use super::*;

use crate::bots::pursuits::market::Delivery;
use crate::store::{GiftAcceptance, GiftParticipant, InventoryWrite};

pub(super) struct Trade {
    transaction: String,
    deliveries: [Option<Delivery>; 2],
    players: [i32; 2],
    items: [Vec<i32>; 2],
    offers: [[bool; 12]; 2],
    accepted: [bool; 2],
    // The selected 123.5.1 client (§_-KK§) counts getTimer(), not simulation ticks: https://openrotmg.org/restoration/reference-data/client-123.5.1.swf
    ready: Instant,
    settlement: Settlement,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Settlement {
    Negotiating,
    WaitingForSaves { market_pair: Option<[i32; 2]> },
    Committing,
}
pub struct TradePlan {
    pub transaction: String,
    pub(crate) delivery: Option<Delivery>,
    market_pair: Option<[i32; 2]>,
    key: i32,
    pub plans: [InventoryPlan; 2],
}
#[derive(Default)]
pub(crate) struct IncomingTradeOutcome {
    pub plan: Option<TradePlan>,
    pub witness: Option<crate::store::TradeWitness>,
}
#[derive(Default)]
pub(crate) struct GiftOutcome {
    pub plan: Option<TradePlan>,
    pub acceptance: Option<GiftAcceptance>,
}

fn exchanged_items(items: &[Vec<i32>; 2], offers: &[[bool; 12]; 2]) -> Result<[Vec<i32>; 2]> {
    let mut inventories = items.clone();
    for side in 0..2 {
        for slot in 4..12 {
            if offers[side][slot] {
                inventories[side][slot] = -1;
            }
        }
    }
    for side in 0..2 {
        for slot in 4..12 {
            if offers[1 - side][slot] {
                let destination = inventories[side][4..]
                    .iter()
                    .position(|item| *item == -1)
                    .ok_or_else(|| controller("trade recipient inventory is full"))?
                    + 4;
                inventories[side][destination] = items[1 - side][slot];
            }
        }
    }
    Ok(inventories)
}
#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum TradeAction {
    Request {
        name: String,
    },
    Change {
        offer: [bool; 12],
    },
    Accept {
        mine: [bool; 12],
        theirs: [bool; 12],
    },
    Cancel,
}
fn offer(out: &mut Writer, values: &[bool; 12]) {
    out.i16(12);
    for value in values {
        out.u8(u8::from(*value));
    }
}
impl World {
    pub(crate) fn revoke_autonomous_trade(&mut self, id: i32, session: [i32; 3]) -> Result<bool> {
        let p = self.players.get(&id).context("autonomous trader missing")?;
        ensure!(
            p.controller == Controller::Autonomous && session[1..] == [id, p.character.id],
            "autonomous revocation controller/session changed"
        );
        if !p.live_actions_unlocked() {
            return Ok(false);
        }
        self.trade_requests
            .retain(|from, (to, _)| *from != id && *to != id);
        self.cancel_trade(id, "Negotiated consent revoked; fresh agreement required.");
        tracing::info!(
            player = id,
            ?session,
            "market native acceptance revoked before policy update"
        );
        Ok(true)
    }
    pub(crate) fn autonomous_trade(
        &mut self,
        id: i32,
        session: [i32; 3],
        action: TradeAction,
        delivery: Delivery,
    ) -> Result<Option<TradePlan>> {
        let p = self.players.get(&id).context("autonomous trader missing")?;
        ensure!(
            p.controller == Controller::Autonomous && session[1..] == [id, p.character.id],
            "autonomous trade controller/session changed"
        );
        let side = delivery
            .terms
            .accounts
            .iter()
            .position(|a| *a == p.character.account)
            .context("market consent belongs to another account")?;
        ensure!(
            delivery == delivery.terms.delivery(delivery.ordinal)?
                && delivery.terms.expires > crate::bots::pursuits::market::now(),
            "stale market installment"
        );
        let meeting = Pos {
            x: delivery.terms.meeting[1] as f32 + 0.5,
            y: delivery.terms.meeting[2] as f32 + 0.5,
        };
        ensure!(
            session[0] == delivery.terms.meeting[0] && p.pos.distance(meeting) < 2.,
            "autonomous trade is outside agreed rendezvous"
        );
        let peer = self
            .players
            .iter()
            .find(|(_, q)| {
                q.character.account == delivery.terms.accounts[1 - side]
                    && q.character.name == delivery.terms.names[1 - side]
            })
            .context("market counterparty unavailable")?;
        ensure!(p.known.contains(peer.0), "market counterparty not observed");
        if matches!(
            action,
            TradeAction::Change { .. } | TradeAction::Accept { .. }
        ) {
            let key = self.trade_key(id).context("market trade missing")?;
            let trade = &self.trades[&key];
            ensure!(
                trade.players.contains(peer.0),
                "market WINDOW counterparty changed"
            );
            let index = usize::from(trade.players[1] == id);
            let matches = |items: &[i32], offer: &[bool; 12], side: usize| {
                offer.iter().filter(|b| **b).count() == usize::from(delivery.quantities[side])
                    && offer.iter().enumerate().all(|(slot, b)| {
                        !*b || (slot >= 4 && items[slot] == delivery.terms.goods[side].kind)
                    })
            };
            match &action {
                TradeAction::Change { offer } => ensure!(
                    matches(&trade.items[index], offer, side),
                    "market WINDOW offer differs from remaining installment"
                ),
                TradeAction::Accept { mine, theirs } => ensure!(
                    matches(&trade.items[index], mine, side)
                        && matches(&trade.items[1 - index], theirs, 1 - side),
                    "market WINDOW acceptance differs from remaining installment"
                ),
                _ => unreachable!(),
            }
        }
        match action {
            TradeAction::Request { name } => {
                ensure!(
                    name == delivery.terms.names[1 - side],
                    "market request names another account"
                );
                self.request_trade(id, name)?;
            }
            TradeAction::Change { offer } => self.change_trade(id, offer)?,
            TradeAction::Accept { mine, theirs } => {
                let key = self.trade_key(id).context("market trade missing")?;
                let index = self.trades[&key]
                    .players
                    .iter()
                    .position(|p| *p == id)
                    .unwrap();
                let trade = self.trades.get_mut(&key).unwrap();
                if trade.settlement == Settlement::Negotiating {
                    trade.deliveries[index] = Some(delivery);
                } else {
                    ensure!(
                        trade.deliveries[index].as_ref() == Some(&delivery),
                        "market delivery changed after mutual acceptance"
                    );
                }
                return self.accept_trade(id, mine, theirs);
            }
            TradeAction::Cancel => {
                self.cancel_trade(id, "Market bargain ended.");
            }
        }
        Ok(None)
    }

