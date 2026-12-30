use super::*;
use crate::loot::evaluator;

fn path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("journal-{name}-{}", rand::random::<u64>()));
    std::fs::create_dir(&dir).unwrap();
    dir.join("game.db")
}

async fn fixture(path: &Path) -> (Content, Store, Character) {
    let content = crate::world::test_content();
    let store = Store::open(path, &content).unwrap();
    let a = store.list("journal-fixture".into()).await.unwrap();
    let ch = store
        .create(a.id, content.get(WIZARD).unwrap())
        .await
        .unwrap();
    (content, store, ch)
}

fn write(ch: &Character) -> InventoryWrite {
    InventoryWrite {
        id: ch.id,
        account: ch.account,
        revision: ch.revision,
        items: ch.items.clone(),
    }
}

#[tokio::test]
async fn xml_rewards_journal_terminal_plan_seed_ledger_and_pickup_bind_exact_replay_across_restart()
{
    let path = path("terminal");
    let (content, store, ch) = fixture(&path).await;
    let game = content.game.as_ref().unwrap();
    let defeat = DefeatContext {
        world: 7,
        encounter: Some(99),
        actor: 1000,
        event: 1,
        kind: 0x917,
        utc_date: None,
    };
    let ledger = vec![Contribution {
        character: ch.id,
        world: 7,
        encounter: Some(99),
        effective_damage: 40000,
        alive: true,
        departing: false,
    }];
    let allocation = evaluator::evaluate(game, defeat, &ledger, 52, LIMITS).unwrap();
    assert!(!allocation.allocations().is_empty());
    let payload = TerminalPayload {
        defeat,
        ledger,
        seed: 52,
        allocation: Some(allocation),
        actions: serde_json::json!({}),
    };
    let event = Event::terminal(&game.fingerprint, payload.clone()).unwrap();
    store.prepare_world_event(event.clone()).await.unwrap();
    store.lifecycle_test_lose_reply();
    assert!(store.commit_terminal_event(event.clone()).await.is_err());
    let first = store.world_event(event.id.clone()).await.unwrap().unwrap();
    assert_eq!(first.status, 1);
    assert_eq!(
        store.commit_terminal_event(event.clone()).await.unwrap(),
        first
    );
    store.publish_world_event(event.clone()).await.unwrap();
    let item = payload.allocations()[0].item();
    let mut w = write(&ch);
    w.items[5] = i32::from(item);
    let operation = "a".repeat(32);
    store
        .pick_world_entitlement(event.clone(), 0, operation.clone(), w.clone(), 5)
        .await
        .unwrap();
    drop(store);
    let store = Store::open(&path, &content).unwrap();
    assert_eq!(
        store
            .pick_world_entitlement(event.clone(), 0, operation.clone(), w.clone(), 5)
            .await
            .unwrap(),
        ch.revision + 1
    );
    assert!(
        store
            .pick_world_entitlement(event.clone(), 0, "b".repeat(32), w.clone(), 5)
            .await
            .is_err()
    );
    let mut changed = w.clone();
    changed.revision += 1;
    assert!(
        store
            .pick_world_entitlement(event.clone(), 0, operation, changed, 5)
            .await
            .is_err()
    );
    assert_eq!(store.load(ch.account, ch.id).await.unwrap().items, w.items);
    let mut modified = event.clone();
    let EventPayload::Terminal(body) = &mut modified.payload else {
        panic!("not terminal")
    };
    body.seed = 53;
    assert!(store.prepare_world_event(modified).await.is_err());
    let mut modified = event;
    let EventPayload::Terminal(body) = &mut modified.payload else {
        panic!("not terminal")
    };
    body.ledger[0].effective_damage = 39999;
    assert!(store.prepare_world_event(modified).await.is_err());
}

