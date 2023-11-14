use super::*;
use crate::bots::quest_tests::nexus_explore_fixture;
use crate::content::Map;
use crate::wire::Writer;
use crate::world::TradeAction;
use crate::world::view::{PlayerMarker, VisibleObject};

const SEATS: usize = 38;
const HOUR: u64 = 3_600_000;
const VAULT_PORTAL: i32 = 9000;

struct Merchant {
    market: Market,
    view: PlayerView,
    chests: Vec<[i32; 8]>,
    logout: Option<u64>,
    rested: u64,
    trip_since: Option<u64>,
}
impl Merchant {
    fn goods(&self) -> Vec<i32> {
        let carried = self.view.character.items[4..].iter();
        let mut goods: Vec<_> = carried
            .chain(self.chests.iter().flatten())
            .copied()
            .collect();
        goods.retain(|k| *k >= 0);
        goods.sort_unstable();
        goods
    }
    fn worth(&self, c: &Content) -> u64 {
        let goods = self.goods().into_iter();
        goods
            .filter_map(|kind| worth(&Goods { kind, quantity: 1 }, c))
            .sum()
    }
    /// Every world entry reloads the saved mind, and only a Vault trip keeps the visit.
    fn enter(&mut self, template: &str, position: Pos, visit: bool) {
        let mut next: Market =
            serde_json::from_value(serde_json::to_value(&self.market).unwrap()).unwrap();
        next.name.clone_from(&self.market.name);
        next.seat = Some(tile(position));
        next.remember_vault(self.chests.concat());
        next.bind();
        if visit {
            next.continue_visit(&self.market);
        }
        self.market = next;
        self.trip_since = None;
        self.view.position = position;
        self.view.map.template = Some(template.into());
    }
    fn hears(&mut self, c: &Content, id: u8, body: Vec<u8>) {
        let packet = Packet { id, body };
        self.market.receive(&packet, &self.view, c, None).unwrap();
    }
}
struct Window {
    traders: [usize; 2],
    offers: [Option<[bool; 12]>; 2],
}
/// The 2012-sized crowd on the real Nexus map; only the server's sockets and database are left out.
struct Crowd {
    c: Content,
    grid: Grid,
    spawns: Vec<Pos>,
    portal: Pos,
    merchants: Vec<Merchant>,
    requests: BTreeSet<(usize, usize)>,
    windows: Vec<Window>,
    partners: BTreeMap<[usize; 2], u64>,
    ads: Vec<(u64, usize, [Goods; 2])>,
    trades: Vec<(u64, [Goods; 2])>,
    said: Vec<(usize, String)>,
    /// Bots' answers to each other that everyone can hear.
    haggles: usize,
    rng: rand::rngs::StdRng,
}
fn seen(id: i32, account: Option<i32>, name: &str, position: Pos) -> VisibleObject {
    let player = account.is_some();
    VisibleObject {
        id,
        account,
        kind: if player {
            crate::content::WIZARD
        } else {
            0x720
        },
        name: name.into(),
        position,
        hp: i32::from(player) * 500,
        max_hp: 500,
        level: None,
        equipped: vec![-1; usize::from(player) * 4],
        contents: vec![],
        blocks: false,
        usable: !player,
        condition_mask: None,
    }
}
impl Crowd {
    fn new() -> Self {
        let rng = rand::rngs::StdRng::seed_from_u64(38);
        let (c, first) = nexus_explore_fixture((0, 0), |_| true);
        let map = Map::load(std::path::Path::new("data/nexus.wmap"), &c).unwrap();
        let portal = map.cells.iter().position(|cell| cell.object == Some(0x720));
        let portal = portal.unwrap() as i16;
        let mut merchants = Vec::new();
        for (index, profile) in persona::PERSONAS
            .iter()
            .filter(|p| p.role == persona::Role::Merchant)
            .enumerate()
        {
            let id = index as i32 + 1;
            let mut provision = rand::rngs::StdRng::seed_from_u64(persona::seed(profile.identity));
            let (roster, chests) = persona::life(profile, &c, &mut provision).unwrap();
            let (_, mut view) = crate::bots::quest_tests::fixture();
            view.map.width = map.width;
            view.map.height = map.height;
            view.tiles = first.tiles.clone();
            view.session.world = -2;
            (view.session.player, view.session.account) = (id, id);
            view.session.character = id;
            view.character.items[4..].copy_from_slice(&roster[0].items[4..]);
            merchants.push(Merchant {
                market: Market {
                    name: profile.name.into(),
                    ..Market::default()
                },
                view,
                chests,
                logout: None,
                rested: 0,
                trip_since: None,
            });
        }
        Self {
            grid: Grid::terrain(&first),
            spawns: map
                .spawns
                .iter()
                .map(|(x, y)| Pos { x: *x, y: *y })
                .collect(),
            portal: center((portal % map.width as i16, portal / map.width as i16)),
            c,
            merchants,
            requests: BTreeSet::new(),
            windows: vec![],
            partners: BTreeMap::new(),
            ads: vec![],
            trades: vec![],
            said: vec![],
            haggles: 0,
            rng,
        }
    }
    fn in_nexus(&self, i: usize) -> bool {
        self.merchants[i].logout.is_some()
            && self.merchants[i].view.map.template.as_deref() == Some("nexus")
    }
    fn arrival(&mut self) -> Pos {
        *self.spawns.iter().choose(&mut self.rng).unwrap()
    }
    fn look(&mut self, i: usize, now: u64, start: Instant) {
        let own = self.merchants[i].view.position;
        let others = (0..self.merchants.len()).filter(|j| *j != i && self.in_nexus(*j));
        let (mut objects, mut markers) = (vec![], vec![]);
        if self.in_nexus(i) {
            for j in others {
                let m = &self.merchants[j];
                let (id, at) = (m.view.session.player, m.view.position);
                markers.push(PlayerMarker {
                    id,
                    account: id,
                    name: m.market.name.clone(),
                    position: at,
                });
                if at.distance(own) < 15. {
                    objects.push(seen(id, Some(id), &m.market.name, at));
                }
            }
            if own.distance(self.portal) < 15. {
                objects.push(seen(VAULT_PORTAL, None, "Vault Portal", self.portal));
            }
        } else {
            for (chest, contents) in self.merchants[i].chests.iter().enumerate() {
                let mut object = seen(1000 + chest as i32, None, "Vault Chest", own);
                (object.kind, object.usable) = (0x504, false);
                object.contents = contents.to_vec();
                objects.push(object);
            }
        }
        let view = &mut self.merchants[i].view;
        (view.objects, view.player_markers) = (objects, markers);
        (view.elapsed_ms, view.time_ms) = (now, now);
        view.clock_at = start + Duration::from_millis(now);
        let partners = self.partners.iter().filter(|(_, until)| **until > now);
        view.recent_market_peers = partners
            .filter(|(pair, _)| pair.contains(&i))
            .map(|([a, b], _)| if *a == i { *b } else { *a } as i32 + 1)
            .collect();
    }
    fn say(&mut self, i: usize, message: &Message, now: u64) {
        self.merchants[i].market.said_reply(message, now);
        let m = &self.merchants[i];
        let also = m.market.also(&m.view, &self.c, None).unwrap();
        let words =
            crate::bots::dialogue::market_wording(&m.market.name, message, &also, &self.c).unwrap();
        let text = |recipient: &str| {
            let mut w = Writer::new();
            w.utf(&self.merchants[i].market.name)
                .i32(i as i32 + 1)
                .i32(0)
                .u8(5)
                .utf(recipient)
                .utf(&words)
                .utf("");
            w.0
        };
        let (recipient, body) = match &message.channel {
            Channel::Local => (None, text("")),
            Channel::Tell(name) => (Some(name), text(name)),
            Channel::Guild => unreachable!("traders do not use guild chat"),
        };
        if recipient.is_none()
            && let Some(q) = parse_quote(&message.text, &self.c)
        {
            self.ads.push((now, i, q));
            self.said.push((i, words));
        } else {
            self.haggles += usize::from(recipient.is_none());
        }
        for j in 0..self.merchants.len() {
            if j != i
                && self.in_nexus(j)
                && recipient.is_none_or(|name| *name == self.merchants[j].market.name)
            {
                self.merchants[j].hears(&self.c, wire::TEXT, body.clone());
            }
        }
    }
    fn close(&mut self, i: usize, result: i32) {
        self.requests.retain(|(a, b)| *a != i && *b != i);
        let Some(at) = self.windows.iter().position(|w| w.traders.contains(&i)) else {
            return;
        };
        for j in self.windows.swap_remove(at).traders {
            let mut w = Writer::new();
            w.i32(result).utf("");
            self.merchants[j].hears(&self.c, 12, w.0);
        }
    }
    fn trade(&mut self, i: usize, now: u64) {
        let m = &mut self.merchants[i];
        let Some(action) = m.market.incoming_action(&m.view, &self.c, None).unwrap() else {
            return;
        };
        let window = self.windows.iter().position(|w| w.traders.contains(&i));
        match action {
            TradeAction::Cancel => {
                self.close(i, 1);
                let m = &mut self.merchants[i];
                m.market.end_incoming(&m.view);
                m.market.trade = None;
            }
            TradeAction::Request { name } => {
                let j = self.merchants.iter().position(|m| m.market.name == name);
                let j = j.unwrap();
                if self.windows.iter().any(|w| w.traders.contains(&j)) {
                    return;
                }
                if self.requests.remove(&(j, i)) {
                    for (own, peer) in [(i, j), (j, i)] {
                        let mut w = Writer::new();
                        for (k, items) in [own, peer].map(|k| (k, &self.merchants[k].view)) {
                            w.i16(12);
                            for kind in &items.character.items {
                                w.i32(*kind).i32(0).u8(1).u8(0);
                            }
                            if k == own {
                                w.utf(&self.merchants[peer].market.name);
                            }
                        }
                        self.merchants[own].hears(&self.c, 67, w.0);
                    }
                    self.windows.push(Window {
                        traders: [i, j],
                        offers: [None, None],
                    });
                } else {
                    self.requests.insert((i, j));
                    let mut w = Writer::new();
                    w.utf(&self.merchants[i].market.name);
                    self.merchants[j].hears(&self.c, 61, w.0);
                }
            }
            TradeAction::Change { offer } => {
                let traders = self.windows[window.unwrap()].traders;
                let peer = traders[usize::from(traders[0] == i)];
                let mut w = Writer::new();
                w.i16(12);
                for selected in offer {
                    w.u8(selected.into());
                }
                self.merchants[peer].hears(&self.c, 23, w.0);
            }
            TradeAction::Accept { mine, .. } => {
                let window = &mut self.windows[window.unwrap()];
                window.offers[usize::from(window.traders[1] == i)] = Some(mine);
                if let [Some(a), Some(b)] = window.offers {
                    let traders = window.traders;
                    let given = [(traders[0], a), (traders[1], b)].map(|(k, offer)| {
                        let items = &mut self.merchants[k].view.character.items;
                        let slots = (4..12).filter(|slot| offer[*slot]);
                        slots
                            .map(|slot| std::mem::replace(&mut items[slot], -1))
                            .collect::<Vec<_>>()
                    });
                    for (k, received) in [(traders[0], &given[1]), (traders[1], &given[0])] {
                        let character = &mut self.merchants[k].view.character;
                        character.inventory_revision += 1;
                        for kind in received {
                            let free = (4..12).find(|slot| character.items[*slot] < 0);
                            character.items
                                [free.expect("a trader accepts only what it can carry")] = *kind;
                        }
                    }
                    let mut pair = traders;
                    pair.sort_unstable();
                    let repeated = self.partners.insert(pair, now + HOUR);
                    assert!(repeated.is_none_or(|until| until <= now), "pair rule");
                    self.close(i, 0);
                    for k in traders {
                        self.merchants[k].market.settled();
                    }
                    let goods = given.map(|kinds| Goods {
                        kind: kinds[0],
                        quantity: kinds.len() as u8,
                    });
                    self.trades.push((now, goods));
                }
            }
        }
    }
    fn act(&mut self, i: usize, now: u64) {
        let m = &mut self.merchants[i];
        let decision = m
            .market
            .decide(&m.view, &self.c, None, &self.grid, &mut self.rng)
            .unwrap();
        let market = &self.merchants[i].market;
        if !self.in_nexus(i) || market.preparing && !market.engaged() {
            let since = *self.merchants[i].trip_since.get_or_insert(now);
            assert!(
                now < since + 60_000,
                "a Vault trip got stuck: {:?} at {:?}",
                self.merchants[i].market,
                self.merchants[i].view.position
            );
        } else {
            self.merchants[i].trip_since = None;
        }
        let mut journey = None;
        if let Some(d) = decision {
            journey = d.journey;
            if let Some(Action::Swap { from, to }) = d.item {
                let m = &mut self.merchants[i];
                let own = m.view.session.player;
                for (slot, kind) in [(from, to.kind), (to, from.kind)] {
                    if slot.object == own {
                        m.view.character.items[slot.slot] = kind;
                    } else {
                        m.chests[(slot.object - 1000) as usize][slot.slot] = kind;
                    }
                }
                m.view.character.inventory_revision += 1;
            }
            if let Some(step) = d.movement {
                self.merchants[i].view.position = step;
            }
        }
        match journey {
            Some(Journey::Portal(VAULT_PORTAL)) => {
                self.requests.retain(|(a, b)| *a != i && *b != i);
                self.merchants[i].enter("vault", center((10, 10)), true)
            }
            Some(Journey::Nexus) => {
                let arrival = self.arrival();
                self.merchants[i].enter("nexus", arrival, true);
            }
            Some(other) => panic!("a trader never travels to {other:?}"),
            None => {}
        }
    }
    fn staff(&mut self, now: u64) {
        for i in 0..self.merchants.len() {
            if self.in_nexus(i)
                && !self.merchants[i].market.engaged()
                && (self.merchants[i].logout.unwrap() <= now
                    || self.merchants[i].market.sold_out(&self.merchants[i].view))
            {
                self.merchants[i].logout = None;
                self.merchants[i].rested = now + 20 * 60_000;
            }
        }
        while self.merchants.iter().filter(|m| m.logout.is_some()).count() < SEATS {
            let free = |m: &Merchant| m.logout.is_none() && m.rested <= now;
            let next = (0..self.merchants.len()).filter(|i| free(&self.merchants[*i]));
            let next = next.choose(&mut self.rng).expect("enough rested merchants");
            let arrival = self.arrival();
            self.merchants[next].enter("nexus", arrival, false);
            self.merchants[next].logout = Some(now + self.rng.gen_range(1800..=5400) * 1000);
        }
    }
}

