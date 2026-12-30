use super::*;

#[test]
fn snake_pit_breaks_reachable_cover_before_chasing_distant_cover() {
    use crate::{
        content::{Cell, Map},
        world::{Controller, World, view::VisibleObject},
    };
    let (content, mut view) = super::super::quest_tests::fixture();
    let (near, other, far) = (center((10, 13)), center((7, 10)), center((16, 10)));
    let target = center((18, 10));
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0
        };
        128 * 128
    ];
    for p in [near, other, far] {
        let (x, y) = tile(p);
        cells[y as usize * 128 + x as usize].object = Some(0x172);
    }
    for x in [2, 18] {
        cells[10 * 128 + x].ground = 255;
    }
    view.tiles = Arc::new(crate::navigation::Tiles::new(
        crate::navigation::Geometry::new(
            (128, 128),
            cells.iter().map(|cell| cell.ground).collect(),
            &content.grounds,
        ),
        (0..128).flat_map(|x| (0..128).map(move |y| (x, y))),
    ));
    let content = Arc::new(content);
    let mut world = World::new(
        content.clone(),
        Arc::new(Map {
            elevation: None,
            width: 128,
            height: 128,
            cells,
            spawns: vec![(view.position.x, view.position.y)],
        }),
    )
    .unwrap();
    let mut character = Character::fresh(content.get(0x31d).unwrap()).unwrap();
    character.id = 1;
    character.account = 1;
    character.name = "CoverTester".into();
    character.items[0] = 0xa01;
    let player = world.enter(character, None).unwrap();
    world.players.get_mut(&player).unwrap().controller = Controller::Autonomous;
    view.session.player = player;
    view.character.class = 0x31d;
    view.character.items[..4].copy_from_slice(&world.players[&player].character.items[..4]);
    view.map.name = "Snake Pit".into();
    view.map.template = Some("snake-pit".into());
    view.objects[0].id = -10;
    view.objects[0].kind = 0x917;
    view.objects[0].position = target;
    view.objects[0].condition_mask = Some(crate::condition::bit(crate::condition::INVULNERABLE));
    view.quest = Some(-10);
    let walls: Vec<_> = [near, other, far]
        .into_iter()
        .map(|pos| {
            let wall = world
                .entities
                .values()
                .find(|e| tile(e.pos) == tile(pos) && e.kind == 0x172)
                .unwrap();
            VisibleObject {
                id: wall.id,
                account: None,
                kind: wall.kind,
                name: String::new(),
                position: pos,
                hp: wall.hp,
                max_hp: wall.hp,
                level: None,
                equipped: vec![],
                contents: vec![],
                blocks: true,
                usable: false,
                condition_mask: Some(0),
            }
        })
        .collect();
    let (first, second, distant) = (walls[0].id, walls[1].id, walls[2].id);
    view.objects.extend(walls);
    let mut brain = Brain::new(ARCHETYPES[1], &view);
    let chosen = brain.decide(&view, &content).unwrap();
    assert_eq!(chosen.goal, Goal::Break(first));
    assert_eq!(chosen.aim.map(tile), Some(tile(near)));
    brain.goal = chosen.goal;

    // A moving quest should not pull fire off cover that can still be broken.
    view.objects[0].position = center((2, 10));
    view.tick += 5;
    view.time_ms += 250;
    let kept = brain.decide(&view, &content).unwrap();
    assert_eq!(kept.goal, Goal::Break(first));
    assert_eq!(kept.aim.map(tile), Some(tile(near)));
    // A kept wall that needs a walk loses to one that can be shot right now.
    brain.goal = Goal::Break(distant);
    view.tick += 5;
    view.time_ms += 250;
    let shootable = brain.decide(&view, &content).unwrap();
    assert_ne!(shootable.goal, Goal::Break(distant));
    assert!(shootable.movement.is_none() && shootable.aim.is_some());
    brain.goal = kept.goal;
    execute_inputs(
        &mut world,
        (player, 1, 1),
        kept.movement,
        kept.aim,
        None,
        40,
    )
    .unwrap();
    for _ in 0..40 {
        world.step();
    }
    crate::world::drain_events(&mut world).unwrap();
    assert!(
        world.entities.get(&first).is_none(),
        "held fire should destroy the chosen wall"
    );
    assert_eq!(world.entities[&second].hp, 100);
    assert_eq!(world.entities[&distant].hp, 100);
    view.objects.retain(|object| object.id != first);
    view.tick += 5;
    view.time_ms += 250;
    assert_eq!(
        brain.decide(&view, &content).unwrap().goal,
        Goal::Break(second)
    );
}