#[test]
fn journal_retention_uses_candidate_indexes_on_schema_25() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    migrate(&db, 25).unwrap();
    migrate(&db, 25).unwrap();
    for (sql, indexes) in [
        (compaction_candidates(), &["world_events_uncompacted"][..]),
        (
            prune_candidates(),
            &["SEARCH e USING COVERING INDEX world_events_settled"][..],
        ),
        (
            LOST_ORIGIN_CANDIDATES.to_owned(),
            &["world_events_pending", "world_entitlements_pending"][..],
        ),
    ] {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let plan = stmt
            .query_map(
                rusqlite::params_from_iter(std::iter::repeat_n(
                    rusqlite::types::Null,
                    stmt.parameter_count(),
                )),
                |row| row.get::<_, String>(3),
            )
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        for index in indexes {
            assert!(
                plan.iter().any(|step| step.contains(index)),
                "expected {index}: {plan:?}"
            );
        }
    }
}

#[tokio::test]
async fn journal_pruning_preserves_live_ids_origins_and_settlement() {
    let store = Store::open(Path::new(":memory:"), &crate::world::test_content()).unwrap();
    let now = 1_800_000_000;
    store.call(move |db| {
        db.execute(r#"WITH cases(event,kind,status,age,payload) AS (VALUES
            ('progress','terminal',2,?1,'{"compacted":{"instance":"live"}}'),
            ('recent','terminal',2,?1-1,'{"compacted":{}}'),
            ('missed-progress','terminal',2,?1+7200,'{"compacted":{}}'),
            ('full-progress','terminal',2,?1,'{}'),
            ('live-id','terminal',2,?2,'{"compacted":{}}'),
            ('live-loot','terminal',2,?2,'{"compacted":{"instance":"live"}}'),
            ('parent','terminal',2,?2,'{"compacted":{}}'),
            ('pickup','inventory',2,?2,'{}'),
            ('open-pickup-parent','terminal',2,?2,'{"compacted":{}}'),
            ('open-pickup','inventory',1,?2,'{"payload":{"data":{"origin":{"instance":"gone"}}}}'),
            ('undelivered','terminal',2,?2,'{"payload":{"data":{"actions":{"instance":"gone"}}}}'),
            ('reconciled','terminal',3,?2,'{"payload":{"data":{"actions":{"instance":"gone"}}}}'))
            INSERT INTO world_events
            SELECT event,kind,1,'',payload,'',status,json_object('published_unix',?3-age) FROM cases"#,
            params![PROGRESS_ONLY_RETENTION_S, JOURNAL_RETENTION_S, now])?;
        db.execute_batch("INSERT INTO world_entitlements VALUES
            ('live-loot',0,NULL,1,NULL,2), ('parent',0,NULL,1,'pickup',1),
            ('open-pickup-parent',0,NULL,1,'open-pickup',1),
            ('undelivered',0,NULL,1,NULL,0), ('undelivered',1,NULL,1,NULL,0);")?;
        Ok(())
    }).await.unwrap();
    let live = vec!["live".into()];
    let ids = vec!["live-id".into()];
    assert_eq!(
        store.lost_world_candidates(live.clone()).await.unwrap(),
        [
            ("open-pickup".into(), "gone".into()),
            ("undelivered".into(), "gone".into())
        ]
    );
    assert_eq!(
        store
            .prune_settled_world_events(live.clone(), ids.clone(), now)
            .await
            .unwrap(),
        (2, 1)
    );
    assert_eq!(
        store
            .prune_settled_world_events(live.clone(), ids.clone(), now)
            .await
            .unwrap(),
        (1, 0)
    );
    assert_eq!(
        store
            .prune_settled_world_events(live, ids, now)
            .await
            .unwrap(),
        (0, 0)
    );
    let retained = store
        .call(|db| {
            Ok(db
                .prepare("SELECT event FROM world_events ORDER BY event")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap();
    assert_eq!(
        retained,
        [
            "full-progress",
            "live-id",
            "live-loot",
            "missed-progress",
            "open-pickup",
            "open-pickup-parent",
            "recent",
            "reconciled",
            "undelivered"
        ]
    );
}
