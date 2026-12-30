//! A person with a level 16 bot along in a Sprite World: the bot decides to come, then both play by the live rules.
use super::*;

const SPRITE: u16 = 0x70c;
const NEAR: f32 = 12.;

struct Body {
    id: i32,
    brain: Brain,
    last: Goal,
}

/// Average growth to this level, with weapon and armor of one tier and two Health Potions.
fn leveling(content: &Content, class: u16, level: i32, tier: u8) -> crate::store::Character {
    let mut c = character(content, class, Tier::Entry);
    let rules = &content.classes[&class];
    c.base = crate::store::Character::fresh(content.get(class).unwrap()).unwrap().base;
    c.level = level;
    for (i, (min, max)) in rules.growth.iter().enumerate() {
        c.base[i] = (c.base[i] + (level - 1) * (min + max) / 2).min(rules.caps[i]);
    }
    c.items[0] = gear(content, class, 0, tier);
    // #1845 takes nobody with less than 4 defense along, which a robe gives from tier 3.
    let robe = u8::from(tier == 2 && class == crate::content::WIZARD);
    c.items[2] = gear(content, class, 2, tier + robe);
    c.items[4..6].fill(0xa22);
    (c.hp, c.mp) = (c.base[0], c.base[1]);
    c
}

/// The bot's own answer to a person beside it in the Realm who asks it along, and the outing that follows from a yes.
fn asked(
    view: &mut PlayerView,
    content: &Content,
    profile: Profile,
) -> (String, adventures::Society, Option<adventures::Adventure>) {
    let (name, template) = (view.map.name.clone(), view.map.template.clone());
    (view.map.name, view.map.template) = ("Realm".into(), Some("realm".into()));
    let mut brain = Brain::new(profile, view);
    let mut society = adventures::Society::default();
    society.register(1, Default::default(), &profile);
    let answer = brain
        .asked_along(view, content, (2, "Rue"), SPRITE, &mut society)
        .unwrap();
    let group = society.group(1, view.elapsed_ms);
    (view.map.name, view.map.template) = (name, template);
    (answer, society, group)
}

fn act(world: &mut crate::world::World, body: &mut Body, view: &PlayerView, decision: Decision) {
    let (id, brain) = (body.id, &mut body.brain);
    body.last = decision.goal.clone();
    brain.goal = decision.goal;
    brain.destination = decision.movement;
    let reaction = brain.profile.reaction;
    let grid = (brain.hazard_movement.take())
        .or_else(|| brain.navigation.clone())
        .expect("navigation");
    let held = combat::held_distance(view, reaction);
    let preferred = view.quest.filter(|quest| {
        (brain.unreachable.get(quest)).is_none_or(|until| view.time_ms >= *until)
            && (matches!(brain.goal, Goal::Hunt(id) | Goal::Fight(id) if id == *quest)
                || (view.inputs.as_ref()).is_some_and(|i| i.preferred_quest == Some(*quest)))
    });
    let unreachable = brain.unreachable.clone();
    let movement =
        (decision.movement).and_then(|goal| held_movement(&grid, world.players[&id].pos, goal, held));
    let session = (id, view.session.account, view.session.character);
    let applied = execute_inputs(world, session, movement, decision.aim, decision.item, reaction)
        .and_then(|plan| {
            let inputs = world.players.get_mut(&id).unwrap().inputs.as_mut().unwrap();
            inputs.preferred_quest = preferred;
            inputs.unreachable_targets = unreachable;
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
            let after = world.player_view(1, id, world.now).unwrap();
            brain.mind.events.committed(&after).unwrap();
        }
        Ok(false) => brain.mind.events.rejected(),
        Err(_) => {
            brain.mind.events.rejected();
            if let Some(input) = &mut world.players.get_mut(&id).unwrap().inputs {
                input.release();
            }
            if let Some(pos) = brain.destination {
                brain.blocked.insert(tile(pos), view.tick + 100);
            }
        }
    }
}