#[test]
fn off_axis_known_corner_admits_actual_safe_keys_and_makes_progress() {
    use crate::{
        content::{Cell, Map},
        world::{Controller, World},
    };
    let (content, mut view) = super::super::quest_tests::fixture();
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0
        };
        128 * 128
    ];
    cells[10 * 128 + 12].ground = 0xc9;
    let geometry = crate::navigation::Geometry::new(
        (128, 128),
        cells.iter().map(|c| c.ground).collect(),
        &content.grounds,
    );
    view.tiles = crate::navigation::Tiles::new(
        geometry,
        (0..128).flat_map(|x| (0..128).map(move |y| (x, y))),
    )
    .into();
    view.position = Pos { x: 10.5, y: 10.5 };
    let grid = Grid::terrain(&view);
    let target = Pos { x: 14.5, y: 12. };
    let waypoint = grid.next(view.position, target).unwrap();
    assert!(grid.segment(view.position, waypoint));
    let content = Arc::new(content);
    let mut w = World::new(
        content.clone(),
        Arc::new(Map {
            elevation: None,
            width: 128,
            height: 128,
            cells,
            spawns: vec![(10.5, 10.5)],
        }),
    )
    .unwrap();
    let mut ch = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
    ch.id = 1;
    ch.account = 1;
    ch.base[4] = 25;
    let id = w.enter(ch, None).unwrap();
    w.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    let movement = held_movement(
        &grid,
        view.position,
        waypoint,
        combat::speed(&view) * 7. * 0.05,
    );
    execute_inputs(&mut w, (id, 1, 1), movement, None, None, 7).unwrap();
    for _ in 0..7 {
        w.step();
    }
    let p = &w.players[&id];
    assert!(
        p.inputs.as_ref().unwrap().blocked.is_none(),
        "valid off-axis route must not become a blocked octant ray"
    );
    assert!(
        p.pos.y > 10.6 && p.pos.distance(target) < view.position.distance(target),
        "safe corner progress: {:?}",
        p.pos
    );
}

#[test]
fn full_occupy_wall_route_reaches_goal_through_ordinary_held_inputs() {
    use crate::{
        content::{Cell, Map},
        world::{Controller, World},
    };
    let (content, mut view) = super::super::quest_tests::fixture();
    view.objects.clear();
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0,
        };
        128 * 128
    ];
    cells[10 * 128 + 12].object = Some(0x120);
    let mut wall = super::super::quest_tests::fixture().1.objects.remove(0);
    wall.kind = 0x120;
    wall.position = Pos { x: 12.5, y: 10.5 };
    wall.blocks = true;
    view.objects.push(wall);
    for start in [
        Pos { x: 10.1, y: 10.1 },
        Pos { x: 10.5, y: 9.9 },
        Pos { x: 10.9, y: 10.1 },
        Pos { x: 10.9, y: 10.9 },
        Pos { x: 11.1, y: 9.1 },
    ] {
        for goal in [
            Pos { x: 14.5, y: 10.1 },
            Pos { x: 14.5, y: 10.9 },
            Pos { x: 14.5, y: 11.9 },
        ] {
            view.position = start;
            let mut brain = Brain::new(ARCHETYPES[1], &view);
            let grid = brain.navigation_grid(&view, &content, &[]);
            let mut world = World::new(
                Arc::new(content.clone()),
                Arc::new(Map {
                    elevation: None,
                    width: 128,
                    height: 128,
                    cells: cells.clone(),
                    spawns: vec![(start.x, start.y)],
                }),
            )
            .unwrap();
            let mut character =
                Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
            character.id = 1;
            character.account = 1;
            character.base[4] = 25;
            let id = world.enter(character, None).unwrap();
            world.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
            let mut positions = Vec::new();
            for _ in 0..80 {
                let position = world.players[&id].pos;
                positions.push(position);
                if position.distance(goal) < 0.7 {
                    break;
                }
                let waypoint = grid
                    .next(position, goal)
                    .expect("known route around the wall");
                let movement = held_movement(&grid, position, waypoint, combat::speed(&view) * 0.3);
                execute_inputs(&mut world, (id, 1, 1), movement, None, None, 6).unwrap();
                for _ in 0..6 {
                    world.step();
                }
            }
            assert!(
                world.players[&id].pos.distance(goal) < 0.7,
                "wall route {start:?} -> {goal:?} did not arrive: {positions:?}"
            );
        }
    }
}