    fn gift_writes(
        &self,
        t: &Trade,
        side: usize,
        kind: i32,
        giving: bool,
    ) -> Result<Vec<InventoryWrite>> {
        ensure!(
            t.deliveries == [None, None],
            "gift belongs to a market installment"
        );
        let item = self.content.get(u16::try_from(kind)?)?;
        ensure!(
            item.class == "Equipment"
                && !item.soulbound
                && !item.unsupported_equipment
                && !item.resurrects,
            "unsafe gift item kind {kind}"
        );
        let donor = if giving { side } else { 1 - side };
        ensure!(
            t.offers[1 - donor].iter().all(|b| !b)
                && t.offers[donor].iter().filter(|b| **b).count() == 1,
            "gift terms changed"
        );
        for (slot, selected) in t.offers[donor].iter().enumerate() {
            ensure!(
                !*selected
                    || (slot >= 4
                        && t.items[donor][slot] == kind
                        && self.tradeable(t.players[donor], slot)?),
                "gift is not one held item of kind {kind}"
            );
        }
        let inventories = exchanged_items(&t.items, &t.offers)?;
        Ok(t.players
            .iter()
            .enumerate()
            .map(|(i, player)| {
                let ch = &self.players[player].character;
                InventoryWrite {
                    id: ch.id,
                    account: ch.account,
                    revision: ch.revision,
                    items: inventories[i].clone(),
                }
            })
            .collect())
    }
    pub(crate) fn gift_acceptance_current(&self, acceptance: &GiftAcceptance) -> Result<bool> {
        let id = acceptance.session[1];
        let p = self
            .players
            .get(&id)
            .context("gift acceptance actor missing")?;
        ensure!(
            p.controller == Controller::Autonomous
                && p.character.account == acceptance.own.account
                && p.character.id == acceptance.own.character
                && acceptance.session[2] == p.character.id,
            "gift acceptance controller/session changed"
        );
        let Some(key) = self.trade_key(id) else {
            return Ok(false);
        };
        let t = &self.trades[&key];
        let side = usize::from(t.players[1] == id);
        let writes = match self.gift_writes(t, side, acceptance.kind, acceptance.giving) {
            Ok(writes) => writes,
            Err(error) => {
                tracing::info!(transaction=%acceptance.transaction, %error, "gift acceptance terms invalidated");
                return Ok(false);
            }
        };
        Ok(t.transaction == acceptance.transaction
            && GiftAcceptance::payload_hash(
                acceptance.kind,
                acceptance.giving,
                &serde_json::to_string(&writes)?,
            ) == acceptance.writes_hash
            && t.accepted[side]
            && t.players[1 - side] == acceptance.peer_player
            && p.character.revision == acceptance.own.revision
            && self.players.get(&acceptance.peer_player).is_some_and(|q| {
                q.character.account == acceptance.peer.account
                    && q.character.id == acceptance.peer.character
                    && q.character.name == acceptance.peer_name
                    && q.character.revision == acceptance.peer.revision
            }))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn autonomous_gift(
        &mut self,
        id: i32,
        session: [i32; 3],
        peer: i32,
        peer_binding: (i32, String),
        giving: bool,
        kind: i32,
        action: TradeAction,
    ) -> Result<GiftOutcome> {
        let p = self.players.get(&id).context("gift actor missing")?;
        ensure!(
            p.controller == Controller::Autonomous && session[1..] == [id, p.character.id],
            "gift session/controller changed"
        );
        let q = self
            .players
            .get(&peer)
            .context("gift recipient unavailable")?;
        ensure!(
            p.known.contains(&peer) && p.pos.distance(q.pos) < 2.,
            "gift contact out of reach"
        );
        ensure!(
            q.character.account == peer_binding.0 && q.character.name == peer_binding.1,
            "gift observed counterparty binding changed"
        );
        let peer_name = q.character.name.clone();
        let peer_id = peer;
        match action {
            TradeAction::Request { name } => {
                ensure!(name == peer_name, "gift request names another contact");
                self.request_trade(id, name)?;
            }
            TradeAction::Change { offer } => {
                let key = self.trade_key(id).context("gift trade missing")?;
                let t = &self.trades[&key];
                ensure!(
                    t.players.contains(&peer) && t.deliveries == [None, None],
                    "gift trade belongs to another transaction"
                );
                ensure!(
                    offer.iter().filter(|b| **b).count() == usize::from(giving)
                        && offer.iter().enumerate().all(|(slot, b)| {
                            !*b || (slot >= 4 && p.character.items[slot] == kind)
                        }),
                    "gift offer differs from bound kind/direction"
                );
                self.change_trade(id, offer)?;
            }
            TradeAction::Accept { mine, theirs } => {
                let key = self.trade_key(id).context("gift trade missing")?;
                let t = &self.trades[&key];
                ensure!(
                    t.players.contains(&peer) && t.deliveries == [None, None],
                    "gift trade belongs to another transaction"
                );
                let side = usize::from(t.players[1] == id);
                let writes = self.gift_writes(t, side, kind, giving)?;
                let own = GiftParticipant {
                    account: p.character.account,
                    character: p.character.id,
                    revision: p.character.revision,
                };
                let peer = GiftParticipant {
                    account: q.character.account,
                    character: q.character.id,
                    revision: q.character.revision,
                };
                let writes_hash =
                    GiftAcceptance::payload_hash(kind, giving, &serde_json::to_string(&writes)?);
                let transaction = t.transaction.clone();
                let plan = self.accept_trade(id, mine, theirs)?;
                let acceptance = GiftAcceptance {
                    transaction,
                    session,
                    own,
                    peer,
                    peer_player: peer_id,
                    peer_name,
                    giving,
                    kind,
                    writes_hash,
                };
                return Ok(GiftOutcome {
                    plan,
                    acceptance: Some(acceptance),
                });
            }
            TradeAction::Cancel => {
                self.cancel_trade(id, "Gift declined or contact changed.");
            }
        }
        Ok(GiftOutcome::default())
    }
    pub(crate) fn autonomous_incoming_trade(
        &mut self,
        id: i32,
        session: [i32; 3],
        peer: i32,
        binding: (i32, String),
        action: TradeAction,
        quote: Option<[crate::bots::pursuits::market::Goods; 2]>,
    ) -> Result<IncomingTradeOutcome> {
        let p = self.players.get(&id).context("incoming trader missing")?;
        ensure!(
            p.controller == Controller::Autonomous && session[1..] == [id, p.character.id],
            "incoming trade controller/session changed"
        );
        if matches!(action, TradeAction::Cancel) {
            self.cancel_trade(id, "Incoming exchange declined or contact changed.");
            return Ok(IncomingTradeOutcome::default());
        }
        self.trade_ready(id)?;
        self.trade_ready(peer)?;
        let q = &self.players[&peer];
        ensure!(
            self.template_id() == Some("nexus")
                && p.known.contains(&peer)
                && p.pos.distance(q.pos) < 2.
                && q.character.account == binding.0
                && q.character.name == binding.1,
            "incoming trade observed contact/world changed"
        );
        let market_pair = (q.controller == Controller::Autonomous).then(|| {
            let mut accounts = [p.character.account, q.character.account];
            accounts.sort_unstable();
            accounts
        });
        ensure!(
            market_pair.is_none_or(|pair| self
                .recent_market_pairs
                .get(&pair)
                .is_none_or(|until| self.now >= *until)),
            "autonomous market pair has a recent committed exchange"
        );
        let quote = quote.context("incoming exchange has no inventory-bound quote")?;
        ensure!(
            quote
                .iter()
                .all(|g| (0..=65535).contains(&g.kind) && (1..=8).contains(&g.quantity))
                && quote[0].kind != quote[1].kind,
            "invalid incoming exchange quantities"
        );
        let matches =
            |items: &[i32], mask: &[bool; 12], goods: &crate::bots::pursuits::market::Goods| {
                mask.iter().filter(|b| **b).count() == usize::from(goods.quantity)
                    && mask
                        .iter()
                        .enumerate()
                        .all(|(i, b)| !*b || (i >= 4 && items[i] == goods.kind))
            };
        match action {
            TradeAction::Request { name } => {
                ensure!(
                    name == binding.1
                        && p.character
                            .items
                            .iter()
                            .skip(4)
                            .filter(|k| **k == quote[0].kind)
                            .count()
                            >= usize::from(quote[0].quantity),
                    "incoming exchange request stock changed"
                );
                self.request_trade(id, name)?;
            }
            TradeAction::Change { offer } => {
                let key = self.trade_key(id).context("incoming trade missing")?;
                ensure!(
                    self.trades[&key].players.contains(&peer)
                        && self.trades[&key].deliveries == [None, None],
                    "incoming exchange belongs to another counterparty or installment"
                );
                ensure!(
                    matches(&p.character.items, &offer, &quote[0]),
                    "own offer differs from market quote"
                );
                self.change_trade(id, offer)?;
            }
            TradeAction::Accept { mine, theirs } => {
                let key = self.trade_key(id).context("incoming trade missing")?;
                let t = &self.trades[&key];
                let side = usize::from(t.players[1] == id);
                ensure!(
                    t.players.contains(&peer)
                        && t.deliveries == [None, None]
                        && matches(&t.items[side], &mine, &quote[0])
                        && crate::bots::pursuits::market::pays(
                            &self.content,
                            &quote[1],
                            &t.items[1 - side],
                            &theirs
                        ),
                    "window goods differ from inventory-bound market quote"
                );
                ensure!(
                    market_pair.is_none()
                        || t.items[1 - side]
                            .iter()
                            .zip(theirs)
                            .all(|(kind, selected)| !selected || *kind != quote[0].kind),
                    "autonomous market exchange cannot give and receive the same goods"
                );
                let inventories = exchanged_items(&t.items, &t.offers)?;
                let witness = crate::store::TradeWitness {
                    transaction: t.transaction.clone(),
                    writes: t
                        .players
                        .iter()
                        .enumerate()
                        .map(|(i, id)| {
                            let ch = &self.players[id].character;
                            InventoryWrite {
                                id: ch.id,
                                account: ch.account,
                                revision: ch.revision,
                                items: inventories[i].clone(),
                            }
                        })
                        .collect(),
                };
                let plan = self.accept_trade_with_market_pair(id, mine, theirs, market_pair)?;
                return Ok(IncomingTradeOutcome {
                    plan,
                    witness: Some(witness),
                });
            }
            TradeAction::Cancel => unreachable!(),
        }
        Ok(IncomingTradeOutcome::default())
    }
    pub fn script_trade(&mut self, id: i32, action: TradeAction) -> Result<Option<TradePlan>> {
        ensure!(
            self.players
                .get(&id)
                .context("script trader missing")?
                .controller
                == Controller::Qa,
            "trade control requires a script-owned player"
        );
        if let Some(key) = self.trade_key(id) {
            ensure!(
                self.trades[&key]
                    .players
                    .iter()
                    .all(|id| self.players[id].controller == Controller::Qa),
                "trade control cannot change a browser player's trade"
            );
        }
        match action {
            TradeAction::Request { name } => {
                ensure!(
                    self.players
                        .values()
                        .any(|p| p.character.name == name && p.controller == Controller::Qa),
                    "script trade target must be script-owned"
                );
                self.request_trade(id, name)?;
            }
            TradeAction::Change { offer } => self.change_trade(id, offer)?,
            TradeAction::Accept { mine, theirs } => return self.accept_trade(id, mine, theirs),
            TradeAction::Cancel => {
                self.cancel_trade(id, "Trade cancelled.");
            }
        }
        Ok(None)
    }
    pub(crate) fn has_active_trade(&self, id: i32) -> bool {
        self.trade_key(id).is_some()
    }
    pub(super) fn trade_key(&self, id: i32) -> Option<i32> {
        self.trades
            .iter()
            .find(|(_, trade)| trade.players.contains(&id))
            .map(|(key, _)| *key)
    }
    fn trade_ready(&self, id: i32) -> Result<()> {
        let p = self.players.get(&id).context("trade player missing")?;
        ensure!(
            p.persistence_failure.is_none(),
            "trade player busy, dead, departing or quarantined"
        );
        ensure!(
            p.active() && p.live_actions_unlocked(),
            controller("trade player busy, dead, departing or quarantined")
        );
        Ok(())
    }
    fn trade_accounts(&self, players: [i32; 2]) -> [i32; 2] {
        players.map(|id| self.players[&id].character.account)
    }
    fn tradeable(&self, id: i32, slot: usize) -> Result<bool> {
        let item = self.players[&id].character.items[slot];
        Ok(slot >= 4 && item >= 0 && !self.content.get(u16::try_from(item)?)?.soulbound)
    }
    fn trade_items(&self, out: &mut Writer, id: i32) -> Result<()> {
        let p = &self.players[&id];
        let slots = &self.content.get(p.character.class)?.slots;
        ensure!(
            slots.len() == 12 && p.character.items.len() == 12,
            "invalid trade inventory shape"
        );
        out.i16(12);
        for (slot, item) in p.character.items.iter().enumerate() {
            out.i32(*item)
                .i32(slots[slot])
                .u8(u8::from(self.tradeable(id, slot)?))
                .u8(0);
        }
        Ok(())
    }
    pub fn request_trade(&mut self, id: i32, name: String) -> Result<()> {
        ensure!(
            !name.is_empty() && name.len() <= 16,
            controller("invalid trade target name")
        );
        self.trade_ready(id)?;
        ensure!(self.trade_key(id).is_none(), controller("already trading"));
        // Trades resolve names in this world, not melee range: https://github.com/trapped/rotmg_svr/blob/593e490803fe0ad168ead408cacd5287d778acfe/wServer/realm/entities/player/Player.Trade.cs#L42-L75
        let targets: Vec<_> = self
            .players
            .iter()
            .filter(|(_, p)| p.character.name == name)
            .map(|(id, _)| *id)
            .collect();
        ensure!(
            targets.len() == 1 && targets[0] != id,
            controller("trade target missing, ambiguous or self")
        );
        let target = targets[0];
        self.trade_ready(target)?;
        ensure!(
            self.trade_key(target).is_none(),
            controller("target already trading")
        );
        if self
            .trade_requests
            .get(&target)
            .is_some_and(|(to, expires)| *to == id && *expires > self.now)
        {
            let players = [id, target];
            let mut starts = Vec::new();
            for (mine, theirs) in [(id, target), (target, id)] {
                let mut out = Writer::new();
                self.trade_items(&mut out, mine)?;
                out.utf(&self.players[&theirs].character.name);
                self.trade_items(&mut out, theirs)?;
                starts.push((mine, out.0));
            }
            self.trade_requests
                .retain(|from, (to, _)| !players.contains(from) && !players.contains(to));
            self.trades.insert(
                id,
                Trade {
                    transaction: format!("{:032x}", rand::random::<u128>()),
                    deliveries: [None, None],
                    players,
                    items: players.map(|id| self.players[&id].character.items.clone()),
                    offers: [[false; 12]; 2],
                    accepted: [false; 2],
                    ready: self.clock.now() + Duration::from_millis(3000),
                    settlement: Settlement::Negotiating,
                },
            );
            for (mine, body) in starts {
                send(&self.players[&mine], 67, body);
            }
            tracing::info!(player = id, partner = target, accounts = ?self.trade_accounts(players), "native trade started");
        } else {
            self.trade_requests.insert(id, (target, self.now + 20_000));
            let mut out = Writer::new();
            out.utf(&self.players[&id].character.name);
            send(&self.players[&target], 61, out.0);
            // The requester needs a separate confirmation: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.Trade.cs#L85-L94
            let notice = chat_info(&format!("You have sent a trade request to {name}!"));
            send(&self.players[&id], notice.id, notice.body);
            tracing::info!(
                player = id,
                partner = target,
                accounts = ?self.trade_accounts([id, target]),
                "reciprocal trade request sent"
            );
        }
        Ok(())
    }
    pub fn cancel_trade(&mut self, id: i32, reason: &str) -> bool {
        self.trade_requests
            .retain(|from, (to, _)| *from != id && *to != id);
        let Some(key) = self.trade_key(id) else {
            return false;
        };
        if self.trades[&key].settlement == Settlement::Committing {
            tracing::info!(player=id,accounts=?self.trade_accounts(self.trades[&key].players),%reason,"trade cancellation deferred until atomic commit finishes");
            return false;
        }
        let trade = self.trades.remove(&key).unwrap();
        for player in trade.players {
            let mut out = Writer::new();
            // Internal reasons stay in logs; players see the original server's text.
            out.i32(1).utf("Trade canceled!");
            send(&self.players[&player], 12, out.0);
        }
        tracing::info!(players=?trade.players,accounts=?self.trade_accounts(trade.players),%reason,"trade cancelled without inventory mutation");
        true
    }
    pub fn change_trade(&mut self, id: i32, values: [bool; 12]) -> Result<()> {
        let key = self
            .trade_key(id)
            .ok_or_else(|| controller("no active trade"))?;
        ensure!(
            self.trades[&key].settlement != Settlement::Committing,
            "trade commit pending"
        );
        self.trade_ready(id)?;
        let side = self.trades[&key]
            .players
            .iter()
            .position(|p| *p == id)
            .unwrap();
        for (slot, selected) in values.iter().enumerate() {
            ensure!(
                !selected || self.tradeable(id, slot)?,
                controller("empty, equipped or Soulbound trade offer")
            );
        }
        let trade = self.trades.get_mut(&key).unwrap();
        ensure!(
            self.players[&id].character.items == trade.items[side],
            "trade inventory changed"
        );
        trade.offers[side] = values;
        trade.accepted = [false; 2];
        trade.settlement = Settlement::Negotiating;
        trade.deliveries = [None, None];
        trade.ready = self.clock.now() + Duration::from_millis(3000);
        let other = trade.players[1 - side];
        let mut out = Writer::new();
        offer(&mut out, &values);
        send(&self.players[&other], 23, out.0);
        Ok(())
    }
    pub fn accept_trade(
        &mut self,
        id: i32,
        mine: [bool; 12],
        theirs: [bool; 12],
    ) -> Result<Option<TradePlan>> {
        self.accept_trade_with_market_pair(id, mine, theirs, None)
    }
    fn accept_trade_with_market_pair(
        &mut self,
        id: i32,
        mine: [bool; 12],
        theirs: [bool; 12],
        market_pair: Option<[i32; 2]>,
    ) -> Result<Option<TradePlan>> {
        let key = self
            .trade_key(id)
            .ok_or_else(|| controller("no active trade"))?;
        let trade = &self.trades[&key];
        ensure!(
            trade.settlement != Settlement::Committing,
            "trade commit pending or offer settling"
        );
        ensure!(
            self.clock.now() >= trade.ready,
            controller("trade commit pending or offer settling")
        );
        let side = trade.players.iter().position(|p| *p == id).unwrap();
        ensure!(
            mine == trade.offers[side] && theirs == trade.offers[1 - side],
            controller("stale trade acceptance")
        );
        self.validate_trade_inventories(trade)?;
        if matches!(trade.settlement, Settlement::WaitingForSaves { .. }) {
            return Ok(None);
        }
        let trade = self.trades.get_mut(&key).unwrap();
        trade.accepted[side] = true;
        let other = trade.players[1 - side];
        let mut out = Writer::new();
        offer(&mut out, &trade.offers[1 - side]);
        offer(&mut out, &trade.offers[side]);
        send(&self.players[&other], 18, out.0);
        if !trade.accepted.iter().all(|accepted| *accepted) {
            return Ok(None);
        }
        self.reserve_accepted_trade(key, market_pair)
    }
    fn validate_trade_inventories(&self, trade: &Trade) -> Result<()> {
        for (index, player) in trade.players.iter().enumerate() {
            self.trade_ready(*player)?;
            ensure!(
                self.players[player].character.items == trade.items[index],
                "trade inventory changed"
            );
        }
        Ok(())
    }
    fn reserve_accepted_trade(
        &mut self,
        key: i32,
        market_pair: Option<[i32; 2]>,
    ) -> Result<Option<TradePlan>> {
        let trade = &self.trades[&key];
        let delivery = trade.deliveries.iter().flatten().next().cloned();
        if let Some(delivery) = &delivery {
            ensure!(
                delivery.terms.expires > crate::bots::pursuits::market::now(),
                "market installment expired before mutual native acceptance"
            );
            for index in 0..2 {
                let p = &self.players[&trade.players[index]];
                ensure!(
                    p.controller != Controller::Autonomous
                        || trade.deliveries[index].as_ref() == Some(delivery),
                    "autonomous installment consents differ"
                );
                let side = delivery
                    .terms
                    .accounts
                    .iter()
                    .position(|a| *a == p.character.account)
                    .context("installment counterparty changed")?;
                let offered = trade.items[index]
                    .iter()
                    .zip(trade.offers[index])
                    .filter(|(_, selected)| *selected)
                    .map(|(k, _)| *k)
                    .collect::<Vec<_>>();
                ensure!(
                    offered.len() == delivery.quantities[side] as usize
                        && offered
                            .iter()
                            .all(|k| *k == delivery.terms.goods[side].kind),
                    "native offered goods differ from negotiated installment"
                );
            }
        }
        let transaction = trade.transaction.clone();
        let players = trade.players;
        let inventories = exchanged_items(&trade.items, &trade.offers)?;
        // The exchange advances both revisions; a progress writer can still require either old revision.
        if players.iter().any(|id| self.players[id].save_in_flight()) {
            self.trades.get_mut(&key).unwrap().settlement =
                Settlement::WaitingForSaves { market_pair };
            return Ok(None);
        }
        let plans = [
            self.plan(players[0], inventories[0].clone(), None)?,
            self.plan(players[1], inventories[1].clone(), None)?,
        ];
        for player in players {
            self.players.get_mut(&player).unwrap().pending = true;
        }
        self.trades.get_mut(&key).unwrap().settlement = Settlement::Committing;
        Ok(Some(TradePlan {
            key,
            plans,
            transaction,
            delivery,
            market_pair,
        }))
    }
    pub(crate) fn ready_queued_trades(&self) -> impl Iterator<Item = (i32, [(i32, i32); 2])> + '_ {
        self.trades
            .iter()
            .filter(|(_, trade)| {
                // Acquire both account claims only after their character writes have published.
                matches!(trade.settlement, Settlement::WaitingForSaves { .. })
                    && trade.players.iter().all(|id| {
                        let p = &self.players[id];
                        p.active() && !p.save_in_flight()
                    })
            })
            .map(|(&key, trade)| {
                (
                    key,
                    trade
                        .players
                        .map(|id| (self.players[&id].character.account, id)),
                )
            })
    }
    pub(crate) fn reserve_queued_trade(
        &mut self,
        key: i32,
        players: [i32; 2],
    ) -> Option<TradePlan> {
        let trade = self.trades.get(&key)?;
        let Settlement::WaitingForSaves { market_pair } = trade.settlement else {
            return None;
        };
        if trade.players != players {
            return None;
        }
        match self
            .validate_trade_inventories(trade)
            .and_then(|()| self.reserve_accepted_trade(key, market_pair))
        {
            Ok(plan) => plan,
            Err(error) => {
                self.cancel_trade(key, &format!("Queued trade could not settle: {error:#}"));
                None
            }
        }
    }
    pub fn finish_trade(&mut self, plan: TradePlan, result: Result<Vec<i32>>) -> Result<()> {
        let result = result.and_then(|revisions| {
            ensure!(
                revisions.len() == 2
                    && self
                        .trades
                        .get(&plan.key)
                        .context("reserved trade missing")?
                        .settlement
                        == Settlement::Committing,
                "trade completion shape or state mismatch"
            );
            for (index, write) in plan.plans.iter().enumerate() {
                let p = self
                    .players
                    .get(&write.player)
                    .context("reserved trade participant missing")?;
                // An XP save holding the old revision is not an exchange reservation.
                ensure!(
                    p.pending
                        && !p.progress_started
                        && p.character.revision == write.revision
                        && p.character.id == write.character
                        && p.character.account == write.account
                        && write.revision.checked_add(1) == Some(revisions[index]),
                    "reserved trade owner or revision changed"
                );
            }
            Ok(revisions)
        });
        let revisions = match result {
            Ok(revisions) => revisions,
            Err(error) => {
                for write in &plan.plans {
                    if let Some(p) = self.players.get_mut(&write.player) {
                        p.quarantine(write.player, format!("{error:#}"));
                    }
                }
                return Err(error);
            }
        };
        for (index, write) in plan.plans.into_iter().enumerate() {
            let p = self.players.get_mut(&write.player).unwrap();
            p.character.items = write.items;
            p.character.revision = revisions[index];
            p.pending = false;
        }
        let trade = self.trades.remove(&plan.key).unwrap();
        for player in trade.players {
            let mut out = Writer::new();
            out.i32(0).utf("Trade successful.");
            send(&self.players[&player], 12, out.0);
        }
        if let Some(pair) = plan.market_pair {
            self.recent_market_pairs
                .retain(|_, until| *until > self.now);
            self.recent_market_pairs
                .insert(pair, self.now + 60 * 60_000);
            let goods = [0, 1].map(|side| {
                trade.items[side]
                    .iter()
                    .zip(trade.offers[side])
                    .filter_map(|(kind, selected)| selected.then_some(*kind))
                    .collect::<Vec<_>>()
            });
            tracing::info!(?pair, players=?trade.players, ?goods, "autonomous market exchange committed");
        }
        tracing::info!(players=?trade.players,accounts=?self.trade_accounts(trade.players),revisions=?revisions,"two-owner inventory exchange committed");
        Ok(())
    }
    pub(super) fn trade_step(&mut self) {
        let (players, now) = (&self.players, self.now);
        self.trade_requests.retain(|player, (partner, expires)| {
            let pending = *expires > now;
            if !pending {
                let accounts = [player, partner].map(|id| players[id].character.account);
                tracing::info!(
                    player,
                    partner,
                    ?accounts,
                    "trade request expired unanswered"
                );
            }
            pending
        });
        let interrupted: Vec<_> = self
            .trades
            .values()
            .filter(|t| {
                t.settlement != Settlement::Committing
                    && t.players.iter().any(|id| !self.players[id].active())
            })
            .map(|t| t.players[0])
            .collect();
        for id in interrupted {
            self.cancel_trade(id, "Trade interrupted by departure or death.");
        }
    }
}
#[cfg(test)]
mod community_tests {
    use super::*;
    use crate::store::{InventoryWrite, Store};
    use TradeAction::{Accept, Change, Request};

