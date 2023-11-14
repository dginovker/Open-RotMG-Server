use super::*;
use crate::content::{Cell, game};

#[path = "journal_tests.rs"]
mod journal_tests;
#[path = "thessal_tests.rs"]
mod thessal_tests;

#[test]
fn xml_near_runnable_deduplicates_overlaps_without_widening_the_radius() {
    let (mut world, first) = crate::world::movement_tests::fixture(0x18, false);
    let mut character = world.players[&first].character.clone();
    character.id += 1;
    character.account += 1;
    let second = world.enter(character, None).unwrap();
    world.players.get_mut(&second).unwrap().pos = Pos { x: 31.5, y: 8.5 };
    let overlap = spawn(&mut world, 0x20e, 19.5, 8.5);
    let inside = spawn(&mut world, 0x20e, 28.99, 8.5);
    let edge = spawn(&mut world, 0x20e, 29., 8.5);
    spawn(&mut world, 0x20e, 31., 31.);
    assert_eq!(
        world.xml_near_runnable(),
        BTreeSet::from([overlap, inside, edge])
    );
    world.players.get_mut(&second).unwrap().paused = true;
    assert_eq!(world.xml_near_runnable(), BTreeSet::from([overlap, inside]));
}

fn authored(name: &str, id: u16, body: &str) -> String {
    format!(
        r#"<Object type="{id}" id="{name}" disposition="active" provenance="authored" reason="native World regression" origin="independent fixture">{body}</Object>"#
    )
}

fn spawn(w: &mut World, kind: u16, x: f32, y: f32) -> i32 {
    w.spawn_entity(kind, Pos { x, y }, vec![]).unwrap()
}

fn flat_map(size: usize) -> Map {
    Map {
        elevation: None,
        width: size as i32,
        height: size as i32,
        cells: vec![
            Cell {
                ground: 0x18,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0
            };
            size * size
        ],
        spawns: vec![(64.5, 64.5)],
    }
}

fn flat_nonrealm(content: Arc<Content>) -> World {
    World::in_domain(content, Arc::new(flat_map(128)), WorldDomain::NonRealm).unwrap()
}

#[test]
fn mad_lab_enforcer_lightning_spiral_cadence() -> Result<()> {
    use crate::condition::{INVULNERABLE, STUNNED};
    let content = Arc::new(crate::world::test_content());
    for (label, distances, wall, expected_volleys) in [
        ("3 tiles", [3., 3.], false, Some(1)),
        ("boundary", [3.9, 4.1], false, None),
        ("6 tiles", [6., 6.], false, Some(7)),
        ("blocked at 6 tiles", [6., 6.], true, Some(0)),
    ] {
        let mut w = flat_nonrealm(content.clone());
        w.set_test_template("mad-lab");
        let home = Pos { x: 64.5, y: 64.5 };
        let enemy = spawn(&mut w, 0x982, home.x, home.y);
        let mut door = None;
        if wall {
            for dy in -20..=20 {
                let id = spawn(&mut w, 0x120, home.x + 2., home.y + dy as f32);
                if dy == 0 {
                    door = Some(id);
                }
            }
        }
        let player = crate::world::movement_tests::test_player(&mut w);
        let p = w.players.get_mut(&player).unwrap();
        p.newbie_until = 0;
        p.controller = Controller::Qa;
        w.apply_condition(player, INVULNERABLE, 10_050)?;
        let mut volleys = 0;
        let mut projectiles = 0;
        let mut stuns = 0;
        let mut stunned_ms = 0;
        for tick in 0..200 {
            w.position_entity(enemy, home)?;
            w.players.get_mut(&player).unwrap().pos = Pos {
                x: home.x + distances[tick % 2],
                y: home.y,
            };
            w.step();
            let count = w
                .bullets
                .iter()
                .filter(|b| {
                    b.owner == enemy && b.born == w.now && b.spec.effects.contains(&(STUNNED, 1000))
                })
                .count();
            volleys += usize::from(count > 0);
            projectiles += count;
            if let Some(&(since, until)) = w.players[&player].statuses.get(&STUNNED) {
                stuns += usize::from(since == w.now);
                stunned_ms += 50 * u64::from(until > w.now);
            }
        }
        println!(
            "{label}: {volleys} volleys, {projectiles} projectiles, {stuns} stun application ticks, {stunned_ms} ms stunned"
        );
        assert_eq!(projectiles, 3 * volleys, "{label}");
        if let Some(expected) = expected_volleys {
            assert_eq!((volleys, stuns), (expected, expected), "{label}");
        }
        if let Some(door) = door {
            w.remove_entity(door);
            w.position_entity(enemy, home)?;
            w.step();
            assert_eq!(
                w.bullets
                    .iter()
                    .filter(|b| b.owner == enemy && b.born == w.now)
                    .count(),
                3
            );
        }
    }
    Ok(())
}

#[test]
fn mad_lab_enforcer_wander_resamples_on_state_reentry() -> Result<()> {
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "mad-lab", 12351)?;
    let mut w = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm)?;
    w.set_test_template("mad-lab");
    for id in w.actor_ids.iter().copied().collect::<Vec<_>>() {
        w.remove_entity(id);
    }
    let home = Pos {
        x: 86.01849,
        y: 129.77979,
    };
    let corridor = Pos {
        x: 84.433136,
        y: 126.107376,
    };
    let player = crate::world::movement_tests::test_player(&mut w);
    let p = w.players.get_mut(&player).unwrap();
    p.pos = corridor;
    p.newbie_until = 0;
    let bot = spawn(&mut w, 0x982, home.x, home.y);
    // This actor seed picks a blocked Wander direction at the doorway corner.
    w.prepared_seed = Some(5211 ^ bot as u64);
    assert!(w.walkable(corridor) && w.room_sight_allows(home, corridor));
    w.step();
    assert_eq!(w.entities[&bot].bullet, 3);
    w.step();
    assert_eq!(w.entities[&bot].bullet, 7);
    let retreat = w.entities[&bot].pos;
    assert!(retreat.distance(corridor) > 4.);
    let mut departed = false;
    for _ in 0..30 {
        w.step();
        let pos = w.entities[&bot].pos;
        assert!(w.xml_birth_placeable(0x982, pos, &[bot])?);
        departed |= pos.distance(home).min(pos.distance(retreat)) > 0.01;
    }
    assert!(
        departed,
        "Wander repeated the same blocked draw on every Ini entry"
    );
    Ok(())
}

#[test]
fn mad_lab_gas_controller_fires_red_gas_during_dr_terrible_phase1() -> Result<()> {
    use crate::condition::INVULNERABLE;
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "mad-lab", 12351)?;
    let mut w = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm)?;
    w.set_test_template("mad-lab");
    let boss = |kind| w.entities.values().find(|e| e.kind == kind).map(|e| e.pos);
    let terrible = boss(crate::dungeon::lab::BOSS).context("Dr Terrible")?;
    let controller = boss(0x997).context("Mad Gas Controller")?;
    for kind in 0x993..=0x996 {
        assert!(boss(kind).context("Red Gas Spawner")?.distance(controller) <= 20.);
    }
    let player = crate::world::movement_tests::test_player(&mut w);
    let p = w.players.get_mut(&player).unwrap();
    p.newbie_until = 0;
    p.controller = Controller::Qa;
    w.apply_condition(player, INVULNERABLE, 60_000)?;
    let start = w.now;
    let mut gas = BTreeMap::<i32, u64>::new();
    let mut last = 0;
    // Phase1 sets SpawnGasNow; Phase2 sets StopGasSpawnNow 20 s later.
    for _ in 0..30 * 20 {
        w.players.get_mut(&player).unwrap().pos = Pos {
            x: terrible.x - 6.,
            y: terrible.y,
        };
        w.step();
        for b in w
            .bullets
            .iter()
            .filter(|b| b.born == w.now && (0x993..=0x996).contains(&b.source_kind))
        {
            gas.entry(b.owner).or_insert(w.now - start);
            last = w.now - start;
        }
    }
    println!("first Red Gas per spawner: {gas:?}; last at {last} ms");
    // The chosen corner's spawner stays safe; the other three flash 5 s, then fire.
    assert_eq!(gas.len(), 3);
    assert!(gas.values().all(|&t| (5_000..=10_000).contains(&t)));
    assert!((15_000..21_000).contains(&last), "gas must stop at Phase2");
    Ok(())
}