#[test]
fn full_occupy_half_cell_boundaries_and_mixed_cover_match_observations() {
    let (content, mut view) = super::super::quest_tests::fixture();
    let wall = &mut view.objects[0];
    wall.kind = 0x120;
    wall.position = Pos { x: 12.5, y: 10.5 };
    wall.blocks = true;
    let mut tree = super::super::quest_tests::fixture().1.objects.remove(0);
    tree.id = 3;
    tree.kind = 0x100;
    tree.position = wall.position;
    tree.blocks = true;
    view.objects.push(tree);
    let mut brain = Brain::new(ARCHETYPES[1], &view);
    let grid = brain.navigation_grid(&view, &content, &[]);
    for (from, to) in [
        (Pos { x: 11.49, y: 10.5 }, Pos { x: 11.51, y: 10.5 }),
        (Pos { x: 13.51, y: 10.5 }, Pos { x: 13.49, y: 10.5 }),
        (Pos { x: 12.5, y: 9.49 }, Pos { x: 12.5, y: 9.51 }),
        (Pos { x: 12.5, y: 11.51 }, Pos { x: 12.5, y: 11.49 }),
        (Pos { x: 11.49, y: 9.49 }, Pos { x: 11.51, y: 9.51 }),
    ] {
        assert!(
            !grid.segment(from, to),
            "FullOccupy half-cell edge {from:?} -> {to:?}"
        );
    }
    assert!(grid.segment(Pos { x: 11.5, y: 9.5 }, Pos { x: 13.5, y: 9.5 }));
    assert!(grid.segment(Pos { x: 11.5, y: 9.5 }, Pos { x: 11.5, y: 11.5 }));
    view.position = Pos { x: 50.5, y: 50.5 };
    let tree = view.objects.pop().unwrap();
    view.objects.clear();
    assert!(
        brain
            .navigation_grid(&view, &content, &[])
            .full_occupy
            .contains(&(12, 10)),
        "out-of-view cover retains its observed clearance"
    );
    view.position = Pos { x: 10.5, y: 10.5 };
    view.objects.push(tree);
    let ordinary = brain.navigation_grid(&view, &content, &[]);
    assert!(
        !Arc::ptr_eq(&grid, &ordinary),
        "same-cell FullOccupy change invalidates navigation"
    );
    assert!(ordinary.segment(Pos { x: 11.49, y: 10.5 }, Pos { x: 11.99, y: 10.5 }));
    assert!(!ordinary.segment(Pos { x: 11.5, y: 10.5 }, Pos { x: 12.5, y: 10.5 }));
    view.objects.clear();
    let cleared = brain.navigation_grid(&view, &content, &[]);
    assert_eq!(cleared.full_occupy.len(), 0);
    assert!(cleared.segment(Pos { x: 11.5, y: 10.5 }, Pos { x: 12.5, y: 10.5 }));
}

#[test]
fn tight_known_passage_admits_short_safe_hold_instead_of_waiting_forever() {
    let (_, view) = super::super::quest_tests::fixture();
    let mut grid = Grid::terrain(&view);
    let corridor = [
        (10, 10),
        (11, 10),
        (11, 11),
        (12, 11),
        (13, 11),
        (13, 12),
        (14, 11),
        (14, 12),
    ];
    for x in 6..19 {
        for y in 6..18 {
            if !corridor.contains(&(x, y)) {
                grid.walkable.remove(&(x, y));
            }
        }
    }
    let start = Pos { x: 10.5, y: 10.5 };
    let goal = Pos { x: 14.5, y: 12. };
    assert!(grid.segment(start, goal));
    for index in 0..8 {
        let heading = index as f32 * std::f32::consts::FRAC_PI_4;
        let full = Pos {
            x: start.x + heading.cos() * 4.,
            y: start.y + heading.sin() * 4.,
        };
        assert!(!grid.segment(start, full));
    }
    let step = held_movement(&grid, start, goal, 4.).expect("short known key path fits the corner");
    assert!(grid.segment(start, step) && start.distance(step) > 0.1 && start.distance(step) < 4.);
    assert!(step.distance(goal) < start.distance(goal));
}

