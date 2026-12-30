use super::*;

/// Goods fetched for one known peer; it outlives Vault trips, advertising sessions and item goals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Errand {
    pub account: i32,
    pub quote: [Goods; 2],
    /// Their name when they are a person, who hears about it if the trade falls through.
    pub person: Option<String>,
    until: u64,
}
impl Market {
    pub(super) fn begin_errand(&mut self, v: &PlayerView, account: i32, quote: [Goods; 2]) {
        tracing::info!(
            account = v.session.account,
            peer = account,
            ?quote,
            "market errand started"
        );
        self.quote = Some(quote.clone());
        // If the peer leaves first, the goods are offered to everyone else.
        self.sought = true;
        self.session_used = false;
        let visible = v
            .objects
            .iter()
            .map(|p| (p.id, p.account.unwrap_or(0), &p.name));
        let markers = v.player_markers.iter().map(|m| (m.id, m.account, &m.name));
        let person = visible
            .chain(markers)
            .find(|p| p.1 == account && self.people.contains(&p.0));
        self.errand = Some(Errand {
            account,
            quote,
            person: person.map(|p| p.2.clone()),
            until: v.elapsed_ms + 180_000,
        });
    }
    /// The quote that buys `q[0]` with owned money: the asked goods, else the least valuable cover.
    pub(super) fn payment(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        q: &[Goods; 2],
    ) -> Result<Option<[Goods; 2]>> {
        let mut best = None;
        for kind in self.owned(v).filter(|k| *k >= 0).collect::<BTreeSet<_>>() {
            if !money(c, kind) {
                continue;
            }
            let quantity = self.spare(v, c, future, kind)?.min(8);
            if kind == q[1].kind && quantity >= q[1].quantity {
                return Ok(Some([q[1].clone(), q[0].clone()]));
            }
            if let Some(offer) = bounded_quote(&Goods { kind, quantity }, &q[0], c)
                && let Ok(range) = c.item_values.quote_range(kind)
            {
                let cost = range.max * u64::from(offer[0].quantity);
                if best.as_ref().is_none_or(|(least, _)| cost < *least) {
                    best = Some((cost, offer));
                }
            }
        }
        Ok(best.map(|(_, offer)| offer))
    }
    /// Stops an errand that can no longer end in its trade; true while it still can.
    pub(super) fn errand_current(
        &mut self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        let Some(e) = &self.errand else {
            return Ok(false);
        };
        let [give, want] = &e.quote;
        let reason = if v.elapsed_ms >= e.until {
            "expired"
        } else if v.recent_market_peers.contains(&e.account) {
            "already_traded"
        } else if v.map.template.as_deref() == Some("nexus")
            && !v.player_markers.iter().any(|p| p.account == e.account)
        {
            "peer_left"
        } else if self.spare(v, c, future, give.kind)? < give.quantity {
            "goods_spent"
        } else if self.wanted(v, c, future, want.kind)? < want.quantity
            && (money(c, give.kind) || !money(c, want.kind))
        {
            "no_longer_wanted"
        } else {
            self.quote = Some(e.quote.clone());
            return Ok(true);
        };
        self.end_errand(v, reason);
        Ok(false)
    }
    pub(super) fn end_errand(&mut self, v: &PlayerView, reason: &str) {
        if let Some(e) = self.errand.take() {
            tracing::info!(account = v.session.account, peer = e.account, quote = ?e.quote, reason, "market errand ended");
            if let Some(name) = e.person
                && !matches!(
                    reason,
                    "peer_reached"
                        | "peer_left"
                        | "counterparty_matched"
                        | "already_traded"
                        | "offer_replaced"
                )
            {
                self.excuse(e.account, name);
            }
        }
    }
    /// Nexus half of an errand: out to the Vault while goods are missing, then back to the same peer.
    pub(super) fn nexus_errand(&mut self, v: &PlayerView, grid: &Grid) -> Option<Decision> {
        let e = self.errand.clone()?;
        if !Self::carries(v, &e.quote[0]) || Self::needs_room(v, &e.quote) {
            let trip = self.vault_trip(v, grid);
            if trip.is_none() {
                self.end_errand(v, "vault_unobserved");
            }
            return trip;
        }
        let marker = v.player_markers.iter().find(|p| p.account == e.account)?;
        let distance = v.position.distance(marker.position);
        // A window opened below this health is refused, so the wait happens beside the peer.
        if distance < 12. && v.character.hp * 4 >= v.character.stats[0] * 3 {
            self.end_errand(v, "peer_reached");
            self.incoming = Some(Incoming::outbound(
                v,
                marker.id,
                e.account,
                marker.name.clone(),
                e.quote,
            ));
        }
        Some(Decision {
            movement: (distance >= 1.5)
                .then(|| grid.towards(v.position, marker.position))
                .flatten(),
            ..waiting()
        })
    }
    pub(super) fn vault_trip(&self, v: &PlayerView, grid: &Grid) -> Option<Decision> {
        let Some(portal) = v.objects.iter().find(|p| p.kind == 0x720 && p.usable) else {
            // A trader's stand can be out of sight of the portal; its arrival point is not.
            let arrival = center(self.seat?);
            return (v.position.distance(arrival) > 1.).then(|| Decision {
                movement: grid.towards(v.position, arrival),
                ..waiting()
            });
        };
        let near = v.position.distance(portal.position) < 1.4;
        Some(Decision {
            goal: Goal::Portal(portal.id),
            movement: (!near)
                .then(|| grid.towards(v.position, portal.position))
                .flatten(),
            journey: near.then_some(Journey::Portal(portal.id)),
            ..waiting()
        })
    }
}
pub(super) fn waiting() -> Decision {
    Decision {
        goal: Goal::Wait,
        movement: None,
        aim: None,
        item: None,
        journey: None,
        chat: None,
    }
}
