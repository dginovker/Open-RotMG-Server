use super::*;
use crate::content::item_values::{DEFENSE, LIFE};
use rand::seq::{IteratorRandom, SliceRandom};
use std::time::{Duration, Instant};

pub(crate) mod acquisition;
mod errand;
mod incoming;
mod turns;
use acquisition::{Acquisition, AcquisitionState};
mod replies;
use errand::Errand;
use incoming::Incoming;
pub(in crate::bots) use replies::PendingTrade;
use replies::{BoundReply, ReplyKind};
use turns::Called;
pub(in crate::bots) use turns::{SORRY, price_question};

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("market wall clock predates epoch")
        .as_secs()
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Goods {
    pub kind: i32,
    pub quantity: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Terms {
    pub version: u64,
    pub accounts: [i32; 2],
    pub names: [String; 2],
    pub goods: [Goods; 2],
    pub meeting: [i32; 3],
    pub expires: u64,
    pub batch: u8,
}
impl Terms {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.version > 0
                && self.accounts.iter().all(|a| *a > 0)
                && self.accounts[0] != self.accounts[1]
                && self.names.iter().all(|n| !n.is_empty() && n.len() <= 16)
                && self.names[0] != self.names[1]
                && (1..=8).contains(&self.batch)
                && self
                    .goods
                    .iter()
                    .all(|g| (0..=65535).contains(&g.kind) && (1..=16).contains(&g.quantity))
                && self.goods[0].kind != self.goods[1].kind
                && self.meeting[0] == -2
                && self.meeting[1..].iter().all(|n| (0..=65535).contains(n)),
            "invalid market terms"
        );
        Ok(())
    }
    pub(crate) fn delivery(&self, ordinal: u8) -> Result<Delivery> {
        self.validate()?;
        let quantities = self.goods.each_ref().map(|g| {
            g.quantity
                .saturating_sub(ordinal.saturating_mul(self.batch))
                .min(self.batch)
        });
        ensure!(quantities != [0, 0], "market delivery already complete");
        Ok(Delivery {
            terms: self.clone(),
            ordinal,
            quantities,
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub terms: Terms,
    pub ordinal: u8,
    pub quantities: [u8; 2],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Contact {
    account: i32,
    name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Bargain {
    pub terms: Terms,
    pub own_consent: bool,
    pub agreed: bool,
    pub peer_consent: Option<[i32; 3]>,
    pub confirmed: u8,
    #[serde(default)]
    pub consent_revision: u8,
    pub rounds: u8,
    pub resolution: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct MarketSession {
    anchor: TilePoint,
    until: u64,
    next_move: u64,
    destination: Option<TilePoint>,
    unsold_quote: Option<[Goods; 2]>,
    /// Stands and listens without advertising, as part of every 2012 crowd did.
    quiet: bool,
}
/// Memory only, so it never makes a mind look unsaved.
#[derive(Clone, Debug, Default)]
struct Unsaved<T>(T);
impl<T> PartialEq for Unsaved<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl<T> Eq for Unsaved<T> {}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Market {
    #[serde(skip)]
    session: Option<MarketSession>,
    #[serde(skip)]
    target: Option<i32>,
    #[serde(skip)]
    resource_observation: Option<serde_json::Value>,
    #[serde(skip)]
    vault_refreshed: bool,
    #[serde(skip)]
    session_used: bool,
    #[serde(skip)]
    pub(in crate::bots) name: String,
    #[serde(skip)]
    pub(in crate::bots) trader: bool,
    /// This Nexus visit was made to trade, so it is not a passer-by's coin flip.
    #[serde(skip)]
    pub(in crate::bots) sought: bool,
    /// Where a seated trader arrived in the Nexus; its stand stays near there for the whole login.
    #[serde(skip)]
    pub(in crate::bots) seat: Option<TilePoint>,
    /// The Vault portal, out of sight from the farther stands.
    #[serde(skip)]
    vault_portal: Option<TilePoint>,
    /// Visible players controlled by people, refreshed each tick.
    #[serde(skip)]
    pub(in crate::bots) people: BTreeSet<i32>,
    /// Ads a seated trader overheard: who, their terms and when.
    #[serde(skip)]
    heard: Unsaved<VecDeque<(i32, [Goods; 2], u64)>>,
    #[serde(skip)]
    called: Unsaved<Option<Called>>,
    /// The price this player named to someone, and until when a "k" takes it.
    #[serde(skip)]
    bid: Unsaved<Option<(i32, [Goods; 2], u64)>>,
    /// What this player said aloud to other bots, and to whom.
    #[serde(skip)]
    told: Unsaved<VecDeque<(i32, String)>>,
    /// The last exchange that went through, and when.
    #[serde(skip)]
    pub(in crate::bots) sold: Unsaved<Option<([Goods; 2], u64)>>,
    /// Someone just shouted better terms for the same goods, in words for the model.
    #[serde(skip)]
    pub(in crate::bots) regret: Option<String>,
    /// The person who last offered something here, and when.
    #[serde(skip)]
    offered: Unsaved<Option<(String, u64)>>,
    /// Someone whose offer this player could not settle after all.
    #[serde(skip)]
    released: Option<i32>,
    /// From when a seated trader takes up another bot's ad.
    #[serde(skip)]
    next_deal_ms: Option<u64>,
    /// Since when nothing owned could be offered.
    #[serde(skip)]
    idle_since: Option<u64>,
    /// The offer the last Vault trip was for.
    #[serde(skip)]
    fetched: Option<[Goods; 2]>,
    #[serde(skip)]
    pub(in crate::bots) next_message_ms: u64,
    #[serde(skip)]
    next_request_ms: u64,
    #[serde(skip)]
    errand: Option<Errand>,
    #[serde(default)]
    quote: Option<[Goods; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_unsold_kind: Option<i32>,
    #[serde(default)]
    preparing: bool,
    contacts: Vec<Contact>,
    pub bargain: Option<Bargain>,
    history: VecDeque<Bargain>,
    vault: Option<Vec<i32>>,
    // Old exports retain this hint without restoring the process-local ad timer.
    #[serde(default, rename = "next_ad")]
    legacy_next_ad: u64,
    #[serde(skip)]
    last_queued_ad: Option<([Goods; 2], u64)>,
    #[serde(skip)]
    pub(in crate::bots) outgoing: Option<Message>,
    #[serde(skip)]
    pub(in crate::bots) trade: Option<SessionTrade>,
    #[serde(skip)]
    pub(in crate::bots) incoming: Option<Incoming>,
    #[serde(skip)]
    reply: Option<BoundReply>,
    #[serde(skip)]
    pub(in crate::bots) pending_trade: Option<PendingTrade>,
    #[serde(skip)]
    pub(in crate::bots) revoke_trade: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) enum Channel {
    Local,
    Tell(String),
    Guild,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) struct Message {
    pub text: String,
    pub channel: Channel,
}
impl Message {
    pub(in crate::bots) fn chat(&self) -> String {
        match &self.channel {
            Channel::Local => self.text.clone(),
            Channel::Tell(n) => format!("/tell {n} {}", self.text),
            Channel::Guild => format!("/g {}", self.text),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) struct SessionTrade {
    pub binding: [i32; 3],
    pub peer: String,
    pub items: [Vec<i32>; 2],
    pub tradeable: [bool; 12],
    pub offers: [[bool; 12]; 2],
    pub ready: u64,
    pub ready_at: Instant,
    pub empty_offer_until: Instant,
    pub changed: bool,
}
impl Market {
    pub(crate) fn validate(&self, account: i32) -> Result<()> {
        ensure!(
            self.contacts.len() <= 32
                && self.history.len() <= 8
                && self
                    .last_unsold_kind
                    .is_none_or(|kind| (0..=65535).contains(&kind))
                && self.vault.as_ref().is_none_or(|v| {
                    // One remembered slice of 8 per owned chest.
                    v.len().is_multiple_of(8)
                        && (8..=8 * crate::store::VAULT_CHESTS as usize).contains(&v.len())
                        && v.iter().all(|k| (-1..=65535).contains(k))
                }),
            "invalid market memory bounds"
        );
        ensure!(
            self.quote.as_ref().is_none_or(|q| q
                .iter()
                .all(|g| (0..=65535).contains(&g.kind) && (1..=8).contains(&g.quantity))
                && q[0].kind != q[1].kind),
            "invalid remembered market quote"
        );
        for b in self.bargain.iter().chain(self.history.iter()) {
            b.terms.validate()?;
            ensure!(
                b.terms.accounts.contains(&account)
                    && b.confirmed <= 16
                    && b.consent_revision <= 4
                    && b.resolution.as_ref().is_none_or(|r| r.len() <= 128),
                "invalid account-bound bargain"
            );
        }
        Ok(())
    }
    pub(in crate::bots) fn bind(&mut self) {
        self.session = None;
        self.target = None;
        self.resource_observation = None;
        self.vault_refreshed = false;
        self.session_used = false;
        self.errand = None;
        self.incoming = None;
        self.reply = None;
        self.pending_trade = None;
        self.outgoing = None;
        self.trade = None;
        self.last_queued_ad = None;
        self.revoke_trade = false;
        self.next_request_ms = 0;
        if let Some(b) = &mut self.bargain {
            b.own_consent = false;
            b.peer_consent = None;
        }
    }
    /// Each world entry reloads the durable mind; a Nexus/Vault errand keeps its visit.
    pub(in crate::bots) fn continue_visit(&mut self, previous: &Self) {
        self.session.clone_from(&previous.session);
        self.idle_since = previous.idle_since;
        self.fetched = previous.quote.clone().or(previous.fetched.clone());
        self.session_used = previous.session_used;
        self.vault_refreshed = previous.vault_refreshed;
        self.heard.clone_from(&previous.heard);
        self.next_deal_ms = previous.next_deal_ms;
        self.errand.clone_from(&previous.errand);
        self.bid.clone_from(&previous.bid);
        self.told.clone_from(&previous.told);
        // Binding the item goal cleared the errand's quote.
        if let Some(e) = &self.errand {
            self.quote = Some(e.quote.clone());
        }
    }
    /// Durable chests, loaded on every world entry, so stale memory cannot survive one.
    pub(in crate::bots) fn remember_vault(&mut self, items: Vec<i32>) {
        if self.vault.as_ref() != Some(&items) {
            tracing::info!(name=self.name.as_str(), remembered=?self.vault, durable=?items, "market Vault memory corrected");
            self.vault = Some(items);
        }
    }
    pub(in crate::bots) fn request_due(&mut self, elapsed_ms: u64) -> bool {
        if elapsed_ms < self.next_request_ms {
            return false;
        }
        self.next_request_ms = elapsed_ms + 20_000;
        true
    }
    pub(in crate::bots) fn observe(&mut self, v: &PlayerView) {
        // Publication runs before decide can retire an expired session.
        if self
            .session
            .as_ref()
            .is_some_and(|s| v.elapsed_ms >= s.until)
            && self.outgoing.as_ref().is_some_and(|m| advertises(&m.text))
        {
            self.outgoing = None;
        }
        // A Vault trip prepares the same visit; only an outing ends the market session.
        if !matches!(v.map.template.as_deref(), Some("nexus") | Some("vault")) {
            self.vault_refreshed = false;
            self.end_session(v, "left_nexus");
            self.end_errand(v, "left_nexus");
            self.session_used = false;
        }
        for p in v
            .objects
            .iter()
            .filter(|p| p.hp > 0 && !p.equipped.is_empty())
        {
            if let Some(account) = p.account {
                self.contacts
                    .retain(|c| c.account != account && c.name != p.name);
                self.contacts.push(Contact {
                    account,
                    name: p.name.clone(),
                });
                if self.contacts.len() > 32 {
                    self.contacts.remove(0);
                }
            }
        }
        if let Some(portal) = v.objects.iter().find(|p| p.kind == 0x720) {
            self.vault_portal = Some(tile(portal.position));
        }
        if let Some(vault) = Self::live_vault(v)
            && !vault.is_empty()
        {
            if self.vault.as_ref() != Some(&vault) {
                tracing::info!(account=v.session.account,revision=v.character.inventory_revision,items=?v.character.items,?vault,"market own private stock observed");
            }
            self.vault = Some(vault);
            self.vault_refreshed = true;
        }
    }
    /// The backpack plus every Vault slot, -1 for the empty ones.
    fn owned<'a>(&'a self, v: &'a PlayerView) -> impl Iterator<Item = i32> + 'a {
        let carried = v.character.items.iter().skip(4);
        carried.chain(self.vault.iter().flatten()).copied()
    }
    pub(in crate::bots) fn count(&self, v: &PlayerView, kind: i32) -> usize {
        self.owned(v).filter(|k| *k == kind).count()
    }
    fn carries(v: &PlayerView, goods: &Goods) -> bool {
        let carried = v.character.items.iter().skip(4);
        carried.filter(|k| **k == goods.kind).count() >= usize::from(goods.quantity)
    }
    fn wanted(&self, v: &PlayerView, c: &Content, future: Option<u16>, kind: i32) -> Result<u8> {
        let item = c.get(u16::try_from(kind)?)?;
        if item.soulbound || item.unsupported_equipment {
            return Ok(0);
        }
        if self.seat.is_some() {
            // Stock to trade on, never to drink or wear: traders that used up what they bought dried the market up.
            let room: usize = if withheld(c, kind) || c.item_values.quote_range(kind).is_err() {
                0
            } else if stat_potion(c, kind) {
                8
            } else {
                1
            };
            return Ok(room.saturating_sub(self.count(v, kind)) as u8);
        }
        let desired = if crate::bots::holiday::collectible(c, kind) {
            usize::from(collector(v, kind))
        } else if kind == LIFE {
            if self.gear_want(v, c, future, LIFE_GEAR_TIER)?.is_some() {
                2
            } else {
                0
            }
        } else if kind == DEFENSE && self.gear_want(v, c, future, 8)?.is_some() {
            7
        } else if let Some(index) = progression::potion_index(c, kind)? {
            (c.classes[&v.character.class].caps[index] - v.character.base_stats[index]).clamp(0, 16)
                as usize
        } else if item.activate == "Heal" || (item.activate == "Magic" && v.character.items[1] >= 0)
        {
            2
        } else if progression::priority(v, c, kind, false, future)? >= 60 {
            1
        } else {
            0
        };
        let desired = if kind == DEFENSE && self.cramped() {
            desired.max(self.count(v, kind) + 1)
        } else {
            desired
        };
        Ok(desired.saturating_sub(self.count(v, kind)).min(16) as u8)
    }
    fn spare(&self, v: &PlayerView, c: &Content, future: Option<u16>, kind: i32) -> Result<u8> {
        let item = c.get(u16::try_from(kind)?)?;
        if item.soulbound || item.unsupported_equipment || item.class != "Equipment" {
            return Ok(0);
        }
        Ok(self
            .count(v, kind)
            .saturating_sub(self.keep(v, c, future, kind)?)
            .min(16) as u8)
    }
    fn keep(&self, v: &PlayerView, c: &Content, future: Option<u16>, kind: i32) -> Result<usize> {
        let item = c.get(u16::try_from(kind)?)?;
        Ok(if withheld(c, kind) {
            usize::from(u8::MAX)
        } else if self.seat.is_some() {
            0
        } else if crate::bots::holiday::collectible(c, kind) {
            usize::from(collector(v, kind))
        } else if matches!(kind, SPEED | DEFENSE | LIFE) {
            0
        } else if let Some(index) = progression::potion_index(c, kind)? {
            (c.classes[&v.character.class].caps[index] - v.character.base_stats[index]).clamp(0, 16)
                as usize
        } else if item.activate == "Heal" || (item.activate == "Magic" && v.character.items[1] >= 0)
        {
            2
        } else if progression::priority(v, c, kind, true, future)? >= 60 {
            1
        } else {
            0
        })
    }
    // Live: veterans kept their potions in chests 1-4 while bots read only chest 0.
    fn live_vault(v: &PlayerView) -> Option<Vec<i32>> {
        (v.map.template.as_deref() == Some("vault")).then(|| {
            v.objects
                .iter()
                .filter(|o| o.kind == 0x504)
                .flat_map(|o| o.contents.iter().copied())
                .collect()
        })
    }
    /// The chest holding `take`, or one with a free slot when only depositing.
    fn chest(v: &PlayerView, take: Option<i32>) -> Option<&crate::world::view::VisibleObject> {
        let mut chests = v.objects.iter().filter(|o| o.kind == 0x504);
        let wanted = take.unwrap_or(-1);
        chests
            .clone()
            .find(|o| o.contents.contains(&wanted))
            .or_else(|| chests.next())
    }
    fn verified_count(v: &PlayerView, kind: i32) -> usize {
        v.character
            .items
            .iter()
            .skip(4)
            .copied()
            .chain(Self::live_vault(v).into_iter().flatten())
            .filter(|k| *k == kind)
            .count()
    }
    pub(in crate::bots) fn verified_surplus(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        kind: i32,
    ) -> Result<u8> {
        if !super::settled(v) {
            return Ok(0);
        }
        let item = c.get(u16::try_from(kind)?)?;
        if item.soulbound || item.unsupported_equipment || item.class != "Equipment" {
            return Ok(0);
        }
        Ok(Self::verified_count(v, kind)
            .saturating_sub(self.keep(v, c, future, kind)?)
            .min(16) as u8)
    }
    fn verified_stock(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Vec<Goods>> {
        let mut stock = Vec::new();
        for kind in v
            .character
            .items
            .iter()
            .skip(4)
            .copied()
            .chain(Self::live_vault(v).into_iter().flatten())
            .filter(|k| *k >= 0)
            .collect::<BTreeSet<_>>()
        {
            let quantity = self.verified_surplus(v, c, future, kind)?;
            if quantity > 0 {
                stock.push(Goods { kind, quantity });
            }
        }
        Ok(stock)
    }
    pub(in crate::bots) fn resources(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Option<Acquisition>> {
        if !super::settled(v) || self.locked() {
            return Ok(None);
        }
        self.target
            .map(|target| {
                let mut p = acquisition::plan(c, target, &self.verified_stock(v, c, future)?)?;
                // No native cash terms means loot-only, not an indefinite cash lock or market wait.
                if matches!(p.state, AcquisitionState::NoWholeTerms) {
                    p.release();
                }
                Ok(p)
            })
            .transpose()
    }
    pub(in crate::bots) fn spendable_surplus(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        kind: i32,
    ) -> Result<usize> {
        let actual = usize::from(self.verified_surplus(v, c, future, kind)?);
        if self.locked() {
            return Ok(0);
        }
        Ok(self
            .resources(v, c, future)?
            .map_or(actual, |p| p.spendable(kind, actual)))
    }
    pub(in crate::bots) fn can_use(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        kind: i32,
    ) -> Result<bool> {
        if !super::settled(v) || self.locked() {
            return Ok(false);
        }
        let surplus = usize::from(self.verified_surplus(v, c, future, kind)?);
        let reserved = surplus - self.spendable_surplus(v, c, future, kind)?;
        // Personal keeps are not money. A use may consume one without consuming verified reserved surplus.
        Ok(Self::verified_count(v, kind) > reserved)
    }
    pub(in crate::bots) fn gathers(&self, c: &Content, kind: i32) -> bool {
        self.target
            .is_some_and(|target| acquisition::helps_target(c, target, kind))
    }
    pub(in crate::bots) fn needs_resource(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        kind: i32,
    ) -> Result<bool> {
        if self.target.is_none_or(|target| {
            v.character.items.contains(&target)
                || Self::live_vault(v).is_some_and(|items| items.contains(&target))
                || !acquisition::helps_target(c, target, kind)
        }) {
            return Ok(false);
        }
        Ok(self
            .resources(v, c, future)?
            .is_some_and(|p| matches!(p.state, AcquisitionState::Saving { .. })))
    }
    /// Whether the item it wants is still out of reach.
    pub(in crate::bots) fn saving(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        let state = self.resources(v, c, future)?.map(|p| p.state);
        Ok(matches!(
            state,
            Some(AcquisitionState::Saving { .. } | AcquisitionState::NoWholeTerms)
        ))
    }
    pub(in crate::bots) fn set_target(&mut self, target: Option<i32>) {
        if self.target != target && !self.locked() && self.errand.is_none() {
            self.quote = None;
            self.preparing = false;
        }
        self.target = target;
    }
    pub(in crate::bots) fn observe_goal(
        &mut self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        target: Option<i32>,
    ) -> Result<()> {
        self.set_target(target);
        let p = self.resources(v, c, future)?;
        let (reason, quote) = match p.as_ref().map(|p| &p.state) {
            Some(AcquisitionState::Funded { buy }) => ("buying_funded_exact_target", Some(buy)),
            Some(AcquisitionState::Saving { sale: Some(q) }) => {
                ("earning_fair_surplus_sale", Some(q))
            }
            Some(AcquisitionState::Saving { sale: None }) => ("saving_continue_hunt_loot", None),
            Some(AcquisitionState::NoWholeTerms) => ("loot_only_no_whole_terms", None),
            Some(AcquisitionState::Ineligible(_)) => ("blocked_ineligible_target", None),
            None if !super::settled(v) => ("blocked_unsettled_own_stock", None),
            None if self.locked() => ("blocked_active_exchange", self.quote.as_ref()),
            None => ("no_item_ambition", None),
        };
        let stock = self.verified_stock(v, c, future)?;
        let reservations: Vec<_> = stock.iter().map(|g| serde_json::json!({"kind":g.kind,
            "surplus":g.quantity,"reserved":p.as_ref().map_or(0, |p|p.reserved(g.kind)),
            "spendable":if self.locked() {0} else {p.as_ref().map_or(usize::from(g.quantity), |p|p.spendable(g.kind, usize::from(g.quantity)))}})).collect();
        let withheld: BTreeSet<_> = self.owned(v).filter(|k| withheld(c, *k)).collect();
        let observation = serde_json::json!({"target":target,"reason":reason,"quote":quote,"withheld_underpriced":withheld,
            "blocked":p.as_ref().and_then(|p| if let AcquisitionState::Ineligible(reason)=&p.state {Some(reason)} else {None}),
            "carried":&v.character.items[4..],"live_vault":Self::live_vault(v),
            "resources":reservations,"trade_locked":self.locked()});
        if self.resource_observation.as_ref() != Some(&observation) {
            tracing::info!(account=v.session.account, resource=%observation, "autonomous acquisition resource transition");
            self.resource_observation = Some(observation);
        }
        Ok(())
    }
    pub(in crate::bots) fn resource_payload(&self) -> Option<&serde_json::Value> {
        self.resource_observation.as_ref()
    }
    fn goal_quote(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Option<[Goods; 2]>> {
        if self.target.is_some_and(|target| {
            v.character.items.contains(&target)
                || Self::live_vault(v).is_some_and(|items| items.contains(&target))
        }) {
            return Ok(None);
        }
        Ok(self.resources(v, c, future)?.and_then(|p| match p.state {
            AcquisitionState::Funded { buy } => Some(buy),
            AcquisitionState::Saving { sale } => sale,
            _ => None,
        }))
    }
    /// The last look at the own Vault found no free slot.
    pub(in crate::bots) fn vault_full(&self) -> bool {
        self.vault
            .as_ref()
            .is_some_and(|vault| vault.iter().all(|k| *k >= 0))
    }
    pub(in crate::bots) fn vault_holds(&self, kind: u16) -> bool {
        self.vault
            .as_ref()
            .is_some_and(|vault| vault.contains(&i32::from(kind)))
    }
    /// What this player gives and wants on the current visit, once it has settled on that.
    pub(in crate::bots) fn offer(&self) -> Option<&[Goods; 2]> {
        self.session.as_ref().and(self.quote.as_ref())
    }
    pub(in crate::bots) fn locked(&self) -> bool {
        self.claimed() || self.trade.is_some()
    }
    /// Promised to one peer, so an open trade window is the market's and not a gift's.
    pub(in crate::bots) fn claimed(&self) -> bool {
        self.reserved_bargain() || self.incoming.is_some()
    }
    fn stock(&self, v: &PlayerView, c: &Content, future: Option<u16>) -> Result<Vec<Goods>> {
        let mut goods = Vec::new();
        for kind in self.owned(v).filter(|k| *k >= 0).collect::<BTreeSet<_>>() {
            let quantity = self.spare(v, c, future, kind)?;
            if quantity > 0 {
                goods.push(Goods { kind, quantity });
            }
        }
        Ok(goods)
    }
    fn reserved_bargain(&self) -> bool {
        self.bargain
            .as_ref()
            .is_some_and(|b| b.resolution.is_none())
    }
    /// Committed to one peer; logging out now would break its trade.
    pub(in crate::bots) fn engaged(&self) -> bool {
        self.locked() || self.errand.is_some()
    }
    pub(in crate::bots) fn reserves_stock(&self) -> bool {
        // All of a seated trader's goods are stock: it banks, drinks and wears none of them.
        self.seat.is_some()
            || self.engaged()
            || self.preparing
            || (self.session.is_some() && self.quote.is_some())
    }
    /// Stock the open quote is selling, which banking must leave carried.
    pub(in crate::bots) fn reserved_kind(&self) -> Option<i32> {
        self.quote
            .as_ref()
            .filter(|_| self.reserves_stock())
            .map(|q| q[0].kind)
    }
    fn gear_want(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        minimum_tier: u8,
    ) -> Result<Option<i32>> {
        let mut wants = Vec::new();
        for item in c.objects.values().filter(|o| {
            o.class == "Equipment" && !o.consumable && o.tier.is_some_and(|t| t >= minimum_tier)
        }) {
            if self.wanted(v, c, future, i32::from(item.kind))? > 0 {
                wants.push(i32::from(item.kind));
            }
        }
        // Upgrade preference is personal usefulness, not a tier-based market price.
        Ok((!wants.is_empty()).then(|| wants[style(&self.name) as usize % wants.len()]))
    }
    fn quote(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Option<[Goods; 2]>> {
        if let Some(e) = &self.errand {
            return Ok(Some(e.quote.clone()));
        }
        if self.target.is_some() {
            return self.goal_quote(v, c, future);
        }
        if self.seat.is_none()
            && self.quote.as_ref().is_some_and(|q| q[1].kind == SPEED)
            && v.character.base_stats[4] < c.classes[&v.character.class].caps[4]
            && v.character.items.iter().skip(4).any(|k| *k == SPEED)
        {
            return Ok(None);
        }
        // A seller's fair exact ask can be above our cheapest researched basket.
        if let Some(previous) = &self.quote
            && (money(c, previous[0].kind) || money(c, previous[1].kind))
            && agreeable(previous, c)
            && self.spare(v, c, future, previous[0].kind)? >= previous[0].quantity
            && self.wanted(v, c, future, previous[1].kind)? >= previous[1].quantity
        {
            return Ok(Some(previous.clone()));
        }
        let quotes = self.quotes(v, c, future)?;
        if quotes.is_empty() {
            tracing::debug!(
                account = v.session.account,
                reason = "no_compatible_whole_item_terms",
                "market cannot quote"
            );
            return Ok(None);
        }
        let Some(last) = self.last_unsold_kind else {
            return Ok(Some(
                quotes[style(&self.name) as usize % quotes.len()].clone(),
            ));
        };
        Ok(quotes.into_iter().min_by_key(|q| {
            let kind = merchandise_kind(q, c);
            (kind <= last, kind)
        }))
    }
    fn quotes(&self, v: &PlayerView, c: &Content, future: Option<u16>) -> Result<Vec<[Goods; 2]>> {
        let stock = self.stock(v, c, future)?;
        let mut wants = Vec::new();
        for kind in c.item_values.kinds() {
            if c.item_values.quote_range(kind).is_ok() {
                let quantity = self.wanted(v, c, future, kind)?.min(8);
                if quantity > 0 {
                    wants.push(Goods { kind, quantity });
                }
            }
        }
        let mut quotes = Vec::new();
        for give in stock {
            if let Err(reason) = c.item_values.quote_range(give.kind) {
                tracing::debug!(
                    kind = give.kind,
                    reason,
                    "market stock ineligible for automatic quote"
                );
                continue;
            }
            for want in &wants {
                if let Some(q) = bounded_quote(&give, want, c) {
                    quotes.push(q);
                }
            }
        }
        Ok(quotes)
    }
    /// Other carried gear this seller would give for the price it asks now, to name in the same ad.
    pub(in crate::bots) fn also(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Vec<Goods>> {
        let Some([give, want]) = self.quote.as_ref().filter(|q| !money(c, q[0].kind)) else {
            return Ok(vec![]);
        };
        let mut quotes = self.quotes(v, c, future)?;
        quotes.retain(|q| {
            &q[1] == want
                && q[0].kind != give.kind
                && !money(c, q[0].kind)
                && Self::carries(v, &q[0])
        });
        Ok(quotes.into_iter().map(|[more, _]| more).collect())
    }
    fn due(&self, v: &PlayerView) -> bool {
        self.next_deal_ms.is_some_and(|at| v.elapsed_ms >= at)
    }
    /// About a quarter of the seats shop more than they sell.
    fn shops(&self) -> bool {
        self.seat.is_some() && style(&self.name).is_multiple_of(4)
    }
    /// A seated trader's next offer: often the answer to an ad it just heard, else potions for potions or common gear.
    fn pick(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        rng: &mut impl Rng,
    ) -> Result<Option<[Goods; 2]>> {
        let mut recent = self.heard.0.clone();
        recent.retain(|(_, _, at)| v.elapsed_ms < at + 180_000);
        let mut offers = vec![(5, vec![]), (3, vec![]), (2, vec![])];
        for (peer, ad, _) in recent.iter().filter(|_| self.due(v)) {
            let answer = [ad[1].clone(), ad[0].clone()];
            if !v.recent_market_peers.contains(peer)
                && agreeable(&answer, c)
                && self.spare(v, c, future, answer[0].kind)? >= answer[0].quantity
                && self.wanted(v, c, future, answer[1].kind)? >= answer[1].quantity
            {
                offers[0].1.push(answer);
            }
        }
        for q in self.quotes(v, c, future)? {
            const MANA: i32 = 2794;
            // Only an even swap suits another bot too, and hardly anybody here owns Mana or rarer gear.
            let owned = |kind| stat_potion(c, kind) && kind != MANA;
            if worth(&q[0], c) == worth(&q[1], c)
                && (owned(q[1].kind) || persona::COMMON_GEAR.contains(&q[1].kind))
            {
                let gear = !q.iter().all(|g| stat_potion(c, g.kind));
                offers[1 + usize::from(gear)].1.push(q);
            }
        }
        offers.retain(|(_, class)| !class.is_empty());
        let Ok((_, class)) = offers.choose_weighted(rng, |(weight, _)| *weight) else {
            return Ok(None);
        };
        // Fewest others asking the same keeps the ads varied; a kind that just went unsold comes last.
        Ok(class
            .iter()
            .min_by_key(|q| {
                let same = recent
                    .iter()
                    .filter(|(_, ad, _)| (ad[0].kind, ad[1].kind) == (q[0].kind, q[1].kind));
                (
                    Some(merchandise_kind(q, c)) == self.last_unsold_kind,
                    self.shops() != stat_potion(c, q[0].kind),
                    same.map(|(peer, ..)| peer).collect::<BTreeSet<_>>().len(),
                    rng.r#gen::<u32>(),
                )
            })
            .cloned())
    }
    // Peer gives q[0] for q[1]. Acquisition reservations may pay only for the target or the planned objective.
    fn accepts(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        q: &[Goods; 2],
        objective: Option<&[Goods; 2]>,
    ) -> Result<bool> {
        let target = self.target == Some(q[0].kind) && !v.character.items.contains(&q[0].kind);
        let planned = objective.is_some_and(|o| o[0].kind == q[1].kind && o[1].kind == q[0].kind);
        let spendable = if target || planned {
            usize::from(self.verified_surplus(v, c, future, q[1].kind)?)
        } else {
            self.spendable_surplus(v, c, future, q[1].kind)?
        };
        Ok(spendable >= usize::from(q[1].quantity)
            && if target {
                q[0].quantity == 1
            } else {
                (planned && self.target.is_some())
                    || self.wanted(v, c, future, q[0].kind)? >= q[0].quantity
                    // Owner, 2012: potions are money, so gear sells for any fair potions, not one wanted kind.
                    || money(c, q[0].kind) && !money(c, q[1].kind)
            })
    }

    pub(in crate::bots) fn message_current(
        &self,
        message: &Message,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        if message.text == SORRY {
            return Ok(true);
        }
        if let Some(current) = self.response_current(message, v, c, future)? {
            return Ok(current);
        }
        if let Some(q) = parse_quote(&message.text, c) {
            Ok(v.map.template.as_deref() == Some("nexus")
                && self.incoming.is_none()
                && self.trade.is_none()
                && super::settled(v)
                && v.character
                    .items
                    .iter()
                    .skip(4)
                    .filter(|k| **k == q[0].kind)
                    .count()
                    >= usize::from(q[0].quantity)
                && self
                    .session
                    .as_ref()
                    .is_some_and(|s| v.elapsed_ms < s.until)
                && self.quote(v, c, future)?.as_ref() == Some(&q))
        } else {
            Ok(v.map.template.as_deref() == Some("nexus")
                && super::settled(v)
                && self
                    .quote(v, c, future)?
                    .as_ref()
                    .map(|q| goods_text(&q[1], c))
                    .transpose()?
                    .is_some_and(|want| message.text == format!("nty need {want}")))
        }
    }
    /// After a finished exchange a seated trader moves on to another offer and waits before its next deal.
    fn settled(&mut self) {
        if let Some(session) = &mut self.session {
            session.unsold_quote = None;
        }
        if self.seat.is_some() {
            self.quote = None;
            self.next_deal_ms = None;
        }
    }
    fn queue(&mut self, text: String, channel: Channel) {
        self.outgoing = Some(Message { text, channel });
    }
    pub(in crate::bots) fn finish(&mut self, reason: &str) {
        self.outgoing = None;
        self.quote = None;
        self.errand = None;
        self.preparing = false;
        if let Some(b) = &mut self.bargain
            && b.resolution.is_none()
        {
            b.resolution = Some(reason.into());
            b.own_consent = false;
            b.peer_consent = None;
            self.revoke_trade = reason != "settled_all_installments_transaction_identified";
            tracing::info!(terms=%serde_json::to_string(&b).expect("bargain serialization"),reason,"market remaining balance resolved explicitly");
        }
        self.trade = None;
    }

    fn regret(&mut self, ad: &Advertisement, name: &str, c: &Content, now: u64) -> Result<()> {
        let recent = |(_, at): &&([Goods; 2], u64)| now < at + 15 * 60_000;
        let Some(([gave, got], _)) = self.sold.0.as_ref().filter(recent) else {
            return Ok(());
        };
        let Advertisement::Quote([give, want]) = ad else {
            return Ok(());
        };
        let per = |a: &Goods, b: &Goods| u32::from(a.quantity) * u32::from(b.quantity);
        if (give.kind, want.kind) == (got.kind, gave.kind) && per(give, gave) > per(got, want) {
            self.regret = Some(format!(
                "A moment ago you traded away {} for {}. Now {name} shouts to everyone that they give {} for {}.",
                goods_text(gave, c)?,
                goods_text(got, c)?,
                goods_text(give, c)?,
                goods_text(want, c)?
            ));
            self.sold.0 = None;
        }
        Ok(())
    }
    pub(in crate::bots) fn receive(
        &mut self,
        packet: &Packet,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        self.receive_observed(packet, v, &v.objects, c, future)
    }
    pub(in crate::bots) fn receive_observed(
        &mut self,
        packet: &Packet,
        v: &PlayerView,
        observed_objects: &[crate::world::view::VisibleObject],
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        if packet.id != wire::TEXT {
            return self.trade_packet(packet, v);
        }
        self.hear(packet, v, observed_objects, c, future, false)
    }
    /// A person's ad waits for this player's turn; `called` is that turn.
    fn hear(
        &mut self,
        packet: &Packet,
        v: &PlayerView,
        observed_objects: &[crate::world::view::VisibleObject],
        c: &Content,
        future: Option<u16>,
        called: bool,
    ) -> Result<bool> {
        let mut r = Reader::new(&packet.body);
        let name = r.utf()?;
        let speaker = r.i32()?;
        r.i32()?;
        r.u8()?;
        let recipient = r.utf()?;
        let text = r.utf()?;
        r.utf()?;
        r.done()?;
        if speaker == v.session.player {
            return Ok(false);
        }
        let channel = if recipient.is_empty() {
            Channel::Local
        } else if recipient == "*Guild*" {
            Channel::Guild
        } else if recipient == self.name.as_str() {
            Channel::Tell(name.clone())
        } else {
            return Ok(false);
        };
        if speaker < 0 && matches!(channel, Channel::Local) {
            return Ok(false);
        }
        let seen = observed_objects.iter().find(|p| {
            p.hp > 0
                && !p.equipped.is_empty()
                && p.name == name
                && (speaker == -1 || p.id == speaker)
        });
        // A private message reaches its reader from anywhere in the Nexus.
        let marker = v.player_markers.iter().find(|m| {
            matches!(channel, Channel::Tell(_)) && m.name == name && self.people.contains(&m.id)
        });
        let Some(peer) = (seen.map(|p| Speaker {
            id: p.id,
            account: p.account,
            position: p.position,
        }))
        .or_else(|| {
            marker.map(|m| Speaker {
                id: m.id,
                account: Some(m.account),
                position: m.position,
            })
        }) else {
            return Ok(false);
        };
        let person = self.people.contains(&peer.id);
        if person && v.map.template.as_deref() == Some("nexus") && too_many_choices(&text) {
            tracing::info!(
                account = v.session.account,
                peer = peer.account,
                reason = "too_many_choices",
                "market offer rejected"
            );
            return Ok(true);
        }
        let addressed = crate::bots::social::phrases::addressed(&text, &self.name);
        let body = addressed.as_deref().unwrap_or(&text);
        let lower = body.trim().to_ascii_lowercase();
        let counter = counter_body(&lower);
        let ad = if let Some(counter) = counter {
            parse_advertisement(counter, |s| parse_goods(s, c))
                .filter(|ad| matches!(ad, Advertisement::Quote(_)))
        } else {
            parse_advertisement(body, |s| parse_goods(s, c))
        };
        let ad = ad.or_else(|| self.any_pot(body, v, c));
        let agreed =
            self.bid.0.as_ref().filter(|(account, _, until)| {
                peer.account == Some(*account) && v.elapsed_ms < *until
            });
        let agreed = agreed.filter(|(_, [_, price], _)| turns::agrees(body, price, c));
        let ad = ad.or_else(|| {
            let [give, want] = agreed?.1.clone();
            Some(Advertisement::Quote([want, give]))
        });
        let question =
            price_question(&text, c).filter(|_| person && matches!(channel, Channel::Local));
        let ad = ad.or_else(|| {
            let goods = question.as_deref()?;
            if !goods.is_empty() {
                return Some(Advertisement::Buying(parse_goods(goods, c)?));
            }
            let ([give, want], _) = self.advertised(v)?;
            Some(if money(c, give.kind) && !money(c, want.kind) {
                Advertisement::Selling(want.clone())
            } else {
                Advertisement::Buying(give.clone())
            })
        });
        // "ill take it" is for whoever advertised last, like "how much?"; "gbow" for whoever just listed one.
        let mut taken = None;
        if ad.is_none()
            && person
            && let Some((quote, _)) = self.advertised(v)
        {
            let also = self.also(v, c, future)?.into_iter();
            let mut on_offer = vec![quote.clone()];
            on_offer.extend(also.map(|more| [more, quote[1].clone()]));
            let countered = (self.reply.as_ref()).is_some_and(
                |r| matches!(&r.kind, ReplyKind::Counter(q) | ReplyKind::Offer(q) if q == quote),
            );
            let buys = money(c, quote[0].kind) && !money(c, quote[1].kind) && !countered;
            taken = on_offer.iter().find_map(|q| turns::takes(body, q, buys, c));
        }
        let took = taken.is_some();
        let ad = ad.or(taken);
        let price = turns::open_price(body, c);
        let offers = if ad.is_none() && price.is_none() && person {
            alternatives(&body.to_ascii_lowercase(), c).unwrap_or_default()
        } else {
            vec![]
        };
        // A bot's list is for people to choose from; its trade window offers another bot the first thing on it.
        let ad = ad.or_else(|| {
            let list = listed(body, c).filter(|_| !person)?;
            parse_advertisement(list.first()?, |s| parse_goods(s, c))
        });
        if ad.is_none() && price.is_none() && offers.is_empty() {
            return Ok(false);
        }
        if let Some(ad) = ad.as_ref().filter(|_| channel == Channel::Local) {
            self.regret(ad, &name, c, v.elapsed_ms)?;
        }
        if v.map.template.as_deref() != Some("nexus")
            || peer
                .account
                .is_some_and(|a| v.recent_market_peers.contains(&a))
        {
            return Ok(true);
        }
        if person
            && !called
            && let Some(account) = peer.account
        {
            let several = offers.iter().filter_map(|offer| {
                let ad = parse_advertisement(offer, |s| parse_goods(s, c))?;
                Some((text_packet(&name, speaker, &recipient, offer), Some(ad)))
            });
            let offers: Vec<_> = if offers.is_empty() {
                vec![(packet.clone(), ad)]
            } else {
                several.collect()
            };
            let ready = offers.iter().any(|(_, ad)| match ad {
                Some(Advertisement::Quote([_, asked]) | Advertisement::Buying(asked)) => {
                    Self::carries(v, asked)
                }
                _ => true,
            });
            let mut near = v.position.distance(peer.position);
            let private = matches!(channel, Channel::Tell(_));
            let (mut offers, mut text) = (offers, text);
            if (question.as_deref() == Some("") || took)
                && let Some((_, at)) = self.advertised(v)
            {
                // "how much?" is for whoever advertised last, and each time it may be about another ad.
                near = (v.elapsed_ms - at) as f32 / 1000.;
                offers = vec![(packet.clone(), None)];
                text = format!("{text} {}", v.elapsed_ms / 10_000);
            }
            self.offered.0 = Some((name.clone(), v.elapsed_ms));
            let peer = (peer.id, account, name);
            let call = Called::new(v, offers, peer, text, (near, ready, private));
            // Live, Dec 28 2026: every repeat of an offer started the wait for an answer again.
            if self.called.0.as_ref().is_none_or(|old| !old.repeats(&call)) {
                self.called.0 = Some(call);
            }
            return Ok(true);
        }
        if self.locked() || self.promised().is_some_and(|a| Some(a) != peer.account) {
            return Ok(true);
        }
        let Some(ad) = ad else {
            if let Some((price, account)) = price.zip(peer.account).filter(|_| person) {
                self.respond(v, (peer.id, account, name), ReplyKind::Ask(price), c)?;
            }
            return Ok(true);
        };
        if self.seat.is_some() {
            let mut mirrored = false;
            if !matches!(channel, Channel::Tell(_))
                && let (Advertisement::Quote(q), Some(account)) = (&ad, peer.account)
            {
                mirrored = self
                    .quote
                    .as_ref()
                    .is_some_and(|own| (&own[0], &own[1]) == (&q[1], &q[0]));
                self.heard.0.push_back((account, q.clone(), v.elapsed_ms));
                if self.heard.0.len() > 128 {
                    self.heard.0.pop_front();
                }
            }
            // Traders that took up every bot's ad ran out of hourly partners in minutes, then stood idle.
            if !mirrored && !person && !self.due(v) {
                return Ok(true);
            }
        }
        if let Advertisement::Quote([_, asked]) | Advertisement::Buying(asked) = &ad
            && withheld(c, asked.kind)
            && self.count(v, asked.kind) > 0
        {
            tracing::info!(account = v.session.account, peer = peer.account, ?asked, value = ?c.item_values.get(asked.kind), reason = "underpriced_gear_withheld", "market request for own gear refused");
            return Ok(true);
        }
        // A person is answered even while the next ad is being typed.
        let free = if person {
            !matches!(&self.outgoing, Some(m) if m.channel != Channel::Local)
        } else {
            // Everyone hears a counter now, and answering it with another would never end.
            counter.is_none()
                && matches!(channel, Channel::Local)
                && self.outgoing.is_none()
                && v.elapsed_ms >= self.next_message_ms
        };
        let objective = self.quote(v, c, future)?;
        let related = |o: &[Goods; 2]| match &ad {
            Advertisement::Quote(q) => o[0].kind == q[1].kind && o[1].kind == q[0].kind,
            Advertisement::Buying(g) => o[0].kind == g.kind,
            Advertisement::Selling(g) => o[1].kind == g.kind,
        };
        if let Advertisement::Quote(q) = &ad {
            if !agreeable(&[q[1].clone(), q[0].clone()], c) {
                tracing::info!(
                    account = v.session.account,
                    peer = peer.account,
                    ?q,
                    give_value = ?c.item_values.get(q[0].kind),
                    want_value = ?c.item_values.get(q[1].kind),
                    reason = "outside_shared_value_policy",
                    "market advertised exchange refused"
                );
                if person
                    && free
                    && let Some(account) = peer.account
                    && let Some(offer) = self.asking(v, c, future, q)?
                {
                    self.bid.0 = Some((account, offer.clone(), v.elapsed_ms + turns::STANDBY_MS));
                    self.respond(v, (peer.id, account, name), ReplyKind::Price(offer), c)?;
                }
                return Ok(true);
            }
            // Ads are invitations to inspect a WINDOW, never evidence of consent or payment.
            if let Some(account) = peer.account
                && self.accepts(v, c, future, q, objective.as_ref())?
            {
                if objective.as_ref().is_some_and(related) {
                    self.quote = objective;
                }
                self.end_errand(v, "counterparty_matched");
                let terms = [q[1].clone(), q[0].clone()];
                if person && peer.position.distance(v.position) >= 12. {
                    // They wrote from across the Nexus: the goods are walked over to them.
                    self.begin_errand(v, account, terms.clone());
                    if free {
                        self.respond(v, (peer.id, account, name), ReplyKind::Deal(terms), c)?;
                    }
                    return Ok(true);
                }
                self.incoming = Some(Incoming::outbound(
                    v,
                    peer.id,
                    account,
                    name.clone(),
                    terms.clone(),
                ));
                if person && free {
                    self.respond(v, (peer.id, account, name), ReplyKind::Deal(terms), c)?;
                }
                tracing::info!(
                    account = v.session.account,
                    peer = account,
                    ?q,
                    "market funded counterparty matched"
                );
                return Ok(true);
            }
        }
        // The same terms are as good for goods in the Vault as for carried ones.
        if let Advertisement::Quote([pays, asked]) = &ad
            && person
            && self.errand.is_none()
            && !self.preparing
            && !Self::carries(v, asked)
            && self.spare(v, c, future, asked.kind)? >= asked.quantity
            && self.welcome(v, c, future, pays, asked)?
            && let Some(account) = peer.account
        {
            let terms = [asked.clone(), pays.clone()];
            self.begin_errand(v, account, terms.clone());
            if free {
                self.respond(v, (peer.id, account, name), ReplyKind::Fetch(terms), c)?;
            }
            return Ok(true);
        }
        // Owner, 2012: a player takes saved potions out of the Vault to buy what it wants, and answers with
        // the potions it has: "nty 3 spd".
        if let Advertisement::Quote(q) = &ad
            && !money(c, q[0].kind)
            && self.errand.is_none()
            && !self.preparing
            && self.wanted(v, c, future, q[0].kind)? >= q[0].quantity
            && let Some(account) = peer.account
        {
            let payment = self.payment(v, c, future, q)?;
            let carried = payment.as_ref().is_some_and(|p| Self::carries(v, &p[0]));
            tracing::info!(
                account = v.session.account,
                peer = account,
                ?q,
                ?payment,
                carried,
                vault_known = self.vault.is_some(),
                "market wanted advertisement answered with own potions"
            );
            if let Some(offer) = payment {
                self.begin_errand(v, account, offer.clone());
                if free {
                    let reply = if carried {
                        ReplyKind::Counter(offer)
                    } else {
                        ReplyKind::Fetch(offer)
                    };
                    self.respond(v, (peer.id, account, name), reply, c)?;
                }
                return Ok(true);
            }
        }
        if self.errand.is_some() {
            return Ok(true);
        }
        // Interest alone supplies neither a peer price nor permission to open a trade, so answer with
        // own carried terms. A counter stays current only while it is this bot's quote.
        if !free {
            return Ok(true);
        }
        let mut counters: Vec<_> = objective.into_iter().collect();
        if self.target.is_none() && !self.preparing {
            counters.extend(self.quotes(v, c, future)?);
        }
        if person {
            counters.retain(|o| agreeable(o, c));
        }
        let carried = |o: &[Goods; 2]| Self::carries(v, &o[0]);
        if let Some(counter) = counters.iter().find(|o| {
            related(o) && !carried(o) && self.count(v, o[0].kind) >= usize::from(o[0].quantity)
        }) && counters.iter().all(|o| !(related(o) && carried(o)))
            && !self.preparing
            && let Some(account) = peer.account
        {
            // Owner, 2012: "I have a tier 11 staff in my vault" — the seller fetches it for the buyer.
            self.begin_errand(v, account, counter.clone());
            self.respond(
                v,
                (peer.id, account, name),
                ReplyKind::Fetch(counter.clone()),
                c,
            )?;
            return Ok(true);
        }
        if let Some(counter) = counters.into_iter().find(|o| related(o) && carried(o))
            && let Some(account) = peer.account
        {
            // Incoming requests inherit this quote; preparation keeps the quote it is banking for.
            if !self.preparing {
                self.quote = Some(counter.clone());
                if person {
                    self.priced(account, v);
                }
            }
            let reply = match ad {
                Advertisement::Quote(_) => ReplyKind::Counter(counter),
                _ if person => ReplyKind::Terms(counter),
                _ => ReplyKind::Offer(counter),
            };
            self.respond(v, (peer.id, account, name), reply, c)?;
        }
        Ok(true)
    }
    pub(in crate::bots) fn recover(&mut self, receipts: Vec<Delivery>) -> Result<()> {
        let Some(b) = &mut self.bargain else {
            return Ok(());
        };
        for (ordinal, r) in receipts.iter().enumerate() {
            ensure!(
                r.terms == b.terms
                    && r.ordinal as usize == ordinal
                    && *r == b.terms.delivery(r.ordinal)?,
                "stale, duplicate or foreign settlement receipt"
            );
        }
        ensure!(
            receipts.len() >= b.confirmed as usize,
            "committed market receipts regressed"
        );
        if b.confirmed as usize != receipts.len() {
            self.trade = None;
        }
        b.confirmed = u8::try_from(receipts.len())?;
        if b.terms.delivery(b.confirmed).is_err()
            && b.resolution.as_deref() != Some("settled_all_installments_transaction_identified")
        {
            // A death before the mind save cannot undo a committed final installment.
            b.resolution = None;
            self.finish("settled_all_installments_transaction_identified");
        }
        Ok(())
    }
    /// Selling is worth a trip when the carried spares matter against what the player already owns, or the Vault is full.
    pub(in crate::bots) fn trip_due(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<bool> {
        if self.locked() || !super::settled(v) {
            return Ok(false);
        }
        if self.quote(v, c, future)?.is_none() {
            return Ok(false);
        }
        if self.cramped() {
            return Ok(true);
        }
        let carried: Vec<i32> = v.character.items[4..]
            .iter()
            .copied()
            .filter(|k| *k >= 0)
            .collect();
        let mut units = 0;
        for kind in carried.iter().copied().collect::<BTreeSet<_>>() {
            let count = carried.iter().filter(|k| **k == kind).count() as u64;
            if let Ok(range) = c.item_values.quote_range(kind) {
                units += range.min * u64::from(self.spare(v, c, future, kind)?).min(count);
            }
        }
        Ok(units >= 12.max(self.wealth(v, c) / 8))
    }
    pub(in crate::bots) fn beneath(&self, v: &PlayerView, c: &Content, kind: i32) -> bool {
        c.item_values
            .quote_range(kind)
            .map_or(0, |r| (r.min + r.max) / 2)
            * 40
            < self.wealth(v, c)
    }
    /// Owned value in catalog units; a rich player does not cross the map for what a poor one would.
    fn wealth(&self, v: &PlayerView, c: &Content) -> u64 {
        v.character
            .items
            .iter()
            .chain(self.vault.iter().flatten())
            .filter_map(|k| c.item_values.quote_range(*k).ok())
            .map(|r| (r.min + r.max) / 2)
            .sum()
    }
    /// Owner, 2012: a nearly full Vault is traded up, four Speed into one Defense, to save space.
    fn cramped(&self) -> bool {
        self.vault
            .as_ref()
            .is_some_and(|vault| vault.iter().filter(|k| **k < 0).count() <= 1)
    }
    /// What a persona could offer from its bag and Vault, by the rules a live visit applies.
    pub(in crate::bots) fn offers(
        v: &PlayerView,
        c: &Content,
        vault: Vec<i32>,
    ) -> Result<BTreeMap<i32, u8>> {
        let market = Self {
            vault: Some(vault),
            seat: Some((0, 0)),
            ..Self::default()
        };
        let future = Some(v.character.class);
        market
            .quotes(v, c, future)?
            .into_iter()
            .map(|q| Ok((q[0].kind, market.spare(v, c, future, q[0].kind)?)))
            .collect()
    }
    /// A quote can lapse for a moment, for example until a bought potion is drunk.
    pub(in crate::bots) fn sold_out(&self, v: &PlayerView) -> bool {
        !self.engaged()
            && !self.preparing
            && self
                .idle_since
                .is_some_and(|since| v.elapsed_ms >= since + 60_000)
    }
    fn expire_session(&mut self, v: &PlayerView, c: &Content) {
        if self.target.is_none()
            && let Some(q) = self.session.as_ref().and_then(|s| s.unsold_quote.as_ref())
            && self.quote.as_ref() == Some(q)
        {
            self.last_unsold_kind = Some(merchandise_kind(q, c));
            self.quote = None;
        }
        if self.seat.is_some() {
            self.quote = None;
        }
        self.end_session(v, "elapsed");
    }
    fn end_session(&mut self, v: &PlayerView, reason: &str) {
        self.preparing = false;
        if let Some(s) = self.session.take() {
            tracing::info!(account=v.session.account,elapsed_ms=v.elapsed_ms,anchor=?s.anchor,until=s.until,reason,"market intentional session ended");
        }
        if self.outgoing.as_ref().is_some_and(|m| advertises(&m.text)) {
            self.outgoing = None;
        }
    }
    pub(in crate::bots) fn decide(
        &mut self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        grid: &Grid,
        rng: &mut impl Rng,
    ) -> Result<Option<Decision>> {
        self.observe(v);
        if self.seat.is_some() {
            // Twenty minutes on average: 38 seats close about four deals a minute and never run out of partners.
            self.next_deal_ms
                .get_or_insert_with(|| v.elapsed_ms + rng.gen_range(0..=40 * 60_000));
        }
        if !self.locked()
            && self.target.is_none()
            && let Some(q) = &self.quote
            && self.wanted(v, c, future, q[1].kind)? == 0
            && !(q[1].kind == SPEED
                && v.character.base_stats[4] < c.classes[&v.character.class].caps[4])
        {
            self.quote = None;
            self.preparing = false;
        }
        if !super::settled(v) {
            return Ok(None);
        }
        if let Some(b) = self.bargain.clone().filter(|b| b.resolution.is_none()) {
            let side = b
                .terms
                .accounts
                .iter()
                .position(|a| *a == v.session.account)
                .context("foreign bargain")?;
            let peer = 1 - side;
            let delivery = b.terms.delivery(b.confirmed)?;
            let remaining = b.terms.goods[side]
                .quantity
                .saturating_sub(b.confirmed * b.terms.batch);
            let failure = if now() >= b.terms.expires {
                Some("expired_remaining_balance_unenforced")
            } else if self.count(v, b.terms.goods[side].kind) < remaining as usize {
                Some("promised_stock_changed_remaining_balance_unenforced")
            } else {
                None
            };
            if let Some(reason) = failure {
                self.finish(reason);
                return Ok(None);
            }
            let mut d = Decision {
                goal: Goal::Wait,
                movement: None,
                aim: None,
                item: None,
                journey: None,
                chat: None,
            };
            if v.map.template.as_deref() != Some("nexus")
                && v.map.template.as_deref() != Some("vault")
            {
                d.journey = Some(Journey::Nexus);
                return Ok(Some(d));
            }
            if !b.agreed && b.confirmed == 0 {
                return Ok(Some(d));
            }
            let own = delivery.quantities[side] as usize;
            let needed = delivery.quantities[peer] as usize;
            let carried = v
                .character
                .items
                .iter()
                .skip(4)
                .filter(|k| **k == b.terms.goods[side].kind)
                .count();
            let free = v.character.items.iter().skip(4).filter(|k| **k < 0).count();
            let bank = carried < own || free + own < needed;
            if v.map.template.as_deref() == Some("vault") {
                let take = (carried < own).then_some(b.terms.goods[side].kind);
                let Some(chest) = Self::chest(v, take) else {
                    return Ok(Some(d));
                };
                let transfer = if carried < own
                    && let Some(from) = chest
                        .contents
                        .iter()
                        .position(|k| *k == b.terms.goods[side].kind)
                    && let Some(to) = v
                        .character
                        .items
                        .iter()
                        .enumerate()
                        .skip(4)
                        .find(|(_, k)| **k < 0)
                        .map(|(i, _)| i)
                {
                    Some(Action::Swap {
                        from: Slot {
                            object: chest.id,
                            slot: from,
                            kind: chest.contents[from],
                        },
                        to: super::own(v, to),
                    })
                } else if bank
                    && let Some(to) = chest.contents.iter().position(|k| *k < 0)
                    && let Some(from) = v
                        .character
                        .items
                        .iter()
                        .enumerate()
                        .skip(4)
                        .find(|(_, k)| **k >= 0 && **k != b.terms.goods[side].kind)
                        .map(|(i, _)| i)
                {
                    Some(Action::Swap {
                        from: super::own(v, from),
                        to: Slot {
                            object: chest.id,
                            slot: to,
                            kind: -1,
                        },
                    })
                } else {
                    None
                };
                if let Some(action) = transfer {
                    d.goal = Goal::Bank(chest.id);
                    if v.position.distance(chest.position) < 1.4 {
                        d.item = Some(action)
                    } else {
                        d.movement = grid.towards(v.position, chest.position)
                    }
                } else if bank {
                    self.finish("vault_capacity_or_stock_unavailable_remaining_balance_unenforced");
                } else {
                    d.journey = Some(Journey::Nexus)
                }
                return Ok(Some(d));
            }
            if bank {
                if let Some(p) = v.objects.iter().find(|p| p.kind == 0x720 && p.usable) {
                    d.goal = Goal::Portal(p.id);
                    if v.position.distance(p.position) < 1.4 {
                        d.journey = Some(Journey::Portal(p.id))
                    } else {
                        d.movement = grid.towards(v.position, p.position)
                    }
                }
                return Ok(Some(d));
            }
            let meeting = Pos {
                x: b.terms.meeting[1] as f32 + 0.5,
                y: b.terms.meeting[2] as f32 + 0.5,
            };
            if v.position.distance(meeting) >= 1. {
                d.movement = grid.towards(v.position, meeting);
                return Ok(Some(d));
            }
            return Ok(Some(d));
        }
        if let Some(g) = &self.incoming {
            let mut d = Decision {
                goal: Goal::Wait,
                movement: None,
                aim: None,
                item: None,
                journey: None,
                chat: None,
            };
            if let Some(p) = v
                .objects
                .iter()
                .find(|p| p.id == g.player && p.account == Some(g.account))
                && p.position.distance(v.position) >= 1.5
            {
                d.movement = grid.towards(v.position, p.position);
            }
            return Ok(Some(d));
        }
        if self.trade.is_some() {
            return Ok(Some(Decision {
                goal: Goal::Wait,
                movement: None,
                aim: None,
                item: None,
                journey: None,
                chat: None,
            }));
        }
        let errand = self.errand_current(v, c, future)?;
        if errand
            && v.map.template.as_deref() == Some("nexus")
            && let Some(d) = self.nexus_errand(v, grid)
        {
            return Ok(Some(d));
        }
        if self.target.is_some() && !errand {
            self.quote = self.goal_quote(v, c, future)?;
            if self.quote.is_none() {
                self.preparing = false;
            }
            if !matches!(v.map.template.as_deref(), Some("nexus") | Some("vault")) {
                if matches!(
                    self.resources(v, c, future)?.map(|p| p.state),
                    Some(AcquisitionState::Funded { .. })
                ) && !self.session_used
                {
                    return Ok(Some(Decision {
                        goal: Goal::Wait,
                        movement: None,
                        aim: None,
                        item: None,
                        journey: Some(Journey::Nexus),
                        chat: None,
                    }));
                }
                return Ok(None);
            }
            // A memory can justify inspection, never a funded quote. At most one refresh per outing.
            if v.map.template.as_deref() == Some("nexus")
                && self.quote.is_none()
                && !self.vault_refreshed
                && self
                    .vault
                    .as_ref()
                    .is_some_and(|items| items.iter().any(|k| *k >= 0 && self.gathers(c, *k)))
                && let Some(d) = self.vault_trip(v, grid)
            {
                return Ok(Some(d));
            }
        }
        if v.map.template.as_deref() == Some("vault")
            && let Some(q) = self.quote.clone()
        {
            let mut d = Decision {
                goal: Goal::Wait,
                movement: None,
                aim: None,
                item: None,
                journey: None,
                chat: None,
            };
            let carried = v
                .character
                .items
                .iter()
                .skip(4)
                .filter(|k| **k == q[0].kind)
                .count();
            let free = v.character.items.iter().skip(4).filter(|k| **k < 0).count();
            // The buyer can only spend surplus that will remain verifiable after leaving the Vault.
            // An errand's stock check already counts the stored keeps.
            let keep = if errand {
                0
            } else {
                self.keep(v, c, future, q[0].kind)?
            };
            let required = keep + usize::from(q[0].quantity);
            let carried_surplus = carried.saturating_sub(keep);
            let need_stock = carried_surplus < usize::from(q[0].quantity);
            let need_space = free + usize::from(q[0].quantity) < usize::from(q[1].quantity);
            let Some(chest) = Self::chest(v, (need_stock && !need_space).then_some(q[0].kind))
            else {
                return Ok(Some(d));
            };
            let transfer = if required > v.character.items.len() - 4
                || Self::verified_count(v, q[0].kind) < required
            {
                None
            } else if need_space {
                chest
                    .contents
                    .iter()
                    .position(|k| *k < 0)
                    .zip(
                        v.character
                            .items
                            .iter()
                            .enumerate()
                            .skip(4)
                            .find(|(_, k)| {
                                **k >= 0
                                    && (**k != q[0].kind
                                        || carried_surplus > usize::from(q[0].quantity))
                            })
                            .map(|(i, _)| i),
                    )
                    .map(|(to, from)| Action::Swap {
                        from: super::own(v, from),
                        to: Slot {
                            object: chest.id,
                            slot: to,
                            kind: -1,
                        },
                    })
            } else if need_stock {
                chest
                    .contents
                    .iter()
                    .position(|k| *k == q[0].kind)
                    .zip(
                        v.character
                            .items
                            .iter()
                            .enumerate()
                            .skip(4)
                            .filter(|(_, k)| **k != q[0].kind)
                            // A full backpack swaps another item into the emptied chest slot.
                            .min_by_key(|(_, k)| **k >= 0)
                            .map(|(i, _)| i),
                    )
                    .map(|(from, to)| Action::Swap {
                        from: Slot {
                            object: chest.id,
                            slot: from,
                            kind: q[0].kind,
                        },
                        to: super::own(v, to),
                    })
            } else {
                None
            };
            if let Some(action) = transfer {
                d.goal = Goal::Bank(chest.id);
                if v.position.distance(chest.position) < 1.4 {
                    d.item = Some(action);
                } else {
                    d.movement = grid.towards(v.position, chest.position);
                }
            } else if !need_stock && !need_space {
                d.journey = Some(Journey::Nexus);
            } else {
                self.quote = None;
                self.preparing = false;
                self.end_errand(v, "vault_stock_or_capacity");
                tracing::info!(
                    account = v.session.account,
                    "market preparation unavailable: own vault stock or capacity changed"
                );
                return Ok(None);
            }
            return Ok(Some(d));
        }
        if self.seat.is_some() && v.map.template.as_deref() == Some("vault") {
            // The offer it came for lapsed, and goods it could wear would otherwise hold it here.
            return Ok(Some(Decision {
                journey: Some(Journey::Nexus),
                ..errand::waiting()
            }));
        }
        if v.map.template.as_deref() != Some("nexus") {
            return Ok(None);
        }
        let mut d = Decision {
            goal: Goal::Wait,
            movement: None,
            aim: None,
            item: None,
            journey: None,
            chat: None,
        };
        if self.trade.is_some() {
            return Ok(Some(d));
        }
        if !self.preparing && self.session.is_none() && self.session_used && self.seat.is_none() {
            return Ok(None);
        }
        if !self.preparing
            && self
                .session
                .as_ref()
                .is_some_and(|s| v.elapsed_ms >= s.until)
        {
            self.expire_session(v, c);
            if self.seat.is_none() {
                return Ok(None);
            }
        }
        if self.seat.is_some() && (self.quote.is_none() || self.quote(v, c, future)? != self.quote)
        {
            self.quote = self.pick(v, c, future, rng)?;
        }
        let Some(quote) = self.quote(v, c, future)? else {
            self.end_session(v, "no_real_exchange");
            self.idle_since.get_or_insert(v.elapsed_ms);
            return Ok(None);
        };
        self.quote = Some(quote.clone());
        if self.session.is_none() && !self.preparing {
            self.session_used = true;
            let purposeful = self.target.is_some();
            let trader = self.trader || self.seat.is_some();
            let admitted = purposeful || trader || self.sought || rng.gen_ratio(1, 2);
            let sought = std::mem::take(&mut self.sought);
            tracing::info!(
                account = v.session.account,
                admitted,
                probability = if purposeful || trader || sought {
                    1.0
                } else {
                    0.5
                },
                reason = if purposeful {
                    "affordable_goal_exchange"
                } else if sought {
                    "came_to_trade_loot"
                } else if admitted {
                    "visit_admitted"
                } else {
                    "visit_declined"
                },
                "market autonomous session admission"
            );
            if !admitted {
                return Ok(None);
            }
            let duration_ms = if self.seat.is_some() {
                // A whole login at one stand: an offer nobody takes changes after a few minutes.
                rng.gen_range(180..=480)
            } else if purposeful || sought || trader {
                rng.gen_range(300..=1200)
            } else {
                rng.gen_range(60..=240)
            } * 1000u64;
            let around = self.seat.map_or(v.position, center);
            // Half tiles to the nearest other player; from four on, one-tile steps cannot meet and any spot is as good.
            let room = |p: &TilePoint| {
                v.player_markers
                    .iter()
                    .filter(|peer| peer.id != v.session.player)
                    .map(|peer| (peer.position.distance(center(*p)) * 2.) as u32)
                    .fold(8, u32::min)
            };
            // 2012 frames: most sellers packed around the arrival point, the rest along the way to the Realm portals.
            let ring = match (self.seat, style(&self.name) % 4) {
                (Some(_), 1) => 8. ..=14.,
                (Some(_), _) => 0. ..=8.,
                (None, _) => 0. ..=7.,
            };
            let clear = |p: Pos| {
                // Arrival tiles are a square of four, so three tiles from the own one may still be another.
                (p.x - around.x).abs().max((p.y - around.y).abs()) > 3.5
                    && self
                        .vault_portal
                        .is_none_or(|portal| center(portal).distance(p) > 2.)
            };
            let spots = grid.walkable.terrain.points().filter(|p| {
                grid.walkable.contains(p)
                    && ring.contains(&center(*p).distance(around))
                    && (self.seat.is_none() || clear(center(*p)))
                    && grid.segment(around, center(*p))
            });
            // The best of three spots stands loosely; the best of all would line traders up in a grid.
            let samples = if self.seat.is_some() { 3 } else { usize::MAX };
            let mut spots = spots.collect::<Vec<_>>();
            spots.shuffle(rng);
            spots.truncate(samples);
            self.session = Some(MarketSession {
                anchor: spots
                    .into_iter()
                    .max_by_key(room)
                    .context("market has no reachable Nexus trading position")?,
                until: v
                    .elapsed_ms
                    .checked_add(duration_ms)
                    .context("market session deadline overflow")?,
                next_move: v.elapsed_ms + 10_000,
                destination: None,
                unsold_quote: None,
                quiet: self.seat.is_some() && rng.gen_ratio(1, 6),
            });
            tracing::info!(account=v.session.account,elapsed_ms=v.elapsed_ms,duration_ms,session=?self.session,?quote,values=%serde_json::to_string(&quote.each_ref().map(|g| c.item_values.get(g.kind)))?,"market intentional session started");
        }
        let carried = v
            .character
            .items
            .iter()
            .skip(4)
            .filter(|k| **k == quote[0].kind)
            .count();
        let free = v.character.items.iter().skip(4).filter(|k| **k < 0).count();
        if carried < usize::from(quote[0].quantity)
            || free + usize::from(quote[0].quantity) < usize::from(quote[1].quantity)
        {
            if self.fetched.take().as_ref() == Some(&quote) {
                // The Vault trip did not help; repeating it would walk a seated trader back and forth all login.
                self.last_unsold_kind = Some(merchandise_kind(&quote, c));
                self.quote = None;
                self.end_session(v, "stock_unfetchable");
                self.idle_since.get_or_insert(v.elapsed_ms);
                return Ok(None);
            }
            self.preparing = true;
            if let Some(trip) = self.vault_trip(v, grid) {
                return Ok(Some(trip));
            }
            self.end_session(v, "vault_unobserved");
            self.idle_since.get_or_insert(v.elapsed_ms);
            tracing::info!(
                account = v.session.account,
                "market preparation unavailable: no observed Vault portal"
            );
            return Ok(None);
        }
        self.preparing = false;
        self.idle_since = None;
        self.fetched = None;
        let buying =
            stat_potion(c, quote[0].kind) && (self.shops() || !stat_potion(c, quote[1].kind));
        let Some(s) = self.session.as_mut() else {
            return Ok(None);
        };
        if v.elapsed_ms >= s.until {
            self.expire_session(v, c);
            return Ok(None);
        }
        if v.position.distance(center(s.anchor)) > 1.5 {
            d.movement = grid.towards(v.position, center(s.anchor));
            return Ok(Some(d));
        }
        if v.elapsed_ms >= s.next_move {
            s.next_move = v.elapsed_ms + 10_000;
            let (x, y) = tile(v.position);
            // The half-tile margin leaves room for ordinary controller reaction steps.
            s.destination = [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
                .into_iter()
                .filter(|p| {
                    center(*p).distance(center(s.anchor)) <= 1.5
                        && grid.segment(v.position, center(*p))
                })
                .choose(rng);
            tracing::info!(account=v.session.account,anchor=?s.anchor,target=?s.destination,"market intentional session local step");
        }
        d.movement = s
            .destination
            .map(center)
            .filter(|p| v.position.distance(*p) > 0.2 && grid.segment(v.position, *p));
        let ad_interval = 6_000 + u64::from(style(&self.name) % 7) * 1_000;
        if self.outgoing.is_none()
            && !s.quiet
            && self.last_queued_ad.as_ref().is_none_or(|(terms, at)| {
                // Leave room for other chat without delaying a new offer.
                let repeat = match (terms == &quote, self.seat) {
                    (false, _) => 1,
                    (true, None) => 3,
                    (true, Some(_)) => 4,
                };
                v.elapsed_ms >= at + repeat * ad_interval
            })
        {
            let [give, want] = [goods_text(&quote[0], c)?, goods_text(&quote[1], c)?];
            let ad = if buying {
                format!("wtb {want} for {give}")
            } else {
                format!("wts {give} for {want}")
            };
            ensure!(
                parse_quote(&ad, c).as_ref() == Some(&quote),
                "unresolvable market quote: {ad}"
            );
            s.unsold_quote = Some(quote.clone());
            self.queue(ad, Channel::Local);
            self.last_queued_ad = Some((quote, v.elapsed_ms));
        }
        Ok(Some(d))
    }
    fn trade_packet(&mut self, p: &Packet, v: &PlayerView) -> Result<bool> {
        let mut r = Reader::new(&p.body);
        match p.id {
            61 => {
                let name = r.utf()?;
                r.done()?;
                self.incoming_request(name, v);
            }
            67 => {
                let read_items = |r: &mut Reader<'_>| -> Result<(Vec<i32>, [bool; 12])> {
                    ensure!(r.i16()? == 12, "market trade start shape");
                    let mut items = Vec::new();
                    let mut tradeable = [false; 12];
                    for t in &mut tradeable {
                        items.push(r.i32()?);
                        r.i32()?;
                        *t = r.u8()? == 1;
                        r.u8()?;
                    }
                    Ok((items, tradeable))
                };
                let (mine, tradeable) = read_items(&mut r)?;
                let peer = r.utf()?;
                let (theirs, _) = read_items(&mut r)?;
                r.done()?;
                self.pending_trade = None;
                self.trade = Some(SessionTrade {
                    binding: [v.session.world, v.session.player, v.session.character],
                    peer,
                    items: [mine, theirs],
                    tradeable,
                    offers: [[false; 12]; 2],
                    ready: v.time_ms + 3000,
                    ready_at: v.clock_at + Duration::from_millis(3000),
                    empty_offer_until: v.clock_at + Duration::from_secs(20),
                    changed: false,
                });
            }
            23 => {
                let values = read_offer(&mut r)?;
                r.done()?;
                if let Some(t) = &mut self.trade {
                    if t.offers[1] != values {
                        self.pending_trade = None;
                        t.empty_offer_until = v.clock_at + Duration::from_secs(20);
                    }
                    t.offers[1] = values;
                    t.ready = v.time_ms + 3000;
                    t.ready_at = v.clock_at + Duration::from_millis(3000);
                }
            }
            18 => {
                read_offer(&mut r)?;
                read_offer(&mut r)?;
                r.done()?;
            }
            12 => {
                let result = r.i32()?;
                let reason = r.utf()?;
                r.done()?;
                self.trade = None;
                if result != 0 {
                    self.pending_trade = None;
                }
                if self.incoming.is_some() {
                    self.end_incoming(v);
                }
                tracing::info!(
                    account = v.session.account,
                    result,
                    reason,
                    "market native trade outcome (not a settlement receipt)"
                );
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
/// Whoever an ad came from, in sight or not.
struct Speaker {
    id: i32,
    account: Option<i32>,
    position: Pos,
}
pub(in crate::bots) fn text_packet(
    name: &str,
    speaker: i32,
    recipient: &str,
    text: &str,
) -> Packet {
    let mut out = wire::Writer::new();
    out.utf(name).i32(speaker).i32(0).u8(5).utf(recipient);
    out.utf(text).utf("");
    Packet {
        id: wire::TEXT,
        body: out.0,
    }
}
pub(in crate::bots) const SPEED: i32 = 0xa21;
const LIFE_GEAR_TIER: u8 = 10;
/// Shorter names 2012 traders typed. A bot writes the first one listed for an item and reads them all.
/// Gear and potions: 2012 chat in YTTSrb6Ydsw, NXm4dhW9IOk and 219DV88QRpI ("exa def", "deepsorc"). Every ring
/// grade and stat was seen there, though not every pair. The holiday names, dhide and hydra come from earlier footage.
const NICKNAMES: [(&str, &str); 74] = [
    ("Chicken Leg of Doom", "chicken leg"),
    ("Anatis Staff", "anatis"),
    ("America Ring", "usa ring"),
    ("Gold Medal", "gold medal"),
    ("Silver Medal", "silver medal"),
    ("Bronze Medal", "bronze medal"),
    ("Potion of Speed", "spd"),
    ("Potion of Speed", "speed"),
    ("Potion of Defense", "def"),
    ("Potion of Defense", "defense"),
    ("Potion of Attack", "att"),
    ("Potion of Attack", "atk"),
    ("Potion of Attack", "attack"),
    ("Potion of Dexterity", "dex"),
    ("Potion of Wisdom", "wis"),
    ("Potion of Vitality", "vit"),
    ("Potion of Life", "life"),
    ("Potion of Mana", "mana"),
    ("Ring of Superior Health", "sup hp"),
    ("Ring of Superior Defense", "sup def"),
    ("Ring of Paramount Health", "para hp"),
    ("Ring of Paramount Magic", "para mp"),
    ("Ring of Paramount Attack", "para atk"),
    ("Ring of Paramount Defense", "para def"),
    ("Ring of Paramount Speed", "para spd"),
    ("Ring of Paramount Vitality", "para vit"),
    ("Ring of Paramount Wisdom", "para wis"),
    ("Ring of Paramount Dexterity", "para dex"),
    ("Ring of Exalted Health", "exa hp"),
    ("Ring of Exalted Magic", "exa mp"),
    ("Ring of Exalted Attack", "exa atk"),
    ("Ring of Exalted Defense", "exa def"),
    ("Ring of Exalted Speed", "exa spd"),
    ("Ring of Exalted Vitality", "exa vit"),
    ("Ring of Exalted Wisdom", "exa wis"),
    ("Ring of Exalted Dexterity", "exa dex"),
    ("Drake Hide Armor", "dhide"),
    ("Drake Hide Armor", "drake hide"),
    ("Hippogriff Hide Armor", "hippo"),
    ("Hydra Skin Armor", "hydra"),
    ("Roc Leather Armor", "roc leather"),
    ("Desolation Armor", "deso"),
    ("Vengeance Armor", "veng"),
    ("Vengeance Armor", "veng armor"),
    ("Abyssal Armor", "abby"),
    ("Robe of the Master", "master robe"),
    ("Robe of the Shadow Magus", "magus"),
    ("Robe of the Moon Wizard", "moon robe"),
    ("Dragonsoul Sword", "dsoul"),
    ("Fire Dagger", "fdagger"),
    ("Ragetalon Dagger", "rage"),
    ("Emeraldshard Dagger", "emmy"),
    ("Agateclaw Dagger", "agate"),
    ("Golden Bow", "gbow"),
    ("Verdant Bow", "vbow"),
    ("Bow of Fey Magic", "fey"),
    ("Wand of Deep Sorcery", "deepsorc"),
    ("Wand of Shadow", "shadow"),
    ("Staff of Horror", "horror"),
    ("Staff of Necrotic Arcana", "necrotic"),
    ("Staff of Necrotic Arcana", "necro"),
    ("Staff of Diabolic Secrets", "dia"),
    ("Golden Shield", "gshield"),
    ("Tome of Renewing", "renewing"),
    ("Seal of the Divine", "divine seal"),
    ("Cloak of the Red Agent", "red agent"),
    ("Magesteel Quiver", "magesteel"),
    ("Essence Tap Skull", "etap"),
    ("Cracked Crystal Skull", "cracked skull"),
    ("Destruction Sphere Spell", "dsphere"),
    ("Demonhunter Trap", "demonhunter"),
    ("Dragonstalker Trap", "dstalker"),
    ("Timelock Orb", "timelock"),
    ("Scepter of Skybolts", "skybolts"),
];
/// A bot keeps one of each Oryx keepsake it collects (about one kind per bot) and sells the rest for potions.
fn collector(v: &PlayerView, kind: i32) -> bool {
    (v.session.account ^ kind).rem_euclid(6) == 0
}
fn advertises(text: &str) -> bool {
    text.starts_with("wts ") || text.starts_with("wtb ")
}
fn style(name: &str) -> u32 {
    name.bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))
}
fn fair(q: &[Goods; 2], c: &Content) -> bool {
    if q[0].kind == q[1].kind || q.iter().any(|g| !(1..=8).contains(&g.quantity)) {
        return false;
    }
    compatible(q, c) || overpays(&q[0], &q[1], c) || overpays(&q[1], &q[0], c)
}
/// Twelfths of a value unit at the one price bots hold a kind to: the cheapest whole basket the guide allows,
/// which is three Speed to a Defense.
fn worth(goods: &Goods, c: &Content) -> Option<u64> {
    let range = c.item_values.quote_range(goods.kind).ok()?;
    let relation = c.item_values.get(goods.kind)?.relation.as_ref();
    let each = match relation {
        _ if goods.kind == SPEED => range.max * 12,
        Some(r) if r.denomination == SPEED => {
            r.quantity.min * c.item_values.quote_range(SPEED).ok()?.max
        }
        _ => range.min * 12,
    };
    Some(each * u64::from(goods.quantity))
}
/// Fair terms on which a bot gives `q[0]` for `q[1]` without losing value. Overlapping guide ranges alone let a
/// person buy four Speed for a Defense and sell three back. Gear bots never sell cannot come round again.
fn agreeable(q: &[Goods; 2], c: &Content) -> bool {
    fair(q, c) && (worth(&q[1], c) >= worth(&q[0], c) || withheld(c, q[1].kind))
}
fn compatible(q: &[Goods; 2], c: &Content) -> bool {
    matches!(
        c.item_values.compatible(
            q.each_ref().map(|g| g.kind),
            q.each_ref().map(|g| g.quantity)
        ),
        Ok(true)
    )
}
/// Potions have no change: the smallest whole number of one kind that covers an item's price is
/// fair, up to twice the item's top price.
fn overpays(pay: &Goods, item: &Goods, c: &Content) -> bool {
    let (Ok(potion), Ok(price)) = (
        c.item_values.quote_range(pay.kind),
        c.item_values.quote_range(item.kind),
    ) else {
        return false;
    };
    let top = price.max * u64::from(item.quantity);
    let covers = |quantity| {
        let paid = Goods {
            kind: pay.kind,
            quantity,
        };
        potion.min * u64::from(quantity) >= top || compatible(&[paid, item.clone()], c)
    };
    stat_potion(c, pay.kind)
        && !money(c, item.kind)
        && potion.max * u64::from(pay.quantity) <= 2 * top
        && covers(pay.quantity)
        && !(1..pay.quantity).any(covers)
}
/// A peer WINDOW pays for `want` with at least the asked goods (any extras must be money), or with
/// one money kind whose lowest value covers the highest value `want` could have. Other mixed
/// baskets stay unpriced.
pub(crate) fn pays(c: &Content, want: &Goods, items: &[i32], offer: &[bool; 12]) -> bool {
    let paid: Vec<i32> = (4..12).filter(|i| offer[*i]).map(|i| items[i]).collect();
    if offer[..4].contains(&true) || paid.is_empty() {
        return false;
    }
    let asked = paid.iter().filter(|k| **k == want.kind).count() as u64;
    if asked >= u64::from(want.quantity) {
        return paid.iter().all(|k| *k == want.kind || money(c, *k));
    }
    if paid.iter().any(|k| *k != paid[0]) {
        return false;
    }
    let count = paid.len() as u64;
    money(c, paid[0])
        && matches!(
            (c.item_values.quote_range(paid[0]), c.item_values.quote_range(want.kind)),
            (Ok(p), Ok(w)) if p.min * count >= w.max * u64::from(want.quantity)
        )
}
/// `pays` for what the bot hands over too: the price of gear may itself have been rounded up, so four Defense
/// in place of the gear must not take the Life potion it was worth.
fn settles(c: &Content, q: &[Goods; 2], items: &[i32], offer: &[bool; 12]) -> bool {
    pays(c, &q[1], items, offer)
        && single_payment(c, items, offer)
            .is_none_or(|paid| paid.kind == q[1].kind || worth(&paid, c) >= worth(&q[0], c))
}
/// What a peer WINDOW holds when that is money of a single kind.
fn single_payment(c: &Content, items: &[i32], offer: &[bool; 12]) -> Option<Goods> {
    let paid: Vec<i32> = (0..12).filter(|i| offer[*i]).map(|i| items[i]).collect();
    let kind = *paid.first()?;
    (money(c, kind) && paid.iter().all(|k| *k == kind)).then_some(Goods {
        kind,
        quantity: paid.len() as u8,
    })
}
/// What 2012 traders paid with: permanent stat potions and Paramount Defense rings. The footage also
/// shows Incantations and Resurrection amulets, left out until they have corrected prices.
fn money(c: &Content, kind: i32) -> bool {
    kind == 0xac0 || stat_potion(c, kind)
}
/// The guide dates from the duplication crash, so its prices for gear worth two Defense or more are
/// far too low: bots may buy such gear but never part with it.
fn withheld(c: &Content, kind: i32) -> bool {
    !money(c, kind)
        && !crate::bots::holiday::collectible(c, kind)
        && c.item_values
            .get(kind)
            .and_then(|value| value.range)
            .is_some_and(|range| range.max >= 24)
}
fn stat_potion(c: &Content, kind: i32) -> bool {
    c.objects
        .get(&(kind as u16))
        .is_some_and(|o| o.stat_increase.is_some())
}
fn merchandise_kind(q: &[Goods; 2], c: &Content) -> i32 {
    q[usize::from(money(c, q[0].kind))].kind
}
fn bounded_quote(give: &Goods, want: &Goods, c: &Content) -> Option<[Goods; 2]> {
    // Nobody offered ordinary gear as payment for other gear.
    if give.kind == want.kind || !money(c, give.kind) && !money(c, want.kind) {
        return None;
    }
    // Smallest whole supplied basket, then smallest requested basket whose researched intervals
    // overlap, preferring an even swap. No ad ever asks for more than the item's price.
    let mut rounded = None;
    for supplied in 1..=give.quantity.min(8) {
        for requested in 1..=want.quantity.min(8) {
            let q = [
                Goods {
                    kind: give.kind,
                    quantity: supplied,
                },
                Goods {
                    kind: want.kind,
                    quantity: requested,
                },
            ];
            if agreeable(&q, c) && (compatible(&q, c) || overpays(&q[0], &q[1], c)) {
                if worth(&q[0], c) == worth(&q[1], c) {
                    return Some(q);
                }
                rounded.get_or_insert(q);
            }
        }
    }
    rounded
}
/// "selling t7 bow", "S> t4 skull 1 speed". Nobody named a ring by its tier.
pub(in crate::bots) fn tier_name(item: &crate::content::Object) -> Option<String> {
    let word = (TYPE_WORDS.iter()).find(|word| slot_type(word) == Some(item.slot_type))?;
    Some(format!("t{} {word}", item.tier?))
}
pub(in crate::bots) fn goods_text(g: &Goods, c: &Content) -> Result<String> {
    Ok(format!("{} {}", g.quantity, short_name(g.kind, c)?))
}
pub(in crate::bots) fn short_name(kind: i32, c: &Content) -> Result<String> {
    let item = c.get(u16::try_from(kind)?)?;
    Ok(
        if let Some((_, nick)) = NICKNAMES.iter().find(|(full, _)| *full == item.name) {
            (*nick).to_owned()
        } else if item.name.len() > 17
            && let Some(tiered) = tier_name(item)
        {
            tiered
        } else {
            item.name.clone()
        },
    )
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) enum Advertisement {
    Quote([Goods; 2]),
    Buying(Goods),
    Selling(Goods),
}

pub(in crate::bots) fn parse_goods(s: &str, c: &Content) -> Option<Goods> {
    let s = s.trim();
    // "1def", "3dex pots"
    let (digits, rest) =
        s.split_at(s.len() - s.trim_start_matches(|ch: char| ch.is_ascii_digit()).len());
    let spaced = format!("{digits} {}", rest.trim_start());
    let s = if digits.is_empty() { s } else { &spaced };
    let (quantity, name) = if let Some((n, rest)) = s.split_once(' ') {
        if let Ok(n) = n.parse::<u8>() {
            (n, rest)
        } else {
            (1, s)
        }
    } else {
        (1, s)
    };
    if !(1..=8).contains(&quantity) {
        return None;
    }
    let nick = |name: &str| NICKNAMES.iter().find(|(_, nick)| *nick == name);
    let pots = ["s", " pot", " pots", " potion", " potions"];
    let name = nick(name)
        .or_else(|| (pots.iter()).find_map(|end| nick(name.strip_suffix(end)?)))
        .map_or(name, |(full, _)| full);
    let kind = if let Some((tier, slot)) = tiered(name) {
        let mut items = c
            .objects
            .values()
            .filter(|o| o.class == "Equipment" && o.tier == Some(tier) && o.slot_type == slot);
        let kind = i32::from(items.next()?.kind);
        if items.next().is_some() {
            return None;
        }
        kind
    } else if name.contains(|ch: char| !ch.is_alphanumeric() && !" '.".contains(ch)) {
        return None;
    } else {
        c.item_values.named(name)?
    };
    Some(Goods { kind, quantity })
}

/// "t10 robe", "robe t10", "tier 10 heavy armor". Live: "buying t4 scepter" went unanswered.
fn tiered(name: &str) -> Option<(u8, i32)> {
    let name = name.replace("tier ", "t").replace(" armor", "");
    let (first, last) = name.split_once(' ')?;
    [(first, last), (last, first)]
        .into_iter()
        .find_map(|(tier, kind)| Some((tier.strip_prefix('t')?.parse().ok()?, slot_type(kind)?)))
}

/// The item behind any name players use for it.
pub(in crate::bots) fn named(name: &str, c: &Content) -> Option<i32> {
    let nick = NICKNAMES.iter().find(|(_, nick)| *nick == name);
    c.item_values.named(nick.map_or(name, |(full, _)| full))
}
/// What goes in a slot, in words.
pub(in crate::bots) fn slot_word(slot: i32) -> Option<&'static str> {
    match slot {
        6 => Some("leather armor"),
        7 => Some("heavy armor"),
        9 => Some("ring"),
        _ => (TYPE_WORDS.iter().copied()).find(|word| slot_type(word) == Some(slot)),
    }
}
/// One word per type `slot_type` reads, for writing gear by tier.
const TYPE_WORDS: [&str; 21] = [
    "sword", "dagger", "bow", "tome", "shield", "leather", "heavy", "wand", "spell", "seal",
    "cloak", "robe", "quiver", "helm", "staff", "poison", "skull", "trap", "orb", "prism",
    "scepter",
];
fn slot_type(word: &str) -> Option<i32> {
    Some(match word.strip_suffix('s').unwrap_or(word) {
        "sword" => 1,
        "dagger" | "dirk" => 2,
        "bow" => 3,
        "tome" => 4,
        "shield" => 5,
        "leather" | "hide" => 6,
        "heavy" | "mail" => 7,
        "wand" => 8,
        "spell" => 11,
        "seal" => 12,
        "cloak" => 13,
        "robe" => 14,
        "quiver" => 15,
        "helm" => 16,
        "staff" | "stave" => 17,
        "poison" => 18,
        "skull" => 19,
        "trap" => 20,
        "orb" => 21,
        "prism" => 22,
        "scepter" | "scep" => 23,
        _ => return None,
    })
}

pub(in crate::bots) fn counter_body(text: &str) -> Option<&str> {
    ["nty ", "nah ", "can do ", "no thx ", "sry "]
        .into_iter()
        .find_map(|p| text.strip_prefix(p))
}

/// "s>3 dex b>1def" or "buying def selling 3 dex" as what is sold and what is bought.
fn both_sides(text: &str) -> Option<[&str; 2]> {
    const SELL: [&str; 5] = ["s>", "wts ", "selling ", "sell ", "t>"];
    const BUY: [&str; 4] = ["b>", "wtb ", "buying ", "buy "];
    let split = |first: &[&str], second: &[&str]| {
        let rest = first.iter().find_map(|word| text.strip_prefix(word))?;
        second.iter().find_map(|word| {
            let (first, second) = rest.split_once(&format!(" {word}"))?;
            Some([first, second].map(|side| side.trim_matches([' ', ',', '/', '-'])))
        })
    };
    split(&SELL, &BUY).or_else(|| split(&BUY, &SELL).map(|[bought, sold]| [sold, bought]))
}

/// The offer without its shouting and the name at its end: "S> SUP DEF @@@@Trader!!!".
fn unsigned(text: &str) -> Option<&str> {
    const SHOUT: [char; 3] = ['!', '@', ' '];
    let text = text.trim_end_matches(SHOUT);
    let Some((offer, name)) = text.rsplit_once('@') else {
        return Some(text);
    };
    let name = name.trim_start();
    (name.len() <= 16 && name.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| offer.trim_end_matches(SHOUT))
        .filter(|offer| !offer.contains(['@', '!']))
}
fn opened(text: &str) -> Option<(&'static str, &str)> {
    [
        "wts ", "sell ", "selling ", "s>", "trading ", "trade ", "t>", "wtb ", "buy ", "buying ",
        "b>",
    ]
    .into_iter()
    .find_map(|opening| Some((opening, text.strip_prefix(opening)?.trim())))
}

/// "selling magesteel and dsphere 1 spd each" as one ad for each of them. A price that covers only part of the list,
/// or several goods together, stays unread.
fn listed(text: &str, c: &Content) -> Option<Vec<String>> {
    let lower = text.trim().to_ascii_lowercase().replace(" >", ">");
    let (opening, body) = opened(unsigned(&lower)?)?;
    let (body, each) = (body.strip_suffix(" each")).map_or((body, false), |body| (body, true));
    let ads: Vec<_> = body
        .split([',', '/', '&'])
        .flat_map(|part| part.split(" and "))
        .flat_map(|part| part.split(opening))
        .map(str::trim)
        .filter(|goods| !goods.is_empty())
        .map(|goods| format!("{opening}{goods}"))
        .collect();
    let read = |ad: &String| parse_advertisement(ad, |s| parse_goods(s, c));
    let priced = |ad: &String| Some(matches!(read(ad)?, Advertisement::Quote(_)));
    let priced: Vec<_> = ads.iter().map(priced).collect::<Option<_>>()?;
    let (last, others) = priced.split_last()?;
    if others.is_empty() {
        return None;
    }
    if !each {
        return others.iter().all(|p| p == last).then_some(ads);
    }
    let Advertisement::Quote([give, want]) = read(ads.last()?)? else {
        return None;
    };
    let price = if opening.starts_with(['b']) || opening == "wtb " {
        give
    } else {
        want
    };
    let price = goods_text(&price, c).ok()?;
    let (last, others) = ads.split_last()?;
    let others = others.iter().map(|ad| format!("{ad} for {price}"));
    let ads: Vec<_> = others.chain([last.clone()]).collect();
    ads.iter()
        .all(|ad| matches!(read(ad), Some(Advertisement::Quote(_))))
        .then_some(ads)
}

pub(in crate::bots) fn parse_advertisement(
    text: &str,
    parse: impl Fn(&str) -> Option<Goods>,
) -> Option<Advertisement> {
    let lower = text.trim().to_ascii_lowercase().replace(" >", ">");
    let text = unsigned(&lower)?;
    if let Some([sold, bought]) = both_sides(text) {
        let q = [parse(sold)?, parse(bought)?];
        return (q[0].kind != q[1].kind).then_some(Advertisement::Quote(q));
    }
    let opening = opened(text).map(|(prefix, body)| {
        let buying = matches!(prefix, "wtb " | "buy " | "buying " | "b>");
        (body, buying)
    });
    let (body, buying) = opening.unwrap_or((text, false));
    let explicit = body
        .split_once(" for ")
        .or_else(|| body.split_once('='))
        // "S> Life [ 5 Def ]", "B>Necrotic(1ATK)"
        .or_else(|| {
            let priced = body.strip_suffix([')', ']'])?;
            priced.split_once(['(', '['])
        })
        // "buying def with 3 spd", "S> Mnova - 2 Life"
        .or_else(|| body.split_once(" with ").filter(|_| buying))
        .or_else(|| body.split_once(" - "));
    let mut candidates = Vec::new();
    if let Some((first, second)) = explicit {
        candidates.push([parse(first.trim())?, parse(second.trim())?]);
    } else if opening.is_some() {
        // First as one name: "roc leather armor" is no Roc for a Leather Armor.
        if let Some(goods) = parse(body) {
            return Some(if buying {
                Advertisement::Buying(goods)
            } else {
                Advertisement::Selling(goods)
            });
        }
        for (i, _) in body.char_indices().filter(|(_, ch)| *ch == ' ') {
            if let (Some(first), Some(second)) =
                (parse(body[..i].trim()), parse(body[i + 1..].trim()))
            {
                candidates.push([first, second]);
            }
        }
    }
    if candidates.len() != 1 {
        return None;
    }
    let mut q = candidates.pop()?;
    if q[0].kind == q[1].kind {
        return None;
    }
    if buying {
        q.swap(0, 1);
    }
    Some(Advertisement::Quote(q))
}

/// Each "or" can double the number of offers, even with no separator between the goods and price.
pub(in crate::bots) fn too_many_choices(text: &str) -> bool {
    text.split_whitespace()
        .filter(|w| w.eq_ignore_ascii_case("or"))
        .nth(2)
        .is_some()
}

/// "buy t10 or t11 robe 1 spd" or "selling gbow, dhide" as the ads it stands for. Never take just the part that parsed.
pub(in crate::bots) fn alternatives(text: &str, c: &Content) -> Option<Vec<String>> {
    if too_many_choices(text) {
        return None;
    }
    fn expand(text: &str, c: &Content, budget: &mut usize) -> Option<Vec<String>> {
        *budget = budget.checked_sub(1)?;
        let words: Vec<_> = text.split_whitespace().collect();
        let Some(or) = words.iter().position(|w| w.eq_ignore_ascii_case("or")) else {
            parse_advertisement(text, |s| parse_goods(s, c))?;
            return Some(vec![text.to_owned()]);
        };
        let without = |from: usize, to: usize| [&words[..from], &words[to..]].concat().join(" ");
        (1..=4usize.min(or)).find_map(|before| {
            (1..=4usize.min(words.len() - or - 1)).find_map(|after| {
                let end = or + after + 1;
                if words[or + 1..end]
                    .iter()
                    .any(|w| w.eq_ignore_ascii_case("or"))
                {
                    return None;
                }
                let mut first = expand(&without(or, end), c, budget)?;
                first.extend(expand(&without(or - before, or + 1), c, budget)?);
                Some(first)
            })
        })
    }
    // A short line may still admit many ways to share words around "or".
    listed(text, c).or_else(|| expand(text, c, &mut 64))
}

pub(in crate::bots) fn parse_quote(text: &str, c: &Content) -> Option<[Goods; 2]> {
    match parse_advertisement(text, |s| parse_goods(s, c))? {
        Advertisement::Quote(q) => Some(q),
        // Interest alone supplies neither a price nor consent to an exchange.
        Advertisement::Buying(_) | Advertisement::Selling(_) => None,
    }
}
pub(in crate::bots) fn read_offer(r: &mut Reader<'_>) -> Result<[bool; 12]> {
    ensure!(r.i16()? == 12, "market offer shape");
    let mut a = [false; 12];
    for b in &mut a {
        let n = r.u8()?;
        ensure!(n <= 1, "market offer boolean");
        *b = n == 1;
    }
    Ok(a)
}

#[cfg(test)]
mod crowd_tests;
#[cfg(test)]
mod exchange_tests;
#[cfg(test)]
mod incoming_tests;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turn_tests;

#[cfg(test)]
mod current_message_tests {
    use super::*;

    #[tokio::test]
    async fn market_current_message_cancels_after_stock_context_changes() {
        let (dir, app) = crate::server::test_app();
        app.world.clock.set_paused(true);
        let (owner, id, _packets, _brain) = crate::bots::runtime::tests::actor(
            &app,
            "market-current-747",
            "Trader",
            [SPEED, SPEED, SPEED, SPEED, SPEED, -1, -1, -1],
        )
        .await;
        let mut v = app.world.player_view(id).await.unwrap();
        let mut market = Market {
            name: "Trader".into(),
            ..Market::default()
        };
        market.session = Some(MarketSession {
            anchor: tile(v.position),
            until: v.elapsed_ms + 60000,
            next_move: 0,
            destination: None,
            unsold_quote: None,
            quiet: false,
        });
        let q = market.quote(&v, &app.content, None).unwrap().unwrap();
        let message = Message {
            text: format!(
                "wts {} for {}",
                goods_text(&q[0], &app.content).unwrap(),
                goods_text(&q[1], &app.content).unwrap()
            ),
            channel: Channel::Local,
        };
        assert!(
            market
                .message_current(&message, &v, &app.content, None)
                .unwrap()
        );
        v.character.items[4..].fill(-1);
        assert!(
            !market
                .message_current(&message, &v, &app.content, None)
                .unwrap()
        );
        let refusal = Message {
            text: format!("nty need {}", goods_text(&q[1], &app.content).unwrap()),
            channel: Channel::Local,
        };
        assert!(
            !market
                .message_current(&refusal, &v, &app.content, None)
                .unwrap()
        );
        drop((owner, app));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
