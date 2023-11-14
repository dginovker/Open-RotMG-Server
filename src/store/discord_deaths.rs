use super::*;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};

const FEED_LIMIT: usize = 100;

// The feed is process-local: deaths missed during a restart window are not replayed.
#[derive(Default)]
pub(super) struct Feed(Mutex<VecDeque<Value>>);

impl Feed {
    fn entries(&self) -> Result<std::sync::MutexGuard<'_, VecDeque<Value>>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("Discord death feed lock poisoned"))
    }

    pub(super) fn record(
        &self,
        db: &Connection,
        content: &Content,
        ch: &Character,
        hp_lost: i64,
    ) -> Result<()> {
        let class = content
            .classes
            .get(&ch.class)
            .context("missing class maximum stats")?;
        let name = &content.get(ch.class)?.name;
        let (killed_by, died_at, receipt): (String, u64, String) = db
            .query_row(
                "SELECT killed_by,died_at,receipt FROM deaths WHERE character=?1",
                [ch.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .context("missing committed death receipt")?;
        let receipt =
            death_awards::decode_receipt(&receipt).context("invalid committed death receipt")?;
        let entry = json!({
            "character": i64::from(ch.id), "account": i64::from(ch.account), "name": ch.name,
            "class": name, "level": ch.level, "maxed": class.maxed_stats(&ch.base),
            "fame": receipt.total, "killed_by": killed_by, "hp_lost_last_second": hp_lost, "died_at": died_at,
            "cheater": content.reviewed(ch.account),
        });
        let mut entries = self.entries()?;
        if entries.len() == FEED_LIMIT {
            entries.pop_front();
        }
        entries.push_back(entry);
        Ok(())
    }
}

impl Store {
    pub(crate) fn discord_deaths(&self) -> Result<Value> {
        Ok(json!({"deaths": *self.discord_deaths.entries()?}))
    }
}

#[cfg(test)]
#[tokio::test]
async fn discord_deaths_flag_marked_cheaters() {
    let mut content = crate::world::test_content();
    content.reviewed_accounts =
        crate::content::Reviews::new(vec![crate::content::reviews::Review {
            account: 1,
            reviewed_on: "2026-12-08".into(),
        }]);
    let store = Store::open(Path::new(":memory:"), &content).unwrap();
    for name in ["death-feed-cheater", "death-feed-honest"] {
        let account = store.list(name.into()).await.unwrap().id;
        let mut ch = store
            .create(account, content.get(WIZARD).unwrap())
            .await
            .unwrap();
        (ch.alive, ch.hp) = (false, 0);
        store
            .settle_death(ch, "Lava".into(), Some(30))
            .await
            .unwrap();
    }
    let feed = store.discord_deaths().unwrap();
    let flags: Vec<_> = feed["deaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|death| {
            (
                death["account"].as_i64().unwrap(),
                death["cheater"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(flags, [(1, true), (2, false)]);
}

#[cfg(test)]
#[tokio::test]
async fn discord_deaths_keeps_last_100_in_commit_order() {
    let content = crate::world::test_content();
    let store = Store::open(Path::new(":memory:"), &content).unwrap();
    let account = store.list("death-feed-cap".into()).await.unwrap().id;
    let class = content.get(WIZARD).unwrap();
    let mut committed = Vec::new();
    for _ in 0..102 {
        let mut ch = store.create(account, class).await.unwrap();
        ch.alive = false;
        ch.hp = 0;
        store
            .settle_death(ch.clone(), "Lava".into(), Some(30))
            .await
            .unwrap();
        assert!(
            store
                .settle_death(ch.clone(), "Lava".into(), Some(30))
                .await
                .is_err()
        );
        committed.push(i64::from(ch.id));
    }
    let feed = store.discord_deaths().unwrap();
    let received: Vec<_> = feed["deaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|death| death["character"].as_i64().unwrap())
        .collect();
    assert_eq!(received, committed[2..]);
}
