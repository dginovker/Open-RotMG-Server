use super::*;
use rand::SeedableRng;

#[test]
fn mad_lab_mini_bot_loot_publishes_on_monster_cage() -> Result<()> {
    const MINI_BOT: u16 = 0x1e25;
    const MAGIC_POTION: i32 = 0xa23;
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    w.set_test_template("mad-lab");
    let mut ch = Character::fresh(w.content.get(crate::content::WIZARD)?)?;
    ch.id = 1;
    ch.account = 1;
    ch.name = "Lab Tester".into();
    let player = w.enter(ch, None)?;
    let approach = Pos { x: 64.9, y: 64.5 };
    let cage = Pos { x: 65.5, y: 64.5 };
    let wall = Pos { x: 64.5, y: 65.5 };
    w.players.get_mut(&player).unwrap().pos = approach;
    spawn(&mut w, crate::dungeon::lab::CAGE, cage.x, cage.y);
    spawn(&mut w, 0x188c, wall.x, wall.y);
    let bot = spawn(&mut w, MINI_BOT, approach.x, approach.y);
    let scope = Scope {
        identity: w.xml_identity(bot)?,
        issuer: bot,
        order: None,
        listener: None,
        generation: 0,
    };
    assert!(!w.content.get(MINI_BOT)?.flying);
    assert!(!w.xml_npc_walkable(scope, wall)?);
    assert!(w.xml_npc_walkable(scope, cage)?);
    assert!(!w.walkable(cage) && w.walkable(approach));
    w.position_entity(bot, cage)?;

    w.rng = rand::rngs::StdRng::seed_from_u64(19);
    let hp = w.entities[&bot].hp;
    assert_eq!(w.damage_enemy(player, bot, hp, true, &[], None)?, hp);
    assert!(w.bag_expiry.is_empty());
    drain_events(&mut w)?;
    let bag = *w
        .bag_expiry
        .keys()
        .next()
        .context("Magic Potion bag not published")?;
    let loot = &w.entities[&bag];
    assert_eq!((loot.pos.x.floor(), loot.pos.y.floor()), (65., 64.));
    assert_eq!(loot.items[0], MAGIC_POTION);
    w.swap(
        player,
        Slot {
            object: bag,
            slot: 0,
            kind: MAGIC_POTION,
        },
        Slot {
            object: player,
            slot: 11,
            kind: -1,
        },
    )?;
    assert!(w.entities[&bag].reserved);
    let second = w.loot_bag(cage, Some(1), vec![MAGIC_POTION])?;
    assert_ne!(bag, second);
    assert_eq!(w.entities[&second].pos.distance(cage), 0.);
    Ok(())
}

#[test]
fn loot_bag_rejects_invalid_entity_destinations() {
    let mut w = flat_nonrealm(Arc::new(crate::world::test_content()));
    for (x, error) in [
        (-0.1, "entity destination outside map"),
        (128., "entity destination outside map"),
        (f32::NAN, "non-finite entity destination"),
        (f32::INFINITY, "non-finite entity destination"),
    ] {
        let actual = w
            .loot_bag(Pos { x, y: 64.5 }, Some(1), vec![0xa23])
            .unwrap_err();
        assert!(actual.to_string().contains(error), "{actual:#}");
    }
    assert!(w.bag_expiry.is_empty() && w.entities.is_empty());
}

