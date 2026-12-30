//! Lab only, never committed: crowds of bots against one event boss in a real Realm.
use super::runtime::{execute_inputs, held_movement};
use super::*;
use crate::world::Controller;

const MIXED: [u16; 6] = [0x30e, 0x307, 0x310, 0x31e, 0x325, 0x322];

fn tier_item(c: &Content, slot: i32, tier: u8) -> i32 {
    (c.objects.iter())
        .filter(|(_, o)| o.slot_type == slot && o.tier == Some(tier) && !o.unsupported_equipment)
        .map(|(id, _)| i32::from(*id))
        .min()
        .unwrap()
}
fn fighter(c: &Content, id: i32, class: u16) -> crate::store::Character {
    let mut ch = crate::store::Character::fresh(c.get(class).unwrap()).unwrap();
    let slots = &c.objects[&class].slots;
    (ch.id, ch.account, ch.name, ch.level) = (id, id, format!("Lab{id}"), 20);
    ch.base = c.classes[&class].caps.map(|cap| cap * 6 / 10);
    ch.base[0] = 600;
    ch.base[3] = 5;
    ch.items[0] = tier_item(c, slots[0], list("WEAPON", "8")[0] as u8);
    ch.items[1] = tier_item(c, slots[1], 3);
    ch.items[2] = tier_item(c, slots[2], list("ARMOR", "7")[0] as u8);
    ch.items[3] = 0xabf;
    let potions = list("POTIONS", "0")[0] as usize;
    ch.items[4..4 + potions].fill(0xa22);
    ch.hp = ch.base[0];
    ch.mp = ch.base[1];
    ch
}
struct Lab {
    c: Arc<Content>,
    directory: crate::world::Directory,
    world: crate::world::World,
    drain: crate::world::Drain,
    boss: i32,
    site: Pos,
    kind: u16,
    bots: Vec<(i32, Brain)>,
    next: i32,
    classes: &'static [u16],
    left: Option<usize>,
}
#[derive(Debug, PartialEq, Clone, Copy)]
enum Gone {
    Died,
    Left,
}
impl Lab {
    fn new(kind: u16, seed: u64) -> Self {
        let c = Arc::new(crate::world::test_content());
        let mut directory = crate::world::Directory::prepared(c.clone(), 85, seed, 1).unwrap();
        let mut world = directory.worlds.remove(&-3).unwrap();
        world.rng = rand::rngs::StdRng::seed_from_u64(seed);
        let site = world.summon_event(kind).unwrap();
        let boss = world.entities.values().find(|e| e.kind == kind).unwrap().id;
        directory.clock.set_paused(true);
        let drain = crate::world::Drain::open(&world).unwrap();
        Self {
            c,
            directory,
            world,
            drain,
            boss,
            site,
            kind,
            bots: vec![],
            next: 1,
            classes: &MIXED,
            left: None,
        }
    }
    fn join(&mut self, at: Pos) -> i32 {
        let id = self.next;
        self.next += 1;
        let ch = fighter(&self.c, id, self.classes[id as usize % self.classes.len()]);
        let player = self.world.enter(ch, None).unwrap();
        let p = self.world.players.get_mut(&player).unwrap();
        p.controller = Controller::Autonomous;
        p.pos = at;
        p.newbie_until = self.world.now + 3000;
        let view = self.world.player_view(-3, player, self.world.now).unwrap();
        let mut brain = Brain::new(ARCHETYPES[id as usize % 3], &view);
        brain.crowd.bands.limit = 4;
        self.bots.push((player, brain));
        player
    }
    fn open(&self, at: Pos) -> bool {
        self.world.walkable(at)
    }
    fn alive(&self) -> bool {
        self.world
            .entities
            .get(&self.boss)
            .is_some_and(|b| b.hp > 0)
    }
    fn step(&mut self) -> Vec<(i32, Gone)> {
        self.world.heroes_left = self.left;
        self.world.step();
        self.directory
            .clock
            .advance(std::time::Duration::from_millis(50));
        if !self.world.pending_terminal_events().is_empty()
            || !self.world.delivery_events().is_empty()
        {
            self.drain.refresh(&self.world).unwrap();
            self.drain.run(&mut self.world).unwrap();
        }
        let mut gone = vec![];
        let (world, c) = (&mut self.world, &self.c);
        self.bots.retain_mut(|(id, brain)| {
            let id = *id;
            if !world.pending_deaths_where(|p, _| p == id).is_empty() {
                gone.push((id, Gone::Died));
                return false;
            }
            let mut view = world.player_view(-3, id, world.now).unwrap();
            view.lifecycle.output = OutputState::Live;
            if !view.lifecycle.alive {
                gone.push((id, Gone::Died));
                return false;
            }
            if view.lifecycle.busy || view.tick < brain.next_decision {
                return true;
            }
            let d = brain.decide(&view, c).unwrap();
            match d.journey {
                Some(Journey::Nexus) => {
                    gone.push((id, Gone::Left));
                    world.leave_lab(id);
                    return false;
                }
                Some(Journey::Regroup(target)) => {
                    let to = world.players[&target].pos;
                    let now = world.now;
                    let p = world.players.get_mut(&id).unwrap();
                    (p.pos, p.newbie_until) = (to, now + 3000);
                }
                _ => {}
            }
            carry_out(world, brain, &view, d);
            true
        });
        gone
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
struct Turn;
static RUNNING: (Mutex<u32>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());
impl Turn {
    fn take() -> Self {
        let most = list("JOBS", "4")[0];
        let mut n = RUNNING.0.lock().unwrap();
        while *n >= most { n = RUNNING.1.wait(n).unwrap(); }
        *n += 1;
        Turn
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap() -= 1;
        RUNNING.1.notify_all();
    }
}
fn list(name: &str, all: &str) -> Vec<u32> {
    std::env::var(name)
        .unwrap_or(all.into())
        .split(',')
        .map(|s| {
            s.strip_prefix("0x").map_or_else(
                || s.parse().unwrap(),
                |h| u32::from_str_radix(h, 16).unwrap(),
            )
        })
        .collect()
}


#[test]
#[ignore = "lab"]
fn ships() {
    std::thread::scope(|s| {
        for (label, classes, left) in [("mixed", &MIXED[..], Some(5))] {
            for n in [2, 3, 5] {
                for seed in [855u64, 856, 857] {
                    s.spawn(move || {
                        let _turn = Turn::take();
                        let mut lab = Lab::new(0xe37, seed);
                        (lab.classes, lab.left) = (classes, left);
                        // The ship is the last hero.
                        let others: Vec<i32> = (lab.world.entities.values())
                            .filter(|e| e.id != lab.boss && lab.c.objects[&e.kind].quest)
                            .map(|e| e.id)
                            .collect();
                        for id in others { lab.world.remove_entity(id); }
                        let site = lab.site;
                        let mut placed = 0;
                        for i in 0..200 {
                            let a = i as f32 * 0.7;
                            let at = Pos { x: site.x + 24. * a.cos(), y: site.y + 24. * a.sin() };
                            if placed < n && lab.open(at) { lab.join(at); placed += 1; }
                        }
                        let (mut back, mut gone, mut low, mut close, mut all) = (vec![], vec![], 50000, 0u64, 0u64);
                        while lab.alive() && (!lab.bots.is_empty() || !back.is_empty()) && lab.world.now < 1_500_000 {
                            let boss = &lab.world.entities[&lab.boss];
                            let at = boss.pos;
                            low = low.min(boss.hp);
                            all += lab.bots.len() as u64;
                            close += lab.bots.iter().filter(|b| lab.world.players[&b.0].pos.distance(at) < 12.).count() as u64;
                            for (_, g) in lab.step() {
                                if g == Gone::Left { back.push(lab.world.now + 45_000); }
                                gone.push(g);
                            }
                            let due = back.iter().filter(|t| **t <= lab.world.now).count();
                            back.retain(|t| *t > lab.world.now);
                            for i in 0..due {
                                let a = (lab.world.now as usize + i) as f32;
                                let spot = (0..40).map(|k| a + k as f32 * 0.7).map(|a| Pos { x: at.x + 24. * a.cos(), y: at.y + 24. * a.sin() }).find(|p| lab.open(*p));
                                if let Some(at) = spot { lab.join(at); }
                            }
                        }
                        println!("SHIP {label} n={placed} seed={seed}: {} at {}s, health left {}, within 12 tiles {}%; {} died {} left", if lab.alive() { "stands" } else { "KILLED" }, lab.world.now / 1000, if lab.alive() { low } else { 0 }, 100 * close / all.max(1),
                            gone.iter().filter(|g| **g == Gone::Died).count(), gone.iter().filter(|g| **g == Gone::Left).count());
                    });
                }
            }
        }
    });
}
