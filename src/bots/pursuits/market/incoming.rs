use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) struct Incoming {
    pub session: [i32; 3],
    pub player: i32,
    pub account: i32,
    pub name: String,
    pub quote: Option<[Goods; 2]>,
    until: u64,
    pub(super) requested: bool,
    pub(super) outbound: bool,
}
impl Incoming {
    pub(super) fn outbound(
        v: &PlayerView,
        player: i32,
        account: i32,
        name: String,
        quote: [Goods; 2],
    ) -> Self {
        Self {
            session: [v.session.world, v.session.player, v.session.character],
            player,
            account,
            name,
            quote: Some(quote),
            until: v.elapsed_ms + 60_000,
            requested: false,
            outbound: true,
        }
    }
}
impl Market {
    pub(super) fn incoming_request(&mut self, name: String, v: &PlayerView) {
        if self.incoming.is_some()
            || self.trade.is_some()
            || self.reserved_bargain()
            || v.map.template.as_deref() != Some("nexus")
            || !super::super::settled(v)
        {
            return;
        }
        if let Some(p) = v.objects.iter().find(|p| {
            p.name == name
                // A person who closed one window and asks again is not made to wait.
                && (v.elapsed_ms >= self.next_request_ms || self.people.contains(&p.id))
                && p.account
                    .is_some_and(|a| !v.recent_market_peers.contains(&a))
                && p.hp > 0
                && !p.equipped.is_empty()
                && v.position.distance(p.position) < 2.
        }) {
            let account = p.account.unwrap();
            let bid = (self.bid.0.as_ref())
                .filter(|(to, _, until)| *to == account && v.elapsed_ms < *until)
                .map(|(_, offer, _)| offer.clone());
            // Opening a trade takes the price just named; the goods may still be in the Vault.
            if let Some(offer) = bid.as_ref().filter(|offer| !Self::carries(v, &offer[0])) {
                self.begin_errand(v, account, offer.clone());
                return;
            }
            self.incoming = Some(Incoming {
                session: [v.session.world, v.session.player, v.session.character],
                player: p.id,
                account,
                name,
                // A buyer back from its Vault answers the last ad, even after the session that posted it.
                quote: bid
                    .or_else(|| self.quote.clone())
                    .or_else(|| Some(self.last_queued_ad.as_ref()?.0.clone())),
                until: v.elapsed_ms + 20_000,
                requested: false,
                outbound: false,
            });
        }
    }
    pub(in crate::bots) fn end_incoming(&mut self, v: &PlayerView) {
        self.incoming = None;
        self.next_request_ms = v.elapsed_ms + 20_000;
    }
    pub(in crate::bots) fn incoming_action(
        &mut self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Option<crate::world::TradeAction>> {
        use crate::world::TradeAction;
        let Some(g) = self.incoming.as_ref() else {
            return Ok(None);
        };
        let valid = g.session == [v.session.world, v.session.player, v.session.character]
            && v.map.template.as_deref() == Some("nexus")
            && super::super::settled(v)
            && v.elapsed_ms < g.until
            && v.character.hp * 4 >= v.character.stats[0] * 3
            && !v.recent_market_peers.contains(&g.account)
            && !self.reserved_bargain();
        let peer = v.objects.iter().find(|p| {
            p.id == g.player && p.account == Some(g.account) && p.name == g.name && p.hp > 0
        });
        if !valid || peer.is_none() {
            return Ok(Some(TradeAction::Cancel));
        }
        if self.incoming.as_ref().unwrap().quote.is_none() {
            self.incoming.as_mut().unwrap().quote = self.quote(v, c, future)?;
        }
        let g = self.incoming.as_ref().unwrap();
        let Some(mut q) = g.quote.clone() else {
            return Ok(Some(TradeAction::Cancel));
        };
        if !agreeable(&q, c) {
            tracing::info!(
                account = v.session.account,
                peer = g.account,
                ?q,
                give_value = ?c.item_values.get(q[0].kind),
                want_value = ?c.item_values.get(q[1].kind),
                reason = "outside_shared_value_policy",
                "market incoming exchange refused"
            );
            return Ok(Some(TradeAction::Cancel));
        }
        if self.spare(v, c, future, q[0].kind)? < q[0].quantity {
            tracing::info!(
                account = v.session.account,
                peer = g.account,
                ?q,
                withheld = withheld(c, q[0].kind),
                reason = "goods_not_spare",
                "market incoming exchange refused"
            );
            self.excuse_window();
            return Ok(Some(TradeAction::Cancel));
        }
        if Self::needs_room(v, &q) && v.objects.iter().any(|p| p.kind == 0x720 && p.usable) {
            let peer = (g.player, g.account, g.name.clone());
            if self.people.contains(&peer.0) {
                // An errand comes back to the person it was for; ordinary banking does not.
                self.begin_errand(v, peer.1, q.clone());
                self.respond(v, peer, ReplyKind::Fetch(q), c)?;
            } else {
                self.quote = Some(q.clone());
                self.preparing = true;
                self.respond(v, peer, ReplyKind::Bank(q), c)?;
            }
            tracing::info!(account = v.session.account, "market capacity preparation");
            return Ok(Some(TradeAction::Cancel));
        }
        if peer.unwrap().position.distance(v.position) >= 2. {
            return Ok(None);
        }
        let Some(t) = self.trade.as_mut() else {
            if g.requested {
                return Ok(None);
            }
            let name = g.name.clone();
            let g = self.incoming.as_mut().unwrap();
            g.requested = true;
            g.until = v.elapsed_ms + 60_000;
            tracing::info!(
                account = v.session.account,
                peer = g.account,
                outbound = g.outbound,
                ?q,
                "market inspecting native exchange"
            );
            return Ok(Some(TradeAction::Request { name }));
        };
        if t.binding != g.session || t.peer != g.name || t.items[0] != v.character.items {
            return Ok(Some(TradeAction::Cancel));
        }
        let Some(mine) = select(&t.items[0], &q[0]) else {
            return Ok(Some(TradeAction::Cancel));
        };
        if mine.iter().zip(t.tradeable).any(|(a, b)| *a && !b) {
            return Ok(Some(TradeAction::Cancel));
        }
        let free = v.character.items.iter().skip(4).filter(|k| **k < 0).count();
        if free + usize::from(q[0].quantity) < usize::from(q[1].quantity) {
            return Ok(Some(TradeAction::Cancel));
        }
        if !t.changed || t.offers[0] != mine {
            t.changed = true;
            t.offers[0] = mine;
            t.ready = v.time_ms + 3000;
            t.ready_at = v.clock_at + Duration::from_millis(3000);
            return Ok(Some(TradeAction::Change { offer: mine }));
        }
        let empty = t.offers[1].iter().all(|b| !*b);
        // An empty window is time to inspect, not gift consent or a permanent movement lock.
        if empty && v.clock_at < t.empty_offer_until {
            return Ok(None);
        }
        // Potions are money: any fair amount of one kind buys gear, not only the advertised potion.
        if !pays(c, &q[1], &t.items[1], &t.offers[1])
            && !money(c, q[0].kind)
            && let Some(paid) = single_payment(c, &t.items[1], &t.offers[1])
            && agreeable(&[q[0].clone(), paid.clone()], c)
        {
            q[1] = paid;
        }
        let compatible = settles(c, &q, &t.items[1], &t.offers[1])
            && free + usize::from(q[0].quantity) >= t.offers[1].iter().filter(|b| **b).count();
        if !compatible && v.time_ms >= t.ready && v.clock_at >= t.ready_at {
            tracing::info!(
                account = v.session.account,
                peer = g.account,
                reason = if empty {
                    "empty_offer_timeout"
                } else {
                    "incompatible_offer"
                },
                "market incoming exchange refused"
            );
            // Footage, 2011-2013: most sellers closed a bad window without a word; some said "nty".
            if self.may_write(&g.name)
                && (self.people.contains(&g.player) || style(&self.name) % 5 < 2)
            {
                self.queue(
                    format!("nty need {}", goods_text(&q[1], c)?),
                    Channel::Local,
                );
            }
            return Ok(Some(TradeAction::Cancel));
        }
        self.incoming.as_mut().unwrap().quote = Some(q);
        Ok(
            (compatible && v.time_ms >= t.ready && v.clock_at >= t.ready_at).then_some(
                TradeAction::Accept {
                    mine,
                    theirs: t.offers[1],
                },
            ),
        )
    }
}
fn select(items: &[i32], goods: &Goods) -> Option<[bool; 12]> {
    let mut mask = [false; 12];
    let mut count = 0;
    for (i, k) in items.iter().enumerate().skip(4) {
        if *k == goods.kind && count < goods.quantity {
            mask[i] = true;
            count += 1;
        }
    }
    (count == goods.quantity).then_some(mask)
}
