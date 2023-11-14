use super::*;

/// Loot bags and dungeon portals flash for this long before they vanish.
const WARNING_MS: u64 = 10_000;
const FIRST_PERIOD_MS: u64 = 2_000;
const LAST_PERIOD_MS: u64 = 250;
const BLACK: u32 = 0;

impl World {
    /// Easy Client only: 2012 never warned players, so other sessions must not receive these flashes.
    pub(super) fn closing_step(&mut self) {
        if !self.players.values().any(|p| p.easy) {
            self.closing.clear();
            return;
        }
        let now = self.now;
        let mut ends = BTreeMap::new();
        for (id, at) in (self.bag_expiry.iter().map(|(id, at)| (*id, *at)))
            .chain(self.xml_deadlines())
            .filter(|(_, at)| *at > now && *at - now <= WARNING_MS)
        {
            if (self.entities.get(&id)).is_some_and(|e| {
                matches!(
                    self.content.objects[&e.kind].class.as_str(),
                    "Container" | "Portal"
                )
            }) {
                ends.entry(id)
                    .and_modify(|end: &mut u64| *end = at.min(*end))
                    .or_insert(at);
            }
        }
        self.closing.retain(|id, _| ends.contains_key(id));
        for (id, at) in ends {
            if self.closing.get(&id).is_some_and(|next| now < *next) {
                continue;
            }
            // Each flash is one cycle; cycles shorten evenly with the time left.
            let period =
                LAST_PERIOD_MS + (FIRST_PERIOD_MS - LAST_PERIOD_MS) * (at - now) / WARNING_MS;
            let seconds = period as f32 / 1000.;
            self.flash(id, BLACK, seconds, seconds, |p| p.easy);
            self.closing.insert(id, now + period);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flashes(inbox: &mut mpsc::Receiver<Packet>, id: i32) -> Vec<(f32, u32)> {
        std::iter::from_fn(|| inbox.try_recv().ok())
            .filter(|p| p.id == wire::SHOW_EFFECT)
            .filter_map(|p| {
                let mut r = wire::Reader::new(&p.body);
                let (effect, target, period) =
                    (r.u8().unwrap(), r.i32().unwrap(), r.f32().unwrap());
                let repeats = r.f32().unwrap();
                r.f32().unwrap();
                r.f32().unwrap();
                let color = r.i32().unwrap() as u32;
                (effect == 15 && target == id).then(|| {
                    assert_eq!(repeats, 1.);
                    (period, color & 0xffffff)
                })
            })
            .collect()
    }

    fn fixture() -> (World, Vec<mpsc::Receiver<Packet>>, Pos) {
        let (mut w, first) = movement_tests::fixture(0x18, false);
        let mut ch = w.players[&first].character.clone();
        (ch.account, ch.id) = (ch.account + 1, ch.id + 1);
        let second = w.enter(ch, None).unwrap();
        let pos = w.players[&first].pos;
        let inboxes = [(first, true), (second, false)]
            .into_iter()
            .map(|(id, easy)| {
                let (packets, inbox) = mpsc::channel(256);
                let (lost, _) = watch::channel(None);
                let p = w.players.get_mut(&id).unwrap();
                p.tx = Some(Output { packets, lost });
                p.easy = easy;
                inbox
            })
            .collect();
        (w, inboxes, pos)
    }

    fn assert_warning(w: &mut World, inboxes: &mut [mpsc::Receiver<Packet>], id: i32, end: u64) {
        for p in w.players.values_mut() {
            p.known.insert(id);
        }
        w.now = end - WARNING_MS - 50;
        w.closing_step();
        assert!(flashes(&mut inboxes[0], id).is_empty(), "too early");
        while w.now + 50 < end {
            w.now += 50;
            w.closing_step();
        }
        let seen = flashes(&mut inboxes[0], id);
        assert_eq!(seen[0], (2., BLACK));
        assert!(seen.windows(2).all(|pair| pair[1].0 < pair[0].0));
        assert!(seen.last().unwrap().0 < 0.35, "{seen:?}");
        assert!((10..=14).contains(&seen.len()), "{seen:?}");
        assert!(
            flashes(&mut inboxes[1], id).is_empty(),
            "only the Easy Client is warned"
        );
        w.now = end;
        w.closing_step();
        assert!(w.closing.is_empty());
    }

    #[test]
    fn easy_clients_see_loot_bags_flash_faster_until_they_vanish() {
        let (mut w, mut inboxes, pos) = fixture();
        let bag = w.loot_bag(pos, None, vec![0xa22]).unwrap();
        let end = w.bag_expiry[&bag];
        assert_warning(&mut w, &mut inboxes, bag, end);
    }

    #[test]
    fn easy_clients_see_dungeon_portals_flash_faster_until_they_close() {
        let (mut w, mut inboxes, pos) = fixture();
        let portal = w
            .insert_portal_entity(0x717, pos, "closing portal test")
            .unwrap();
        w.xml_prepare_portal_actor(portal).unwrap();
        w.xml_activate_portal(portal).unwrap();
        let end = w.xml_portal_expiry(portal).unwrap();
        assert_warning(&mut w, &mut inboxes, portal, end);
    }

    #[test]
    fn a_private_bag_never_flashes_for_someone_else() {
        let (mut w, mut inboxes, pos) = fixture();
        let owner = w.players.values().find(|p| !p.easy).unwrap();
        let bag = w
            .loot_bag(pos, Some(owner.character.account), vec![0xa22])
            .unwrap();
        for p in w.players.values_mut() {
            p.known.insert(bag);
        }
        w.now = w.bag_expiry[&bag] - 5_000;
        w.closing_step();
        assert!(flashes(&mut inboxes[0], bag).is_empty());
        assert!(flashes(&mut inboxes[1], bag).is_empty());
    }
}