fn outing(seed: u64, class: u16, profile: Profile, fork: bool, new: bool) -> String {
    plan::GAME_MS.set(1_800_000_000_000);
    let content = content();
    let way = format!("{seed} {} {}", if fork { "fork" } else { "behind" }, if new { "new" } else { "old" });
    let mut directory =
        crate::world::Directory::fixture(content.clone(), 16, seed, Some(seed), 2).unwrap();
    let scope = directory.prepared_instance_with_seed("sprite-world", seed).unwrap();
    directory.clock.set_paused(true);
    let world = directory.worlds.get_mut(&scope).unwrap();
    world.rng = rand::rngs::StdRng::seed_from_u64(seed);
    world.event_rng = rand::rngs::StdRng::seed_from_u64(seed ^ 0x7265616c6d);
    let boss = world.entities.values().find(|e| e.kind == 0xd06).unwrap().id;
    let boss_at = world.entities[&boss].pos;
    let mut person = character(&content, crate::content::WIZARD, Tier::Geared);
    (person.id, person.account, person.name) = (2, 2, "Rue".into());
    let me = world.enter(leveling(&content, class, 16, 2), None).unwrap();
    let rue = world.enter(person, None).unwrap();
    for id in [me, rue] {
        world.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    }
    world.updates(me, true).unwrap();
    world.updates(rue, true).unwrap();
    let see = |world: &crate::world::World, id: i32| {
        let mut view = world.player_view(1, id, world.now).unwrap();
        view.lifecycle.output = OutputState::Live;
        view
    };
    let mut view = see(world, me);
    let (answer, mut society, group) = asked(&mut view, &content, profile);
    assert!(group.is_some(), "stayed behind: {answer}");
    let mut bot = Body { id: me, brain: Brain::new(profile, &view), last: Goal::Wait };
    if !new {
        bot.brain.noticed = None;
    }
    let mut friend = Body {
        id: rue,
        brain: Brain::new(ARCHETYPES[1], &see(world, rue)),
        last: Goal::Wait,
    };
    // The person plays the same in both arms.
    friend.brain.noticed = None;

    let field = route_field(world, &content, boss_at);
    let walked = route_field(world, &content, world.players[&me].pos);
    let at = |field: &BTreeMap<(i32, i32), f32>, p: Pos| {
        field.get(&(p.x as i32, p.y as i32)).copied().unwrap_or(f32::MAX)
    };
    let start = at(&field, world.players[&me].pos);
    let off = |p: Pos| (at(&walked, p) + at(&field, p) - start) / 2.;
    // The deepest side way within seventy steps.
    let side = (walked.iter().filter(|(_, w)| **w <= 70.))
        .map(|(p, w)| (Pos { x: p.0 as f32 + 0.5, y: p.1 as f32 + 0.5 }, *w))
        .filter(|(p, _)| off(*p) >= 15.)
        .max_by(|a, b| off(a.0).total_cmp(&off(b.0)).then(b.1.total_cmp(&a.1)))
        .map(|(p, _)| p);
    if fork && side.is_none() {
        return "NOFORK".into();
    }
    let detour = side.map(|p| route_field(world, &content, p));
    let (mut away, mut looked, mut joined) = (fork, None::<u64>, None);
    let drain = crate::world::Drain::open(world).unwrap();
    let (mut gone, mut switches, mut together, mut samples) = (None, 0, 0, 0);
    let (mut apart, mut longest, mut fights, mut alone, mut helped) = (None, 0, 0, 0, 0);
    let (mut best, mut best_at, mut hits, mut tiles) = (f32::MAX, 0, 0, 0);
    let (mut wrong, mut astray, mut arrived) = (Vec::new(), None, None);
    let mut past = std::collections::VecDeque::new();
    let (mut stuck, mut low, mut regroups) = (None, 1_f32, 0);
    let (mut rue_pos, mut goals) = (boss_at, BTreeMap::new());
    let detail = listed::<u8>("DETAIL").is_some();
    let fine = listed::<u8>("FINE").is_some();
    let mut why = String::new();
    let outcome = loop {
        let world = directory.worlds.get_mut(&scope).unwrap();
        world.step();
        directory.clock.advance(std::time::Duration::from_millis(50));
        journal_terminals(world, &drain);
        let now = world.now;
        plan::GAME_MS.set(1_800_000_000_000 + now);
        if !world.pending_deaths_where(|id, _| id == me).is_empty() {
            break Outcome::Died;
        }
        if world.cleared {
            break Outcome::Cleared;
        }
        if gone.is_none() && !world.pending_deaths_where(|id, _| id == rue).is_empty() {
            gone = Some(("died", now));
            bot.brain.escort.died = true;
        }
        let pos = world.players[&me].pos;
        if gone.is_none() {
            rue_pos = world.players[&rue].pos;
        }
        let gap = pos.distance(rue_pos);
        let count = |id: &i32| {
            (world.players.get(id)).map_or((0, 0), |p| (p.character.lifetime.projectile_hits, p.character.tiles))
        };
        let (a, b) = (count(&me), count(&rue));
        let route = at(&field, pos).min(at(&field, rue_pos));
        let resting = matches!(bot.last, Goal::Recover) || matches!(friend.last, Goal::Recover);
        if route + 0.5 < best || a.0 + b.0 >= hits + 30 || a.1 + b.1 >= tiles + 10 || resting {
            (best, best_at) = (best.min(route), now);
            (hits, tiles) = (a.0 + b.0, a.1 + b.1);
        }
        if now - best_at > 60_000 {
            break Outcome::Stalled;
        }
        if now > 900_000 {
            break Outcome::Timeout;
        }
        if at(&field, pos) <= 12. {
            arrived.get_or_insert(now);
        }
        if arrived.is_none() && walked.contains_key(&(pos.x as i32, pos.y as i32)) {
            match &mut astray {
                None if off(pos) >= 3. => astray = Some(off(pos)),
                Some(_) if off(pos) < 3. => {
                    wrong.extend(astray.take().filter(|deep| *deep >= 10.));
                }
                Some(deep) => *deep = deep.max(off(pos)),
                None => {}
            }
        }
        if now % 250 == 0 {
            samples += 1;
            past.push_back((now, pos, a.0, matches!(bot.last, Goal::Recover), gap));
            if past.front().is_some_and(|p| now - p.0 > 60_000) {
                let first = past.pop_front().unwrap();
                let still = past.iter().all(|p| p.1.distance(first.1) < 3. && !p.3);
                // Keeping someone company, who may be resting, is not being stuck.
                if still && a.0 < first.2 + 10 && past.iter().any(|p| p.4 > NEAR) {
                    stuck.get_or_insert(now);
                }
            }
            if detail && now % 2000 == 0 {
                println!("  {way} {}s bot {:.0?} {:?} hp {} off {:.0} rue {:.0?} {:?} gap {gap:.0}", now / 1000, (pos.x, pos.y), bot.last, world.players[&me].character.hp, off(pos), (rue_pos.x, rue_pos.y), friend.last);
            }
            if gone.is_none() {
                together += i32::from(gap <= NEAR);
                match (apart, gap > NEAR) {
                    (None, true) => apart = Some(now),
                    (Some(since), true) => longest = longest.max(now - since),
                    _ => apart = None,
                }
                let hostile = world.entities.values().any(|e| {
                    let o = &content.objects[&e.kind];
                    o.enemy && !o.blocks && e.hp > 0 && e.pos.distance(rue_pos) < 8.
                });
                if hostile {
                    fights += 1;
                    alone += i32::from(gap > NEAR);
                    helped += i32::from(gap <= NEAR && bot.brain.last_aim + 1000 > now);
                }
            }
        }

        let mut teleport = None;
        if gone.is_none() {
            let mut view = see(world, rue);
            if !view.lifecycle.busy && view.tick >= friend.brain.next_decision {
                let near_boss = rue_pos.distance(boss_at) <= 20.;
                if away && side.is_some_and(|p| p.distance(rue_pos) < 3.) {
                    if looked.is_none() {
                        joined = Some(gap);
                    }
                    away = now < *looked.get_or_insert(now) + 5000;
                }
                let behind = !fork && !near_boss;
                friend.brain.companion = behind.then_some(me);
                friend.brain.invitation_until = u64::MAX;
                if away || behind {
                    view.quest = None;
                    view.objects.retain(|o| o.id != boss || near_boss);
                }
                let mut d = friend.brain.decide(&view, &content).unwrap();
                let free = friend.brain.activity != Activity::Survive
                    && !matches!(d.goal, Goal::Fight(_) | Goal::Loot(_));
                if away && free {
                    let detour = detour.as_ref().unwrap();
                    let mut path = vec![tile(rue_pos)];
                    while path.len() < 6 {
                        let (x, y) = path[path.len() - 1];
                        let steps = |p: &(i16, i16)| {
                            detour.get(&(i32::from(p.0), i32::from(p.1))).copied().unwrap_or(f32::MAX)
                        };
                        let next = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                            .into_iter()
                            .min_by(|a, b| steps(a).total_cmp(&steps(b)))
                            .unwrap();
                        if steps(&next) >= steps(&(x, y)) {
                            break;
                        }
                        path.push(next);
                    }
                    let grid = friend.brain.navigation.clone().unwrap();
                    d.movement = grid.follow(rue_pos, &path[1..]);
                }
                match d.journey {
                    Some(Journey::Regroup(to)) => {
                        teleport = Some((rue, to));
                        d.journey = None;
                        act(world, &mut friend, &view, d);
                    }
                    Some(_) => {
                        gone = Some(("left", now));
                        world.leave(rue).unwrap();
                    }
                    None => act(world, &mut friend, &view, d),
                }
            }
        }
        let view = see(world, me);
        low = low.min(view.character.hp as f32 / view.character.stats[0] as f32);
        if !view.lifecycle.busy && view.tick >= bot.brain.next_decision {
            bot.brain.group = society.group(1, view.elapsed_ms);
            if bot.brain.escort(&view).is_some_and(|word| word.over.is_some()) {
                society.leave(2);
                bot.brain.group = None;
                bot.brain.escort = escort::Escort::default();
            }
            let mut d = bot.brain.decide(&view, &content).unwrap();
            if fine {
                println!("  {way} {now} {:?} {:?} {:?} {:?} {:?} hp {} mp {} exp {} items {:?} rue {rue_pos:?} {:?}", pos, d.goal, d.movement, d.item, bot.brain.plan.owner(), view.character.hp, view.character.mp, view.character.experience, view.character.items, friend.last);
            }
            *goals.entry(goal_name(&d.goal)).or_insert(0) += 1;
            let follows = |g: &Goal| matches!(g, Goal::Follow(_));
            switches += i32::from(follows(&d.goal) != follows(&bot.last));
            match d.journey {
                Some(Journey::Regroup(to)) => {
                    teleport = Some((me, to));
                    regroups += 1;
                    d.journey = None;
                    act(world, &mut bot, &view, d);
                }
                Some(_) => {
                    why = (bot.brain.plan.events.back()).map_or(String::new(), |e| e.reason.clone());
                    let near: Vec<_> = (view.objects.iter())
                        .filter(|o| content.objects[&o.kind].enemy && o.position.distance(pos) < 10.)
                        .map(|o| content.objects[&o.kind].name.as_str())
                        .collect();
                    why = format!("{why} hp {} gap {gap:.0} route {:.0} off {:.0} near {near:?}", view.character.hp, at(&field, pos), off(pos));
                    break Outcome::Escaped;
                }
                None => act(world, &mut bot, &view, d),
            }
        }
        if let Some((id, to)) = teleport {
            let received = directory.clock.now();
            let _ = directory.teleport(id, to, received);
        }
    };
    let world = &directory.worlds[&scope];
    let credited = (world.players.get(&me)).is_some_and(|p| p.character.clears()[2] > 0);
    format!(
        "{outcome:?} {}s credited {credited} person {gone:?} arrived {:?} wrong {wrong:.0?} together {}% longest {}s fights {fights} alone {alone} helped {helped} joined {joined:.0?} switches {switches} stuck {stuck:?} regroups {regroups} low {low:.2} goals {goals:?} why {why:?} answer {answer:?}",
        world.now / 1000,
        arrived.map(|ms| ms / 1000),
        100 * together / samples.max(1),
        longest / 1000,
    )
}