#[test]
fn mouse_aimed_spell_uses_actual_cursor_and_tome_does_not_move_it() {
    use crate::{
        content::Map,
        world::{Controller, World},
    };
    let content = Arc::new(crate::world::test_content());
    let map = Arc::new(Map::load(std::path::Path::new("data/tutorial.wmap"), &content).unwrap());
    let mut w = World::new(content.clone(), map).unwrap();
    for (n, class) in [crate::content::WIZARD, crate::content::PRIEST]
        .into_iter()
        .enumerate()
    {
        let mut ch = Character::fresh(content.get(class).unwrap()).unwrap();
        ch.id = n as i32 + 1;
        ch.account = ch.id;
        ch.mp = 1000;
        let character = ch.id;
        let id = w.enter(ch, None).unwrap();
        w.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
        let pos = w.players[&id].pos;
        let desired = Pos {
            x: pos.x + 4.,
            y: pos.y,
        };
        let shots = w.bullets.len();
        execute_inputs(
            &mut w,
            (id, character, character),
            None,
            None,
            Some(Action::Use {
                slot: 1,
                x: desired.x,
                y: desired.y,
            }),
            4,
        )
        .unwrap();
        let input = w.players[&id].inputs.as_ref().unwrap();
        if class == crate::content::WIZARD {
            assert!(!input.fire);
            let cursor = input.cursor.unwrap();
            assert!(cursor.distance(desired) > 3.);
            assert_eq!(w.bullets.len() - shots, 20);
            assert!(
                w.bullets[shots..]
                    .iter()
                    .all(|b| b.start.distance(cursor) < 1e-5)
            );
        } else {
            assert!(
                input.cursor.unwrap().distance(pos) < 1e-5 && !input.fire,
                "self-centered tome cannot drag pointer"
            );
        }
    }
}

#[test]
fn trap_cast_waits_for_walkable_cursor_without_releasing_movement() {
    use crate::{
        content::{Cell, Map},
        world::{Controller, World},
    };
    let content = Arc::new(crate::world::test_content());
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0,
        };
        16 * 16
    ];
    cells[10 * 16 + 12].ground = 255;
    let mut w = World::new(
        content.clone(),
        Arc::new(Map {
            elevation: None,
            width: 16,
            height: 16,
            cells,
            spawns: vec![(10.5, 10.5)],
        }),
    )
    .unwrap();
    let mut ch = Character::fresh(content.get(0x322).unwrap()).unwrap();
    ch.id = 1;
    ch.account = 1;
    let id = w.enter(ch, None).unwrap();
    w.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    let session = (id, 1, 1);
    let (blocked, desired) = (center((12, 10)), center((14, 10)));
    let movement = Some(center((10, 13)));
    let cast = || {
        Some(Action::Use {
            slot: 1,
            x: desired.x,
            y: desired.y,
        })
    };
    execute_inputs(&mut w, session, None, Some(blocked), None, 1).unwrap();
    w.step();
    assert!(!w.walkable(w.players[&id].inputs.as_ref().unwrap().cursor.unwrap()));
    assert!(w.walkable(desired));

    let mana = w.players[&id].character.mp;
    let start = w.players[&id].pos;
    execute_inputs(&mut w, session, movement, None, cast(), 1).unwrap();
    assert_eq!(w.players[&id].character.mp, mana);
    w.step();
    assert!(w.players[&id].pos.y > start.y);
    execute_inputs(&mut w, session, movement, None, cast(), 1).unwrap();
    assert!(
        w.players[&id].character.mp < mana,
        "legal cursor casts the trap"
    );

    let start = w.players[&id].pos;
    w.players.get_mut(&id).unwrap().character.mp = 0;
    execute_inputs(&mut w, session, movement, None, cast(), 1).unwrap();
    w.step();
    assert!(
        w.players[&id].pos.y > start.y,
        "cast refusal keeps movement"
    );
}