#[test]
fn shoot_retries_close_miss_but_cools_down_after_far_miss() -> Result<()> {
    use crate::condition::{INVISIBLE, PARALYZED};
    let content = Arc::new(crate::world::test_content());
    for (initial_distance, first_volley_at) in [(9., 100), (28.5, 100), (29., 1550)] {
        let mut w = flat_nonrealm(content.clone());
        let home = Pos { x: 64.5, y: 64.5 };
        let enemy = spawn(&mut w, 0x982, home.x, home.y);
        let target = crate::world::movement_tests::test_player(&mut w);
        let p = w.players.get_mut(&target).unwrap();
        p.newbie_until = 0;
        p.pos.x = home.x + initial_distance;
        let mut ch = p.character.clone();
        ch.id = 2;
        ch.account = 2;
        let observer = w.enter(ch, None)?;
        w.players.get_mut(&observer).unwrap().pos.x = home.x - 6.;
        // Keep the NPC awake without offering a nearer Shoot target.
        w.apply_condition(observer, INVISIBLE, 2000)?;
        w.apply_condition(enemy, PARALYZED, 2000)?;
        for at in (50..=1550).step_by(50) {
            w.now = at;
            if at == 100 {
                w.players.get_mut(&target).unwrap().pos.x = home.x + 6.;
            }
            w.xml_step()?;
            let count = w
                .bullets
                .iter()
                .filter(|b| b.owner == enemy && b.born == at)
                .count();
            assert_eq!(
                count,
                3 * usize::from(at == first_volley_at),
                "{initial_distance} tiles, {at} ms"
            );
        }
    }
    Ok(())
}

#[test]
fn red_demon_minions_escape_existing_solid_overlap() -> Result<()> {
    const RED_DEMON: u16 = 0x668;
    const IMP: u16 = 0x669;
    const GREY_WALL: u16 = 0x120;
    let (mut w, player) = crate::world::movement_tests::fixture(0x18, false);
    w.prepared_seed = Some(71);
    let origin = Pos { x: 8.5, y: 8.5 };
    let p = w.players.get_mut(&player).unwrap();
    p.pos = Pos { x: 13.5, y: 8.5 };
    p.newbie_until = 0;
    let parent = spawn(&mut w, RED_DEMON, origin.x, origin.y);
    w.xml_step()?;
    assert_eq!(w.child_entities(parent).count(), 11);
    assert!(
        w.child_entities(parent)
            .all(|e| e.pos.distance(origin) == 0.)
    );

    // Scenery can be laid over living enemies after birth, e.g. by a map stamp.
    spawn(&mut w, GREY_WALL, origin.x, origin.y);
    spawn(&mut w, GREY_WALL, 10.5, 8.5);
    assert!(!w.xml_birth_placeable(IMP, origin, &[])?);
    for _ in 0..40 {
        w.now += 50;
        w.xml_step()?;
        assert!(
            w.child_entities(parent)
                .all(|e| e.pos.x.floor() != 10. || e.pos.y.floor() != 8.)
        );
    }
    let moved: Vec<_> = w.child_entities(parent).map(|e| e.pos).collect();
    assert_eq!(moved.len(), 11);
    assert!(
        moved
            .iter()
            .all(|pos| pos.x.floor() != 8. || pos.y.floor() != 8.),
        "minions stuck inside wall: {moved:?}"
    );
    assert!(moved.iter().any(|pos| pos.distance(moved[0]) > 0.1));
    Ok(())
}

#[test]
fn npc_collision_ignores_the_crowd_but_tracks_solids_and_reservations() -> Result<()> {
    const IMP: u16 = 0x669;
    const WALL: u16 = 0x120;
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    let origin = Pos { x: 8.5, y: 8.5 };
    let crowded = Pos { x: 9.5, y: 8.5 };
    let other = Pos { x: 10.5, y: 8.5 };
    let mover = spawn(&mut w, IMP, origin.x, origin.y);
    let scope = Scope {
        identity: w.xml_identity(mover)?,
        issuer: mover,
        order: None,
        listener: None,
        generation: 0,
    };
    for _ in 0..256 {
        spawn(&mut w, IMP, crowded.x, crowded.y);
    }
    let crowd_cell = crowded.y as usize * w.map.width as usize + crowded.x as usize;
    assert_eq!(w.cells.ids(crowd_cell).len(), 256);
    let visits = &super::collision::COLLISION_VISITS;
    visits.set(0);
    assert!(w.xml_birth_placeable(IMP, crowded, &[])?);
    let full_scan = visits.replace(0);
    assert_eq!(full_scan, 256);
    assert!(w.xml_npc_walkable(scope, crowded)?);
    let motion = visits.get();
    println!("Crowded cell: full scan visited {full_scan} occupants; NPC motion visited {motion}");
    assert_eq!(motion, 0);

    let reserved = w.cells.ids(crowd_cell)[0];
    w.set_entity_reserved(reserved, true).unwrap();
    assert_eq!(
        w.cells.obstructions(crowd_cell).collect::<Vec<_>>(),
        [reserved]
    );
    assert!(!w.xml_npc_walkable(scope, crowded)?);
    w.position_entity(reserved, other)?;
    assert!(w.xml_npc_walkable(scope, crowded)?);
    assert!(!w.xml_npc_walkable(scope, other)?);
    w.set_entity_reserved(reserved, false).unwrap();
    assert!(w.xml_npc_walkable(scope, other)?);

    let wall = spawn(&mut w, WALL, crowded.x, crowded.y);
    assert!(!w.xml_npc_walkable(scope, crowded)?);
    w.position_entity(mover, crowded)?;
    assert!(w.xml_npc_walkable(scope, crowded)?);
    w.position_entity(mover, origin)?;
    w.remove_entity(wall);
    assert!(w.xml_npc_walkable(scope, crowded)?);
    Ok(())
}

#[test]
fn bes_orbit_clears_a_pillar_when_both_directions_aim_into_it() -> Result<()> {
    use crate::dungeon::tomb::{ANCHOR, BES};
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "tomb-of-the-ancients", 12351)?;
    let mut w = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm)?;
    w.set_test_template("tomb-of-the-ancients");
    w.prepared_seed = Some(1767);
    crate::world::movement_tests::test_player(&mut w);
    let center = w.entities.of_kind(ANCHOR).next().unwrap().pos;
    // Replay the observed NW contact and its quarter-turn using Waiting's slower radius-four Orbit.
    let actors = [
        spawn(&mut w, BES, 73.77124, 72.93928),
        spawn(&mut w, BES, 72.93928, 87.22876),
    ];
    w.xml_step()?;
    for tick in 1..=12 {
        let before = actors.map(|id| w.entities[&id].pos);
        w.now += 50;
        w.xml_step()?;
        for (id, from) in actors.into_iter().zip(before) {
            let to = w.entities[&id].pos;
            let (_, orbit) = w
                .xml
                .motions
                .iter()
                .find(|(t, _)| t.scope.identity.actor == id)
                .context("Bes Orbit")?;
            assert!(w.xml_birth_placeable(BES, to, &[id])?);
            assert!(
                from.distance(to) <= orbit.speed as f32 * 0.05 + 0.0001,
                "over budget: {from:?} → {to:?}"
            );
            if tick == 1 {
                assert_eq!(from.distance(to), 0.);
                assert_eq!(orbit.direction, 1., "must reverse at {from:?}");
            }
        }
    }
    for id in actors {
        let pos = w.entities[&id].pos;
        assert!(pos.distance(center) < 9., "Bes pinned at {pos:?}");
    }
    Ok(())
}