#[test]
fn limon_glowing_realm_portal_outlives_native_portal_lifetime() {
    let content = Arc::new(crate::world::test_content());
    let mut d = Directory::fixture(content.clone(), 2, 1, Some(1), 1).unwrap();
    d.prepared_seed = Some(12351 ^ d.next_world as u64);
    let world = d
        .instance(
            "sprite-world",
            None,
            Some(d.dungeon_return_from(-3).unwrap()),
        )
        .unwrap();
    let w = d.worlds.get_mut(&world).unwrap();
    assert_eq!(
        w.xml_world_template().unwrap().clear.as_ref().unwrap().boss,
        0xd06
    );
    let limon = w.entities.values().find(|e| e.kind == 0xd06).unwrap().id;
    let corpse = w.entities[&limon].pos;
    let mut ch = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
    (ch.account, ch.id) = (world, world);
    let player = w.enter(ch, None).unwrap();
    w.players.get_mut(&player).unwrap().pos = corpse;
    w.defeat_entity(limon).unwrap();
    super::drain_events(w).unwrap();
    let portal = w.entities.values().find(|e| e.kind == 0x70e).unwrap().id;
    w.now += 10 * 60_000;
    w.xml_step().unwrap();
    assert!(w.entities.contains_key(&portal));
    assert_eq!(w.xml_portal_expiry(portal), None);
    for _ in 0..2 * DUNGEON_PORTAL_TICKS {
        d.coordinator_step();
    }
    let w = &d.worlds[&world];
    assert!(w.entities.contains_key(&portal));
    d.worlds
        .get_mut(&world)
        .unwrap()
        .players
        .get_mut(&player)
        .unwrap()
        .pos = d.worlds[&world].entities[&portal].pos;
    assert_eq!(d.destination(player, Some(portal)).unwrap().2, -3);
}

#[test]
fn realm_clear_exits_stay_visible_and_usable_until_instance_retirement() {
    use crate::content::game::ClearRoute;

    let content = Arc::new(crate::world::test_content());
    let mut d = Directory::fixture(content.clone(), 2, 1, Some(1), 1).unwrap();
    for spec in &content.game.as_ref().unwrap().worlds {
        let Some(clear) = &spec.clear else { continue };
        let ClearRoute::RealmExit(kind) = clear.route else {
            continue;
        };
        let template = &spec.id;
        let seed = if template == "mad-lab" {
            12756984986915669354 // Issue #1570's generated layout
        } else {
            12351
        };
        d.prepared_seed = Some(seed ^ d.next_world as u64);
        let world = d
            .instance(template, None, Some(d.dungeon_return_from(-3).unwrap()))
            .unwrap();
        let w = d.worlds.get_mut(&world).unwrap();
        let boss = w.entities.values().find(|e| e.kind == clear.boss).unwrap();
        let (boss, corpse, hp) = (boss.id, boss.pos, boss.hp);
        let (packets, mut inbox) = mpsc::channel(256);
        let (lost, _observed) = tokio::sync::watch::channel(None);
        let mut ch = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
        ch.account = world;
        ch.id = world;
        ch.name = "Clear Tester".into();
        let player = w.enter(ch, Some(Output { packets, lost })).unwrap();
        let entrance = w.players[&player].pos;
        if template == "mad-lab" {
            assert_eq!((entrance.x, entrance.y), (164.5, 253.5));
            assert!(
                w.entities
                    .values()
                    .any(|e| e.kind == crate::dungeon::lab::EMERGENCY)
            );
        }
        w.players.get_mut(&player).unwrap().pos = corpse;
        w.updates(player, false).unwrap();
        while inbox.try_recv().is_ok() {}

        if template == "mad-lab" {
            assert_eq!(
                w.damage_enemy(player, boss, hp, true, &[], None).unwrap(),
                hp
            );
        } else {
            // The other encounters' combat gates are independent of clear publication.
            w.defeat_entity(boss).unwrap();
        }
        assert!(!w.cleared && !w.entities.values().any(|e| e.kind == kind));
        super::drain_events(w).unwrap();
        assert!(w.cleared && !w.entities.contains_key(&boss), "{template}");
        let exits: Vec<_> = w.entities.values().filter(|e| e.kind == kind).collect();
        assert_eq!(exits.len(), 1, "{template}");
        let exit = exits[0];
        let (id, pos) = (exit.id, exit.pos);
        assert_eq!((kind, exit.name.as_str()), (0x704, "Realm Portal"));
        assert!(
            exit.published && w.walkable(pos) && corpse.distance(pos) <= 2.001,
            "{template}"
        );
        let mut object = Writer::new();
        object.i16(kind as i16).i32(id).f32(pos.x).f32(pos.y);
        let assert_update = |inbox: &mut mpsc::Receiver<Packet>| {
            assert!(
                std::iter::from_fn(|| inbox.try_recv().ok()).any(|p| p.id == wire::UPDATE
                    && p.body
                        .windows(object.0.len())
                        .any(|bytes| bytes == object.0)),
                "{template}: {id} missing from UPDATE"
            );
        };
        w.updates(player, false).unwrap();
        assert_update(&mut inbox);
        w.players.get_mut(&player).unwrap().pos = pos;
        assert_eq!(d.destination(player, Some(id)).unwrap().2, -3);

        let w = d.worlds.get_mut(&world).unwrap();
        w.players.get_mut(&player).unwrap().pos = entrance;
        w.updates(player, false).unwrap();
        assert!(!w.players[&player].known.contains(&id), "{template}");
        w.now += 5 * 60_000;
        w.xml_step().unwrap();
        assert!(
            w.entities.contains_key(&id),
            "{template}: exit at {},{} expired before return (boss at {},{})",
            pos.x,
            pos.y,
            corpse.x,
            corpse.y
        );
        assert_eq!(w.xml_portal_expiry(id), None, "{template}");
        w.players.get_mut(&player).unwrap().pos = pos;
        w.updates(player, false).unwrap();
        assert_update(&mut inbox);
        assert_eq!(d.destination(player, Some(id)).unwrap().2, -3);
    }
}

