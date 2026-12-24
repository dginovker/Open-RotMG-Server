use super::runtime::{execute_inputs, held_movement};
use super::*;
use crate::world::Controller;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Cleared,
    Died,
    Escaped,
    Stalled,
    Timeout,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Tier {
    Entry,
    Geared,
}

#[allow(dead_code)]
#[derive(Debug)]
pub(super) struct Trial {
    outcome: Outcome,
    game_ms: u64,
    goals: BTreeMap<String, u32>,
    journeys: Vec<String>,
    start_distance: f32,
    closest: f32,
    // Tiles of true route to the boss through breakable walls: at the start and the least seen during the run.
    start_route: f32,
    route_left: f32,
    // `route_left` as of 60 s of game time (or the end of the run).
    route_60: f32,
    // (enemy name, hits, damage taken after defense) per hostile projectile source.
    hits: Vec<(String, u32, i32)>,
    boss_hp: i32,
    boss_hp_start: i32,
    end: Pos,
    end_goal: String,
    enemy_shots: u32,
    damage_taken: i32,
    kills: u32,
    // Greater Pit Snakes and Vipers killed.
    greater_kills: u32,
    // Health Potions drunk.
    potions_drunk: u32,
    walls_broken: u32,
    tiles_seen: u32,
    quest_is_boss: bool,
    quest_lost_at: Option<u64>,
    // (game ms, position, goal, hp) every 5 s.
    trace: Vec<(u64, Pos, String, i32)>,
}

const LIMIT_MS: u64 = 480_000;
const STALL_MS: u64 = 90_000;
const WARRIOR: u16 = 0x31d;

// Route distance to the boss from every tile: walkable ground and breakable walls count, solid walls do not.
fn route_field(
    world: &crate::world::World,
    content: &Content,
    boss: i32,
) -> BTreeMap<(i32, i32), f32> {
    let solid: std::collections::BTreeSet<_> = world
        .entities
        .values()
        .filter(|e| {
            content
                .objects
                .get(&e.kind)
                .is_some_and(|o| o.blocks && !o.destructible)
        })
        .map(|e| (e.pos.x as i32, e.pos.y as i32))
        .collect();
    let open = |x: i32, y: i32| {
        world
            .map
            .cell(x as f32, y as f32)
            .is_some_and(|c| content.grounds[&c.ground] > 0.)
            && !solid.contains(&(x, y))
    };
    let at = world.entities[&boss].pos;
    let start = (at.x as i32, at.y as i32);
    let mut field = BTreeMap::from([(start, 0.)]);
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some((x, y)) = queue.pop_front() {
        let d = field[&(x, y)];
        for next in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
            if !field.contains_key(&next) && open(next.0, next.1) {
                field.insert(next, d + 1.);
                queue.push_back(next);
            }
        }
    }
    field
}

fn content() -> Arc<Content> {
    Arc::new(crate::world::test_content())
}

// First weapon of the class's weapon slot type at exactly this tier.
fn weapon(content: &Content, class: u16, tier: u8) -> i32 {
    let slot = content.objects[&class].slots[0];
    let mut ids: Vec<_> = content
        .objects
        .iter()
        .filter(|(_, o)| o.slot_type == slot && o.tier == Some(tier))
        .map(|(id, _)| *id)
        .collect();
    ids.sort();
    ids[0] as i32
}

// Entry is the bots' own Snake Pit gate (progression.rs `ready`); Geared is a character well past it.
fn character(content: &Content, tier: Tier) -> crate::store::Character {
    let mut c = crate::store::Character::fresh(content.get(WARRIOR).unwrap()).unwrap();
    c.id = 1;
    c.account = 1;
    c.name = "Trial".into();
    match tier {
        Tier::Entry => {
            c.level = 14;
            c.base[0] = 350;
            c.base[3] = 4;
            c.items[0] = weapon(content, WARRIOR, 4);
        }
        Tier::Geared => {
            c.level = 20;
            c.base[0] = 600;
            c.base[3] = 25;
            c.items[0] = weapon(content, WARRIOR, 8);
            // A level 20 at the pit: Mithril Armor, a Ring of Paramount Attack and six Health Potions.
            c.items[2] = 0xa12;
            c.items[3] = 0xabf;
            c.items[4..10].fill(0xa22);
        }
    }
    c.hp = c.base[0];
    c
}