#[test]
fn sea_mare_orders_separate_the_sea_horses_at_the_authored_orbit_radius() -> Result<()> {
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    w.prepared_seed = Some(12351);
    let mare = spawn(&mut w, 0x170a, 64.5, 64.5);
    let player = crate::world::movement_tests::test_player(&mut w);
    let p = w.players.get_mut(&player).unwrap();
    p.newbie_until = 0;
    p.pos = Pos { x: 67.5, y: 64.5 };

    let mut stacked_at_birth = false;
    let mut observed = false;
    for at in (0..=11_300).step_by(50) {
        w.now = at;
        w.xml_step()?;
        let center = w.entities[&mare].pos;
        let horses: Vec<_> = w
            .child_entities(mare)
            .filter(|e| e.kind == 0x1709)
            .map(|e| e.pos)
            .collect();
        if horses.len() != 8 {
            continue;
        }
        stacked_at_birth |= horses.iter().all(|p| p.distance(center) < 0.01);
        if at % 250 != 0 && at != 11_300 {
            continue;
        }
        let mut pairs = Vec::new();
        for (i, a) in horses.iter().enumerate() {
            pairs.extend(horses[i + 1..].iter().map(|b| a.distance(*b)));
        }
        pairs.sort_by(f32::total_cmp);
        let median = (pairs[13] + pairs[14]) / 2.;
        let radii: Vec<_> = horses.iter().map(|p| p.distance(center)).collect();
        let orbit = w.xml.orders.iter().find_map(|((issuer, _), order)| {
            (*issuer == mare).then(|| {
                let behavior = &order.definition.states[order.state as usize].behaviors[0];
                assert_eq!(behavior.kind, K::Orbit);
                n(behavior, F::Radius) as f32
            })
        });
        let close = pairs.iter().filter(|&&d| d < 0.1).count();
        println!(
            "{at} ms: orbit={orbit:?} median={median:.2} close pairs={close}/28 radii={radii:.2?}"
        );
        if at >= 11_000
            && let Some(radius) = orbit
        {
            observed |= median > radius / 10. && radii.iter().all(|d| (d - radius).abs() < 0.35);
        }
    }
    assert!(
        stacked_at_birth,
        "MakeMinions should still spawn at the Mare"
    );
    assert!(
        observed,
        "eight horses never spread onto the published Orbit ring"
    );
    Ok(())
}

#[test]
fn stheno_pets_keep_orbiting_past_snake_pit_cover() -> Result<()> {
    use std::f64::consts::{PI, TAU};
    const PET: u16 = 0x918;
    let seed = 855;
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "snake-pit", seed)?;
    let mut w = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm)?;
    w.prepared_seed = Some(seed);
    let (boss, home) = w
        .entities
        .of_kind(0x917)
        .map(|e| (e.id, e.pos))
        .next()
        .unwrap();
    let player = crate::world::movement_tests::test_player(&mut w);
    let p = w.players.get_mut(&player).unwrap();
    p.newbie_until = 0;
    p.pos = Pos {
        x: home.x - 3.,
        y: home.y,
    };
    let mut traces = std::collections::BTreeMap::<i32, Vec<(u64, Pos, Pos)>>::new();
    for at in (0..=18_000).step_by(50) {
        w.now = at;
        w.xml_step()?;
        let center = w.entities[&boss].pos;
        for pet in w.child_entities(boss).filter(|e| e.kind == PET) {
            assert!(
                w.xml_birth_placeable(PET, pet.pos, &[pet.id])?,
                "pet {} inside cover at {at} ms: {:?}",
                pet.id,
                pet.pos
            );
            let trace = traces.entry(pet.id).or_default();
            if trace.is_empty() {
                assert_eq!(pet.pos.distance(center), 0., "pet not born at Stheno");
            }
            trace.push((at, pet.pos, center));
        }
    }
    assert_eq!(traces.len(), 4);
    for (pet, trace) in traces {
        let (mut still, mut longest) = (0, 0);
        let mut angular_travel = 0.;
        for pair in trace.windows(2) {
            let (_, from, old_center) = pair[0];
            let (_, to, center) = pair[1];
            still = if from.distance(to) < 0.0001 {
                still + 1
            } else {
                0
            };
            longest = longest.max(still);
            if [(from, old_center), (to, center)]
                .into_iter()
                .all(|(p, c)| (p.distance(c) - 8.).abs() < 0.5)
            {
                let angle = heading(center, to) - heading(old_center, from);
                angular_travel += ((angle + PI).rem_euclid(TAU) - PI).abs();
            }
        }
        println!(
            "pet={pet} samples={} longest_stall={longest} ring_radians={angular_travel:.3} (ms, pet, Stheno)={}",
            trace.len(),
            serde_json::to_string(&trace)?
        );
        assert!(trace.len() >= 200);
        assert!(longest <= 12, "pet {pet} pinned for {longest} ticks");
        assert!(
            angular_travel >= TAU,
            "pet {pet} only covered {angular_travel:.2} radians along Stheno's ring"
        );
    }
    Ok(())
}

#[test]
fn snake_pit_treasure_button_reveals_the_sourced_guard() -> Result<()> {
    const DART: u16 = 0xe25;
    const GUARD: u16 = 0xe26;
    const BUTTON: u16 = 0xe27;
    const SPAWNER: u16 = 0xe28;
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "snake-pit", 0)?;
    let mut w = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm)?;
    let player = crate::world::movement_tests::test_player(&mut w);
    let rooms: Vec<_> = w.entities.of_kind(SPAWNER).map(|e| e.pos).collect();
    assert!(!rooms.is_empty(), "seed 0 must have a treasure room");
    let advance = |w: &mut World, ticks| -> Result<()> {
        for _ in 0..ticks {
            w.now += 50;
            w.xml_step()?;
            drain_events(w)?;
        }
        Ok(())
    };
    for center in rooms {
        w.players.get_mut(&player).unwrap().pos = center;
        advance(&mut w, 30)?;
        let guard = w
            .entities
            .of_kind(GUARD)
            .find(|e| e.home.distance(center) < 1.)
            .context("recovered MakeMinions did not create the treasure Guard")?;
        assert_eq!(guard.size, 0, "Guard revealed before the switch");
        let id = guard.id;
        let button_pos = {
            let mut buttons = w
                .entities
                .of_kind(BUTTON)
                .filter(|e| e.home.distance(center) <= 12.);
            let button = buttons.next().context("treasure room has no switch")?;
            assert!(buttons.next().is_none(), "duplicate treasure switches");
            assert_eq!(*button.parent, Some(id));
            button.pos
        };
        assert_eq!(w.child_entities(id).filter(|e| e.kind == DART).count(), 10);
        w.players.get_mut(&player).unwrap().pos = button_pos;
        advance(&mut w, 10)?;
        assert!(
            w.entities[&id].size > 0,
            "treasure switch left the Guard invisible"
        );
        assert_eq!(
            w.entities
                .of_kind(GUARD)
                .filter(|e| e.home.distance(center) < 1.)
                .count(),
            1
        );
    }
    Ok(())
}

pub(crate) fn drain_events(w: &mut World) -> Result<()> {
    if w.pending_terminal_events().is_empty() && w.delivery_events().is_empty() {
        return Ok(());
    }
    std::thread::scope(|scope| {
        scope
            .spawn(|| Drain::open(w)?.run(w))
            .join()
            .expect("shared real-journal test drain panicked")
    })
}

