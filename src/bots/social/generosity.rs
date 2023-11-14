use super::*;
use equipment::{Candidate, Policy};

#[derive(Clone)]
pub(super) struct Check {
    market: pursuits::market::Market,
    policy: Policy,
    cognition: pursuits::Cognition,
    recovery: f32,
    recover_until: u64,
}
impl Check {
    fn select(&self, v: &PlayerView, c: &Content) -> Result<Option<Candidate>> {
        let mut policy = self.policy.clone();
        policy.available &= v.tick >= self.recover_until
            && v.character.hp as f32 / v.character.stats[0] as f32 >= self.recovery
            && v.objects.iter().all(|o| {
                !c.objects[&o.kind].enemy || o.hp <= 0 || v.position.distance(o.position) > 12.
            })
            && combat::clearance(v, v.position) >= self.cognition.pickup_clearance;
        for bag in v
            .objects
            .iter()
            .filter(|o| c.objects[&o.kind].class == "Container")
        {
            if progression::pickup(v, c, bag, policy.future_class, Some(&self.market))?.is_some() {
                policy.available = false;
            }
        }
        equipment::select(v, c, &self.market, &policy)
    }
    pub(super) fn current(
        &self,
        candidate: &Candidate,
        v: &PlayerView,
        c: &Content,
    ) -> Result<bool> {
        Ok(self.select(v, c)?.as_ref() == Some(candidate))
    }
}
impl Brain {
    pub(super) fn equipment_check(&self, v: &PlayerView, candidate: Option<&Candidate>) -> Check {
        let asked = candidate.and_then(|g| Some((g.recipient_account, g.requested?)));
        self.gift_check(v, candidate, asked)
    }
    fn gift_check(
        &self,
        v: &PlayerView,
        candidate: Option<&Candidate>,
        asked: Option<(i32, phrases::Gear)>,
    ) -> Check {
        let mut market = self.mind.market.clone();
        // Only this offer's unchanged native window is exempt from its own stock lock.
        if let (Some(candidate), Some(t)) = (candidate, market.trade.as_ref())
            && t.binding
                == [
                    candidate.world,
                    candidate.own_player,
                    candidate.own_character,
                ]
            && t.peer == candidate.recipient_name
            && t.items[0] == v.character.items
            && candidate.inventory_revision == v.character.inventory_revision
        {
            market.trade = None;
        }
        // Whoever is asked gives to friends and company too.
        let free = self.agreement.is_none()
            && self.companion.is_none()
            && self.group.is_none()
            && !self.proposing
            && self
                .offered
                .as_ref()
                .is_none_or(|o| o.until <= v.elapsed_ms);
        let available = (free || asked.is_some())
            && !market.reserves_stock()
            && self
                .plan
                .owner()
                .is_none_or(|owner| owner == plan::Owner::Gift);
        Check {
            market,
            policy: Policy {
                future_class: self.mind.future_class,
                current_goal: self.mind.intentions.as_ref().and_then(|i| i.item_target()),
                willingness: self.profile.companions,
                available,
                asked,
                bonds: (v.objects.iter().filter_map(|o| o.account))
                    .map(|account| (account, self.mind.social.bond(account)))
                    .filter(|(_, bond)| *bond > 0)
                    .collect(),
            },
            cognition: self.mind.cognition.clone(),
            recovery: self.profile.recovery,
            recover_until: self.recover_until,
        }
    }
    pub(in crate::bots) fn equipment_opportunity(
        &mut self,
        v: &PlayerView,
        c: &Content,
    ) -> Result<bool> {
        if !self.mind.social.equipment_due(v) {
            return Ok(false);
        }
        let Some(candidate) = self.equipment_check(v, None).select(v, c)? else {
            return Ok(false);
        };
        let drop = self.rng.gen_ratio(1, 4);
        self.mind.social.offer_equipment(v, c, candidate, drop)?;
        Ok(true)
    }
    /// What this player would give someone who asks for gear, or why it gives nothing, for it to say.
    pub(in crate::bots) fn gear_for(
        &self,
        v: &PlayerView,
        c: &Content,
        account: i32,
        gear: phrases::Gear,
    ) -> Result<std::result::Result<Candidate, &'static str>> {
        if self.mind.social.giving_elsewhere(account) {
            return Ok(Err("you already have a gift exchange going on"));
        }
        let check = self.gift_check(v, None, Some((account, gear)));
        if let Some(candidate) = check.select(v, c)? {
            return Ok(Ok(candidate));
        }
        let mut willing = check.policy.clone();
        (willing.available, willing.willingness) = (true, 6.);
        Ok(Err(if check.market.reserves_stock() {
            "what you carry is for trading"
        } else if v.character.hp * 4 < v.character.stats[0] * 3 {
            "you are hurt and need a moment yourself"
        } else if !equipment::steady(v)
            || !matches!(v.map.template.as_deref(), Some("nexus" | "realm"))
        {
            "you won't stop to trade right now"
        } else if equipment::select(v, c, &check.market, &willing)?.is_none() {
            "you carry nothing spare that is better than theirs"
        } else if check.policy.willingness < 6. {
            "you keep your spare gear for yourself"
        } else {
            "you have something for them but are in the middle of something, so not right now"
        }))
    }
}

pub(super) async fn drop_equipment(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
    candidate: Candidate,
) -> Result<()> {
    let check = brain.equipment_check(v, Some(&candidate));
    let content = app.content.clone();
    let id = v.session.player;
    let account = v.session.account;
    let kind = candidate.kind;
    let result = crate::server::guarded_inventory(app, id, move |w, current| {
        ensure!(
            !w.has_active_trade(id),
            crate::server::lifecycle::controller("equipment drop blocked by active native trade")
        );
        ensure!(
            check.current(&candidate, &current, &content)?,
            crate::server::lifecycle::controller("equipment drop candidate expired")
        );
        w.autonomous_action(
            id,
            Action::Drop {
                slot: crate::world::Slot {
                    object: id,
                    slot: candidate.slot,
                    kind: candidate.kind,
                },
            },
        )
    })
    .await?;
    match result {
        Ok(true) => tracing::info!(
            account,
            kind,
            "equipment surplus removed into an ordinary ground bag; no delivery inferred"
        ),
        Ok(false) => anyhow::bail!("equipment drop produced no inventory plan"),
        Err(error) => {
            tracing::warn!(account, kind, %error, "equipment drop rejected; no delivery inferred")
        }
    }
    Ok(())
}