#[test]
fn clear_portal_publishes_immediately_when_party_bags_fill_its_ring() -> Result<()> {
    let w = &mut flat_nonrealm(Arc::new(crate::world::test_content()));
    w.xml.template = Some("snake-pit".into());
    let boss = spawn(w, 0x917, 64.5, 64.5);
    let mut ch = Character::fresh(w.content.get(crate::content::WIZARD)?)?;
    ch.id = 1;
    ch.account = 1;
    ch.name = "Bag Tester".into();
    let p = w.enter(ch, None)?;
    let pos = w.entities[&boss].pos;
    w.players.get_mut(&p).unwrap().pos = pos;
    for now in (0..=3500).step_by(50) {
        w.now = now;
        w.xml_step()?;
    }
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::TAU / 8.;
        let bag = Pos {
            x: pos.x + 2. * angle.cos(),
            y: pos.y + 2. * angle.sin(),
        };
        w.loot_bag(bag, Some(1), vec![0xa23])?;
    }
    let hp = w.entities[&boss].hp;
    assert_eq!(w.damage_enemy(p, boss, hp, true, &[], None)?, hp);
    w.now += 50;
    w.xml_step()?;
    let event = w
        .pending_terminal_events()
        .pop()
        .context("terminal still pending")?;
    let portal = &event.terminal_payload()?.actions["publication"]["clear_portal"];
    assert!(!portal.is_null(), "{portal}");
    Ok(())
}