/// One world's journal, kept open so long trials do not reopen the store for every kill.
pub(crate) struct Drain {
    runtime: tokio::runtime::Runtime,
    store: crate::store::Store,
    db: rusqlite::Connection,
}
impl Drain {
    pub(crate) fn open(w: &World) -> Result<Self> {
        let path = w.terminal_store_path();
        Ok(Self {
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
            store: crate::store::Store::open(&path, &w.content)?,
            db: rusqlite::Connection::open(&path)?,
        })
    }
    pub(crate) fn run(&self, w: &mut World) -> Result<()> {
        let (store, db) = (&self.store, &self.db);
        for p in w.players.values() {
            // The Store holds the last committed history; shots fired since are not yet saved.
            let ch = &crate::store::Character {
                lifetime: p.committed_lifetime.clone(),
                ..p.character.clone()
            };
            db.execute(
                "INSERT OR IGNORE INTO accounts(id,guid,name) VALUES(?1,?2,?3)",
                rusqlite::params![
                    ch.account,
                    format!("world-component-{}", ch.account),
                    ch.name
                ],
            )?;
            db.execute(
                "INSERT OR IGNORE INTO account_fame VALUES(?1,0,0)",
                [ch.account],
            )?;
            db.execute("INSERT OR IGNORE INTO vaults(account,chest,items) VALUES(?1,0,'[-1,-1,-1,-1,-1,-1,-1,-1]')", [ch.account])?;
            db.execute("INSERT INTO characters(id,account,stats,items,revision,alive) SELECT ?1,?2,?3,?4,?5,?6 WHERE NOT EXISTS(SELECT 1 FROM characters WHERE id=?1)", rusqlite::params![ch.id, ch.account, serde_json::to_string(ch)?, serde_json::to_string(&ch.items)?, ch.revision, ch.alive])?;
        }
        self.runtime.block_on(async {
            for event in w.pending_terminal_events() {
                let record = store.coordinate_terminal(event.clone()).await?;
                w.finish_terminal_event(record)?;
                store.publish_world_event(event.clone()).await?;
                w.acknowledge_terminal_publication(event.id);
            }
            for event in w.delivery_events() {
                let expiry = w.entitlement_expiries(&event);
                if !expiry.is_empty() {
                    store
                        .expire_world_entitlements(event.clone(), expiry)
                        .await?;
                }
                let rows = store.unpicked_entitlements(event.clone()).await?;
                w.publish_entitlements(event, rows)?;
            }
            Ok(())
        })
    }
    /// Trials change characters without the live store commits, so refresh the rows held.
    pub(crate) fn refresh(&self, w: &World) -> Result<()> {
        for p in w.players.values() {
            let ch = crate::store::Character {
                lifetime: p.committed_lifetime.clone(),
                ..p.character.clone()
            };
            self.db.execute(
                "UPDATE characters SET stats=?2, items=?3, revision=?4, alive=?5 WHERE id=?1",
                rusqlite::params![
                    ch.id,
                    serde_json::to_string(&ch)?,
                    serde_json::to_string(&ch.items)?,
                    ch.revision,
                    ch.alive
                ],
            )?;
        }
        Ok(())
    }
}

fn fixture(body: &str) -> (World, i32, i32) {
    let mut content = crate::world::test_content();
    let mut rules = authored("Pirate", 0x600, body)
        + &authored("Piratess", 0x601, "<Behavior>RemainVisible</Behavior>");
    for (kind, service) in [(6, "projectile"), (0x504, "container"), (0x307, "player")] {
        let name = &content.objects[&kind].name;
        rules += &format!(
            r#"<Object type="{kind}" id="{name}" disposition="native" nativeService="{service}" provenance="authored" origin="selected native fixture service" reason="explicit bounded World fixture dependency"/>"#
        );
    }
    let inputs = crate::content::game::test_inputs::selected([
        (
            "game/123.5.1/game.xml",
            br#"<Game schema="1"><Include file="rules.xml"/><Root object="Pirate"/></Game>"#
                .to_vec(),
        ),
        (
            "game/123.5.1/rules.xml",
            format!("<Objects>{rules}</Objects>").into_bytes(),
        ),
    ]);
    content.game = Some(Arc::new(game::compile_fixture(&content, inputs).unwrap()));
    let mut w = flat_nonrealm(Arc::new(content));
    let mut ch = Character::fresh(w.content.get(0x307).unwrap()).unwrap();
    ch.account = 1;
    ch.id = 1;
    let player = w.enter(ch, None).unwrap();
    w.players.get_mut(&player).unwrap().pos = Pos { x: 65.5, y: 64.5 };
    let id = spawn(&mut w, 0x600, 64.5, 64.5);
    (w, player, id)
}