fn goal_name(goal: &Goal) -> String {
    format!("{goal:?}").split('(').next().unwrap().to_owned()
}

// The server journals terminals between ticks; without it defeated walls and snakes stay in custody.
// The shared drain keeps one store file per process and instance and inserts each character only once, so refresh the rows it holds first.
fn journal_terminals(world: &mut crate::world::World) {
    if world.pending_terminal_events().is_empty() && world.delivery_events().is_empty() {
        return;
    }
    // Tests share the process, so one drain at a time owns the files.
    static DRAIN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _owner = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
    let path = world.terminal_store_path();
    if path.exists() {
        let db = rusqlite::Connection::open(&path).unwrap();
        for p in world.players.values() {
            let ch = crate::store::Character {
                lifetime: p.committed_lifetime.clone(),
                ..p.character.clone()
            };
            db.execute(
                "UPDATE characters SET stats=?2, items=?3, revision=?4, alive=?5 WHERE id=?1",
                rusqlite::params![
                    ch.id,
                    serde_json::to_string(&ch).unwrap(),
                    serde_json::to_string(&ch.items).unwrap(),
                    ch.revision,
                    ch.alive
                ],
            )
            .unwrap();
        }
    }
    crate::world::drain_events(world).unwrap();
}

pub(super) fn trial(seed: u64, tier: Tier, profile: Profile) -> Trial {
    trial_until(seed, tier, profile, LIMIT_MS)
}