#[test]
fn inventory_action_waits_out_xp_save_without_dropping_movement() {
    use crate::{
        content::{Cell, Map},
        world::{Controller, Slot, World},
    };
    let content = Arc::new(crate::world::test_content());
    let cell = Cell {
        ground: 1,
        object: None,
        config: String::new(),
        terrain: 0,
        region: 0,
    };
    let mut w = World::new(
        content.clone(),
        Arc::new(Map {
            elevation: None,
            width: 16,
            height: 16,
            cells: vec![cell; 16 * 16],
            spawns: vec![(8.5, 4.5)],
        }),
    )
    .unwrap();
    let mut ch = Character::fresh(content.get(0x322).unwrap()).unwrap();
    ch.id = 1;
    ch.account = 1;
    let id = w.enter(ch, None).unwrap();
    w.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    w.players
        .get_mut(&id)
        .unwrap()
        .queue_experience(10, None, false)
        .unwrap();
    assert_eq!(w.pending_progress_where(|_, _| true).len(), 1);
    let kind = w.players[&id].character.items[0];
    let drop = Some(Action::Drop {
        slot: Slot {
            object: id,
            slot: 0,
            kind,
        },
    });
    let start = w.players[&id].pos;
    let goal = Some(Pos {
        x: start.x,
        y: start.y + 3.,
    });
    assert!(
        execute_inputs(&mut w, (id, 1, 1), goal, None, drop, 1)
            .unwrap()
            .is_none()
    );
    w.step();
    assert!(
        w.players[&id].pos.y > start.y,
        "movement survives the held item action"
    );
    assert_eq!(w.players[&id].character.items[0], kind);
}