#[test]
fn xml_move_rechecks_intermediate_tiles_after_a_reservation_changes() -> Result<()> {
    let (mut world, _, mover) =
        fixture(r#"<Behavior speed="8" distance="8" angle="0" cooldown="0">Move</Behavior>"#);
    let blocker = spawn(&mut world, 0x601, 65.5, 64.5);
    world.now += 50;
    world.xml_step()?;
    assert_eq!(world.entities[&mover].pos.x, 64.5);

    world.set_entity_reserved(blocker, true).unwrap();
    world.now += 50;
    world.xml_step()?;
    assert_eq!(world.entities[&mover].pos.x, 64.5);

    world.set_entity_reserved(blocker, false).unwrap();
    world.now += 50;
    world.xml_step()?;
    assert_eq!(world.entities[&mover].pos.x, 66.5);
    Ok(())
}

#[test]
fn remove_on_empty_waits_for_the_last_item_not_for_players_to_leave() -> Result<()> {
    let (mut world, _, bag) = fixture("<Behavior>RemoveOnEmpty</Behavior>");
    world.entities.get_mut(&bag).unwrap().items = vec![0xa4f, -1];
    for _ in 0..3 {
        world.now += 50;
        world.xml_step()?;
    }
    assert!(world.entities.contains_key(&bag));

    world.entities.get_mut(&bag).unwrap().items[0] = -1;
    world.now += 50;
    world.xml_step()?;
    assert!(!world.entities.contains_key(&bag), "empty bag stayed");
    Ok(())
}

#[test]
fn exist_and_none_exist_use_other_live_entities_of_the_requested_kinds() -> Result<()> {
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    let id = spawn(&mut w, 0x600, 10.5, 10.5);
    let scope = Scope {
        identity: w.xml_identity(id)?,
        issuer: id,
        order: None,
        listener: None,
        generation: 0,
    };
    let exists = |w: &World, kinds: &[u16]| behavior::World::exists(w, scope, kinds);
    assert!(!exists(&w, &[0x600, 0x601])?);
    let other = spawn(&mut w, 0x601, 15.5, 10.5);
    assert!(exists(&w, &[0x600, 0x601])?);
    w.entities.get_mut(&other).unwrap().hp = 0;
    assert!(!exists(&w, &[0x601])?);
    w.entities.get_mut(&other).unwrap().hp = 1;
    assert!(exists(&w, &[0x601])?);
    w.remove_entity(other);
    assert!(!exists(&w, &[0x601])?);

    let bag = w.insert_native_entity(
        0x500,
        NativeService::Container,
        Pos { x: 20.5, y: 10.5 },
        vec![],
        "existence predicate test",
    )?;
    assert_eq!(w.entities[&bag].hp, 0);
    assert!(exists(&w, &[0x500])?);
    w.set_entity_reserved(bag, true).unwrap();
    w.entities.set_kind(bag, 0x503);
    w.set_entity_reserved(bag, false).unwrap();
    assert!(!exists(&w, &[0x500])?);
    assert!(exists(&w, &[0x503])?);
    w.remove_entity(bag);
    assert!(!exists(&w, &[0x503])?);
    Ok(())
}

#[test]
fn medusa_grenade_sends_throw_then_aoe_and_applies_damage_on_landing() {
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    let mut ch = Character::fresh(w.content.get(0x307).unwrap()).unwrap();
    ch.base[0] = 500;
    ch.hp = ch.base[0];
    ch.account = 1;
    ch.id = 1;
    let (packets, mut inbox) = mpsc::channel(64);
    let (lost, _) = watch::channel(None);
    let player = w.enter(ch, Some(Output { packets, lost })).unwrap();
    let target = w.players[&player].pos;
    let hp = w.players[&player].character.hp;
    let defense = w.defense(player).unwrap();
    let medusa = spawn(&mut w, 0x654, target.x - 5., target.y);
    let mut drain = || std::iter::from_fn(|| inbox.try_recv().ok()).collect::<Vec<_>>();
    drain();

    w.now = 50;
    w.xml_step().unwrap();
    let packets = drain();
    let (throw_index, thrown) = packets
        .iter()
        .enumerate()
        .find(|(_, p)| p.id == wire::SHOW_EFFECT)
        .expect("throw packet");
    assert!(packets[..throw_index].iter().any(|p| p.id == wire::UPDATE));
    let mut effect = wire::Reader::new(&thrown.body);
    assert_eq!(effect.u8().unwrap(), 4);
    assert_eq!(effect.i32().unwrap(), medusa);
    assert_eq!(effect.f32().unwrap(), target.x);
    assert_eq!(effect.f32().unwrap(), target.y);
    effect.take(8).unwrap();
    assert_eq!(effect.i32().unwrap() as u32, 0xffff0000);
    effect.done().unwrap();
    assert!(packets.iter().all(|p| p.id != wire::AOE));

    w.remove_entity(medusa);
    w.now += 1499;
    w.xml_step().unwrap();
    assert_eq!(w.players[&player].character.hp, hp);
    assert!(drain().iter().all(|p| p.id != wire::AOE));
    w.now += 1;
    w.xml_step().unwrap();
    assert_eq!(
        w.players[&player].character.hp,
        hp - crate::condition::damage(150, defense, 0, false)
    );
    let packets = drain();
    let impacts: Vec<_> = packets.iter().filter(|p| p.id == wire::AOE).collect();
    assert_eq!(
        impacts.len(),
        1,
        "Medusa damage landed without the native AOE packet"
    );
    let mut impact = wire::Reader::new(&impacts[0].body);
    assert_eq!(impact.f32().unwrap(), target.x);
    assert_eq!(impact.f32().unwrap(), target.y);
    assert_eq!(impact.f32().unwrap(), 4.);
    assert_eq!(impact.i16().unwrap(), 150);
    assert_eq!(impact.u8().unwrap(), 0);
    assert_eq!(impact.f32().unwrap(), 0.);
    assert_eq!(impact.i16().unwrap(), 0x654);
    impact.done().unwrap();
}

#[test]
fn recovered_realm_movement_uses_source_speed_and_gods_follow_at_seven_to_ten_tiles() {
    let mut map = flat_map(128);
    let mut elevation = vec![0; map.cells.len()];
    for y in 48..80 {
        elevation[y * 128 + 48..y * 128 + 80].fill(254);
    }
    elevation[16 * 128 + 32] = 254;
    elevation[32 * 128 + 16] = 254;
    map.elevation = Some(elevation.into());
    let mut w = World::in_domain(
        Arc::new(crate::world::test_content()),
        Arc::new(map),
        WorldDomain::Realm,
    )
    .unwrap();
    let mut ch = Character::fresh(w.content.get(crate::content::WIZARD).unwrap()).unwrap();
    ch.account = 1;
    ch.id = 1;
    let player = w.enter(ch, None).unwrap();
    w.players.get_mut(&player).unwrap().newbie_until = 0;

    for (kind, player_gap, speed, state_delay) in [
        (0x60a, 9., 2., 0),     // Lowlands Sandsman Archer, without its anchor.
        (0x625, 9., 7., 0),     // Midlands Ice Sprite.
        (0x651, 9., 5., 0),     // White Demon.
        (0x652, 9., 2., 0),     // Sprite God wanders rather than following.
        (0x654, 9., 5., 0),     // Medusa.
        (0x655, 9., 5., 0),     // Ent God.
        (0x656, 9., 5., 0),     // Beholder.
        (0x657, 9., 5., 0),     // Flying Brain.
        (0x658, 9., 5., 0),     // Slime God.
        (0x659, 9., 5., 0),     // Ghost God.
        (0x91a, 6., 3.5, 2000), // Djinn follows in Wait1 after the opening Bullet1 phase.
        (0x6d8, 9., 4., 50),    // Leviathan transitions to its opening Move.
    ] {
        let id = spawn(&mut w, kind, 64.5, 64.5);
        let start = w.now;
        let mut traveled = 0.;
        for elapsed in (0..=1000 + state_delay).step_by(50) {
            let old = w.entities[&id].pos;
            w.players.get_mut(&player).unwrap().pos = Pos {
                x: old.x + player_gap,
                y: old.y,
            };
            w.now = start + elapsed;
            w.xml_step().unwrap();
            let pos = w.entities[&id].pos;
            if elapsed > state_delay {
                let step = old.distance(pos);
                assert!(
                    (step - speed * 0.05).abs() < 0.0001,
                    "{kind:#x} at {elapsed}ms: {step}"
                );
                if speed == 5. {
                    assert!(
                        (pos.x - old.x - step).abs() < 0.0001,
                        "{kind:#x} did not pursue east"
                    );
                }
                traveled += step;
            }
        }
        assert!(
            (traveled - speed).abs() < 0.001,
            "{kind:#x}: {traveled} tiles/s"
        );
        w.remove_entity(id);
    }

    let id = spawn(&mut w, 0x654, 16.5, 16.5);
    w.players.get_mut(&player).unwrap().pos = Pos { x: 16.5, y: 25.5 };
    w.xml_step().unwrap();
    w.now += 50;
    w.xml_step().unwrap();
    let pos = w.entities[&id].pos;
    assert_eq!(
        (pos.x, pos.y),
        (16.625, 16.5),
        "StayAbove breaks equal-distance cross-block ties by y before x"
    );
}

#[test]
fn stay_above_idle_recheck_allows_god_to_cross_lava() -> Result<()> {
    let mut map = flat_map(128);
    let mut elevation = vec![254; map.cells.len()];
    for y in 0..128 {
        let tile = y * 128 + 64;
        map.cells[tile].ground = 0xf4;
        elevation[tile] = 0;
    }
    map.elevation = Some(elevation.into());
    let mut w = World::in_domain(
        Arc::new(crate::world::test_content()),
        Arc::new(map),
        WorldDomain::Realm,
    )?;
    let player = crate::world::movement_tests::test_player(&mut w);
    let p = w.players.get_mut(&player).unwrap();
    p.pos = Pos { x: 73., y: 64.5 };
    p.newbie_until = 0;
    let id = spawn(&mut w, 0x651, 63.75, 64.5);
    let mut entered_lava = false;
    for tick in 0..=12 {
        w.now = tick * 50;
        w.xml_step()?;
        let pos = w.entities[&id].pos;
        entered_lava |= w.map.cell(pos.x, pos.y).unwrap().ground == 0xf4;
    }
    assert!(
        entered_lava && w.entities[&id].pos.x >= 65.,
        "White Demon did not cross the lava: {:?}",
        w.entities[&id].pos
    );
    Ok(())
}

#[test]
fn medusa_wander_repicks_within_distance_budget() {
    let mut map = flat_map(128);
    map.elevation = Some(vec![254; map.cells.len()].into());
    let mut w = World::in_domain(
        Arc::new(crate::world::test_content()),
        Arc::new(map),
        WorldDomain::Realm,
    )
    .unwrap();
    w.prepared_seed = Some(6);
    let mut ch = Character::fresh(w.content.get(crate::content::WIZARD).unwrap()).unwrap();
    ch.base[0] = 500;
    ch.hp = ch.base[0];
    ch.account = 1;
    ch.id = 1;
    let player = w.enter(ch, None).unwrap();
    let p = w.players.get_mut(&player).unwrap();
    p.newbie_until = 0;
    p.pos = Pos { x: 68.5, y: 64.5 };
    let id = spawn(&mut w, 0x654, 64.5, 64.5);
    w.xml_step().unwrap();
    let local = w.xml_game().definitions[&0x654]
        .states
        .iter()
        .flat_map(|s| &s.behaviors)
        .find(|b| b.kind == K::Wander)
        .unwrap()
        .local;
    let token = *w
        .xml
        .motions
        .keys()
        .find(|token| token.local == local)
        .unwrap();
    let start = w.entities[&id].pos;
    let mut prev = start;
    let mut leg = 0.;
    let mut completed = 0;
    let mut drift = 0.0_f32;
    for at in (50..=3000).step_by(50) {
        w.now = at;
        w.xml_step().unwrap();
        let pos = w.entities[&id].pos;
        let step = prev.distance(pos);
        assert!((step - 0.1).abs() < 0.0001, "speed at {at}ms: {step}");
        leg += step;
        assert!(leg <= 0.8001, "Wander leg traveled {leg} tiles at {at}ms");
        if !w.xml.motions.contains_key(&token) {
            assert!(leg >= 0.2999, "Wander leg ended after {leg} tiles");
            completed += 1;
            leg = 0.;
        }
        drift = drift.max(start.distance(pos));
        prev = pos;
    }
    assert!(completed >= 7, "only {completed} completed Wander legs");
    assert!(drift < 2.5, "seeded Medusa drifted {drift} tiles");
    assert!(eligible(&w.players[&player]));
    println!("Medusa completed {completed} Wander legs; peak drift {drift:.3} tiles");
}

#[test]
fn limon_releases_stay_close_to_spawn_on_sprite_conveyors() -> Result<()> {
    let content = Arc::new(crate::world::test_content());
    let seed = 0;
    let map = crate::dungeon::generate_selected(&content, "sprite-world", seed)?;
    let trace = |map: Map| -> Result<Vec<(u64, Pos, u8, f32)>> {
        let mut w = World::in_domain(content.clone(), Arc::new(map), WorldDomain::NonRealm)?;
        w.prepared_seed = Some(seed);
        let (id, home) = w
            .entities
            .of_kind(0xd06)
            .map(|e| (e.id, e.home))
            .next()
            .unwrap();
        let player = crate::world::movement_tests::test_player(&mut w);
        let p = w.players.get_mut(&player).unwrap();
        p.pos = home;
        p.newbie_until = 0;
        let phase = |w: &World| {
            let actor = &w.xml.actors[&id];
            actor
                .path()
                .iter()
                .any(|&state| actor.definition().states[state as usize].name == "circle_player")
        };
        for at in (0..=3000).step_by(50) {
            w.now = at;
            w.xml_step()?;
            if phase(&w) {
                break;
            }
        }
        assert!(phase(&w), "Limon never entered his first attack phase");
        // Isolate a crossing at seed 0's west conveyor from the opening Wander's heading.
        let west = |distance: f32| Pos {
            x: home.x - distance,
            y: home.y,
        };
        w.position_entity(id, west(7.25))?;
        w.players.get_mut(&player).unwrap().pos = west(9.);
        let mut trace = Vec::new();
        for tick in 0..=40 {
            if tick != 0 {
                w.now += 50;
                w.xml_step()?;
            }
            let pos = w.entities[&id].pos;
            trace.push((
                tick,
                pos,
                w.map.cell(pos.x, pos.y).unwrap().ground,
                pos.distance(home),
            ));
        }
        assert!(phase(&w));
        Ok(trace)
    };
    let moving = trace(map.clone())?;
    let mut ordinary = map;
    for cell in &mut ordinary.cells {
        if (0xa1..=0xa4).contains(&cell.ground) {
            cell.ground = 0xa0;
        }
    }
    let ordinary = trace(ordinary)?;
    assert!(content.pushes[&moving[0].2] != (0., 0.));
    assert!(
        moving
            .iter()
            .zip(ordinary)
            .all(|(a, b)| a.1.distance(b.1) < 0.0001),
        "enemy trajectory changed with ground push"
    );
    println!("Sprite World seed {seed}, (tick, position, ground, radius): {moving:?}");
    assert!(moving[1].3 < 7., "initial return must cross the leash");
    for samples in moving.windows(3) {
        let (a, b, c) = (samples[0].1, samples[1].1, samples[2].1);
        let dot = (b.x - a.x) * (c.x - b.x) + (b.y - a.y) * (c.y - b.y);
        if dot < 0. {
            assert!(
                a.distance(b).max(b.distance(c)) <= 0.451,
                "snap-back exceeded the 0.45-tile Circle step: {samples:?}"
            );
        }
    }
    assert!(
        moving.iter().all(|sample| sample.3 >= 4.9),
        "return kept dragging Limon home instead of releasing to Circle"
    );
    Ok(())
}

#[test]
fn dungeon_wander_resumes_at_walls_without_entering_them() {
    let content = Arc::new(crate::world::test_content());
    let mut stalls = Vec::new();
    for (dungeon, ordinary) in [
        ("mad-lab", 0x979..=0x979),
        ("abyss-of-demons", 0x66e..=0x670),
        ("undead-lair", 0xd91..=0xd95),
    ] {
        let seed = 12351;
        let map = crate::dungeon::generate_selected(&content, dungeon, seed).unwrap();
        let mut w =
            World::in_domain(content.clone(), Arc::new(map), WorldDomain::NonRealm).unwrap();
        w.name = dungeon.into();
        w.prepared_seed = Some(seed);
        let blocked = |w: &World, p: Pos| {
            w.map
                .cell(p.x, p.y)
                .is_none_or(|c| content.grounds[&c.ground] <= 0.)
                || w.entities_at(p).any(|e| {
                    let o = &content.objects[&e.kind];
                    o.full_occupy || o.enemy_occupy_square
                })
        };
        let walls_near = |w: &World, pos: Pos, offset: f32| {
            [(offset, 0.), (-offset, 0.), (0., offset), (0., -offset)]
                .into_iter()
                .filter(|&(dx, dy)| {
                    blocked(
                        w,
                        Pos {
                            x: pos.x + dx,
                            y: pos.y + dy,
                        },
                    )
                })
                .count()
        };
        let watched = w
            .actor_ids
            .iter()
            .copied()
            .filter(|id| ordinary.contains(&w.entities[id].kind))
            .max_by_key(|id| walls_near(&w, w.entities[id].pos, 1.))
            .expect("generated dungeon lacks ordinary enemies");
        let mut ch = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
        ch.id = 1;
        ch.account = 1;
        let player = w.enter(ch, None).unwrap();
        w.players.get_mut(&player).unwrap().newbie_until = 0;
        let mut prev = w.entities[&watched].pos;
        let (mut still, mut longest, mut wall_ticks) = (0, 0, 0);
        for at in (0..=10_000).step_by(50) {
            // Stay in the watched enemy's Follow stop range to exercise its ordinary Wander.
            w.players.get_mut(&player).unwrap().pos = prev;
            w.now = at;
            w.xml_step().unwrap();
            for e in w.actor_ids.iter().map(|id| &w.entities[id]).filter(|e| {
                let o = &content.objects[&e.kind];
                e.hp > 0 && o.enemy && !o.static_object && !o.flying
            }) {
                assert!(
                    !blocked(&w, e.pos),
                    "{dungeon} tick {at}: enemy id={} kind={:#x} parent={:?} in blocked cell {:?}",
                    e.id,
                    e.kind,
                    *e.parent,
                    e.pos
                );
            }
            let pos = w.entities[&watched].pos;
            let at_wall = walls_near(&w, pos, 0.2) > 0;
            wall_ticks += usize::from(at_wall);
            if at_wall && pos.distance(prev) == 0. {
                still += 1;
                longest = longest.max(still);
            } else {
                still = 0;
            }
            prev = pos;
        }
        assert!(wall_ticks > 0, "{dungeon} did not exercise wall contact");
        println!("{dungeon}: {wall_ticks} wall ticks, longest stall {longest} ticks");
        if longest > 20 {
            stalls.push((dungeon, w.entities[&watched].kind, longest, prev));
        }
    }
    assert!(stalls.is_empty(), "Wander pinned at walls: {stalls:?}");
}

#[test]
fn scripted_enemy_births_reject_no_walk_ground() {
    let (mut w, _, parent) = fixture(
        r#"<Behavior childIds="Piratess" maxChildren="1" minOffset="1.5" maxOffset="1.5">MakeMinions</Behavior>
        <Behavior type="auto" childId="Piratess" range="3" defaultAngle="0">ObjectToss</Behavior>"#,
    );
    let map = Arc::make_mut(&mut w.map);
    for y in 62..=66 {
        for x in 62..=67 {
            if (x, y) != (64, 64) {
                map.cells[y * 128 + x].ground = 0xb7;
            }
        }
    }
    w.xml_step().unwrap();
    w.now = 1500;
    w.xml_step().unwrap();
    assert_eq!(
        w.child_entities(parent).count(),
        0,
        "birth on selected NoWalk ground"
    );
    assert!(w.xml.births.is_empty(), "toss reserved a blocked landing");

    Arc::make_mut(&mut w.map).cells[64 * 128 + 63].ground = 0x18;
    for at in (1550..=6500).step_by(50) {
        w.now = at;
        w.xml_step().unwrap();
    }
    let child = w
        .child_entities(parent)
        .next()
        .expect("offset birth did not redraw");
    assert_eq!((child.pos.x.floor(), child.pos.y.floor()), (63., 64.));
}

#[test]
fn follow_cools_after_target_loss_or_duration_but_tracks_inside_stop_range() {
    for (duration, loses_target) in [("0", true), ("0.4", false)] {
        let (mut w, player, id) = fixture(&format!(
            r#"<Behavior range="2" speed="1" duration="{duration}" cooldown="0.2">Follow</Behavior>"#,
        ));
        w.players.get_mut(&player).unwrap().newbie_until = 0;
        for (at, target_x, actor_x) in [
            (0, 65.5, 64.5),    // Acquire within stop range, without moving.
            (250, 70.5, 65.75), // Integrate one 250ms simulated interval.
            (300, 66.5, 65.75), // An idle chase must not restart its duration.
            (350, 70.5, 66.),
            (400, if loses_target { 80. } else { 70.5 }, 66.),
            (450, 70.5, 66.),
            (550, 70.5, 66.),
            (600, 70.5, 66.25),
        ] {
            w.players.get_mut(&player).unwrap().pos.x = target_x;
            w.now = at;
            w.xml_step().unwrap();
            assert!(
                (w.entities[&id].pos.x - actor_x).abs() < 0.0001,
                "duration={duration} at={at}"
            );
        }
    }
}

#[test]
fn xml_runtime_world_xml_only_cooldown_state_and_birth_mutations_change_observed_services() {
    fn candidate(name: &str, cooldown: &str, state: &str, children: usize) -> World {
        let (mut w, _, _) = fixture(&format!(
            r#"<Behavior childIds="Piratess" maxChildren="{children}" cooldown="10">MakeMinions</Behavior><Behavior type="auto" projectileId="0" cooldown="{cooldown}">Shoot</Behavior><State id="shield"><Behavior effect="Invulnerable">ConditionEffect</Behavior><Transition afterTime="{state}">open</Transition></State><State id="open"/>"#
        ));
        w.name = name.into();
        for at in (0..400).step_by(50) {
            w.now = at;
            w.xml_step().unwrap();
        }
        w
    }
    let a = candidate("Fixture", "0.2", "0.1", 1);
    let renamed = candidate("Renamed Fixture", "0.2", "0.1", 1);
    let b = candidate("Fixture", "0.4", "0.4", 2);
    assert_eq!(a.bullets.len(), 2);
    assert_eq!(b.bullets.len(), 1);
    assert_eq!(a.entities.values().filter(|e| e.kind == 0x601).count(), 1);
    assert_eq!(b.entities.values().filter(|e| e.kind == 0x601).count(), 2);
    let root = |w: &World| {
        w.entities
            .values()
            .find(|e| e.kind == 0x600)
            .unwrap()
            .condition
            & crate::condition::bit(crate::condition::INVULNERABLE)
    };
    assert_eq!(root(&a), 0);
    assert_ne!(root(&b), 0);
    assert_eq!(renamed.bullets.len(), a.bullets.len());
    assert_eq!(renamed.entities.len(), a.entities.len());
    assert_eq!(root(&renamed), root(&a));
}

#[test]
fn xml_cutover_invalid_owned_key_route_does_not_reserve_or_spend() {
    let mut content = crate::world::test_content();
    let game = Arc::make_mut(content.game.as_mut().unwrap());
    let route = game.portal_routes.remove(&0x70c).unwrap();
    for bad in [
        None,
        Some(game::PortalDestination::Nexus),
        Some(game::PortalDestination::Instance("pirate-cave".into())),
    ] {
        let mut content = content.clone();
        if let Some(destination) = bad {
            let mut route = route.clone();
            route[0].destination = destination;
            Arc::make_mut(content.game.as_mut().unwrap())
                .portal_routes
                .insert(0x70c, route);
        }
        let mut world = flat_nonrealm(Arc::new(content));
        world.xml.template = Some("nexus".into());
        let mut ch = Character::fresh(world.content.get(crate::content::WIZARD).unwrap()).unwrap();
        ch.account = 1;
        ch.id = 1;
        ch.items[4] = 0x71f;
        let player = world.enter(ch, None).unwrap();
        let p = &world.players[&player];
        let (items, revision) = (p.character.items.clone(), p.character.revision);
        let (ids, entities) = (world.ids.load(Ordering::Relaxed), world.entities.len());
        let error = world
            .use_item(
                player,
                Slot {
                    object: player,
                    slot: 4,
                    kind: 0x71f,
                },
                p.pos,
            )
            .err()
            .unwrap();
        let error = format!("{error:#}");
        assert!(
            error.contains("owned portal preflight before inventory reservation")
                && error.contains("kind=0x70c"),
            "{error}"
        );
        let p = &world.players[&player];
        assert!(!p.pending);
        assert_eq!(
            (p.character.items.clone(), p.character.revision),
            (items, revision)
        );
        assert_eq!(
            (world.ids.load(Ordering::Relaxed), world.entities.len()),
            (ids, entities)
        );
    }
}

#[test]
fn child_counts_follow_adoption_reparenting_and_removal() {
    let (mut w, _, first) = fixture("<Behavior>RemainVisible</Behavior>");
    let second = spawn(&mut w, 0x600, 60.5, 60.5);
    let child = spawn(&mut w, 0x601, 62.5, 62.5);
    w.set_parent(child, Some(first));
    assert_eq!(
        (w.xml_owned_count(first), w.xml_owned_count(second)),
        (1, 0)
    );
    w.set_parent(child, Some(second));
    assert_eq!(
        (w.xml_owned_count(first), w.xml_owned_count(second)),
        (0, 1)
    );
    w.remove_entity(child);
    assert_eq!(w.xml_owned_count(second), 0);
}

#[test]
fn batched_xml_forget_withdraws_nested_orders_and_keeps_surviving_effects() -> Result<()> {
    use crate::condition::{SLOWED, WEAK, bit};

    let (mut w, player, issuer) = fixture(r#"<Behavior speed="1">Wander</Behavior>"#);
    let second = spawn(&mut w, 0x600, 60.5, 60.5);
    let relay = spawn(&mut w, 0x600, 61.5, 60.5);
    let listener = spawn(&mut w, 0x600, 62.5, 60.5);
    let own = |id| -> Result<Scope> {
        Ok(Scope {
            identity: w.xml_identity(id)?,
            issuer: id,
            order: None,
            listener: None,
            generation: 0,
        })
    };
    let listen = |id, issuer| -> Result<Scope> {
        Ok(Scope {
            issuer,
            order: Some(1),
            listener: Some(2),
            generation: 3,
            ..own(id)?
        })
    };
    let top = own(issuer)?;
    let inherited = listen(relay, issuer)?;
    let downstream = listen(listener, relay)?;
    let live = Token {
        scope: own(listener)?,
        local: 0,
    };
    let forgotten = Token {
        scope: own(second)?,
        local: 0,
    };
    let nested = Token {
        scope: downstream,
        local: 0,
    };
    let definition = w.xml_game().definitions[&0x601].clone();
    let state = definition.root;
    for scope in [top, inherited] {
        w.xml.orders.insert(
            (scope.identity.actor, 1),
            Published {
                scope,
                definition: Arc::new(definition.clone()),
                state,
                generation: 3,
                targets: None,
            },
        );
    }
    for scope in [inherited, downstream] {
        w.xml.listening.insert(scope, BTreeSet::from([state]));
    }
    w.xml_refresh_interest(listener)?;
    assert!(w.xml.visible.contains(&listener));
    w.xml_condition(nested, &Condition::Selected(WEAK), true)?;
    w.xml_condition(live, &Condition::Selected(SLOWED), true)?;
    for (token, condition) in [(nested, WEAK), (forgotten, WEAK), (live, SLOWED)] {
        w.xml.auras.insert((token, player, condition));
    }
    w.xml_refresh_auras();
    assert_eq!(w.players[&player].xml_conditions, bit(WEAK) | bit(SLOWED));

    w.detach_entity(second);
    w.detach_entity(issuer);
    w.xml_forget(&mut [second, issuer]);

    assert!(w.xml.orders.is_empty() && w.xml.listening.is_empty());
    assert!(!w.xml.visible.contains(&listener));
    assert_eq!(w.entities[&listener].condition, bit(SLOWED));
    assert_eq!(w.players[&player].xml_conditions, bit(SLOWED));
    Ok(())
}

#[test]
fn slow_npc_phase_reports_the_next_tick_by_actor_kind() {
    let (mut world, _) = crate::world::movement_tests::fixture(0x18, false);
    spawn(&mut world, 0x20e, 19.5, 8.5);
    let slow = crate::performance::Measurement {
        wall: std::time::Duration::from_millis(51),
        cpu: None,
    };
    assert!(world.slow_npc_kinds(slow).is_none());
    // Stands in for an expensive kind's actors already timed this tick.
    let expensive = (std::time::Duration::from_secs(1), 3);
    world.npc_profile.as_mut().unwrap().insert(0x91b, expensive);
    world.npc_step();
    let report = world.slow_npc_kinds(slow).unwrap();
    assert_eq!(report["kinds"], 2);
    assert_eq!(report["top"][0]["kind"], "0x91b");
    assert_eq!(report["top"][0]["actors"], 3);
    assert_eq!(report["top"][1]["kind"], "0x20e");
    assert_eq!(report["top"][1]["actors"], 1);
    let name = &world.content.objects[&0x91b].name;
    assert_eq!(report["top"][0]["name"], name.as_str());
    assert!(world.slow_npc_kinds(slow).is_none());
    assert!(
        world.npc_profile.is_none(),
        "rate limit must not re-arm timing"
    );
}

#[test]
fn strayed_god_keeps_one_way_home_for_twenty_seconds() -> Result<()> {
    const DEMON: u16 = 0x651;
    let mut map = flat_map(128);
    let mut elevation = vec![0u8; map.cells.len()];
    elevation[64 * 128 + 100] = 254;
    map.elevation = Some(elevation.clone().into());
    let mut w = World::in_domain(
        Arc::new(crate::world::test_content()),
        Arc::new(map),
        WorldDomain::Realm,
    )?;
    let id = spawn(&mut w, DEMON, 64.5, 64.5);
    let game = w.content.game.clone().unwrap();
    let climb = (game.definitions[&DEMON].states.iter())
        .flat_map(|s| &s.behaviors)
        .find(|b| b.kind == K::StayAbove)
        .unwrap();
    let token = Token {
        scope: Scope {
            identity: w.xml_identity(id)?,
            issuer: id,
            order: None,
            listener: None,
            generation: 0,
        },
        local: climb.local,
    };
    let goal = |w: &World, x: f32| {
        w.xml_return_goal(climb, Pos { x, y: 64.5 }, DEMON, token)
            .map(|p| p.map(|p| (p.x, p.y)))
    };
    let raise = |w: &mut World, elevation: &[u8]| -> Result<()> {
        let map = Arc::make_mut(&mut w.map);
        map.elevation = Some(elevation.to_vec().into());
        w.xml.elevation_blocks = environment::ElevationBlocks::new(&w.map)?;
        Ok(())
    };
    assert_eq!(goal(&w, 64.5)?, Some((100.5, 64.5)));
    elevation[64 * 128 + 70] = 254;
    raise(&mut w, &elevation)?;
    w.now += 19_999;
    assert_eq!(goal(&w, 64.5)?, Some((100.5, 64.5)), "no search yet");
    w.now += 1;
    assert_eq!(goal(&w, 64.5)?, Some((70.5, 64.5)));
    assert_eq!(goal(&w, 70.5)?, None, "home again");
    assert!(w.xml.returns.borrow().is_empty());
    // Arriving somewhere that is no longer high enough looks again at once.
    assert_eq!(goal(&w, 64.5)?, Some((70.5, 64.5)));
    elevation[64 * 128 + 70] = 0;
    raise(&mut w, &elevation)?;
    assert_eq!(goal(&w, 70.5)?, Some((100.5, 64.5)));
    w.remove_entity(id);
    w.xml_step()?;
    assert!(w.xml.returns.borrow().is_empty(), "the dead keep no memory");
    Ok(())
}

#[test]
fn sheep_without_grass_search_the_map_once_a_second() -> Result<()> {
    const SHEEP: u16 = 0x1ff;
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    for cell in &mut Arc::make_mut(&mut w.map).cells {
        cell.ground = 0xb9; // Snow
    }
    let id = spawn(&mut w, SHEEP, 8.5, 8.5);
    let scope = Scope {
        identity: w.xml_identity(id)?,
        issuer: id,
        order: None,
        listener: None,
        generation: 0,
    };
    let game = w.content.game.clone().unwrap();
    let walk = (game.definitions[&SHEEP].states.iter())
        .flat_map(|s| &s.behaviors)
        .find(|b| b.kind == K::Walk)
        .unwrap();
    let goal = |w: &World| w.xml_environment_goal(walk, Pos { x: 8.5, y: 8.5 }, SHEEP, scope);
    assert!(goal(&w)?.is_none());
    let grass = 12 * w.map.width as usize + 12;
    Arc::make_mut(&mut w.map).cells[grass].ground = 0x48;
    w.now += 999;
    assert!(goal(&w)?.is_none(), "an empty map is not rescanned yet");
    w.now += 1;
    assert_eq!(goal(&w)?.map(|p| (p.x, p.y)), Some((12.5, 12.5)));
    w.now += 1;
    assert!(goal(&w)?.is_some(), "successful searches stay live");
    Ok(())
}