/// `SEEDS=1,2 PERSONA=BoxxyCC THREADS=4 cargo test company -- --ignored --nocapture`
#[test]
#[ignore]
fn company() {
    let content = content();
    let profile = selected_profile(&listed::<String>("PERSONA").unwrap()[0]).unwrap();
    for class in [crate::content::WIZARD, 0x31e] {
        for (level, tier) in [(13, 2), (16, 1), (16, 2), (20, 2)] {
            let mut d = crate::world::Directory::fixture(content.clone(), 16, 1, Some(1), 2).unwrap();
            let scope = d.prepared_instance_with_seed("sprite-world", 1).unwrap();
            let world = d.worlds.get_mut(&scope).unwrap();
            let me = world.enter(leveling(&content, class, level, tier), None).unwrap();
            let mut person = character(&content, class, Tier::Geared);
            (person.id, person.account, person.name) = (2, 2, "Rue".into());
            world.enter(person, None).unwrap();
            world.updates(me, true).unwrap();
            let mut view = world.player_view(1, me, 1000).unwrap();
            view.lifecycle.output = OutputState::Live;
            let stats = view.character.stats;
            let alone = progression::ready(&view, &content, SPRITE);
            let (answer, _, group) = asked(&mut view, &content, profile);
            println!("ASKED {class:#x} level {level} tier {tier} hp {} def {} alone {alone} comes {} says {answer:?}", stats[0], stats[3], group.is_some());
        }
    }
    let mut cases = vec![];
    for seed in listed::<u64>("SEEDS").unwrap() {
        for class in listed::<u16>("CLASS").unwrap() {
            for fork in [false, true] {
                for new in [true] {
                    cases.push((seed, class, fork, new));
                }
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..listed("THREADS").map_or(4, |t| t[0]) {
            scope.spawn(|| {
                while let Some(&(seed, class, fork, new)) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
                {
                    let ran = std::panic::catch_unwind(|| outing(seed, class, profile, fork, new));
                    let (way, arm) = (if fork { "fork" } else { "behind" }, if new { "new" } else { "old" });
                    println!("COMPANY {way} {class:#x} {seed} {arm} {}", ran.unwrap_or("PANIC".into()));
                }
            });
        }
    });
}