#[tokio::test]
async fn virtual_inputs_execute_held_diagonal_and_actual_cursor_between_decisions() {
    let (dir, app) = server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, _brain) =
        tests::actor(&app, "virtual-inputs", "Trader", [-1; 8]).await;
    let view = app.world.player_view(id).await.unwrap();
    let session = (id, view.session.account, view.session.character);
    let start = view.position;
    let step_speed = (4. + 5.6 * view.character.stats[4] as f32 / 75.) * 0.05;
    let target = Pos {
        x: start.x + 7.,
        y: start.y + 3.,
    };
    server::inventory(&app, id, move |w| {
        execute_inputs(
            w,
            session,
            Some(Pos {
                x: start.x + 5.,
                y: start.y + 5.,
            }),
            Some(target),
            None,
            6,
        )
    })
    .await
    .unwrap()
    .unwrap();
    app.world
        .for_player(id)
        .call(move |w| {
            let mut distance = 0.;
            let mut expected_distance = 0.;
            let mut shots = 0;
            for _ in 0..12 {
                let before = w.players[&id].pos;
                let bullet = w.players[&id].next_bullet;
                let ground = w.map.cell(before.x, before.y).unwrap().ground;
                expected_distance += step_speed * w.content.grounds[&ground];
                w.step();
                let p = &w.players[&id];
                let dx = p.pos.x - before.x;
                let dy = p.pos.y - before.y;
                assert!((dx - dy).abs() < 1e-4, "normalized held diagonal");
                distance += before.distance(p.pos);
                let input = p.inputs.as_ref().unwrap();
                assert_eq!(input.keys, [1, 1]);
                if p.next_bullet != bullet {
                    shots += 1;
                    let shot = w
                        .bullets
                        .iter()
                        .find(|b| b.owner == id && b.id == bullet)
                        .unwrap();
                    let cursor = input.cursor.unwrap();
                    if shots == 1 {
                        assert!(
                            cursor.distance(target) > 1.,
                            "first shot must not snap to observed lead"
                        );
                    }
                    assert!(
                        (shot.angle - angle(p.pos, cursor)).abs() < 1e-5,
                        "weapon uses actual cursor, not latest target"
                    );
                }
            }
            assert!(
                (distance - expected_distance).abs() < 1e-3,
                "ordinary speed, not doubled diagonal: {distance}"
            );
            assert!((2..12).contains(&shots), "held ordinary cooldown: {shots}");
            Ok(())
        })
        .await
        .unwrap();
    let state = app.world.player_view(id).await.unwrap();
    let cursor = state.inputs.as_ref().unwrap().cursor.unwrap();
    let new_target = Pos {
        x: start.x - 4.,
        y: start.y - 6.,
    };
    server::inventory(&app, id, move |w| {
        execute_inputs(w, session, None, Some(new_target), None, 6)
    })
    .await
    .unwrap()
    .unwrap();
    let changed = app.world.player_view(id).await.unwrap();
    assert!(
        changed.inputs.unwrap().cursor.unwrap().distance(cursor) < 1e-6,
        "target change cannot snap actual cursor"
    );
    app.world
        .for_player(id)
        .call(move |w| {
            w.step();
            Ok(())
        })
        .await
        .unwrap();
    let changed = app.world.player_view(id).await.unwrap();
    let input = changed.inputs.unwrap();
    assert_eq!(input.keys, [0, 0]);
    assert!(input.cursor.unwrap().distance(cursor) <= 1.001);
    let mut last_tick = None;
    let packet = app
        .world
        .spectator_cursor(-2, id, session.1, session.2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((packet.id, packet.body.len()), (250, 21));
    assert!(crate::world::spectator::advance_cursor(&mut last_tick, &packet).unwrap());
    let duplicate = app
        .world
        .spectator_cursor(-2, id, session.1, session.2)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !crate::world::spectator::advance_cursor(&mut last_tick, &duplicate).unwrap(),
        "paused world poll must not refresh native cursor"
    );
    app.world
        .for_player(id)
        .call(move |w| {
            w.step();
            Ok(())
        })
        .await
        .unwrap();
    let advanced = app
        .world
        .spectator_cursor(-2, id, session.1, session.2)
        .await
        .unwrap()
        .unwrap();
    assert!(crate::world::spectator::advance_cursor(&mut last_tick, &advanced).unwrap());
    let mut r = Reader::new(&packet.body);
    assert_eq!(r.i32().unwrap(), id);
    assert_eq!(r.i32().unwrap(), session.2);
    assert_eq!(r.i32().unwrap() as u32, changed.tick as u32);
    assert_eq!(r.f32().unwrap(), input.cursor.unwrap().x);
    assert_eq!(r.f32().unwrap(), input.cursor.unwrap().y);
    assert_eq!(r.u8().unwrap(), 1);
    r.done().unwrap();
    for (world, player, account, character) in [
        (-3, id, session.1, session.2),
        (-2, id, session.1 + 1, session.2),
        (-2, id, session.1, session.2 + 1),
        (-2, i32::MAX, session.1, session.2),
    ] {
        assert!(
            app.world
                .spectator_cursor(world, player, account, character)
                .await
                .unwrap()
                .is_none()
        );
    }
    let plan = app
        .world
        .for_player(id)
        .call(move |w| {
            assert!(
                execute_inputs(w, (id, session.1, session.2 + 1), None, None, None, 6).is_err()
            );
            assert!(
                execute_inputs(w, session, None, Some(Pos { x: f32::NAN, y: 1. }), None, 6)
                    .is_err()
            );
            let plan = w.drop_item(
                id,
                crate::world::Slot {
                    object: id,
                    slot: 0,
                    kind: w.players[&id].character.items[0],
                },
            )?;
            w.step();
            let p = &w.players[&id];
            let state = p.inputs.as_ref().unwrap();
            assert!(!state.fire && state.cursor.is_some() && state.keys == [0, 0]);
            Ok(plan)
        })
        .await
        .unwrap();
    assert!(
        server::inventory(&app, id, move |_| Ok(Some(plan)))
            .await
            .unwrap()
            .unwrap()
    );
    app.world
        .for_player(id)
        .call(move |w| {
            w.step();
            assert!(
                !w.players[&id].inputs.as_ref().unwrap().fire,
                "busy completion cannot revive held work"
            );
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        app.world
            .spectator_cursor(-2, id, session.1, session.2)
            .await
            .unwrap()
            .is_some()
    );
    stop_inputs(&app, id).await.unwrap();
    let stopped = app.world.player_view(id).await.unwrap().inputs.unwrap();
    assert!(stopped.cursor.is_some() && !stopped.fire && stopped.keys == [0, 0]);
    lifecycle::finalize(&app, id, CloseReason::Controller)
        .unwrap()
        .wait()
        .await
        .unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn travel_beside_a_tree_row_off_center_keeps_moving() {
    // Live: bots a fraction of a tile into the half beside trees flipped between a straight route and re-centering.
    use crate::{
        content::{Cell, Map},
        world::{Controller, World},
    };
    let (content, mut view) = super::super::quest_tests::fixture();
    view.objects.clear();
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0,
        };
        128 * 128
    ];
    let template = super::super::quest_tests::fixture().1.objects.remove(0);
    for x in 3..15 {
        cells[11 * 128 + x].object = Some(0x120);
        let mut tree = super::super::quest_tests::fixture().1.objects.remove(0);
        tree.id = 100 + x as i32;
        tree.kind = 0x120;
        tree.position = Pos {
            x: x as f32 + 0.5,
            y: 11.5,
        };
        tree.blocks = true;
        view.objects.push(tree);
    }
    drop(template);
    let start = Pos { x: 15.42, y: 10.58 };
    let goal = Pos { x: 1.5, y: 10.9 };
    view.position = start;
    let mut brain = Brain::new(ARCHETYPES[1], &view);
    let grid = brain.navigation_grid(&view, &content, &[]);
    let mut world = World::new(
        Arc::new(content.clone()),
        Arc::new(Map {
            elevation: None,
            width: 128,
            height: 128,
            cells,
            spawns: vec![(start.x, start.y)],
        }),
    )
    .unwrap();
    let mut character = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
    character.id = 1;
    character.account = 1;
    character.base[4] = 25;
    let id = world.enter(character, None).unwrap();
    world.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    world.players.get_mut(&id).unwrap().pos = start;
    let mut positions = Vec::new();
    for _ in 0..120 {
        let position = world.players[&id].pos;
        positions.push((position.x, position.y));
        if position.distance(goal) < 1. {
            break;
        }
        let Some(waypoint) = grid.towards(position, goal) else {
            panic!("no route from {position:?} after {positions:?}");
        };
        let movement = held_movement(&grid, position, waypoint, combat::speed(&view) * 0.3);
        execute_inputs(&mut world, (id, 1, 1), movement, None, None, 6).unwrap();
        for _ in 0..6 {
            world.step();
        }
    }
    assert!(
        world.players[&id].pos.distance(goal) < 1.,
        "stuck beside the trees: {:?}",
        &positions[positions.len().saturating_sub(12)..]
    );
}

