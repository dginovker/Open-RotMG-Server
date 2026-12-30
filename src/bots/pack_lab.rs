//! Lab only, never merged: single beginners beside real packs of a real Realm.
use super::runtime::{execute_inputs, held_movement};
use super::*;
use crate::world::Controller;

fn tier_item(c: &Content, slot: i32, tier: u8) -> i32 {
    (c.objects.iter())
        .filter(|(_, o)| o.slot_type == slot && o.tier == Some(tier) && !o.unsupported_equipment)
        .map(|(id, _)| i32::from(*id))
        .min()
        .unwrap()
}
#[derive(Default)]
struct Score {
    class: u16,
    pack: u16,
    alive_ms: u64,
    end: &'static str,
    decisions: u32,
    idle: u32,
    shots: u32,
    recoveries: Vec<u64>,
    retreats: Vec<u64>,
    xp: i32,
    crowded: u32,
}

#[test]
#[ignore = "lab"]
fn packs() {
    let seeds = std::env::var("SEEDS").unwrap_or("1".into());
    let mode = std::env::var("DE_REALM").unwrap_or("main".into());
    let c = Arc::new(crate::world::test_content());
    for seed in seeds.split(',').map(|s| s.parse::<u64>().unwrap()) {
        let mut directory = crate::world::Directory::prepared(c.clone(), 85, seed, 1).unwrap();
        let mut world = directory.worlds.remove(&-3).unwrap();
        world.rng = rand::rngs::StdRng::seed_from_u64(seed);
        directory.clock.set_paused(true);
        let drain = crate::world::Drain::open(&world).unwrap();
        let group = |kind: u16| match kind {
            0x64a..=0x650 => 1,
            0x642..=0x645 => 2,
            0x91a => 3,
            _ => 0,
        };
        let djinn = std::env::var("DJINN").is_ok();
        let (level, exp, hp, away) = if djinn {
            (16, 11300, 500, 9.)
        } else {
            (13, 7300, 430, 14.)
        };
        let mut packs: Vec<(usize, u16, Pos)> = (world.entities.values())
            .filter(|e| {
                if djinn {
                    e.kind == 0x91a
                } else {
                    matches!(e.kind, 0x650 | 0x645)
                }
            })
            .map(|e| {
                let near = |o: &&crate::world::Entity| {
                    group(o.kind) == group(e.kind) && o.pos.distance(e.pos) < 10.
                };
                (world.entities.values().filter(near).count(), e.kind, e.pos)
            })
            .collect();
        packs.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.x.total_cmp(&b.2.x)));
        let mut spots: Vec<(u16, Pos, Pos)> = vec![];
        for (_, kind, at) in packs {
            if spots.len() < 16
                && spots.iter().all(|s| s.1.distance(at) > 80.)
                && let Some(start) = (0..40).map(|i| i as f32 * 0.7).find_map(|a| {
                    let p = Pos {
                        x: at.x + away * a.cos(),
                        y: at.y + away * a.sin(),
                    };
                    world.walkable(p).then_some(p)
                })
            {
                spots.push((kind, at, start));
            }
        }
        let mut bots = vec![];
        for (i, (kind, _, start)) in spots.iter().enumerate() {
            let class = if i % 2 == 0 { 0x30e } else { 0x31e };
            let id = i as i32 + 1;
            let mut ch = crate::store::Character::fresh(c.get(class).unwrap()).unwrap();
            (ch.id, ch.account, ch.name, ch.level) = (id, id, format!("Lab{id}"), level);
            ch.exp = exp;
            ch.base = [hp, 200, 35, 1, 28, 30, 20, 25];
            ch.items.fill(-1);
            ch.items[0] = tier_item(&c, c.objects[&class].slots[0], 4);
            (ch.hp, ch.mp) = (hp, 200);
            let player = world.enter(ch, None).unwrap();
            let p = world.players.get_mut(&player).unwrap();
            p.controller = Controller::Autonomous;
            p.pos = *start;
            let view = world.player_view(-3, player, world.now).unwrap();
            let brain = Brain::new(ARCHETYPES[i % 3], &view);
            bots.push((
                player,
                brain,
                Score {
                    class,
                    pack: *kind,
                    ..Score::default()
                },
            ));
        }
        let begin = world.now;
        let mut done = vec![];
        while !bots.is_empty() && world.now < begin + 120_000 {
            world.step();
            directory
                .clock
                .advance(std::time::Duration::from_millis(50));
            if !world.pending_terminal_events().is_empty() || !world.delivery_events().is_empty() {
                drain.refresh(&world).unwrap();
                drain.run(&mut world).unwrap();
            }
            let mut keep = vec![];
            for (id, mut brain, mut score) in bots.drain(..) {
                score.alive_ms = world.now - begin;
                if !world.pending_deaths_where(|p, _| p == id).is_empty() {
                    score.end = "died";
                    done.push(score);
                    continue;
                }
                let mut view = world.player_view(-3, id, world.now).unwrap();
                view.lifecycle.output = OutputState::Live;
                view.map.allow_teleport = false;
                view.player_markers.retain(|m| m.id == id);
                if !view.lifecycle.alive {
                    score.end = "died";
                    done.push(score);
                    continue;
                }
                score.xp = view.character.experience - exp;
                if view.lifecycle.busy || view.tick < brain.next_decision {
                    keep.push((id, brain, score));
                    continue;
                }
                (brain.crowd.bands).observe(&view, &c, &mut brain.mind.godlands, false, "Lab");
                let was = brain.goal.clone();
                let d = brain.decide(&view, &c).unwrap();
                if d.goal == Goal::Recover && was != Goal::Recover {
                    score.recoveries.push(world.now);
                }
                if matches!(d.journey, Some(Journey::Nexus)) {
                    score.end = "left";
                    world.players.remove(&id);
                    done.push(score);
                    continue;
                }
                let foes = (view.objects.iter())
                    .filter(|o| o.hp > 0 && c.objects[&o.kind].enemy)
                    .filter(|o| o.position.distance(view.position) < 12.)
                    .count();
                score.decisions += 1;
                score.crowded += u32::from(foes >= 5);
                score.shots += u32::from(d.aim.is_some());
                score.idle += u32::from(d.aim.is_none() && d.movement.is_none() && foes > 0);
                carry_out(&mut world, &mut brain, &view, d);
                keep.push((id, brain, score));
            }
            bots = keep;
        }
        done.extend(bots.into_iter().map(|b| b.2));
        for s in &done {
            let again = |v: &[u64]| v.windows(2).filter(|w| w[1] - w[0] < 15_000).count();
            println!(
                "LAB {mode} {seed} {:#x} {:#x} {} {} {} {} {} {} {} {} {} {} {}",
                s.class,
                s.pack,
                if s.end.is_empty() { "alive" } else { s.end },
                s.alive_ms,
                s.decisions,
                s.idle,
                s.shots,
                s.recoveries.len(),
                again(&s.recoveries),
                s.retreats.len(),
                again(&s.retreats),
                s.xp,
                s.crowded
            );
        }
    }
}
fn carry_out(
    world: &mut crate::world::World,
    brain: &mut Brain,
    view: &PlayerView,
    decision: Decision,
) {
    let player = view.session.player;
    let session = (player, view.session.account, view.session.character);
    brain.goal = decision.goal;
    brain.destination = decision.movement;
    let reaction = brain.profile.reaction;
    let grid = (brain.hazard_movement.take())
        .or_else(|| brain.navigation.clone())
        .unwrap();
    let held = combat::held_distance(view, reaction);
    let walking = decision.journey.is_none();
    let movement = decision.movement.filter(|_| walking);
    let (aim, item) = (
        decision.aim.filter(|_| walking),
        decision.item.filter(|_| walking),
    );
    let preferred = view
        .quest
        .filter(|q| matches!(brain.goal, Goal::Hunt(id) | Goal::Fight(id) if id == *q));
    let unreachable = brain.unreachable.clone();
    let movement =
        movement.and_then(|goal| held_movement(&grid, world.players[&player].pos, goal, held));
    let applied = execute_inputs(world, session, movement, aim, item, reaction).and_then(|plan| {
        let inputs = world
            .players
            .get_mut(&player)
            .unwrap()
            .inputs
            .as_mut()
            .unwrap();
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
            let after = world.player_view(-3, player, world.now).unwrap();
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
}
