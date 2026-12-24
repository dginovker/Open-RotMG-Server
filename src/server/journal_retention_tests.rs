use super::*;

#[tokio::test]
async fn journal_retention_leaves_a_rehearsal_copy_unchanged_until_the_grace_elapses() {
    let (dir, mut app) = account_actions::tests::fixture();
    let db = rusqlite::Connection::open(dir.join("game.db")).unwrap();
    let published = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_secs()).unwrap()
        - 2 * crate::store::world_events::JOURNAL_RETENTION_S;
    db.execute(
        r#"INSERT INTO world_events VALUES ('settled','terminal',1,'','{"compacted":{}}','',2,json_object('published_unix',?1))"#,
        [published],
    )
    .unwrap();
    let count = || -> i64 {
        db.query_row("SELECT count(*) FROM world_events", [], |r| r.get(0))
            .unwrap()
    };
    let now = published + 2 * crate::store::world_events::JOURNAL_RETENTION_S;
    prune_journal_history(&app, vec![], vec![], now)
        .await
        .unwrap();
    assert_eq!(count(), 1, "a fresh process rewrote its journal");
    app.started -= JOURNAL_RETENTION_GRACE;
    prune_journal_history(&app, vec![], vec![], now)
        .await
        .unwrap();
    assert_eq!(count(), 0, "retention never resumed");
}