#[test]
fn travel_through_a_one_tile_tree_corridor_off_center_keeps_moving() {
    // Live: off the center line of a one-tile corridor, bots flipped between two tile centers and never got in line.
    use crate::{
        content::{Cell, Map},
        world::{Controller, World},
    };
    let (content, mut view) = super::super::quest_tests::fixture();
    view.objects.clear();
    let mut cells = vec![
        Cell {
            ground: 1,
            object: None,
            config: String::new(),
            terrain: 0,
            region: 0,
        };
        128 * 128
    ];
    let template = super::super::quest_tests::fixture().1.objects.remove(0);
    for (x, y) in (3..15).flat_map(|x| [(x, 9), (x, 11)]) {
        cells[y * 128 + x].object = Some(0x120);
        let mut tree = super::super::quest_tests::fixture().1.objects.remove(0);
        tree.id = 100 + (y * 20 + x) as i32;
        tree.kind = 0x120;
        tree.position = Pos {
            x: x as f32 + 0.5,
            y: 11.5,
        };
        tree.blocks = true;
        view.objects.push(tree);
    }
    drop(template);
    let start = Pos { x: 15.64, y: 10.6 };
    let goal = Pos { x: 1.5, y: 10.5 };
    view.position = start;
    let mut brain = Brain::new(ARCHETYPES[1], &view);
    let grid = brain.navigation_grid(&view, &content, &[]);
    let mut world = World::new(
        Arc::new(content.clone()),
        Arc::new(Map {
            elevation: None,
            width: 128,
            height: 128,
            cells,
            spawns: vec![(start.x, start.y)],
        }),
    )
    .unwrap();
    let mut character = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
    character.id = 1;
    character.account = 1;
    character.base[4] = 25;
    let id = world.enter(character, None).unwrap();
    world.players.get_mut(&id).unwrap().controller = Controller::Autonomous;
    world.players.get_mut(&id).unwrap().pos = start;
    let mut positions = Vec::new();
    for _ in 0..120 {
        let position = world.players[&id].pos;
        positions.push((position.x, position.y));
        if position.distance(goal) < 1. {
            break;
        }
        let Some(waypoint) = grid.towards(position, goal) else {
            panic!("no route from {position:?} after {positions:?}");
        };
        let movement = held_movement(&grid, position, waypoint, combat::speed(&view) * 0.3);
        execute_inputs(&mut world, (id, 1, 1), movement, None, None, 6).unwrap();
        for _ in 0..6 {
            world.step();
        }
    }
    assert!(
        world.players[&id].pos.distance(goal) < 1.,
        "stuck in the corridor: {:?}",
        &positions[positions.len().saturating_sub(12)..]
    );
}
