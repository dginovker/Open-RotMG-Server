//! Lab only, never committed: crowds of bots against one event boss in a real Realm.
use super::runtime::{execute_inputs, held_movement};
use super::*;
use crate::world::Controller;

const CLASSES: [u16; 6] = [0x30e, 0x307, 0x310, 0x31e, 0x325, 0x322];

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
    ch.items[0] = tier_item(c, slots[0], 8);
    ch.items[1] = tier_item(c, slots[1], 3);
    ch.items[2] = tier_item(c, slots[2], 7);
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
    society: adventures::Society,
    people: BTreeSet<i32>,
    said: Vec<String>,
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
            society: adventures::Society::default(),
            people: BTreeSet::new(),
            said: vec![],
        }
    }
    fn join(&mut self, at: Pos) -> i32 {
        let id = self.next;
        self.next += 1;
        let ch = fighter(&self.c, id, CLASSES[id as usize % CLASSES.len()]);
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
        let (society, people, said) = (&mut self.society, &self.people, &mut self.said);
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
            brain.mind.market.people = people.clone();
            brain.own_up(&view, c, society).unwrap();
            if let Some((line, _)) = brain.remark.take() { said.push(format!("{}s {line}", world.now / 1000)); }
            let d = brain.decide(&view, c).unwrap();
            if let Some(chat) = d.chat && chat != "train here" { said.push(format!("{}s [{chat}]", world.now / 1000)); }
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
        let most = list("JOBS", "2")[0];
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
const ALL: &str = "0xd56,0xd59,0xd5f,0xd50,0xd54,0xd61,0xe37";

#[test]
#[ignore = "lab"]
fn fights() {
    let (kinds, crowds, seeds) = (
        list("KINDS", ALL),
        list("CROWDS", "3,6,10"),
        list("SEEDS", "855,856"),
    );
    std::thread::scope(|s| {
        for kind in kinds {
            for &n in &crowds {
                for &seed in &seeds {
                    s.spawn(move || {
                let _turn = Turn::take();
 let mut lab = Lab::new(kind as u16, seed.into());
                let site = lab.site;
                let mut placed = 0;
                for i in 0..200 {
                    let a = i as f32 * 0.7;
                    let at = Pos { x: site.x + 24. * a.cos(), y: site.y + 24. * a.sin() };
                    if placed < n && lab.open(at) { lab.join(at); placed += 1; }
                }
                let mut back: Vec<u64> = vec![];
let (mut ticks, mut band) = (0u32, [0u32; 5]);
let mut gone = vec![];
                while lab.alive() && (!lab.bots.is_empty() || !back.is_empty()) && lab.world.now < 300_000 {
    ticks += 1;
    let at = lab.world.entities[&lab.boss].pos;
    let d: Vec<f32> = lab.bots.iter().map(|b| lab.world.players[&b.0].pos.distance(at)).collect();
    for (n, (lo, hi)) in [(0., 9.), (9., 12.), (12., 16.), (16., 20.), (20., 30.)].into_iter().enumerate() {
        band[n] += u32::from(d.iter().any(|d| (lo..hi).contains(d)));
    }

                    for (_, g) in lab.step() {
                        gone.push((g, lab.world.now / 1000));
                        if g == Gone::Left { back.push(lab.world.now + 45_000); }
                    }
                    let due = back.iter().filter(|t| **t <= lab.world.now).count();
                    back.retain(|t| *t > lab.world.now);
                    for i in 0..due {
                        let a = (lab.world.now as usize + i) as f32;
                        if let Some(at) = (0..40).map(|k| a + k as f32 * 0.7).map(|a| Pos { x: at.x + 24. * a.cos(), y: at.y + 24. * a.sin() }).find(|p| lab.open(*p)) { lab.join(at); }
                    }
                    
                }
                let left = lab.world.entities.get(&lab.boss).map_or(0, |b| b.hp);
                println!("FIGHT {} n={placed} seed={seed}: {} at {}s hp left {left}; {} died {} left; bands {:?}", lab.c.objects[&lab.kind].name,
                    if left <= 0 { "KILLED" } else { "stands" }, lab.world.now / 1000,
                    gone.iter().filter(|g| g.0 == Gone::Died).count(), gone.iter().filter(|g| g.0 == Gone::Left).count(), band.map(|b| b * 100 / ticks.max(1)));
            });
                }
            }
        }
    });
}

/// Six fight; every 8 s somebody arrives at a given distance. What happens to them in the next 20 s?
#[test]
#[ignore = "lab"]
fn landings() {
    let (kinds, seeds) = (list("KINDS", ALL), list("SEEDS", "855,856,857"));
    std::thread::scope(|s| {
        for kind in kinds {
            for &seed in &seeds {
                s.spawn(move || {
                    let _turn = Turn::take();
 let mut lab = Lab::new(kind as u16, seed.into());
                    let mut rng = rand::rngs::StdRng::seed_from_u64(seed.into());
                    let mut landed: BTreeMap<i32, (u64, f32, i32, i32, Option<(Gone, u64)>)> =
                        BTreeMap::new();
                    let mut guard = std::collections::BTreeSet::new();
                    while lab.world.now < 420_000 {
                        if !lab.alive() {
                            break;
                        }
                        let site = lab.world.entities[&lab.boss].pos;
                        let around = |rng: &mut rand::rngs::StdRng, d: f32, lab: &Lab| {
                            (0..40).find_map(|_| {
                                let a = rng.gen_range(0.0..std::f32::consts::TAU);
                                let at = Pos {
                                    x: site.x + d * a.cos(),
                                    y: site.y + d * a.sin(),
                                };
                                lab.open(at).then_some(at)
                            })
                        };
                        guard.retain(|id| lab.bots.iter().any(|b| b.0 == *id));
                        while guard.len() < 6 {
                            let Some(at) = around(&mut rng, 24., &lab) else {
                                break;
                            };
                            guard.insert(lab.join(at));
                        }
                        if lab.world.now > 15_000 && lab.world.now.is_multiple_of(4000) {
                            let d = [6., 9., 12., 15., 18., 21., 25.][rng.gen_range(0..7)];
                            if let Some(at) = around(&mut rng, d, &lab) {
                                let id = lab.join(at);
                                landed.insert(id, (lab.world.now, d, 600, 600, None));
                            }
                        }
                        // Keep the boss up for the whole run.
                        let max = lab.c.objects[&lab.kind].hp;
                        lab.world.entities.get_mut(&lab.boss).unwrap().hp = max;
                        let gone = lab.step();
                        let now = lab.world.now;
                        for (id, g) in gone {
                            if let Some(l) = landed.get_mut(&id) {
                                l.4 = Some((g, now - l.0));
                            }
                        }
                        let mut done = vec![];
                        for (id, l) in &mut landed {
                            if l.4.is_some() {
                                continue;
                            }
                            let hp = lab.world.players[id].character.hp;
                            if now - l.0 <= 3000 {
                                l.2 = l.2.min(hp);
                            }
                            if now - l.0 <= 20_000 {
                                l.3 = l.3.min(hp);
                            } else {
                                done.push(*id);
                            }
                        }
                        for id in done {
                            landed.get_mut(&id).unwrap().4 = Some((Gone::Left, 99_999));
                            lab.bots.retain(|b| b.0 != id);
                            lab.world.leave_lab(id);
                        }
                    }
                    for (_, (_, d, low3, low20, end)) in landed {
                        println!("LAND {:#x} {d} {low3} {low20} {end:?}", lab.kind);
                    }
                });
            }
        }
    });
}

struct Bot {
    player: i32,
    brain: Brain,
    slot: usize,
    level: i32,
}
struct Up {
    kind: u16,
    id: i32,
    at: Pos,
    since: u64,
    end: Option<u64>,
    came: BTreeMap<usize, u64>,
    peak: usize,
    dead: Vec<(i32, u64)>,
}
/// A Realm of forty as in the population runs, in virtual time: sixteen level 20s and twenty-four below, each with its
/// persona's ordinary character. One event boss at a time, the same at the same minute whatever the bots do.
#[test]
#[ignore = "lab"]
fn realm() {
    let (seeds, minutes, every) = (list("SEEDS", "1"), u64::from(list("MINUTES", "60")[0]), u64::from(list("EVERY", "8")[0]));
    std::thread::scope(|s| {
        for seed in seeds {
            s.spawn(move || {
                let _turn = Turn::take();
                let c = Arc::new(crate::world::test_content());
                let mut directory = crate::world::Directory::prepared(c.clone(), 85, seed.into(), 1).unwrap();
                let mut world = directory.worlds.remove(&-3).unwrap();
                world.rng = rand::rngs::StdRng::seed_from_u64(seed.into());
                directory.clock.set_paused(true);
                let drain = crate::world::Drain::open(&world).unwrap();
                let mut rng = rand::rngs::StdRng::seed_from_u64(seed.into());
                let mut cast: Vec<Profile> = (persona::PERSONAS.iter())
                    .filter(|p| !matches!(p.role, persona::Role::Merchant | persona::Role::Trader))
                    .copied().collect();
                { use rand::seq::SliceRandom; cast.shuffle(&mut rng); }
                let mut lives: Vec<(Profile, crate::store::Character)> = vec![];
                for wanted in [true, false] {
                    let most = if wanted { 16 } else { 24 };
                    let mut n = 0;
                    for p in &cast {
                        if n == most { break; }
                        let life = persona::life(p, &c, &mut rng).unwrap().0;
                        let Some(ch) = life.into_iter().find(|ch| ch.alive) else { continue };
                        if (ch.level == 20) == wanted && !lives.iter().any(|l| l.0.identity == p.identity) {
                            lives.push((*p, ch));
                            n += 1;
                        }
                    }
                    assert_eq!(n, most);
                }
                let mut next = 0;
                // Who is out of the Realm, and until when.
                let mut away: Vec<(u64, usize, Option<crate::store::Character>)> = (0..lives.len()).map(|i| (i as u64 * 1500, i, None)).collect();
                let mut bots: Vec<Bot> = vec![];
                let mut ups: Vec<Up> = vec![];
                let mut hours = [0u64; 2];
                let mut deaths = [0u32; 2];
                let (mut left, mut jumps) = (0u32, 0u32);
                let mut cost: [(f64, u64); 2] = [(0., 0); 2];
                let kinds = [0xd56u16, 0xd54, 0xd59, 0xd5f, 0xd61, 0xd50, 0xe37];
                let end = minutes * 60_000;
                while world.now < end {
                    let now = world.now;
                    let (back, still): (Vec<_>, Vec<_>) = away.into_iter().partition(|a| a.0 <= now);
                    away = still;
                    for (_, slot, saved) in back {
                        let (profile, fresh) = &lives[slot];
                        let mut ch = saved.unwrap_or_else(|| fresh.clone());
                        next += 1;
                        (ch.id, ch.account, ch.name) = (next, slot as i32 + 1, profile.name.into());
                        let stats = ch.effective(&c).unwrap();
                        (ch.hp, ch.mp) = (stats[0], stats[1]);
                        let level = ch.level;
                        let player = world.enter(ch, None).unwrap();
                        world.players.get_mut(&player).unwrap().controller = Controller::Autonomous;
                        let view = world.player_view(-3, player, now).unwrap();
                        bots.push(Bot { player, brain: Brain::new(*profile, &view), slot, level });
                    }
                    // The first five minutes are for getting about.
                    let n = ups.len();
                    if now >= 300_000 + n as u64 * every * 60_000 && now.is_multiple_of(1000) && n < 7 * 3 {
                        if let Some(u) = ups.last_mut() && u.end.is_none() && world.entities.contains_key(&u.id) {
                            // Its time is over: whatever belongs to it goes.
                            let family: Vec<i32> = world.entities.values().filter(|e| e.id == u.id).map(|e| e.id).collect();
                            for id in family { world.remove_entity(id); }
                            u.end = Some(u64::MAX);
                        }
                        let kind = kinds[(n + seed as usize) % 7];
                        if let Ok(at) = world.summon_event(kind) {
                            let id = world.entities.values().filter(|e| e.kind == kind).map(|e| e.id).max().unwrap();
                            ups.push(Up { kind, id, at, since: now, end: None, came: BTreeMap::new(), peak: 0, dead: vec![] });
                        }
                    }
                    let timer = crate::performance::Measure::start();
                    world.step();
                    directory.clock.advance(std::time::Duration::from_millis(50));
                    if !world.pending_terminal_events().is_empty() || !world.delivery_events().is_empty() {
                        drain.refresh(&world).unwrap();
                        drain.run(&mut world).unwrap();
                    }
                    let now = world.now;
                    let mut keep = Vec::with_capacity(bots.len());
                    for mut b in bots {
                        let id = b.player;
                        let mut view = world.player_view(-3, id, now).unwrap();
                        view.lifecycle.output = OutputState::Live;
                        let old = usize::from(b.level == 20);
                        if !view.lifecycle.alive || !world.pending_deaths_where(|p, _| p == id).is_empty() {
                            deaths[old] += 1;
                            for u in ups.iter_mut().filter(|u| u.end.is_none()) {
                                if u.at.distance(view.position) < 45. { u.dead.push((b.level, (now - u.since) / 1000)); }
                            }
                            world.leave_lab(id);
                            away.push((now + 60_000, b.slot, None));
                            continue;
                        }
                        hours[old] += 50;
                        b.level = view.character.level;
                        if let Some(u) = ups.last_mut() && u.end.is_none() && u.at.distance(view.position) < 25. {
                            u.came.entry(b.slot).or_insert(now - u.since);
                        }
                        if view.lifecycle.busy || view.tick < b.brain.next_decision {
                            keep.push(b);
                            continue;
                        }
                        let d = b.brain.decide(&view, &c).unwrap();
                        let gone = match d.journey {
                            // Nexus, bank and back; or a dungeon.
                            Some(Journey::Nexus) => Some(60_000),
                            Some(Journey::Portal(_)) => Some(240_000),
                            Some(Journey::Regroup(target)) => {
                                jumps += 1;
                                if let Some(to) = world.players.get(&target).map(|p| p.pos) {
                                    let p = world.players.get_mut(&id).unwrap();
                                    (p.pos, p.newbie_until) = (to, now + 3000);
                                }
                                None
                            }
                            None => None,
                        };
                        if let Some(ms) = gone {
                            left += 1;
                            let ch = world.players[&id].character.clone();
                            world.leave_lab(id);
                            away.push((now + ms, b.slot, Some(ch)));
                            continue;
                        }
                        carry_out(&mut world, &mut b.brain, &view, d);
                        keep.push(b);
                    }
                    bots = keep;
                    let mut crowd = 0;
                    if let Some(u) = ups.last_mut() && u.end.is_none() {
                        crowd = bots.iter().filter(|b| world.players[&b.player].pos.distance(u.at) < 25.).count();
                        u.peak = u.peak.max(crowd);
                        if !world.entities.contains_key(&u.id) { u.end = Some(now); }
                    }
                    let spent = timer.finish().cpu.unwrap().as_secs_f64() * 1000.;
                    let k = &mut cost[usize::from(crowd >= 4)];
                    (k.0, k.1) = (k.0 + spent, k.1 + 1);
                    if now.is_multiple_of(300_000) { eprintln!("seed {seed}: minute {}", now / 60_000); }
                }
                for u in &ups {
                    let first = u.came.values().min().map(|t| t / 1000);
                    let killed = u.end.filter(|t| *t != u64::MAX).map(|t| (t - u.since) / 1000);
                    println!("BOSS {{\"seed\":{seed},\"kind\":{},\"came\":{},\"peak\":{},\"first\":{},\"killed\":{},\"dead\":{:?},\"up\":{}}}", u.kind, u.came.len(), u.peak,
                        first.map_or("null".into(), |t| t.to_string()), killed.map_or("null".into(), |t| t.to_string()), u.dead.iter().map(|d| [d.0 as u64, d.1]).collect::<Vec<_>>(), (end.min(u.since + every * 60_000) - u.since) / 1000);
                }
                println!("REALM {{\"seed\":{seed},\"dead\":{deaths:?},\"hours\":[{:.3},{:.3}],\"left\":{left},\"jumps\":{jumps},\"tick_ms\":[{:.3},{:.3}],\"crowded_ticks\":{}}}", hours[0] as f64 / 3.6e6, hours[1] as f64 / 3.6e6,
                    cost[0].0 / cost[0].1.max(1) as f64, cost[1].0 / cost[1].1.max(1) as f64, cost[1].1);
            });
        }
    });
}


/// A new player shoots the Mysterious Crystal of a real Realm and types "cry" after ten seconds. NEAR bots of any level stand around it, FAR
/// level 20s are a teleport away; all have their personas' own gear.
#[test]
#[ignore = "lab"]
fn crystal() {
    let (nears, fars, seeds, silent) = (list("NEAR", "10,20"), list("FAR", "0"), list("SEEDS", "1,2,3"), list("SILENT", "0")[0] == 1);
    let old = list("OLD", "0")[0] == 1;
    std::thread::scope(|s| {
        for &near in &nears { for &far in &fars { for &seed in &seeds {
            s.spawn(move || {
                let _turn = Turn::take();
                let c = Arc::new(crate::world::test_content());
                let mut directory = crate::world::Directory::prepared(c.clone(), 85, seed.into(), 1).unwrap();
                let mut world = directory.worlds.remove(&-3).unwrap();
                world.rng = rand::rngs::StdRng::seed_from_u64(seed.into());
                let (crystal, site) = world.entities.values().find(|e| e.kind == 0x935).map(|e| (e.id, e.pos)).unwrap();
                directory.clock.set_paused(true);
                let drain = crate::world::Drain::open(&world).unwrap();
                let mut lab = Lab { c: c.clone(), directory, world, drain, boss: crystal, site, kind: 0x935, bots: vec![], next: 1,
                    society: adventures::Society::default(), people: BTreeSet::new(), said: vec![] };
                let mut rng = rand::rngs::StdRng::seed_from_u64(u64::from(seed) * 1000 + u64::from(near) * 10 + u64::from(far));
                let mut cast: Vec<Profile> = persona::PERSONAS.iter()
                    .filter(|p| !matches!(p.role, persona::Role::Merchant | persona::Role::Trader)).copied().collect();
                { use rand::seq::SliceRandom; cast.shuffle(&mut rng); }
                // Half of those near are level 20, the rest whatever they are.
                let (mut lives, mut veterans) = (vec![], 0);
                for p in &cast {
                    if lives.len() == (near + far) as usize { break; }
                    let life = persona::life(p, &c, &mut rng).unwrap().0;
                    let want20 = lives.len() >= near as usize || lives.len() % 2 == 0;
                    if let Some(ch) = life.into_iter().find(|ch| ch.alive && (ch.level == 20) == want20 && ch.level >= 3 && ch.items[0] >= 0) {
                        veterans += u32::from(ch.level == 20);
                        lives.push((*p, ch));
                    }
                }
                let join = |lab: &mut Lab, (profile, ch): &(Profile, crate::store::Character), turn: usize, tiles: f32| {
                    let at = (0..2000).map(|k| (turn as f32 * 2.4 + k as f32 * 0.7, tiles + (k / 9) as f32 * 0.5))
                        .map(|(a, r)| Pos { x: site.x + r * a.cos(), y: site.y + r * a.sin() }).find(|p| lab.open(*p)).unwrap();
                    let id = lab.next;
                    lab.next += 1;
                    let mut ch = ch.clone();
                    (ch.id, ch.account, ch.name) = (id, id, format!("Lab{id}"));
                    let stats = ch.effective(&lab.c).unwrap();
                    (ch.hp, ch.mp) = (stats[0], stats[1]);
                    let player = lab.world.enter(ch, None).unwrap();
                    let p = lab.world.players.get_mut(&player).unwrap();
                    p.controller = Controller::Autonomous;
                    p.pos = at;
                    p.newbie_until = lab.world.now + 3000;
                    let view = lab.world.player_view(-3, player, lab.world.now).unwrap();
                    let mut brain = Brain::new(*profile, &view);
                    brain.crowd.bands.limit = 4;
                    lab.bots.push((player, brain));
                    player
                };
                // The caller plays like a bot told to shoot the crystal.
                let mut guest = crate::store::Character::fresh(c.get(0x30e).unwrap()).unwrap();
                guest.level = 1 + (seed as i32 % 3) * 3;
                let guest = (ARCHETYPES[2], guest);
                let me = join(&mut lab, &guest, 0, 6.);
                lab.people.insert(me);
                let mut slots = BTreeMap::new();
                for (slot, life) in lives.iter().enumerate() {
                    let tiles = if slot < near as usize { 5. + 7. * (slot as f32 / near as f32) } else { 60. + 10. * (slot % 5) as f32 };
                    let id = join(&mut lab, life, slot, tiles);
                    slots.insert(id, slot);
                }
                let (mut cracked, mut killed) = (None, None);
                let (mut last, mut shot, mut best) = (1_000_000, 0i64, 0i64);
                let mut dead: Vec<(u64, i32, bool)> = vec![];
                let mut left = 0;
                let mut back: Vec<(u64, usize)> = vec![];
                let mut her_end = None;
                let mut there: Vec<usize> = vec![];
                let mut arrived = BTreeMap::new();
                while lab.world.now < 420_000 && killed.is_none() {
                    let now = lab.world.now;
                    if !old && now.is_multiple_of(1000) && let Some((id, brain)) = lab.bots.iter_mut().find(|b| b.0 == me) {
                        brain.calls.boss = Some(rally::Called { kind: 0x935, actor: *id, until: now + 5000, seen: true });
                        brain.rally.recall = None;
                    }
                    if now == 10_000 && !silent {
                        for i in 0..lab.bots.len() {
                            let id = lab.bots[i].0;
                            if id == me { continue; }
                            let view = lab.world.player_view(-3, id, now).unwrap();
                            let b = &mut lab.bots[i].1;
                            b.mind.market.people = [me].into();
                            b.receive_call(&view, &c, me, &format!("Lab{me}"), "", "cry").unwrap();
                        }
                    }
                    let levels: BTreeMap<i32, i32> = lab.world.players.iter().map(|(id, p)| (*id, p.character.level)).collect();
                    for (id, g) in lab.step() {
                        if id == me { her_end = Some((g, lab.world.now / 1000)); continue; }
                        let slot = slots[&id];
                        if g == Gone::Died { dead.push((lab.world.now / 1000, levels[&id], cracked.is_some())); } else { left += 1; back.push((lab.world.now + 45_000, slot)); }
                    }
                    let now = lab.world.now;
                    if now.is_multiple_of(1000) {
                        let near: Vec<_> = lab.bots.iter().filter(|b| b.0 != me && lab.world.players[&b.0].pos.distance(site) < 16.).map(|b| b.0).collect();
                        for id in &near { arrived.entry(slots[id]).or_insert(now / 1000); }
                        if now.is_multiple_of(10_000) { there.push(near.len()); }
                    }
                    let (due, still): (Vec<_>, Vec<_>) = back.into_iter().partition(|b| b.0 <= now);
                    back = still;
                    for (_, slot) in due { let id = join(&mut lab, &lives[slot], slot, 30.); slots.insert(id, slot); }
                    match lab.world.entities.get(&crystal) {
                        Some(e) => {
                            if e.hp > last { best = best.max(shot); shot = 0; } else { shot += i64::from(last - e.hp); }
                            last = e.hp;
                        }
                        None if cracked.is_none() => cracked = Some(now / 1000),
                        None => {}
                    }
                    if cracked.is_some() && !lab.world.entities.values().any(|e| e.kind == 0x941) && now / 1000 > cracked.unwrap() + 5 { killed = Some(now / 1000); }
                }
                best = best.max(shot);
                println!("CRYSTAL near={near} far={far} seed={seed} level20={veterans}: cracked {cracked:?} killed {killed:?} best {best}; caller level {} {her_end:?}; dead (s, level, after crack) {dead:?}; left {left}; at it every 10 s {there:?}; came {:?}; said {:?}",
                    guest.1.level, arrived.iter().filter(|a| *a.0 >= near as usize).map(|a| *a.1).collect::<Vec<_>>(), lab.said);
            });
        } } }
    });
}
