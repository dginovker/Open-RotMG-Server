use super::*;

async fn fresh_schema_account(content: &Content) -> (std::path::PathBuf, i32) {
    let dir = std::env::temp_dir().join(format!(
        "community-schema-preserved-{}",
        rand::random::<u64>()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("game.db");
    eprintln!("fresh schema fixture: {}", path.display());
    let store = Store::open(&path, content).unwrap();
    let ch = store
        .persona_character(
            "persona:v1:Schema".into(),
            vec![Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap()],
            vec![[-1; 8]],
            None,
        )
        .await
        .unwrap();
    store
        .save_bot_mind(crate::bots::pursuits::Mind::new(ch.account))
        .await
        .unwrap();
    let mut vault = store.vault(ch.account, 0).await.unwrap();
    vault.items[0] = 0xa22;
    store
        .exchange_transaction(
            vec![InventoryWrite {
                id: ch.id,
                account: ch.account,
                revision: ch.revision,
                items: ch.items,
            }],
            vec![vault],
            None,
            Some(("schema-fixture-receipt".into(), None)),
        )
        .await
        .unwrap();
    drop(store);
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE accounts SET vault_mask=3 WHERE id=?1", [ch.account])
        .unwrap();
    db.execute("INSERT INTO vaults(account,chest,items,revision) VALUES(?1,1,'[2594,-1,-1,-1,-1,-1,-1,-1]',7)", [ch.account]).unwrap();
    (path, ch.account)
}

fn canonical_schema_rows(db: &Connection) -> Vec<String> {
    [
        "SELECT json_group_array(json_array(id,guid,name,credits,character_slots,vault_mask)) FROM accounts",
        "SELECT json_group_array(json_array(id,account,stats,items,revision,alive)) FROM characters",
        "SELECT json_group_array(json_array(account,chest,items,revision)) FROM vaults",
        "SELECT json_group_array(json_array(account,balance,earned)) FROM account_fame",
    ].map(|sql| db.query_row(sql, [], |r| r.get(0)).unwrap()).to_vec()
}

#[tokio::test]
async fn community_schema17_migrates_canonical16_and_committed_reopen_preserves_account_character_vault_mind_and_receipt()
 {
    let content = Content::load(Path::new("data")).unwrap();
    let (path, account) = fresh_schema_account(&content).await;
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE world_entitlements; DROP TABLE world_events; DROP TABLE portable_history; DROP TABLE portable_consumed_levels; DROP TABLE portable_assists; DROP TABLE account_origins; DROP TABLE save_namespace; DROP TABLE email_password_resets; DROP TABLE verified_emails; DROP TABLE email_verifications; DROP TABLE email_send_attempts; DROP TABLE legacy_claims; DROP TABLE level_credits; ALTER TABLE deaths DROP COLUMN receipt; ALTER TABLE collections DROP COLUMN source; PRAGMA user_version=16;").unwrap();
    let before = canonical_schema_rows(&db);
    let feature_rows = |db: &Connection| -> Vec<String> {
        ["SELECT json_group_array(json_array(account,revision,mind)) FROM bot_minds",
         "SELECT json_group_array(json_array(id,owners,writes,revisions,delivery,market_key)) FROM trade_transactions"]
        .map(|sql| db.query_row(sql, [], |r| r.get(0)).unwrap()).to_vec()
    };
    let features = feature_rows(&db);
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        16
    );
    let reopened = Store::open(&path, &content)
        .expect("committed schema17 must reopen without losing canonical or community state");
    assert_eq!(reopened.vaults(account).await.unwrap().len(), 2);
    assert_eq!(
        reopened.bot_mind(account).await.unwrap().unwrap().revision,
        1
    );
    assert_eq!(canonical_schema_rows(&db), before);
    assert_eq!(feature_rows(&db), features);
    drop(reopened);
    db.execute_batch("PRAGMA user_version=26").unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        Store::open(&path, &content)
            .err()
            .unwrap()
            .to_string()
            .contains("unsupported game database schema 26")
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[tokio::test]
async fn persona_alt_is_added_only_while_no_living_level_twenty_exists() {
    // Live Oct 2026: 37 of 52 online personas had no living level 20 left after event deaths.
    let content = Content::load(Path::new("data")).unwrap();
    let (path, account) = fresh_schema_account(&content).await;
    let store = Store::open(&path, &content).unwrap();
    let mut alt = Character::fresh(content.get(crate::content::WIZARD).unwrap()).unwrap();
    alt.level = 20;
    let id = store
        .persona_alt(account, alt.clone(), false)
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .persona_alt(account, alt, false)
            .await
            .unwrap()
            .is_none()
    );
    let added = store.load(account, id).await.unwrap();
    assert!(added.alive && added.level == 20 && added.account == account);
}

#[tokio::test]
async fn trades_record_time_and_goods_once_and_older_trades_stay_unknown() {
    let content = Content::load(Path::new("data")).unwrap();
    let path = std::env::temp_dir().join(format!("trade-goods-{}.db", rand::random::<u64>()));
    let store = Store::open(&path, &content).unwrap();
    let mut writes = Vec::new();
    for (guid, slot, items) in [
        ("left", 4, [0xa21, 0xa21, 0xa22]),
        ("right", 8, [0xae9, 0xa20, -1]),
    ] {
        let account = store.list(guid.into()).await.unwrap().id;
        let ch = store
            .create(account, content.get(crate::content::WIZARD).unwrap())
            .await
            .unwrap();
        let mut held = [ch.items[..4].to_vec(), vec![-1; 8]].concat();
        held[slot..slot + 3].copy_from_slice(&items);
        writes.push(InventoryWrite {
            id: ch.id,
            account,
            revision: ch.revision,
            items: held,
        });
        writes.last_mut().unwrap().revision = store
            .exchange(vec![writes.last().unwrap().clone()], vec![])
            .await
            .unwrap()[0];
    }
    let old = "a".repeat(32);
    let old_writes = writes.clone();
    let revisions = store
        .exchange_trade(old.clone(), old_writes.clone(), None)
        .await
        .unwrap();
    for (write, revision) in writes.iter_mut().zip(revisions) {
        write.revision = revision;
    }
    drop(store);
    let db = Connection::open(&path).unwrap();
    // The previous server's database has the trade but no goods table.
    db.execute_batch("DROP TABLE trade_goods").unwrap();
    let trade = |id: &str| -> String {
        db.query_row("SELECT quote(id)||quote(owners)||quote(writes)||quote(revisions)||quote(delivery)||quote(market_key) FROM trade_transactions WHERE id=?1", [id], |r| r.get(0)).unwrap()
    };
    let before = trade(&old);

    let store = Store::open(&path, &content).unwrap();
    let (left, right) = writes.split_at_mut(1);
    // Two Speed for one Life, with the received goods landing in other slots.
    left[0].items[4..7].copy_from_slice(&[0xae9, -1, 0xa22]);
    right[0].items[4..6].fill(0xa21);
    right[0].items[8] = -1;
    let new = "b".repeat(32);
    let now = || -> i64 {
        db.query_row("SELECT unixepoch()", [], |r| r.get(0))
            .unwrap()
    };
    let started = now();
    let revisions = store
        .exchange_trade(new.clone(), writes.clone(), None)
        .await
        .unwrap();
    let finished = now();
    for (id, writes, expected) in [
        (&new, writes.clone(), revisions),
        (
            &old,
            old_writes.clone(),
            old_writes.iter().map(|w| w.revision + 1).collect(),
        ),
    ] {
        let replayed = store.exchange_trade(id.clone(), writes, None).await;
        assert_eq!(replayed.unwrap(), expected);
    }
    let recorded: Vec<(String, i64, String)> = db
        .prepare("SELECT trade,traded_at,goods FROM trade_goods")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    let (trade_id, traded_at, goods) = &recorded[0];
    assert_eq!((trade_id, goods.as_str()), (&new, "[[2593,2593],[2793]]"));
    assert!((started..=finished).contains(traded_at));
    assert_eq!(trade(&old), before);
}