#[test]
fn a_full_crowd_keeps_trading_for_hours_with_varied_ads_around_the_arrival_point() {
    let mut crowd = Crowd::new();
    let stock = |crowd: &Crowd| {
        let mut all: Vec<_> = crowd.merchants.iter().flat_map(Merchant::goods).collect();
        all.sort_unstable();
        all
    };
    let worths = |crowd: &Crowd| -> Vec<u64> {
        let merchants = crowd.merchants.iter();
        merchants.map(|m| m.worth(&crowd.c)).collect()
    };
    let (goods, worth) = (stock(&crowd), worths(&crowd));
    let potions = goods.iter().filter(|k| stat_potion(&crowd.c, **k)).count();
    let hours = 4;
    let start = Instant::now();
    let middle = Pos { x: 78., y: 74. };
    let (mut on_screen, mut together) = (vec![], 0);
    for now in (0..hours * HOUR).step_by(1000) {
        crowd.staff(now);
        for i in 0..crowd.merchants.len() {
            if crowd.merchants[i].logout.is_none() {
                continue;
            }
            crowd.look(i, now, start);
            if crowd.merchants[i].market.incoming.is_some() {
                crowd.trade(i, now);
            }
            let m = &mut crowd.merchants[i];
            if m.view.elapsed_ms >= m.market.next_message_ms
                && let Some(message) = m.market.outgoing.take()
                && m.market
                    .message_current(&message, &m.view, &crowd.c, None)
                    .unwrap()
            {
                m.market.next_message_ms = now + 1500;
                crowd.say(i, &message, now);
            }
            crowd.act(i, now);
        }
        if now % 60_000 == 0 && now >= HOUR / 6 {
            let standing: Vec<_> = (0..crowd.merchants.len())
                .filter(|i| crowd.in_nexus(*i))
                .map(|i| crowd.merchants[i].view.position)
                .collect();
            let near = |p: &&Pos| (p.x - middle.x).abs() <= 8. && (p.y - middle.y).abs() <= 7.5;
            on_screen.push(standing.iter().filter(near).count());
            together += standing
                .iter()
                .enumerate()
                .filter(|(i, p)| standing[..*i].iter().any(|q| q.distance(**p) < 0.7))
                .count();
            for m in &crowd.merchants {
                if let (Some(_), Some(s)) = (m.logout, &m.market.session) {
                    let anchor = center(s.anchor);
                    let arrives = crowd.spawns.iter().any(|p| p.distance(anchor) < 0.5);
                    assert!(!arrives && anchor.distance(crowd.portal) > 2.);
                }
            }
        }
    }
    let per_hour: Vec<usize> = (0..hours)
        .map(|h| crowd.trades.iter().filter(|(at, _)| at / HOUR == h).count())
        .collect();
    let mut offers = BTreeMap::new();
    for (_, _, q) in &crowd.ads {
        *offers.entry([q[0].kind, q[1].kind]).or_insert(0usize) += 1;
    }
    let commonest = *offers.values().max().unwrap() as f64 / crowd.ads.len() as f64;
    let advertisers = [70_000, 270_000].map(|span| {
        let mut counts: Vec<_> = (HOUR / 6 / span..hours * HOUR / span)
            .map(|w| {
                let ads = crowd.ads.iter().filter(|(at, ..)| at / span == w);
                ads.map(|(_, who, _)| who).collect::<BTreeSet<_>>().len()
            })
            .collect();
        counts.sort_unstable();
        counts[counts.len() / 2]
    });
    let ads_a_minute = crowd.ads.len() as u64 / (hours * 60);
    let haggles_a_minute = crowd.haggles as f64 / (hours * 60) as f64;
    on_screen.sort_unstable();
    let screen = on_screen[on_screen.len() / 2];
    let gear = |q: &[Goods; 2]| q.iter().any(|g| !money(&crowd.c, g.kind));
    let gear_ads = crowd.ads.iter().filter(|(_, _, q)| gear(q)).count();
    let gear_trades = crowd.trades.iter().filter(|(_, q)| gear(q)).count();
    let report = format!(
        "potions provisioned {potions}, worth {} def; trades an hour {per_hour:?} ({gear_trades} for gear); ads a minute {ads_a_minute}, answers {haggles_a_minute:.2}, {} for gear, {} different offers, commonest {commonest:.3}; advertisers in 70/270 s {advertisers:?}; on screen {screen} (least {}); sharing a spot {:.1}; took {:?}",
        worth.iter().sum::<u64>() / 144,
        gear_ads as f64 / crowd.ads.len() as f64,
        offers.len(),
        on_screen[0],
        together as f64 / on_screen.len() as f64,
        start.elapsed(),
    );
    println!("{report}");
    let share = |has: fn(&str) -> bool| {
        let ads = crowd.said.iter().filter(|(_, line)| has(line)).count();
        ads as f64 / crowd.said.len() as f64
    };
    let lists = share(|line| line.to_lowercase().contains(" and "));
    let trading = share(|line| line.to_lowercase().starts_with("trading"));
    println!("ads naming several goods {lists:.2}, trading {trading:.2}");
    assert!((0.05..=0.35).contains(&lists) && trading <= 0.1);
    assert_eq!(stock(&crowd), goods, "goods are conserved: {report}");
    assert_eq!(worths(&crowd), worth, "nobody gains on anybody: {report}");
    assert!(per_hour.iter().all(|n| *n >= 30), "{report}");
    assert!(
        per_hour[3] * 4 >= per_hour[0] * 3,
        "trade dries up: {report}"
    );
    assert!(commonest <= 0.2, "{report}");
    assert!((34..=77).contains(&ads_a_minute), "{report}");
    // 2012 heard 9 to 14 a minute; more would mean bots answering each other's answers.
    assert!(crowd.haggles > 0 && haggles_a_minute <= 14., "{report}");
    assert!(advertisers[0] >= 28 && advertisers[1] >= 35, "{report}");
    assert!(screen >= 28, "{report}");
}
