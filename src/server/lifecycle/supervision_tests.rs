use super::*;
use std::time::Duration;

fn fixture() -> (std::path::PathBuf, App) {
    let (dir, mut app) = super::super::account_actions::tests::fixture();
    let directory = crate::world::Directory::test_with_seed(
        std::path::Path::new("data"),
        app.content.clone(),
        16,
        12351,
    )
    .unwrap();
    app.world = crate::world::Handle::supervised(
        directory,
        crate::supervision::Supervisor::recovered(dir.join("incident.json"), &app.store).unwrap(),
    );
    app.world.clock.set_paused(true);
    (dir, app)
}

async fn avatar(app: &App, name: &str) -> (Owner, i32, crate::store::Character) {
    let account = app.store.list(name.into()).await.unwrap().id;
    let character = app
        .store
        .create(account, app.content.get(WIZARD).unwrap())
        .await
        .unwrap();
    let snapshot = character.clone();
    let owner = app.claim_session(account).unwrap();
    let binding = binding(app, account).unwrap();
    let player = app
        .world
        .call(move |world| {
            let player = world.enter(character, None)?;
            binding(player)?;
            Ok(player)
        })
        .await
        .unwrap();
    (owner, player, snapshot)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fatal_world_and_persistence_workers_stop_real_server_and_preserve_incident() {
    for component in ["world", "persistence"] {
        let (dir, app) = fixture();
        if component == "persistence" {
            let account = app.store.list("orphan-progress".into()).await.unwrap().id;
            let character = app
                .store
                .create(account, app.content.get(WIZARD).unwrap())
                .await
                .unwrap();
            app.world
                .call(move |world| {
                    let id = world.enter(character, None)?;
                    world.players.get_mut(&id).unwrap().character.lifetime.tiles += 1;
                    Ok(())
                })
                .await
                .unwrap();
        }
        let server_app = app.clone();
        let server = tokio::spawn(async move {
            super::super::serve(
                server_app,
                "127.0.0.1:0".parse().unwrap(),
                "data".into(),
                false,
                None,
            )
            .await
        });
        if component == "world" {
            assert!(
                app.world
                    .directory::<()>(|_| panic!("injected world worker panic"))
                    .await
                    .is_err()
            );
        }
        let error = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("critical {component} worker")),
            "{error:#}"
        );
        assert!(*app.shutdown.borrow());
        let incident = app.world.supervisor.latest().unwrap().unwrap();
        assert_eq!(incident.component, component);
        assert_eq!(
            incident.failure,
            if component == "world" {
                "panicked"
            } else {
                "failed"
            }
        );
        assert!(
            crate::supervision::Supervisor::recovered(dir.join("incident.json"), &app.store)
                .is_ok()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn realm_progress_starts_each_owned_save_before_waiting_for_other_accounts() {
    let (_, app) = fixture();
    let mut avatars = Vec::new();
    for name in ["save-first", "save-second", "save-third"] {
        avatars.push(avatar(&app, name).await);
    }
    let ids: Vec<_> = avatars.iter().map(|(_, id, _)| *id).collect();
    let expected = app
        .world
        .call(move |world| {
            let mut expected = std::collections::BTreeMap::new();
            for id in ids {
                let player = world.players.get_mut(&id).unwrap();
                player.character.lifetime.tiles += 1;
                expected.insert(id, player.character.lifetime.tiles);
            }
            Ok(expected)
        })
        .await
        .unwrap();
    let (entered, release) = app.store.lifecycle_test_pause_reply();
    let saving = tokio::spawn({
        let app = app.clone();
        async move { super::super::persistence_tick(&app).await }
    });
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .unwrap()
        .unwrap();
    let submitted = tokio::time::timeout(Duration::from_secs(1), async {
        while app.store.lifecycle_pending_jobs() < avatars.len() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), saving)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        submitted.is_ok(),
        "later accounts remain reserved without starting their saves while native input waits"
    );
    for (owner, id, before) in avatars {
        let saved = app.store.load(before.account, before.id).await.unwrap();
        assert_eq!(saved.lifetime.tiles, expected[&id]);
        assert_eq!(saved.items, before.items);
        assert!(saved.alive);
        assert!(!state(&app, before.account).unwrap().0);
        owner
            .close(&app, CloseReason::Transport)
            .unwrap()
            .unwrap()
            .wait()
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn mutually_accepted_trade_waits_for_progress_and_transfers_items_once() {
    let (_dir, app) = fixture();
    let (owner_a, a, first) = avatar(&app, "deferred-trade-a").await;
    let (owner_b, b, second) = avatar(&app, "deferred-trade-b").await;
    assert_eq!(first.items[4], 0xa22);
    assert_eq!(second.items[4..6], [0xa22, -1]);
    let (entered, release) = app.store.lifecycle_test_pause_reply();
    let saving = tokio::spawn({
        let app = app.clone();
        async move {
            player(&app, a, "trade_test_progress", move |app| async move {
                let (_, snapshot) = app
                    .world
                    .for_player(a)
                    .call(move |w| {
                        w.players
                            .get_mut(&a)
                            .unwrap()
                            .queue_experience(10, None, false)?;
                        w.pending_progress_where(|id, _| id == a)
                            .pop()
                            .context("wanted one in-flight progress save")
                    })
                    .await?;
                persist_progress_inner(&app, a, snapshot).await
            })
            .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .unwrap()
        .unwrap();

    let mine = std::array::from_fn(|i| i == 4);
    let theirs = [false; 12];
    app.world
        .for_player(a)
        .call(move |w| {
            assert!(w.players[&a].save_in_flight());
            w.request_trade(a, w.players[&b].character.name.clone())?;
            w.request_trade(b, w.players[&a].character.name.clone())?;
            w.change_trade(a, mine)?;
            Ok(())
        })
        .await
        .unwrap();
    app.world.clock.set_paused(false);
    tokio::time::sleep(Duration::from_millis(3050)).await;
    app.world.clock.set_paused(true);
    app.world
        .for_player(b)
        .call(move |w| {
            assert!(w.accept_trade(a, mine, theirs)?.is_none());
            for _ in 0..2 {
                assert!(w.accept_trade(b, theirs, mine)?.is_none());
            }
            assert!(w.ready_queued_trades().next().is_none());
            assert!(w.players[&a].save_in_flight());
            assert!(!w.players[&b].save_in_flight());
            assert_eq!(w.players[&a].character.items[4], 0xa22);
            assert_eq!(w.players[&b].character.items[5], -1);
            Ok(())
        })
        .await
        .unwrap();

    release.send(()).unwrap();
    saving.await.unwrap().unwrap();
    assert!(persistence_tick(&app).await.unwrap());
    assert!(!persistence_tick(&app).await.unwrap());
    let mut expected = [first, second];
    expected[0].items[4] = -1;
    expected[0].exp = 10;
    expected[1].items[5] = 0xa22;
    for ((owner, player), before) in [(owner_a, a), (owner_b, b)].into_iter().zip(expected) {
        let saved = app.store.load(before.account, before.id).await.unwrap();
        assert_eq!(saved.items, before.items);
        assert_eq!(saved.exp, before.exp);
        assert_eq!(saved.revision, before.revision + 1);
        app.world
            .for_player(player)
            .call(move |w| {
                assert!(!w.has_active_trade(player));
                assert_eq!(w.players[&player].character.items, saved.items);
                assert_eq!(w.players[&player].character.revision, saved.revision);
                Ok(())
            })
            .await
            .unwrap();
        owner
            .close(&app, CloseReason::Transport)
            .unwrap()
            .unwrap()
            .wait()
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn native_inventory_queue_commits_swap_then_potion_use_then_drop_once() {
    let (_dir, mut app) = fixture();
    let (owner, id, mut saved) = avatar(&app, "deferred-native-inventory").await;
    let ring = 0xa2b;
    saved.items[5] = 0xa23;
    saved.items[7] = ring;
    assert_eq!(saved.items[4], 0xa22);
    saved.revision = app
        .store
        .exchange(
            vec![InventoryWrite {
                id: saved.id,
                account: saved.account,
                revision: saved.revision,
                items: saved.items.clone(),
            }],
            vec![],
        )
        .await
        .unwrap()[0];
    let prepared = saved.clone();
    let (tx, mut rx) = mpsc::channel(64);
    let (lost, _) = tokio::sync::watch::channel(None);
    let output = crate::world::Output {
        packets: tx.clone(),
        lost: lost.clone(),
    };
    let (first, pos) = app
        .world
        .for_player(id)
        .call(move |w| {
            let p = w.players.get_mut(&id).unwrap();
            p.character = prepared;
            p.character.hp = 1;
            p.character.mp = 1;
            p.tx = Some(output);
            let pos = p.pos;
            let first = w
                .native_use_item(
                    id,
                    1,
                    Slot {
                        object: id,
                        slot: 4,
                        kind: 0xa22,
                    },
                    pos,
                )?
                .context("immediate potion plan")?;
            Ok((first, pos))
        })
        .await
        .unwrap();

    let mut session = Session {
        account: Some(owner),
        player: Some(id),
        ..Session::default()
    };
    let mut swap = Writer::new();
    swap.i32(2)
        .f32(pos.x)
        .f32(pos.y)
        .i32(id)
        .u8(5)
        .i16(0xa23)
        .i32(id)
        .u8(6)
        .i16(-1);
    handle(
        &mut app,
        vec![(
            Packet {
                id: 65,
                body: swap.0,
            },
            std::time::Instant::now(),
        )],
        &mut session,
        &tx,
        &lost,
    )
    .await
    .unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(
        app.store.load(saved.account, saved.id).await.unwrap().items,
        saved.items
    );

    player(&app, id, "held_inventory", move |a| async move {
        persist(&a, first).await
    })
    .await
    .unwrap();
    let applied = app.store.load(saved.account, saved.id).await.unwrap();
    assert_eq!(applied.items[4..8], [-1, 0xa23, -1, ring]);
    assert_eq!(applied.revision, saved.revision + 1);
    let mut potion = Writer::new();
    potion.i32(3).i32(id).u8(6).i16(0xa23).f32(pos.x).f32(pos.y);
    let mut drop = Writer::new();
    drop.i32(id).u8(7).i16(ring as i16);
    for (packet, body) in [(30, potion.0), (35, drop.0)] {
        handle(
            &mut app,
            vec![(Packet { id: packet, body }, std::time::Instant::now())],
            &mut session,
            &tx,
            &lost,
        )
        .await
        .unwrap();
    }
    assert_eq!(
        app.store.load(saved.account, saved.id).await.unwrap(),
        applied
    );
    for (offset, expected) in [[-1, 0xa23, ring], [-1, -1, ring], [-1, -1, -1]]
        .into_iter()
        .enumerate()
    {
        assert!(persistence_tick(&app).await.unwrap());
        let applied = app.store.load(saved.account, saved.id).await.unwrap();
        assert_eq!(applied.items[5..8], expected);
        assert_eq!(applied.revision, saved.revision + 2 + offset as i32);
    }
    assert!(!persistence_tick(&app).await.unwrap());
    app.world
        .for_player(id)
        .call(move |w| {
            let dropped = w
                .entities
                .values()
                .filter(|bag| bag.items.first() == Some(&ring))
                .collect::<Vec<_>>();
            assert_eq!(dropped.len(), 1);
            assert!(!dropped[0].reserved);
            assert!(w.players[&id].character.mp > 1);
            Ok(())
        })
        .await
        .unwrap();
    let results: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|packet| packet.id == 4)
        .map(|packet| packet.body)
        .collect();
    assert_eq!(results, [0i32.to_be_bytes(); 4]);
    session
        .account
        .take()
        .unwrap()
        .close(&app, CloseReason::Transport)
        .unwrap()
        .unwrap()
        .wait()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_shutdown_drain_records_incident_and_restart_admits_the_account() {
    let (dir, app) = fixture();
    let (_owner, player, mut character) = avatar(&app, "held-shutdown").await;
    let account = character.account;
    let operation = reserve_player(&app, account, player, "held_shutdown_save")
        .unwrap()
        .unwrap();
    character.lifetime.tiles += 1;
    let (committed, release_sql) = app.store.lifecycle_test_pause_reply();
    let completion = tokio::spawn(complete(operation, move |app| async move {
        stage(Stage::Store);
        app.store.progress(character).await?;
        stage(Stage::Publication);
        Ok(())
    }));
    tokio::time::timeout(Duration::from_secs(5), committed)
        .await
        .unwrap()
        .unwrap();
    drain::prepare(&app);
    app.shutdown.send_replace(true);
    let error = tokio::time::timeout(Duration::from_secs(20), drain::terminate(&app))
        .await
        .unwrap()
        .unwrap_err();
    let original = error.to_string();
    assert!(original.contains("shutdown drain failed"), "{original}");
    assert!(original.contains("drain deadline exceeded"), "{original}");
    assert!(!completion.is_finished());
    assert!(state(&app, account).unwrap().0);
    let error = super::super::failed_shutdown(&app, error)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), original);
    let incident = app.world.supervisor.latest().unwrap().unwrap();
    assert_eq!(incident.component, "shutdown");
    assert_eq!(incident.failure, "failed");
    release_sql.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let store = crate::store::Store::open(&dir.join("game.db"), &app.content).unwrap();
    let restarted =
        crate::supervision::Supervisor::recovered(dir.join("incident.json"), &store).unwrap();
    assert!(restarted.ensure_running().is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_publication_still_saves_releases_and_drains() {
    // Live Nov 3: 15 bot re-entries failed at publication; their claims refused every deploy drain until restart.
    let (dir, app) = fixture();
    let (owner, player, character) = avatar(&app, "failed-publication").await;
    let account = character.account;
    let operation = reserve_player(&app, account, player, "autonomous_reentry")
        .unwrap()
        .unwrap();
    let error = complete(operation, |_| async {
        stage(Stage::Publication);
        Err::<(), _>(anyhow::anyhow!("invalid market memory bounds"))
    })
    .await
    .unwrap_err();
    assert!(error.to_string().contains("invalid market memory bounds"));
    let finalized = owner.close(&app, CloseReason::Controller).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(10), finalized.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(state(&app, account).is_none(), "the account is released");
    assert!(
        !app.world
            .call(move |w| Ok(w.players.contains_key(&player)))
            .await
            .unwrap(),
        "the failed avatar keeps a player slot"
    );
    drain::prepare(&app);
    app.shutdown.send_replace(true);
    tokio::time::timeout(Duration::from_secs(20), drain::terminate(&app))
        .await
        .unwrap()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
