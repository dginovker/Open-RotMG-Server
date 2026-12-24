use super::*;

#[test]
fn lair_generated_rooms_keep_coherent_families_and_reachable_enemies() {
    let content = Arc::new(crate::world::test_content());
    let mut bat_kinds = BTreeSet::new();
    for seed in [0, 1, 2, 3, 858, 12351, 54321, u64::MAX] {
        let map = crate::dungeon::generate_selected(&content, "undead-lair", seed).unwrap();
        let mut families = BTreeMap::<u8, BTreeSet<u8>>::new();
        let mut bats_by_room = BTreeMap::<u8, usize>::new();
        for cell in &map.cells {
            let family = match cell.object {
                Some(0xd91..=0xd95) => 0,
                Some(0xd96..=0xd98) => 1,
                Some(0xd99..=0xd9a) => 2,
                Some(0xd9b | 0xd9e) => 3,
                Some(0xda4) => 4,
                Some(0xda5 | 0xda6) => 5,
                Some(kind @ (0xda0 | 0xda1)) => {
                    *bats_by_room.entry(cell.region).or_default() += 1;
                    bat_kinds.insert(kind);
                    6
                }
                _ => continue,
            };
            families.entry(cell.region).or_default().insert(family);
        }
        assert!(families.len() >= 30);
        assert!(families.values().all(|kinds| kinds.len() == 1));
        assert!(bats_by_room.values().all(|count| (8..=10).contains(count)));
        let (x, y) = map.spawns[0];
        let start = y as i32 * map.width + x as i32;
        let world = World::new(content.clone(), Arc::new(map)).unwrap();
        let mut visited = BTreeSet::from([start]);
        let mut queue = vec![start];
        let point = |i| Pos {
            x: (i % world.map.width) as f32 + 0.5,
            y: (i / world.map.width) as f32 + 0.5,
        };
        let mut i = 0;
        while i < queue.len() {
            for next in [
                queue[i] - 1,
                queue[i] + 1,
                queue[i] - world.map.width,
                queue[i] + world.map.width,
            ] {
                if world.walkable(point(next)) && visited.insert(next) {
                    queue.push(next);
                }
            }
            i += 1;
        }
        assert!(
            world
                .actors()
                .filter(|e| world.content.objects[&e.kind].enemy)
                .all(|e| visited.contains(&(e.pos.y as i32 * world.map.width + e.pos.x as i32))),
            "unreachable enemy in lair seed {seed}"
        );
    }
    assert_eq!(bat_kinds, BTreeSet::from([0xda0, 0xda1]));
}

#[test]
fn lair_septavius_spiral_spawns_owned_class_ghosts() {
    let content = Arc::new(crate::world::test_content());
    let map = crate::dungeon::generate_selected(&content, "undead-lair", 12351).unwrap();
    let mut world = World::in_domain(content, Arc::new(map), WorldDomain::NonRealm).unwrap();
    world.set_test_template("undead-lair");
    let boss = world.actors().find(|actor| actor.kind == 0xd90).unwrap();
    let boss_pos = boss.pos;
    let boss = boss.id;
    assert!(
        !world
            .actors()
            .any(|actor| (0xdaa..=0xdb2).contains(&actor.kind))
    );

    let player = movement_tests::test_player(&mut world);
    world.players.get_mut(&player).unwrap().pos = Pos {
        x: boss_pos.x - 6.,
        y: boss_pos.y,
    };
    for now in [0, 50, 100] {
        world.now = now;
        world.xml_step().unwrap();
    }
    let mut counts = BTreeMap::new();
    for ghost in world.child_entities(boss) {
        *counts.entry(ghost.kind).or_insert(0) += 1;
    }
    assert_eq!(
        counts,
        BTreeMap::from([
            (0xdaa, 1),
            (0xdab, 4),
            (0xdac, 1),
            (0xdad, 4),
            (0xdae, 1),
            (0xdaf, 4)
        ])
    );

    let archer = world
        .child_entities(boss)
        .find(|ghost| ghost.kind == 0xdaa)
        .unwrap()
        .id;
    world.remove_entity(archer);
    world.now += 50;
    world.xml_step().unwrap();
    assert_eq!(
        world.child_entities(boss).count(),
        14,
        "spiral escorts do not refill within the phase"
    );
}

#[test]
fn serialized_development_map_preserves_schema_and_private_visibility() {
    let content = Arc::new(crate::world::test_content());
    let map = Map {
        elevation: None,
        width: 8,
        height: 8,
        cells: vec![
            crate::content::Cell {
                ground: 0x18,
                object: None,
                config: String::new(),
                terrain: 0,
                region: 0
            };
            64
        ],
        spawns: vec![(4.5, 4.5)],
    };
    let mut world = World::new(content, Arc::new(map)).unwrap();
    let mut character = Character::fresh(world.content.get(0x30e).unwrap()).unwrap();
    character.account = 101;
    character.id = 1001;
    let player = world.enter(character, None).unwrap();
    let public = world
        .loot_bag(Pos { x: 2.5, y: 2.5 }, None, vec![0xa1f])
        .unwrap();
    let own = world
        .loot_bag(Pos { x: 3.5, y: 2.5 }, Some(101), vec![0xa1f])
        .unwrap();
    let other = world
        .loot_bag(Pos { x: 4.5, y: 2.5 }, Some(202), vec![0xa1f])
        .unwrap();
    for (observer, account) in [(None, -1), (Some(player), 101)] {
        let actual: serde_json::Value =
            serde_json::from_slice(&world.inspect_map(observer).unwrap()).unwrap();
        let entities: Vec<_> = world
            .entities
            .values()
            .filter(|e| e.accessible(account))
            .collect();
        assert_eq!(
            actual,
            serde_json::json!({"width":8,"height":8,"blocked":[],"entities":entities})
        );
        let ids: Vec<_> = actual["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_i64().unwrap() as i32)
            .collect();
        assert!(ids.contains(&public));
        assert_eq!(ids.contains(&own), observer.is_some());
        assert!(!ids.contains(&other));
    }
    world.entities.get_mut(&public).unwrap().pos.x = 2.3;
    let actual: serde_json::Value =
        serde_json::from_slice(&world.inspect_map(None).unwrap()).unwrap();
    let serialized = actual["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == public)
        .unwrap();
    assert_eq!(
        serialized["pos"]["x"].as_f64().unwrap() as f32,
        world.entities[&public].pos.x
    );
    assert!(world.inspect_map(Some(i32::MAX)).is_err());
}
