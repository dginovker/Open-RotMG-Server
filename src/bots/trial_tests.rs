use super::runtime::{execute_inputs, held_movement};
use super::*;
use crate::world::Controller;
use std::{cmp::Reverse, collections::BTreeMap};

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
    /// Level 20 at every stat cap with the best tiered gear and eight potions.
    Maxed,
    /// As those who answered dungeon calls in fit-for-calls' runs: level 20, their commonest gear, no potion.
    Caller,
}
fn caller_gear(class: u16) -> [i32; 4] {
    match class {
        0x300 => [0xa74, 0xa59, 0xad3, 0xa4e],
        0x307 => [0xa8b, 0xa63, 0xa8e, 0xabd],
        0x30e => [0xaa0, 0xad5, 0xa94, 0xab8],
        0x310 => [0xa87, 0xa33, 0xa96, 0xabe],
        0x31d => [0xa82, 0xa68, 0xa13, 0xa28],
        0x31e => [0xa82, 0xa0a, 0xa13, 0xa4d],
        0x31f => [0xa47, 0xa54, 0xa93, 0xabe],
        0x320 => [0xa19, 0xaa5, 0xad3, 0xa27],
        0x321 => [0xa9f, 0xaac, 0xa60, 0xa4d],
        0x322 => [0xa1c, 0xab3, 0xad2, 0xa2d],
        0x323 => [0xaa1, 0xa45, 0xa95, 0xabe],
        0x324 => [0xa88, 0xb1d, 0xa8e, 0xa4d],
        0x325 => [0xa85, 0xb30, 0xa94, 0xabd],
        _ => panic!("class {class:#x}"),
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Case {
    dungeon: &'static str,
    class: u16,
    tier: Tier,
    seed: u64,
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
    // Wall seconds spent in: world step, journal, view, decision.
    phases: [f32; 4],
    // Why the bot chose to leave for the Nexus.
    escape: String,
    // (game ms, position, goal, hp) every 5 s.
    trace: Vec<(u64, Pos, String, i32)>,
    last: std::collections::VecDeque<String>,
    xp: i32,
    low: i32,
}

// Oryx's Castle and the worlds past it, which no dungeon portal opens.
const ENDGAME: [&str; 3] = ["oryx-castle", "oryx-chamber", "wine-cellar"];
const LIMIT_MS: u64 = 480_000;
const STALL_MS: u64 = 90_000;
const WARRIOR: u16 = 0x31d;
/// The most skilled persona the live population can produce.
const PRO: Profile = Profile {
    recovery: 0.3,
    reaction: 3,
    // persona.rs: everyone this skilled knows the Lab's pools.
    knows_blue: true,
    ..ARCHETYPES[1]
};

// Route distance to the boss from every tile: walkable ground, breakable walls and keyed doors count, solid walls do not.
fn route_field(
    world: &crate::world::World,
    content: &Content,
    boss: i32,
) -> BTreeMap<(i32, i32), f32> {
    let solid: std::collections::BTreeSet<_> = world
        .entities
        .values()
        .filter(|e| {
            content.objects.get(&e.kind).is_some_and(|o| {
                o.blocks && !o.destructible && crate::dungeon::davy::door_color(e.kind).is_none()
            })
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

// The actors whose deaths finish each dungeon; Clear rules may name a stand-in such as the Tomb anchor.
fn bosses(dungeon: &str) -> Vec<u16> {
    match dungeon {
        // The way to the Chamber opens when both guardians are dead.
        "oryx-castle" => crate::endgame::GUARDIANS.to_vec(),
        "oryx-chamber" => vec![crate::endgame::ORYX],
        "wine-cellar" => vec![crate::endgame::ORYX2],
        "tomb-of-the-ancients" => vec![0xd26, 0xd27, 0xd28, 0xd29, 0xd3d, 0xd3e, 0xd3f],
        "manor-of-the-immortals" => vec![crate::dungeon::manor::BOSS],
        _ => crate::dungeon::DUNGEONS
            .iter()
            .filter(|d| d.1 == dungeon)
            .map(|d| d.3)
            .collect(),
    }
}

fn best(content: &Content, slot: i32) -> i32 {
    content
        .objects
        .iter()
        .filter(|(_, o)| o.slot_type == slot && !o.unsupported_equipment)
        .max_by_key(|(id, o)| (o.tier, Reverse(**id)))
        .map(|(id, _)| i32::from(*id))
        .unwrap()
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
fn character(content: &Content, class: u16, tier: Tier) -> crate::store::Character {
    let mut c = crate::store::Character::fresh(content.get(class).unwrap()).unwrap();
    c.id = 1;
    c.account = 1;
    c.name = "Trial".into();
    match tier {
        Tier::Entry => {
            c.level = 14;
            c.base[0] = 350;
            c.base[3] = 4;
            c.items[0] = weapon(content, class, 4);
        }
        Tier::Geared => {
            c.level = 20;
            c.base[0] = 600;
            c.base[3] = 25;
            c.items[0] = weapon(content, class, 8);
            // A level 20 at the pit: Mithril Armor, a Ring of Paramount Attack and six Health Potions.
            c.items[2] = 0xa12;
            c.items[3] = 0xabf;
            c.items[4..10].fill(0xa22);
        }
        Tier::Caller => {
            c.level = 20;
            for (stat, (low, high)) in c.base.iter_mut().zip(content.classes[&class].growth) {
                *stat += 19 * (low + high) / 2;
            }
            c.items[..4].copy_from_slice(&caller_gear(class));
        }
        Tier::Maxed => {
            c.level = 20;
            c.base = content.classes[&class].caps;
            for slot in 0..3 {
                c.items[slot] = best(content, content.objects[&class].slots[slot]);
            }
            // Ring of Exalted Health, six Health and two Magic Potions.
            c.items[3] = 0xacd;
            c.items[4..10].fill(0xa22);
            c.items[10..12].fill(0xa23);
        }
    }
    c.hp = c.base[0];
    c
}

fn goal_name(goal: &Goal) -> String {
    format!("{goal:?}").split('(').next().unwrap().to_owned()
}

// The server journals terminals between ticks; without it defeated walls and snakes stay in custody.
fn journal_terminals(world: &mut crate::world::World, drain: &crate::world::Drain) {
    if world.pending_terminal_events().is_empty() && world.delivery_events().is_empty() {
        return;
    }
    drain.refresh(world).unwrap();
    drain.run(world).unwrap();
}

pub(super) fn trial(seed: u64, tier: Tier, profile: Profile) -> Trial {
    trial_until(seed, tier, profile, LIMIT_MS)
}

pub(super) fn trial_until(seed: u64, tier: Tier, profile: Profile, limit_ms: u64) -> Trial {
    let case = Case {
        dungeon: "snake-pit",
        class: WARRIOR,
        tier,
        seed,
    };
    run(case, profile, limit_ms)
}

pub(super) fn run(case: Case, profile: Profile, limit_ms: u64) -> Trial {
    let seed = case.seed;
    let content = content();
    // The live creation path for a portal into the pit: a prepared dungeon instance with its XML template, population and clear rule.
    let mut directory =
        crate::world::Directory::fixture(content.clone(), 16, seed, Some(seed), 2).unwrap();
    let instance = directory
        .prepared_instance_with_seed(case.dungeon, seed)
        .unwrap();
    let mut world = directory.worlds.remove(&instance).unwrap();
    if case.dungeon == crate::endgame::CASTLE {
        // `replace_realm` lands fewer than 20 arrivals on the first island.
        Arc::make_mut(&mut world.map).spawns.truncate(1);
    }
    // Same seeding as the realm path in world.rs, so a seed replays.
    world.rng = rand::rngs::StdRng::seed_from_u64(seed);
    world.event_rng = rand::rngs::StdRng::seed_from_u64(seed ^ 0x7265616c6d);
    let bosses = bosses(case.dungeon);
    let boss_life = |world: &crate::world::World| -> i32 {
        world
            .entities
            .values()
            .filter(|e| bosses.contains(&e.kind))
            .map(|e| e.hp)
            .sum()
    };
    let boss = world
        .entities
        .values()
        .find(|e| bosses.contains(&e.kind))
        .unwrap_or_else(|| panic!("{case:?} has no boss at entry"))
        .id;
    let boss_pos = world.entities[&boss].pos;
    let player = world
        .enter(character(&content, case.class, case.tier), None)
        .unwrap();
    // Ability cooldowns read the game clock; a free-running one let 1 ms of jitter move a helm cast and fork a replay.
    directory.clock.set_paused(true);
    world.players.get_mut(&player).unwrap().controller = Controller::Autonomous;
    let view = world.player_view(1, player, world.now).unwrap();
    let mut brain = Brain::new(profile, &view);
    let start_distance = world.players[&player].pos.distance(boss_pos);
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
    let boss_hp_start = boss_life(&world);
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
    let mut hits_mark = 0;
    let mut newest = world.entities.keys().copied().max().unwrap();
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
    let mut escape = String::new();
    let mut trace = Vec::new();
    let mut recent = std::collections::VecDeque::new();
    let xp0 = world.players[&player].character.exp;
    let (mut xp, mut low) = (0, i32::MAX);
    let mut hp = world.players[&player].character.hp;
    let drain = crate::world::Drain::open(&world).unwrap();
    let mut phases = [0_f32; 4];
    let outcome = loop {
        let timer = std::time::Instant::now();
        world.step();
        phases[0] += timer.elapsed().as_secs_f32();
        directory
            .clock
            .advance(std::time::Duration::from_millis(50));
        let timer = std::time::Instant::now();
        journal_terminals(&mut world, &drain);
        phases[1] += timer.elapsed().as_secs_f32();
        enemy_shots += world
            .bullets
            .iter()
            .filter(|b| !b.friendly && b.born == world.now)
            .count() as u32;
        if let Some(p) = world.players.get(&player) {
            damage_taken += (hp - p.character.hp).max(0);
            if p.character.hp != hp {
                recent.push_back(format!("{} hp {hp}->{}", world.now, p.character.hp));
            }
            hp = p.character.hp;
            low = low.min(hp);
            xp = p.character.exp - xp0;
        }
        while recent.len() > 60 {
            recent.pop_front();
        }
        potions_left = potions_left.min(health_potions(&world).unwrap_or(potions_left));
        let before = (kills, walls_broken);
        greaters.retain(|id| {
            let alive = world.entities.contains_key(id);
            greater_kills += u32::from(!alive);
            alive
        });
        // Enemies made during the run, such as a Sarcophagus's priests, are progress too; endless swarms give no experience.
        for (id, e) in world.entities.iter() {
            let o = &content.objects[&e.kind];
            if *id > newest && o.enemy && o.xp_multiplier > 0. {
                tracked.push((*id, false));
            }
        }
        newest = world.entities.keys().copied().fold(newest, i32::max);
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
            let seen = world.player_view(1, player, world.now).unwrap();
            let near = seen
                .objects
                .iter()
                .filter(|o| content.objects[&o.kind].enemy && o.position.distance(p.pos) < 12.)
                .count();
            trace.push((
                world.now,
                p.pos,
                format!(
                    "{last:?} air {} near {near} route {:.0} mp {} pots {potions_left} boss {}",
                    seen.character.oxygen,
                    route_at(p.pos),
                    p.character.mp,
                    boss_life(&world)
                ),
                p.character.hp,
            ));
        }
        if !world.pending_deaths_where(|id, _| id == player).is_empty() {
            break Outcome::Died;
        }
        if world.cleared {
            break Outcome::Cleared;
        }
        let life = boss_life(&world);
        let p = world.players[&player].pos;
        route_left = route_left.min(route_at(p));
        if world.now >= 60_000 {
            route_60.get_or_insert(route_left);
        }
        let d = p.distance(boss_pos);
        if d + 0.5 < closest || life < boss_hp {
            closest = closest.min(d);
            boss_hp = life;
            best_at = world.now;
        }
        // Progress also means killing, breaking cover, or uncovering 10 or more new tiles.
        if (kills, walls_broken) != before || tiles_seen >= tiles_mark + 10 {
            best_at = world.now;
        }
        if tiles_seen >= tiles_mark + 10 {
            tiles_mark = tiles_seen;
        }
        // Fights with healers or a boss of 100000 HP go longer than this without a kill; landing hits is not wandering.
        let hits = world.players[&player].character.lifetime.projectile_hits;
        if hits >= hits_mark + 50 {
            hits_mark = hits;
            best_at = world.now;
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
        let timer = std::time::Instant::now();
        let mut view = world.player_view(1, player, world.now).unwrap();
        phases[2] += timer.elapsed().as_secs_f32();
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
        let timer = std::time::Instant::now();
        let decision = brain.decide(&view, &content).unwrap();
        phases[3] += timer.elapsed().as_secs_f32();
        {
            let mut near: Vec<_> = view
                .objects
                .iter()
                .filter(|o| {
                    content.objects[&o.kind].enemy
                        && o.hp > 0
                        && o.position.distance(view.position) < 9.
                })
                .map(|o| {
                    (
                        o.position.distance(view.position),
                        content.objects[&o.kind]
                            .name
                            .replace(" of the Abyss", "")
                            .replace("Lair ", ""),
                        o.hp,
                    )
                })
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            recent.push_back(format!(
                "{} {:?} at {:.1},{:.1} hp {} step {:?} aim {} shots {} near {}",
                world.now,
                decision.goal,
                view.position.x,
                view.position.y,
                view.character.hp,
                decision.movement.map(|m| (
                    (m.x - view.position.x) as i32,
                    (m.y - view.position.y) as i32
                )),
                decision.aim.is_some(),
                view.projectiles
                    .iter()
                    .filter(|b| hostile(&view, b.owner))
                    .count(),
                near.iter()
                    .map(|(d, n, h)| format!("{n}@{d:.1}/{h}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        if let Some(journey) = &decision.journey {
            let name = format!("{journey:?}");
            if !journeys.contains(&name) {
                journeys.push(name);
            }
            escape = brain
                .plan
                .events
                .back()
                .map_or_else(|| format!("{:?}", decision.goal), |e| e.reason.clone());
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
        boss_hp,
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
        escape,
        phases,
        trace,
        last: recent,
        xp,
        low,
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

// No quest arrow leads to Dr Terrible: the old bot fought the first room until it stalled 292 tiles away from him.
#[test]
fn mad_lab_bot_finds_dr_terrible_and_hurts_him() {
    let case = Case {
        dungeon: "mad-lab",
        class: WARRIOR,
        tier: Tier::Maxed,
        seed: 1,
    };
    let t = run(case, PRO, 300_000);
    assert!(t.boss_hp < t.boss_hp_start / 2, "{t:?}");
}

// Every key, every matching door and all eight of Davy's lanterns stand between the entrance and a clear.
#[test]
fn locker_bot_opens_the_way_to_davy_and_lights_his_lanterns() {
    let case = Case {
        dungeon: crate::dungeon::davy::TEMPLATE,
        class: WARRIOR,
        tier: Tier::Maxed,
        seed: 3,
    };
    let t = run(case, PRO, 900_000);
    assert_eq!(t.outcome, Outcome::Cleared, "{t:?}");
}

fn listed<T: std::str::FromStr>(name: &str) -> Option<Vec<T>> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .split(',')
            .map(|s| s.parse().unwrap_or_else(|_| panic!("{name}={value}")))
            .collect(),
    )
}

// Every class soloing every dungeon: `DUNGEONS=sprite-world CLASSES=Wizard,Knight SEEDS=1,2 THREADS=6 DETAIL=1 cargo test dungeon_matrix -- --ignored --nocapture`
#[test]
#[ignore]
fn dungeon_matrix() {
    let content = content();
    let dungeons = listed::<String>("DUNGEONS");
    let classes = listed::<String>("CLASSES");
    let seeds = listed("SEEDS").unwrap_or(vec![1]);
    let limit = listed::<u64>("LIMIT_S").map(|l| l[0]);
    let mut cases = Vec::new();
    for &seed in &seeds {
        for dungeon in crate::dungeon::DUNGEONS
            .map(|d| d.1)
            .into_iter()
            .chain(ENDGAME)
        {
            for &class in content.classes.keys() {
                let name = &content.objects[&class].name;
                if dungeons
                    .as_ref()
                    .is_none_or(|d| d.iter().any(|d| d == dungeon))
                    && classes.as_ref().is_none_or(|c| c.contains(name))
                {
                    cases.push(Case {
                        dungeon,
                        class,
                        tier: Tier::Maxed,
                        seed,
                    });
                }
            }
        }
    }
    assert!(!cases.is_empty(), "no dungeon and class match");
    let next = std::sync::atomic::AtomicUsize::new(0);
    let tally = std::sync::Mutex::new(BTreeMap::<_, (u32, u32)>::new());
    std::thread::scope(|scope| {
        for _ in 0..listed("THREADS").map_or(4, |t| t[0]) {
            scope.spawn(|| {
                while let Some(&case) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
                {
                    let class = content.objects[&case.class].name.as_str();
                    let started = std::time::Instant::now();
                    // A Priest takes 500 s on average to reach Thessal and 160 s to kill her; live play has no limit.
                    let limit = limit.unwrap_or(match case.dungeon {
                        "ocean-trench" => 1200,
                        // Its three bosses have 270000 HP between them.
                        "tomb-of-the-ancients" => 7200,
                        "oryx-castle" | "oryx-chamber" | "wine-cellar" => 3600,
                        _ => 900,
                    }) * 1000;
                    let ran = std::panic::catch_unwind(|| run(case, PRO, limit));
                    let mut tally = tally.lock().unwrap();
                    let cell = tally.entry((case.dungeon, class)).or_default();
                    cell.1 += 1;
                    let Ok(mut t) = ran else {
                        println!("CASE {} {class} {} PANIC", case.dungeon, case.seed);
                        continue;
                    };
                    cell.0 += u32::from(t.outcome == Outcome::Cleared);
                    t.hits.sort_by_key(|h| Reverse(h.2));
                    let mut goals: Vec<_> = t.goals.iter().collect();
                    goals.sort_by_key(|g| Reverse(g.1));
                    println!(
                        "CASE {} {class} {} {:?} {}s wall {:.0}s {:.0?} route {:.0}->{:.0} boss {}/{} kills {} damage {} potions {} escape {:?} goals {:?} hits {:?}",
                        case.dungeon,
                        case.seed,
                        t.outcome,
                        t.game_ms / 1000,
                        started.elapsed().as_secs_f32(),
                        t.phases,
                        t.start_route,
                        t.route_left,
                        t.boss_hp,
                        t.boss_hp_start,
                        t.kills,
                        t.damage_taken,
                        t.potions_drunk,
                        t.escape,
                        &goals[..goals.len().min(4)],
                        &t.hits[..t.hits.len().min(5)],
                    );
                    if listed::<u8>("DETAIL").is_some() {
                        for (ms, pos, goal, hp) in &t.trace {
                            println!(
                                "  {}s ({:.0},{:.0}) {goal} hp {hp}",
                                ms / 1000,
                                pos.x,
                                pos.y
                            );
                        }
                    }
                }
            });
        }
    });
    for ((dungeon, class), (cleared, runs)) in tally.into_inner().unwrap() {
        println!("TALLY {dungeon} {class} {cleared}/{runs}");
    }
}

// What answering a dungeon call is like for one level 20: `SEEDS=1,2 THREADS=4 cargo test caller_lab -- --ignored --nocapture`
#[test]
#[ignore]
fn caller_lab() {
    let content = content();
    let personas: Vec<_> = persona::PERSONAS
        .iter()
        .filter(|p| p.role != persona::Role::Trader && p.role != persona::Role::Merchant)
        .copied()
        .collect();
    let tier = match listed::<String>("TIER").as_ref().map(|t| t[0].as_str()) {
        Some("Maxed") => Tier::Maxed,
        Some("Geared") => Tier::Geared,
        Some("Entry") => Tier::Entry,
        _ => Tier::Caller,
    };
    let mut cases = Vec::new();
    for seed in listed::<u64>("SEEDS").expect("SEEDS") {
        for dungeon in listed::<String>("DUNGEONS")
            .map_or(vec!["abyss-of-demons", "undead-lair"], |d| {
                d.into_iter().map(|d| &*d.leak()).collect()
            })
        {
            for &class in content.classes.keys() {
                cases.push((
                    Case {
                        dungeon,
                        class,
                        tier,
                        seed,
                    },
                    personas[(seed as usize * 31 + class as usize * 7) % personas.len()],
                ));
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..listed("THREADS").map_or(4, |t| t[0]) {
            scope.spawn(|| {
                while let Some(&(case, persona)) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
                {
                    let name = &content.objects[&case.class].name;
                    let Ok(t) = std::panic::catch_unwind(|| {
                        run(
                            case,
                            persona,
                            1000 * listed("LIMIT_S").map_or(600, |l| l[0]),
                        )
                    }) else {
                        println!("ROW\t{}\t{name}\t{}\tPANIC", case.dungeon, case.seed);
                        continue;
                    };
                    let mut row = format!(
                        "ROW\t{}\t{name}\t{}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                        case.dungeon,
                        case.seed,
                        t.outcome,
                        t.game_ms,
                        t.kills,
                        t.xp,
                        t.low,
                        t.escape,
                        persona.name,
                        persona.stars
                    );
                    if t.outcome == Outcome::Died || listed::<u8>("DETAIL").is_some() {
                        for line in &t.last {
                            row += &format!("  {line}\n");
                        }
                        let mut hits = t.hits.clone();
                        hits.sort_by_key(|h| Reverse(h.2));
                        row += &format!("  hits {:?}\n", &hits[..hits.len().min(4)]);
                    }
                    print!("{row}");
                }
            });
        }
    });
}