pub(super) fn trial_until(seed: u64, tier: Tier, profile: Profile, limit_ms: u64) -> Trial {
    let content = content();
    // The live creation path for a portal into the pit: a prepared dungeon instance with its XML template, population and clear rule.
    let mut directory =
        crate::world::Directory::fixture(content.clone(), 16, seed, Some(seed), 2).unwrap();
    let instance = directory
        .prepared_instance_with_seed("snake-pit", seed)
        .unwrap();
    let mut world = directory.worlds.remove(&instance).unwrap();
    // Same seeding as the realm path in world.rs, so a seed replays.
    world.rng = rand::rngs::StdRng::seed_from_u64(seed);
    world.event_rng = rand::rngs::StdRng::seed_from_u64(seed ^ 0x7265616c6d);
    let boss = world.actors().find(|e| e.kind == 0x917).unwrap().id;
    let player = world.enter(character(&content, tier), None).unwrap();
    // Ability cooldowns read the game clock; a free-running one let 1 ms of jitter move a helm cast and fork a replay.
    directory.clock.set_paused(true);
    world.players.get_mut(&player).unwrap().controller = Controller::Autonomous;
    let view = world.player_view(1, player, world.now).unwrap();
    let mut brain = Brain::new(profile, &view);
    let start_distance = world.players[&player]
        .pos
        .distance(world.entities[&boss].pos);
    let field = route_field(&world, &content, boss);
    let route_at = |p: Pos| {
        field
            .get(&(p.x as i32, p.y as i32))
            .copied()
            .unwrap_or(f32::MAX)
    };
    let start_route = route_at(world.players[&player].pos);
    let mut route_left = start_route;
    let mut route_60 = None;
    let (mut goals, mut closest, mut best_at) = (BTreeMap::new(), f32::MAX, 0u64);
    let mut journeys: Vec<String> = Vec::new();
    let boss_hp_start = world.entities[&boss].hp;
    let mut boss_hp = boss_hp_start;
    let mut last = Goal::Wait;
    let (mut enemy_shots, mut damage_taken) = (0u32, 0i32);
    // Dungeon population at entry: (id, is_wall) for every enemy and breakable cover other than the boss.
    let mut tracked: Vec<(i32, bool)> = world
        .entities
        .values()
        .filter(|e| e.id != boss)
        .filter_map(|e| {
            let o = content.objects.get(&e.kind)?;
            // Neck cover is an enemy-flagged Wall, so test the class before the enemy flag.
            if o.class != "Wall" && o.enemy && !o.passive_destructible() {
                Some((e.id, false))
            } else if o.class == "Wall" || o.passive_destructible() || o.destructible {
                Some((e.id, true))
            } else {
                None
            }
        })
        .collect();
    let (mut kills, mut walls_broken) = (0u32, 0u32);
    let mut greaters: Vec<i32> = world
        .entities
        .values()
        .filter(|e| {
            content
                .objects
                .get(&e.kind)
                .is_some_and(|o| o.name.starts_with("Greater Pit"))
        })
        .map(|e| e.id)
        .collect();
    let mut greater_kills = 0u32;
    let health_potions = |world: &crate::world::World| {
        world.players.get(&player).map(|p| {
            p.character
                .items
                .iter()
                .skip(4)
                .filter(|i| **i == 0xa22)
                .count() as u32
        })
    };
    let start_potions = health_potions(&world).unwrap_or(0);
    let mut potions_left = start_potions;
    let (mut tiles_seen, mut tiles_mark) = (0u32, 0u32);
    let mut quest_is_boss = None;
    let mut quest_lost_at = None;
    let mut trace = Vec::new();
    let mut hp = world.players[&player].character.hp;
    let outcome = loop {
        world.step();
        directory
            .clock
            .advance(std::time::Duration::from_millis(50));
        journal_terminals(&mut world);
        enemy_shots += world
            .bullets
            .iter()
            .filter(|b| !b.friendly && b.born == world.now)
            .count() as u32;
        if let Some(p) = world.players.get(&player) {
            damage_taken += (hp - p.character.hp).max(0);
            hp = p.character.hp;
        }
        potions_left = potions_left.min(health_potions(&world).unwrap_or(potions_left));
        let before = (kills, walls_broken);
        greaters.retain(|id| {
            let alive = world.entities.contains_key(id);
            greater_kills += u32::from(!alive);
            alive
        });
        tracked.retain(|&(id, wall)| {
            let alive = world.entities.contains_key(&id);
            if !alive {
                if wall {
                    walls_broken += 1;
                } else {
                    kills += 1;
                }
            }
            alive
        });
        if world.now / 5000 >= trace.len() as u64
            && let Some(p) = world.players.get(&player)
        {
            trace.push((world.now, p.pos, goal_name(&last), p.character.hp));
        }
        if !world.pending_deaths_where(|id, _| id == player).is_empty() {
            break Outcome::Died;
        }
        let Some(b) = world.entities.get(&boss) else {
            break Outcome::Cleared;
        };
        let p = world.players[&player].pos;
        route_left = route_left.min(route_at(p));
        if world.now >= 60_000 {
            route_60.get_or_insert(route_left);
        }
        let d = p.distance(b.pos);
        if d + 0.5 < closest || b.hp < boss_hp {
            closest = closest.min(d);
            boss_hp = b.hp;
            best_at = world.now;
        }
        // Progress also means killing, breaking cover, or uncovering 10 or more new tiles.
        if (kills, walls_broken) != before || tiles_seen >= tiles_mark + 10 {
            best_at = world.now;
        }
        if tiles_seen >= tiles_mark + 10 {
            tiles_mark = tiles_seen;
        }
        // Backing off to heal is not wandering; the clock waits until the bot is fighting or walking again.
        if matches!(last, Goal::Recover) {
            best_at = world.now;
        }
        if world.now - best_at > STALL_MS {
            break Outcome::Stalled;
        }
        if world.now > limit_ms {
            break Outcome::Timeout;
        }
        let mut view = world.player_view(1, player, world.now).unwrap();
        // A bare world has no socket; the controller requires a live output.
        view.lifecycle.output = OutputState::Live;
        tiles_seen = view.tiles.len() as u32;
        if view.quest.is_none() {
            quest_lost_at.get_or_insert(world.now);
        }
        // The rest mirrors the autonomous loop in runtime.rs; the App-only parts (store saves, dialogue, social) are left out.
        if view.lifecycle.busy || view.tick < brain.next_decision {
            continue;
        }
        quest_is_boss.get_or_insert(view.quest == Some(boss));
        let decision = brain.decide(&view, &content).unwrap();
        if let Some(journey) = &decision.journey {
            let name = format!("{journey:?}");
            if !journeys.contains(&name) {
                journeys.push(name);
            }
            // Any journey takes the bot out of the world in the live loop.
            break Outcome::Escaped;
        }
        *goals.entry(goal_name(&decision.goal)).or_insert(0) += 1;
        last = decision.goal.clone();
        brain.goal = decision.goal;
        brain.destination = decision.movement;
        let reaction = brain.profile.reaction;
        let grid = brain
            .hazard_movement
            .take()
            .or_else(|| brain.navigation.clone())
            .expect("virtual input navigation missing");
        let held_distance = combat::held_distance(&view, reaction);
        let walking = decision.journey.is_none();
        let movement = decision.movement.filter(|_| walking);
        let aim = decision.aim.filter(|_| walking);
        let item = decision.item.filter(|_| walking);
        let preferred_quest = view.quest.filter(|quest| {
            brain
                .unreachable
                .get(quest)
                .is_none_or(|until| view.time_ms >= *until)
                && (matches!(brain.goal, Goal::Hunt(id) | Goal::Fight(id) if id == *quest)
                    || view
                        .inputs
                        .as_ref()
                        .is_some_and(|inputs| inputs.preferred_quest == Some(*quest)))
        });
        let unreachable_targets = brain.unreachable.clone();
        let movement = movement
            .and_then(|goal| held_movement(&grid, world.players[&player].pos, goal, held_distance));
        let applied = execute_inputs(&mut world, (player, 1, 1), movement, aim, item, reaction)
            .and_then(|plan| {
                let inputs = world
                    .players
                    .get_mut(&player)
                    .expect("controller input owner")
                    .inputs
                    .as_mut()
                    .expect("accepted controller inputs");
                inputs.preferred_quest = preferred_quest;
                inputs.unreachable_targets = unreachable_targets;
                // The live loop commits the inventory change to the store; here it always succeeds.
                match plan {
                    Some(plan) => {
                        let revision = plan.revision + 1;
                        world.finish_inventory(plan, Ok(revision)).map(|()| true)
                    }
                    None => Ok(false),
                }
            });
        match applied {
            Ok(true) => {
                let after = world.player_view(1, player, world.now).unwrap();
                brain.mind.events.committed(&after).unwrap();
            }
            Ok(false) => brain.mind.events.rejected(),
            Err(_) => {
                brain.mind.events.rejected();
                if let Some(input) = &mut world.players.get_mut(&player).unwrap().inputs {
                    input.release();
                }
                if let Some(pos) = brain.destination {
                    brain.blocked.insert(tile(pos), view.tick + 100);
                }
            }
        }
    };
    Trial {
        outcome,
        game_ms: world.now,
        goals,
        journeys,
        start_distance,
        closest,
        start_route,
        route_left,
        route_60: route_60.unwrap_or(route_left),
        hits: world
            .hits_by_source
            .iter()
            .map(|(kind, (n, damage))| (content.objects[kind].name.clone(), *n, *damage))
            .collect(),
        boss_hp: world.entities.get(&boss).map_or(0, |b| b.hp),
        boss_hp_start,
        end: world
            .players
            .get(&player)
            .map_or(Pos { x: 0., y: 0. }, |p| p.pos),
        end_goal: goal_name(&last),
        enemy_shots,
        damage_taken,
        kills,
        greater_kills,
        potions_drunk: start_potions - potions_left,
        walls_broken,
        tiles_seen,
        quest_is_boss: quest_is_boss.unwrap_or(false),
        quest_lost_at,
        trace,
    }
}