    impl World {}
    async fn fixture() -> (World, Store, [i32; 2], [mpsc::Receiver<Packet>; 2]) {
        let content = Arc::new(crate::world::test_content());
        let store = Store::open(std::path::Path::new(":memory:"), &content).unwrap();
        let map =
            Arc::new(Map::load(std::path::Path::new("data/tutorial.wmap"), &content).unwrap());
        let mut w = World::new(content, map).unwrap();
        let mut players = Vec::new();
        let mut receivers = Vec::new();
        for guid in ["trade-a", "trade-b"] {
            let account = store.list(guid.into()).await.unwrap();
            let character = store
                .create(account.id, w.content.get(crate::content::WIZARD).unwrap())
                .await
                .unwrap();
            let (packets, receiver) = mpsc::channel(64);
            let (lost, _) = watch::channel(None);
            players.push(w.enter(character, Some(Output { packets, lost })).unwrap());
            receivers.push(receiver);
        }
        let ids = [players[0], players[1]];
        let plan = w
            .swap(
                ids[1],
                Slot {
                    object: ids[1],
                    slot: 0,
                    kind: 0xa97,
                },
                Slot {
                    object: ids[1],
                    slot: 5,
                    kind: -1,
                },
            )
            .unwrap();
        let revision = store
            .exchange(
                vec![InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                }],
                vec![],
            )
            .await
            .unwrap()[0];
        w.finish_inventory(plan, Ok(revision)).unwrap();
        let mut receivers: [mpsc::Receiver<Packet>; 2] = receivers.try_into().ok().unwrap();
        for r in &mut receivers {
            while r.try_recv().is_ok() {}
        }
        (w, store, ids, receivers)
    }
    fn start(w: &mut World, players: [i32; 2]) {
        w.request_trade(players[0], w.players[&players[1]].character.name.clone())
            .unwrap();
        w.request_trade(players[1], w.players[&players[0]].character.name.clone())
            .unwrap();
    }
    async fn offers(w: &mut World, players: [i32; 2]) -> [[bool; 12]; 2] {
        let mut offers = [[false; 12]; 2];
        offers[0][4] = true;
        offers[1][5] = true;
        w.change_trade(players[0], offers[0]).unwrap();
        w.change_trade(players[1], offers[1]).unwrap();
        tokio::time::sleep(Duration::from_millis(3050)).await;
        offers
    }
    fn writes(plan: &TradePlan) -> Vec<InventoryWrite> {
        plan.plans
            .iter()
            .map(|p| InventoryWrite {
                id: p.character,
                account: p.account,
                revision: p.revision,
                items: p.items.clone(),
            })
            .collect()
    }

    fn gift_action(
        w: &mut World,
        actor: i32,
        peer: i32,
        kind: i32,
        giving: bool,
        action: TradeAction,
    ) -> Result<GiftOutcome> {
        let session = [-2, actor, w.players[&actor].character.id];
        let binding = (
            w.players[&peer].character.account,
            w.players[&peer].character.name.clone(),
        );
        w.autonomous_gift(actor, session, peer, binding, giving, kind, action)
    }
    fn gift_start(w: &mut World, actor: i32, peer: i32, kind: i32, giving: bool) {
        w.players.get_mut(&actor).unwrap().controller = Controller::Autonomous;
        w.updates(actor, true).unwrap();
        w.request_trade(peer, w.players[&actor].character.name.clone())
            .unwrap();
        let name = w.players[&peer].character.name.clone();
        gift_action(w, actor, peer, kind, giving, Request { name }).unwrap();
    }

    #[tokio::test]
    async fn gift_kind_health_and_held_equipment_require_exact_committed_witness() {
        for (kind, slot, giving) in [(0xa22, 4, true), (0xa97, 5, true), (0xa97, 5, false)] {
            let (mut w, store, ids, _receivers) = fixture().await;
            let [recipient, donor] = ids;
            let (actor, peer) = if giving {
                (donor, recipient)
            } else {
                (recipient, donor)
            };
            assert_eq!(w.players[&donor].character.items[slot], kind);
            let item = w.content.get(kind as u16).unwrap();
            if kind == 0xa97 {
                assert!(
                    w.content
                        .get(w.players[&recipient].character.class)
                        .unwrap()
                        .slots[..4]
                        .contains(&item.slot_type)
                );
            }
            let gift = |w: &mut World, kind, giving, action| {
                gift_action(w, actor, peer, kind, giving, action)
            };
            let before = ids.map(|id| w.players[&id].character.items.clone());
            gift_start(&mut w, actor, peer, kind, giving);
            let mut offered = [false; 12];
            offered[slot] = true;
            let (mine, theirs) = if giving {
                (offered, [false; 12])
            } else {
                ([false; 12], offered)
            };
            gift(&mut w, kind, giving, Change { offer: mine }).unwrap();
            w.change_trade(peer, theirs).unwrap();
            assert!(gift(&mut w, kind, giving, Accept { mine, theirs }).is_err());
            let key = w.trade_key(actor).unwrap();
            w.trades.get_mut(&key).unwrap().ready = w.clock.now();
            let outcome = gift(&mut w, kind, giving, Accept { mine, theirs }).unwrap();
            assert!(outcome.plan.is_none());
            let witness = outcome.acceptance.unwrap();
            assert_eq!((witness.kind, witness.giving), (kind, giving));
            assert!(w.gift_acceptance_current(&witness).unwrap());
            assert!(!store.gift_committed(witness.clone()).await.unwrap());
            let mut substitutions = Vec::new();
            for field in 0..9 {
                let mut bad = witness.clone();
                match field {
                    0 => bad.kind ^= 1,
                    1 => bad.giving = !bad.giving,
                    2 => bad.writes_hash[0] ^= 1,
                    3 => bad.peer.account += 1,
                    4 => bad.peer.character += 1,
                    5 => bad.peer.revision += 1,
                    6 => bad.peer_name.push('x'),
                    7 => bad.peer_player += 100,
                    _ => bad.transaction = "0".repeat(32),
                }
                assert!(!w.gift_acceptance_current(&bad).unwrap());
                substitutions.push(bad);
            }
            let mut bad = witness.clone();
            bad.session[2] += 1;
            assert!(w.gift_acceptance_current(&bad).is_err());
            let mut bad = witness.clone();
            bad.own.account += 100;
            assert!(w.gift_acceptance_current(&bad).is_err());
            let plan = w.accept_trade(peer, theirs, mine).unwrap().unwrap();
            assert_eq!(before, ids.map(|id| w.players[&id].character.items.clone()));
            assert!(!store.gift_committed(witness.clone()).await.unwrap());
            let writes = writes(&plan);
            let revisions = store
                .exchange_trade(plan.transaction.clone(), writes.clone(), None)
                .await
                .unwrap();
            assert!(store.gift_committed(witness.clone()).await.unwrap());
            for bad in substitutions.into_iter().take(6) {
                assert!(store.gift_committed(bad).await.is_err());
            }
            assert_eq!(
                store
                    .exchange_trade(plan.transaction.clone(), writes, None)
                    .await
                    .unwrap(),
                revisions
            );
            w.finish_trade(plan, Ok(revisions)).unwrap();
            assert!(!w.gift_acceptance_current(&witness).unwrap());
            assert!(store.gift_committed(witness.clone()).await.unwrap());
            assert!(store.gift_committed(witness).await.unwrap());
            assert_eq!(w.players[&donor].character.items[slot], -1);
            assert_eq!(w.players[&recipient].character.items[5], kind);
            assert_eq!(
                w.players[&recipient]
                    .character
                    .items
                    .iter()
                    .filter(|k| **k == kind)
                    .count(),
                before[0].iter().filter(|k| **k == kind).count() + 1
            );
            for id in ids {
                let ch = &w.players[&id].character;
                let saved = store.load(ch.account, ch.id).await.unwrap();
                assert_eq!(
                    (saved.revision, saved.items),
                    (ch.revision, ch.items.clone())
                );
            }
        }
    }

    #[tokio::test]
    async fn gift_kind_rejects_changed_goods_quantity_reciprocal_and_stale_acceptance() {
        let (mut w, store, [peer, actor], _receivers) = fixture().await;
        let empty = [false; 12];
        let gift =
            |w: &mut World, kind, giving, action| gift_action(w, actor, peer, kind, giving, action);
        let accept = |w: &mut World, kind, giving, mine, theirs| {
            gift(w, kind, giving, Accept { mine, theirs })
        };
        gift_start(&mut w, actor, peer, 0xa97, true);
        let mut mine = [false; 12];
        mine[5] = true;
        for (kind, giving, offer) in [
            (0xa22, true, mine),
            (0xa97, false, mine),
            (0xa97, true, [false; 12]),
        ] {
            assert!(gift(&mut w, kind, giving, Change { offer }).is_err());
        }
        let mut equipped = [false; 12];
        equipped[1] = true;
        assert!(gift(&mut w, 0xa2e, true, Change { offer: equipped }).is_err());
        gift(&mut w, 0xa97, true, Change { offer: mine }).unwrap();
        let key = w.trade_key(actor).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        assert!(accept(&mut w, 0xa22, true, mine, empty).is_err());
        assert!(accept(&mut w, 0xa97, false, mine, empty).is_err());
        let witness = accept(&mut w, 0xa97, true, mine, empty)
            .unwrap()
            .acceptance
            .unwrap();
        let mut reciprocal = [false; 12];
        reciprocal[4] = true;
        w.change_trade(peer, reciprocal).unwrap();
        assert!(!w.gift_acceptance_current(&witness).unwrap());
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        assert!(accept(&mut w, 0xa97, true, mine, reciprocal).is_err());
        w.change_trade(peer, [false; 12]).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        assert!(accept(&mut w, 0xa97, true, mine, reciprocal).is_err());
        let mut multiple = mine;
        multiple[4] = true;
        assert!(gift(&mut w, 0xa97, true, Change { offer: multiple }).is_err());
        w.change_trade(actor, multiple).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        assert!(accept(&mut w, 0xa97, true, multiple, empty).is_err());
        assert!(!store.gift_committed(witness).await.unwrap());
        assert!(w.cancel_trade(actor, "fixture complete"));
    }

    #[tokio::test]
    async fn gift_kind_rejects_unsafe_items_and_market_installments() {
        use crate::bots::pursuits::market::{Goods, Terms};
        let (mut w, _store, [peer, actor], _receivers) = fixture().await;
        let empty = [false; 12];
        let gift =
            |w: &mut World, kind, giving, action| gift_action(w, actor, peer, kind, giving, action);
        let accept = |w: &mut World, kind, giving, mine, theirs| {
            gift(w, kind, giving, Accept { mine, theirs })
        };
        gift_start(&mut w, actor, peer, 0xa97, true);
        let mut mine = [false; 12];
        mine[5] = true;
        gift(&mut w, 0xa97, true, Change { offer: mine }).unwrap();
        let key = w.trade_key(actor).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        for restriction in 0..3 {
            let content = Arc::make_mut(&mut w.content);
            let item = content.objects.get_mut(&0xa97).unwrap();
            item.soulbound = restriction == 0;
            item.unsupported_equipment = restriction == 1;
            item.resurrects = restriction == 2;
            assert!(accept(&mut w, 0xa97, true, mine, empty).is_err());
        }
        Arc::make_mut(&mut w.content)
            .objects
            .get_mut(&0xa97)
            .unwrap()
            .resurrects = false;
        let delivery = Terms {
            version: 1,
            accounts: [
                w.players[&actor].character.account,
                w.players[&peer].character.account,
            ],
            names: [
                w.players[&actor].character.name.clone(),
                w.players[&peer].character.name.clone(),
            ],
            goods: [
                Goods {
                    kind: 0xa97,
                    quantity: 1,
                },
                Goods {
                    kind: 0xa22,
                    quantity: 1,
                },
            ],
            meeting: [-2, 1, 1],
            expires: crate::bots::pursuits::market::now() + 60,
            batch: 1,
        }
        .delivery(0)
        .unwrap();
        w.trades.get_mut(&key).unwrap().deliveries[0] = Some(delivery.clone());
        assert!(gift(&mut w, 0xa97, true, Change { offer: mine }).is_err());
        assert!(accept(&mut w, 0xa97, true, mine, empty).is_err());
        assert_eq!(w.trades[&key].deliveries[0], Some(delivery));
    }

    #[tokio::test]
    async fn autonomous_market_rejects_same_kind_currency_on_both_sides() {
        use crate::bots::pursuits::market::Goods;
        let (mut w, _, ids, _) = fixture().await;
        w.name = "Nexus".into();
        w.xml.template = Some("nexus".into());
        let [id, peer] = ids;
        let mut speed = [false; 12];
        speed[4..8].fill(true);
        for id in ids {
            let player = w.players.get_mut(&id).unwrap();
            player.controller = Controller::Autonomous;
            player.character.items[4..8].fill(0xa21);
        }
        w.updates(id, true).unwrap();
        start(&mut w, ids);
        for id in ids {
            w.change_trade(id, speed).unwrap();
        }
        let s = [-2, id, w.players[&id].character.id];
        let seller = &w.players[&peer].character;
        let result = w.autonomous_incoming_trade(
            id,
            s,
            peer,
            (seller.account, seller.name.clone()),
            TradeAction::Accept {
                mine: speed,
                theirs: speed,
            },
            Some([
                Goods {
                    kind: 0xa21,
                    quantity: 4,
                },
                Goods {
                    kind: 0xa20,
                    quantity: 1,
                },
            ]),
        );
        assert_eq!(
            result.err().unwrap().to_string(),
            "autonomous market exchange cannot give and receive the same goods"
        );
    }

    #[tokio::test]
    async fn incoming_market_window_exchange_requires_real_payment_and_commits_durable_receipt() {
        use crate::bots::pursuits::market::Goods;
        let (mut w, store, ids, _) = fixture().await;
        for (side, id) in ids.into_iter().enumerate() {
            let mut items = w.players[&id].character.items.clone();
            items[4..].fill(-1);
            if side == 0 {
                // A LIFE overpays the quoted DEF.
                items[4] = 0xae9;
            } else {
                items[4..8].fill(0xa21);
            }
            let plan = w.plan(id, items, None).unwrap();
            w.players.get_mut(&id).unwrap().pending = true;
            let revision = store
                .exchange(
                    vec![InventoryWrite {
                        id: plan.character,
                        account: plan.account,
                        revision: plan.revision,
                        items: plan.items.clone(),
                    }],
                    vec![],
                )
                .await
                .unwrap()[0];
            w.finish_inventory(plan, Ok(revision)).unwrap();
        }
        w.name = "Nexus".into();
        w.xml.template = Some("nexus".into());
        w.players.get_mut(&ids[1]).unwrap().controller = Controller::Autonomous;
        w.updates(ids[1], true).unwrap();
        let session = [-2, ids[1], w.players[&ids[1]].character.id];
        let binding = (
            w.players[&ids[0]].character.account,
            w.players[&ids[0]].character.name.clone(),
        );
        let quote = Some([
            Goods {
                kind: 0xa21,
                quantity: 4,
            },
            Goods {
                kind: 0xa20,
                quantity: 1,
            },
        ]);
        let request = || TradeAction::Request {
            name: binding.1.clone(),
        };
        assert!(
            w.autonomous_incoming_trade(ids[1], session, ids[0], binding.clone(), request(), None)
                .is_err()
        );
        w.request_trade(ids[0], w.players[&ids[1]].character.name.clone())
            .unwrap();
        w.autonomous_incoming_trade(
            ids[1],
            session,
            ids[0],
            binding.clone(),
            request(),
            quote.clone(),
        )
        .unwrap();
        let mut mine = [false; 12];
        mine[4..8].fill(true);
        let mut theirs = [false; 12];
        theirs[4] = true;
        assert!(
            w.autonomous_incoming_trade(
                ids[1],
                session,
                ids[0],
                binding.clone(),
                TradeAction::Change { offer: theirs },
                quote.clone()
            )
            .is_err()
        );
        w.autonomous_incoming_trade(
            ids[1],
            session,
            ids[0],
            binding.clone(),
            TradeAction::Change { offer: mine },
            quote.clone(),
        )
        .unwrap();
        w.change_trade(ids[0], theirs).unwrap();
        let key = w.trade_key(ids[1]).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        for (own, other) in [([false; 12], theirs), (mine, [false; 12]), (mine, mine)] {
            assert!(
                w.autonomous_incoming_trade(
                    ids[1],
                    session,
                    ids[0],
                    binding.clone(),
                    TradeAction::Accept {
                        mine: own,
                        theirs: other
                    },
                    quote.clone()
                )
                .is_err()
            );
        }
        let accepted = w
            .autonomous_incoming_trade(
                ids[1],
                session,
                ids[0],
                binding,
                TradeAction::Accept { mine, theirs },
                quote,
            )
            .unwrap();
        assert!(accepted.plan.is_none());
        let witness = accepted.witness.unwrap();
        assert!(
            !store.trade_committed(witness.clone()).await.unwrap(),
            "native acceptance is not settlement"
        );
        let plan = w.accept_trade(ids[0], theirs, mine).unwrap().unwrap();
        let transaction = plan.transaction.clone();
        let writes = writes(&plan);
        let revisions = store
            .exchange_trade(transaction.clone(), writes.clone(), None)
            .await
            .unwrap();
        assert_eq!(
            store
                .exchange_trade(transaction, writes, None)
                .await
                .unwrap(),
            revisions,
            "durable transaction receipt makes duplicate settlement idempotent"
        );
        assert!(store.trade_committed(witness.clone()).await.unwrap());
        let mut wrong = witness;
        wrong.writes[0].items[4] = 0xa22;
        assert!(
            store.trade_committed(wrong).await.is_err(),
            "another payload under the same receipt cannot authorize thanks"
        );
        w.finish_trade(plan, Ok(revisions)).unwrap();
        assert_eq!(w.players[&ids[1]].character.items[4], 0xae9);
        assert_eq!(
            w.players[&ids[0]]
                .character
                .items
                .iter()
                .filter(|k| **k == 0xa21)
                .count(),
            4
        );
        for id in ids {
            let p = &w.players[&id];
            let saved = store
                .load(p.character.account, p.character.id)
                .await
                .unwrap();
            assert_eq!(saved.items, p.character.items);
            assert_eq!(saved.revision, p.character.revision);
        }
    }

    #[tokio::test]
    async fn trade_logs_name_both_accounts_and_unanswered_requests() {
        let (mut w, store, ids, _) = fixture().await;
        let log = std::env::temp_dir().join(format!("trade-log-{}", rand::random::<u64>()));
        // With a single subscriber alive, a parallel test reaching one of these lines first turns it off for good.
        let _second = tracing::Dispatch::new(tracing_subscriber::registry());
        let _logs = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(std::fs::File::create(&log).unwrap()))
                .finish(),
        );
        let name = w.players[&ids[1]].character.name.clone();
        w.request_trade(ids[0], name).unwrap();
        w.now += 19_999;
        w.trade_step();
        assert_eq!(w.trade_requests.len(), 1);
        w.now += 1;
        w.trade_step();
        w.trade_step();
        start(&mut w, ids);
        assert!(w.cancel_trade(ids[0], "fixture"));
        start(&mut w, ids);
        let empty = [false; 12];
        let key = w.trade_key(ids[0]).unwrap();
        w.trades.get_mut(&key).unwrap().ready = w.clock.now();
        w.accept_trade(ids[0], empty, empty).unwrap();
        let plan = w.accept_trade(ids[1], empty, empty).unwrap().unwrap();
        let revisions = store
            .exchange_trade(plan.transaction.clone(), writes(&plan), None)
            .await;
        w.finish_trade(plan, revisions).unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        let [a, b] = ids.map(|id| w.players[&id].character.account);
        for (message, count) in [
            ("reciprocal trade request sent", 3),
            ("trade request expired unanswered", 1),
            ("native trade started", 2),
            ("trade cancelled without inventory mutation", 1),
            ("two-owner inventory exchange committed", 1),
        ] {
            let lines: Vec<_> = text.lines().filter(|l| l.contains(message)).collect();
            assert_eq!(lines.len(), count, "{message}: {text}");
            assert!(
                lines
                    .iter()
                    .all(|l| l.contains(&format!("accounts=[{a}, {b}]"))
                        || l.contains(&format!("accounts=[{b}, {a}]"))),
                "{message}: {text}"
            );
        }
    }

    #[tokio::test]
    async fn trade_offer_reset_keeps_elapsed_settling_and_atomic_commit_guards() {
        let (mut w, store, ids, _) = fixture().await;
        w.players.get_mut(&ids[1]).unwrap().pos.x += 3.;
        start(&mut w, ids);
        let masks = offers(&mut w, ids).await;
        assert!(
            w.accept_trade(ids[0], masks[0], masks[1])
                .unwrap()
                .is_none()
        );
        w.clock.set_paused(true);
        w.change_trade(ids[1], [false; 12]).unwrap();
        let trade = &w.trades[&w.trade_key(ids[0]).unwrap()];
        assert_eq!(trade.accepted, [false; 2]);
        assert_eq!(trade.ready - w.clock.now(), Duration::from_millis(3000));
        w.now += 10_000;
        tokio::time::sleep(Duration::from_millis(3050)).await;
        assert!(w.accept_trade(ids[0], masks[0], [false; 12]).is_err());
        w.clock.set_paused(false);
        tokio::time::sleep(Duration::from_millis(3050)).await;
        assert!(
            w.accept_trade(ids[0], masks[0], masks[1])
                .err()
                .unwrap()
                .to_string()
                .contains("stale trade acceptance")
        );
        assert!(
            w.accept_trade(ids[0], masks[0], [false; 12])
                .unwrap()
                .is_none()
        );
        let before = ids.map(|id| w.players[&id].character.items.clone());
        let plan = w
            .accept_trade(ids[1], [false; 12], masks[0])
            .unwrap()
            .unwrap();
        assert!(w.accept_trade(ids[1], [false; 12], masks[0]).is_err());
        assert!(w.change_trade(ids[0], masks[0]).is_err());
        assert!(!w.cancel_trade(ids[0], "pending commit"));
        assert_eq!(before, ids.map(|id| w.players[&id].character.items.clone()));
        let expected = plan.plans.each_ref().map(|p| {
            (
                p.player,
                p.account,
                p.character,
                p.revision + 1,
                p.items.clone(),
            )
        });
        let revisions = store
            .exchange_trade(plan.transaction.clone(), writes(&plan), None)
            .await
            .unwrap();
        w.finish_trade(plan, Ok(revisions)).unwrap();
        for (id, account, character, revision, items) in expected {
            let saved = store.load(account, character).await.unwrap();
            assert_eq!((saved.revision, saved.items), (revision, items.clone()));
            assert_eq!(w.players[&id].character.items, items);
        }
        assert!(w.accept_trade(ids[0], masks[0], [false; 12]).is_err());
    }
}
