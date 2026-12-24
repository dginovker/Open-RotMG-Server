use std::collections::{BTreeMap, BTreeSet};

type Stats = BTreeMap<u8, Vec<u8>>;

#[derive(Default)]
pub(super) struct Cache {
    statuses: BTreeMap<i32, (Option<[u8; 8]>, Stats)>,
    pub elided: u64,
}
impl Cache {
    /// None when neither position nor any stat changed; the 123.5.1 client then zeroes the object's
    /// velocity and keeps its last tick position (GameObject.as myLastTickId_ < lastTickId_).
    pub fn encode(&mut self, id: i32, recipient: i32, status: Vec<u8>) -> Option<Vec<u8>> {
        assert!(status.len() >= 14, "truncated object status for {id}");
        let count = i16::from_be_bytes(status[12..14].try_into().unwrap());
        assert!(count >= 0, "negative stat count for {id}");
        let position: [u8; 8] = status[4..12].try_into().unwrap();
        let (last_position, previous) = self.statuses.entry(id).or_default();
        let moved = last_position.replace(position) != Some(position);
        let mut seen = [false; 256];
        let mut out = status[..14].to_vec();
        let mut cursor = 14;
        let mut fields = Vec::new();
        for _ in 0..count {
            let key = *status.get(cursor).expect("truncated internal stat key");
            assert!(!seen[key as usize], "duplicate stat {key} for {id}");
            seen[key as usize] = true;
            cursor += 1;
            let length = if matches!(key, 31 | 62) {
                let prefix = status
                    .get(cursor..cursor + 2)
                    .expect("truncated stat string length");
                2 + usize::from(u16::from_be_bytes(prefix.try_into().unwrap()))
            } else {
                4
            };
            let value = status
                .get(cursor..cursor + length)
                .expect("truncated internal stat value");
            let changed = previous.get(&key).is_none_or(|old| old != value);
            if changed {
                previous.insert(key, value.to_vec());
            }
            fields.push((key, value, changed));
            cursor += length;
        }
        assert_eq!(cursor, status.len(), "trailing stat bytes for {id}");
        // Flash caches the star badge in its name bitmap; stat 56 invalidates it.
        let stars_changed = fields
            .iter()
            .any(|(key, _, changed)| *key == 30 && *changed);
        let mut changed = 0i16;
        for (key, value, different) in fields {
            // 123.5.1 GameObject.damage ORs local hit effects; stat 29 must replace even an unchanged mask.
            if different || key == 56 && stars_changed || key == 29 && id == recipient {
                out.push(key);
                out.extend(value);
                changed += 1;
            }
        }
        previous.retain(|key, _| seen[*key as usize]);
        out[12..14].copy_from_slice(&changed.to_be_bytes());
        if changed == 0 {
            self.elided += 1;
        }
        (moved || changed > 0).then_some(out)
    }
    pub fn forget(&mut self) {
        self.statuses.clear();
    }
    pub fn retain(&mut self, known: &BTreeSet<i32>) {
        self.statuses.retain(|id, _| known.contains(id));
    }
}

#[test]
fn idle_statuses_are_omitted_while_moved_ones_are_sent() {
    let status = |x: f32, hp: i32| {
        let mut out = 7i32.to_be_bytes().to_vec();
        out.extend(x.to_be_bytes());
        out.extend(4f32.to_be_bytes());
        out.extend(1i16.to_be_bytes());
        out.push(1);
        out.extend(hp.to_be_bytes());
        out
    };
    let mut cache = Cache::default();
    assert_eq!(cache.encode(7, 1, status(3., 100)), Some(status(3., 100)));
    assert_eq!(cache.encode(7, 1, status(3., 100)), None);
    let moved = cache.encode(7, 1, status(3.5, 100)).unwrap();
    assert_eq!((moved.len(), &moved[4..8]), (14, &3.5f32.to_be_bytes()[..]));
    assert_eq!(cache.encode(7, 1, status(3.5, 90)), Some(status(3.5, 90)));
    assert_eq!(cache.encode(7, 1, status(3.5, 90)), None);
}