#[test]
fn snake_pit_trial_runs_the_live_dungeon() {
    // Fidelity: the bot must leave spawn, Stheno must be present, and the run must end on its own terms.
    let t = trial(855, Tier::Geared, ARCHETYPES[1]);
    eprintln!("{t:?}");
    assert!(
        t.goals.values().sum::<u32>() > 20,
        "bot made decisions: {t:?}"
    );
    assert!(
        t.closest < t.start_distance,
        "bot moved toward Stheno: {t:?}"
    );
    assert!(t.enemy_shots > 0, "enemies never fired: {t:?}");
    assert!(t.damage_taken > 0, "bot never took damage: {t:?}");
}

#[test]
fn snake_pit_trial_replays_a_seed() {
    let (a, b) = (
        trial(855, Tier::Geared, ARCHETYPES[1]),
        trial(855, Tier::Geared, ARCHETYPES[1]),
    );
    eprintln!("{a:?}\n{b:?}");
    assert_eq!(a.outcome, b.outcome, "{a:?} vs {b:?}");
    assert_eq!(a.game_ms, b.game_ms, "{a:?} vs {b:?}");
    assert_eq!(a.closest, b.closest, "{a:?} vs {b:?}");
    assert_eq!(a.damage_taken, b.damage_taken, "{a:?} vs {b:?}");
    assert_eq!(a.enemy_shots, b.enemy_shots, "{a:?} vs {b:?}");
}