#[tokio::test]
async fn xml_hard_scripted_birth_preflight_replays_without_reroll() {
    use crate::store::Store;
    let content = Arc::new(crate::world::test_content());
    let path = std::env::temp_dir().join(format!("hard-preflight-{}.db", rand::random::<u64>()));
    let store = Store::open(&path, &content).unwrap();
    let account = store.list("hard-preflight".into()).await.unwrap();
    let ch = store
        .create(account.id, content.get(crate::content::WIZARD).unwrap())
        .await
        .unwrap();
    let w = &mut flat_nonrealm(content.clone());
    w.xml.template = Some("snake-pit".into());
    let boss = spawn(w, 0x917, 64.5, 64.5);
    let p = w.enter(ch.clone(), None).unwrap();
    let pos = w.entities[&boss].pos;
    w.players.get_mut(&p).unwrap().pos = pos;
    for now in (0..=3500).step_by(50) {
        w.now = now;
        w.xml_step().unwrap();
    }
    w.xml.fail_next_terminal_birth_plan = true;
    let mut rng = rand::rngs::StdRng::seed_from_u64(52);
    let seed = rng.r#gen::<u64>();
    w.rng = rand::rngs::StdRng::seed_from_u64(52);
    let hp = w.entities[&boss].hp;
    assert_eq!(w.damage_enemy(p, boss, hp, true, &[], None).unwrap(), hp);
    let ledger = w.xml.facts[&boss].ledger.clone();
    assert_eq!(w.xml.facts[&boss].seed, seed);
    assert_eq!(ledger[0].effective_damage, hp as u64);
    let defeated_at = w.now;
    for delta in [
        50,
        50 + terminal::PREFLIGHT_RETRY_MS,
        100 + terminal::PREFLIGHT_RETRY_MS,
    ] {
        assert!(w.pending_terminal_events().is_empty());
        assert!(w.entities[&boss].reserved);
        assert_eq!(w.players[&p].terminal_captures, 1);
        // Neither unrelated draws nor a later position can change the original captured defeat.
        let _ = w.rng.r#gen::<u64>();
        w.players.get_mut(&p).unwrap().pos = Pos { x: 1., y: 1. };
        w.xml.fail_next_terminal_birth_plan = true;
        w.now = defeated_at + delta;
        w.xml_step().unwrap();
    }
    let event = w.pending_terminal_events().pop().unwrap();
    let payload = event.terminal_payload().unwrap();
    let publication = &payload.actions["publication"];
    let abandoned = &publication["abandoned_births"][0];
    assert_eq!(abandoned["disposition"], "physical_effect_abandoned");
    assert_eq!(abandoned["effect"], "scripted_birth_plan");
    assert!(
        abandoned["preflight"]
            .as_str()
            .unwrap()
            .contains("injected")
    );
    assert!(!publication["clear_portal"].is_null());
    assert_eq!(publication["now"], defeated_at);
    assert_eq!(publication["defeat_recipients"][0]["character"], ch.id);
    assert_eq!(payload.seed, seed);
    assert_eq!(
        serde_json::to_value(&payload.ledger).unwrap(),
        serde_json::to_value(&ledger).unwrap()
    );
    let expected = crate::loot::evaluator::evaluate(
        w.xml_game(),
        payload.defeat,
        &ledger,
        seed,
        crate::store::world_events::LIMITS,
    )
    .unwrap();
    assert!(!expected.allocations().is_empty());
    assert_eq!(
        serde_json::to_value(&payload.allocation).unwrap(),
        serde_json::to_value(expected).unwrap()
    );

    // Reject a real journal write and let both windows elapse with no receipt.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER reject_terminal BEFORE INSERT ON world_events BEGIN SELECT RAISE(ABORT, 'preflight test Store unavailable'); END;").unwrap();
    assert!(store.coordinate_terminal(event.clone()).await.is_err());
    assert!(store.world_event(event.id.clone()).await.unwrap().is_none());
    w.now += 2 * terminal::PREFLIGHT_RETRY_MS;
    w.xml_step().unwrap();
    assert_eq!(w.pending_terminal_events(), std::slice::from_ref(&event));
    assert!(w.entities[&boss].reserved && !w.cleared);
    assert_eq!(w.players[&p].terminal_captures, 1);
    assert_eq!(store.load(ch.account, ch.id).await.unwrap(), ch);
    db.execute_batch("DROP TRIGGER reject_terminal").unwrap();
    drop(db);
    let committed = store.coordinate_terminal(event.clone()).await.unwrap();
    assert_eq!(committed.status, 1);
    drop(store);

    let store = Store::open(&path, &content).unwrap();
    assert_eq!(
        store.coordinate_terminal(event.clone()).await.unwrap(),
        committed
    );
    let rows = store.unpicked_entitlements(event.clone()).await.unwrap();
    assert_eq!(rows.len(), payload.allocations().len());
    for (ordinal, (row, allocation)) in rows.iter().zip(payload.allocations()).enumerate() {
        assert_eq!(
            (row.ordinal, row.item, row.owner),
            (ordinal, allocation.item(), allocation.owner())
        );
    }
    w.finish_terminal_event(committed.clone()).unwrap();
    w.finish_terminal_event(committed).unwrap();
    assert!(!w.entities.contains_key(&boss) && w.cleared);
    assert_eq!(w.players[&p].terminal_captures, 0);
    assert_eq!(w.entities.values().filter(|e| e.kind == 0x704).count(), 1);
    let saved = store.load(ch.account, ch.id).await.unwrap();
    assert_eq!(saved.kills, ch.kills + 1);
    assert_eq!(saved.dungeons[0], ch.dungeons[0] + 1);
    assert!(saved.exp > ch.exp);
    assert_eq!(w.players[&p].character, saved);
    assert_eq!(
        store
            .publish_world_event(event.clone())
            .await
            .unwrap()
            .status,
        2
    );
    assert_eq!(store.coordinate_terminal(event).await.unwrap().status, 2);
    assert_eq!(store.load(ch.account, ch.id).await.unwrap(), saved);
}