#[test]
fn snake_pit_bot_keeps_hunting_stheno_after_a_blocked_neck() {
    let t = trial(855, Tier::Geared, ARCHETYPES[1]);
    eprintln!("{t:?}");
    assert_eq!(t.quest_lost_at, None, "quest was set aside: {t:?}");
}

// Geared seed 12351 digs through the necks along the spine; the old bot picked walls by straight-line distance and was
// still near the start after a minute.
#[test]
fn snake_pit_bot_digs_toward_stheno_not_into_branches() {
    let t = trial_until(12351, Tier::Geared, ARCHETYPES[1], 90_000);
    eprintln!("{t:?}");
    assert!(
        t.route_60 < 0.75 * t.start_route,
        "bot was not along the route after a minute: {t:?}"
    );
}

// Geared seed 1 sets the neck wall at (64,106) aside at 84 s because a Fight on it had no walk route (and blocks the tile
// for good once it is dug), then shuffles beside it until the stall at 176 s; the route wall must stay breakable.
#[test]
fn snake_pit_bot_keeps_breaking_the_route_wall_after_a_blocked_fight() {
    let t = trial_until(1, Tier::Geared, ARCHETYPES[1], 300_000);
    eprintln!("{t:?}");
    assert!(
        t.route_left < 0.75 * t.start_route,
        "route wall was left standing: {t:?}"
    );
}

// Geared seed 6 dithers in the grate room: dodging between a dozen snakes replaced the route step on most decisions,
// so the bot was still at route 111 of 138 when it stalled at 120 s.
#[test]
fn snake_pit_bot_keeps_its_route_step_while_dodging_in_a_room() {
    let t = trial_until(6, Tier::Geared, ARCHETYPES[1], 120_000);
    eprintln!("{t:?}");
    assert!(
        t.route_left < 0.75 * t.start_route,
        "dodging replaced the route step: {t:?}"
    );
}

// Geared seed 5 hunts for minutes at 40% health with all six potions in the bag: only a retreat or an urgent volley drank.
#[test]
fn snake_pit_bot_drinks_a_potion_while_hunting_hurt() {
    let t = trial_until(5, Tier::Geared, ARCHETYPES[1], 250_000);
    eprintln!("{t:?}");
    assert!(t.potions_drunk >= 1, "no potion before 250 s: {t:?}");
}

fn print_row(tier: Tier, seed: u64, t: &Trial) {
    let mut top: Vec<_> = t.goals.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1));
    println!(
        "{tier:?}	{seed}	{:?}	{}s	start {:.1}	closest {:.1}	route {:.0}->{:.0}	boss_hp {}	end ({:.0},{:.0}) {}	damage {}	journeys {:?}	{:?}",
        t.outcome,
        t.game_ms / 1000,
        t.start_distance,
        t.closest,
        t.start_route,
        t.route_left,
        t.boss_hp,
        t.end.x,
        t.end.y,
        t.end_goal,
        t.damage_taken,
        t.journeys,
        &top[..top.len().min(4)]
    );
    println!("	hits {:?}", t.hits);
    println!(
        "	kills {} greater {}	walls {}	tiles {}	quest_is_boss {}	potions {}",
        t.kills, t.greater_kills, t.walls_broken, t.tiles_seen, t.quest_is_boss, t.potions_drunk
    );
    if matches!(t.outcome, Outcome::Stalled | Outcome::Timeout) {
        let last = t.trace.len().saturating_sub(13);
        for (ms, pos, goal, hp) in &t.trace[last..] {
            println!(
                "	trace {}s ({:.0},{:.0}) {goal} hp {hp}",
                ms / 1000,
                pos.x,
                pos.y
            );
        }
    }
}

// Geared seed 22 spent the run chasing Stheno's pets and swarm, which she remakes every few seconds, and left her at 6091 of 7500.
#[test]
fn snake_pit_bot_leaves_stheno_pets_and_swarm_alone() {
    let t = trial(22, Tier::Geared, ARCHETYPES[1]);
    eprintln!("{t:?}");
    assert!(t.boss_hp < 5500, "Stheno was barely touched: {t:?}");
}

#[test]
#[ignore]
fn snake_pit_sweep() {
    for tier in [Tier::Entry, Tier::Geared] {
        for seed in [855, 12351, 1, 2, 3, 4, 5, 6] {
            print_row(tier, seed, &trial(seed, tier, ARCHETYPES[1]));
        }
    }
}

// The 8 sweep seeds plus 16 more, geared only; trials own their worlds, so they run on parallel threads.
#[test]
#[ignore]
fn snake_pit_sweep_wide() {
    let seeds: Vec<u64> = [855, 12351, 1, 2, 3, 4, 5, 6]
        .into_iter()
        .chain(7..=22)
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let runs = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(&seed) = seeds.get(at) else { break };
                    let t = trial(seed, Tier::Geared, ARCHETYPES[1]);
                    runs.lock().unwrap().push((at, seed, t));
                }
            });
        }
    });
    let mut runs = runs.into_inner().unwrap();
    runs.sort_by_key(|run| run.0);
    for (_, seed, t) in &runs {
        print_row(Tier::Geared, *seed, t);
    }
    let n = runs.len() as f32;
    let count = |o: Outcome| runs.iter().filter(|run| run.2.outcome == o).count();
    println!(
        "SUMMARY runs {} cleared {} died {} escaped {} stalled {} timeout {} mean_route_left {:.1} mean_stheno_hp_left {:.0} damaged_stheno {}",
        runs.len(),
        count(Outcome::Cleared),
        count(Outcome::Died),
        count(Outcome::Escaped),
        count(Outcome::Stalled),
        count(Outcome::Timeout),
        runs.iter().map(|run| run.2.route_left).sum::<f32>() / n,
        runs.iter().map(|run| run.2.boss_hp as f32).sum::<f32>() / n,
        runs.iter()
            .filter(|run| run.2.boss_hp < run.2.boss_hp_start)
            .count()
    );
}
