use super::*;
use phrases::Meaning::{self, *};
use serde::{Deserialize, Serialize};

const HEALTH: i32 = 0xa22;
/// Live, Dec 28 2026: begging for potions was 44% of what bots said in Realms.
const ASK_AGAIN_MS: u64 = 20 * 60_000;
const THANK_AGAIN_MS: u64 = 120_000;
/// How long each player nearer to a request gets to answer it first.
const TURN_MS: u64 = 3000;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Interaction {
    HealedBy,
    ReceivedHealth,
    GaveHealth,
    ReceivedEquipment,
    GaveEquipment,
    Refused,
    Recognized,
    // A new kind must be readable one release before it is written, or a rollback could not load the mind.
    Talked,
    Adventured,
    BeatBoss,
    SawDie,
}
impl Interaction {
    /// Worth more than the heals a bot gets every minute.
    pub(in crate::bots) fn rare(&self) -> bool {
        !matches!(self, Self::HealedBy | Self::Refused | Self::Recognized)
    }
}
// A new field makes the previous release's backup check refuse the mind, so a rollback would stop the backups.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Episode {
    pub account: i32,
    pub name: String,
    pub own_character: i32,
    pub interaction: Interaction,
    pub amount: i32,
}
#[derive(Clone, Debug, PartialEq)]
struct Gift {
    account: i32,
    player: i32,
    name: String,
    giving: bool,
    kind: i32,
    item_name: String,
    equipment: Option<equipment::Candidate>,
    until: u64,
    /// How far the other may stand until the trade opens.
    reach: f32,
    session: [i32; 3],
    requested: bool,
    consent: bool,
    acceptance: Option<crate::store::GiftAcceptance>,
    cancelled: bool,
}
impl Gift {
    fn matches(&self, acceptance: &crate::store::GiftAcceptance, v: &PlayerView) -> bool {
        self.session == [v.session.world, v.session.player, v.session.character]
            && acceptance.session == self.session
            && acceptance.own.account == v.session.account
            && acceptance.own.character == v.session.character
            && acceptance.peer.account == self.account
            && acceptance.peer_player == self.player
            && acceptance.peer_name == self.name
            && acceptance.giving == self.giving
            && acceptance.kind == self.kind
    }
}
/// Something to say; its words are chosen when it is typed.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    meaning: Meaning,
    to: String,
    named: bool,
    item: Option<String>,
    until: u64,
}
/// A request or offer of a health potion that this player may answer.
#[derive(Clone, Debug, PartialEq)]
struct Request {
    asks: bool,
    account: i32,
    player: i32,
    name: String,
    named: bool,
    willingness: f32,
    due: u64,
}
/// Asking for health: from when again, whom already, and when each of them was last around.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::bots) struct Pleas {
    next: u64,
    begged: BTreeMap<i32, u64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Life {
    pub episodes: VecDeque<Episode>,
    #[serde(skip)]
    gift: Option<Gift>,
    #[serde(skip)]
    drop: Option<equipment::Candidate>,
    #[serde(skip)]
    pub(in crate::bots) outgoing: Option<String>,
    #[serde(skip)]
    line: Option<Line>,
    #[serde(skip)]
    pub(in crate::bots) voice: phrases::Voice,
    #[serde(skip)]
    heard: Option<Request>,
    /// The player asked for a health potion, and until when any "sure" of theirs answers it.
    #[serde(skip)]
    asked: Option<(i32, u64)>,
    #[serde(skip)]
    next_thanks: u64,
    #[serde(skip)]
    heal_notice: i32,
    #[serde(skip)]
    heal_tick: u64,
    #[serde(skip)]
    heal_origin: Option<(f32, f32)>,
    #[serde(skip)]
    next_request: u64,
    #[serde(skip)]
    pleas: Pleas,
    #[serde(skip)]
    waiting: Option<(i32, u64)>,
    #[serde(skip)]
    recognized: BTreeSet<i32>,
    #[serde(skip)]
    private_trial: Option<(i32, u64)>,
}
fn health(v: &PlayerView) -> usize {
    v.character
        .items
        .iter()
        .skip(4)
        .filter(|k| **k == HEALTH)
        .count()
}
/// Bots only trade with whoever is beside them; a person may be a few steps off and is walked to.
fn reach(people: &BTreeSet<i32>, player: i32) -> f32 {
    if people.contains(&player) { 8. } else { 2. }
}
fn one_in(v: &PlayerView, player: i32, n: u64) -> bool {
    let roll = format!("{}:{player}:{}", v.session.account, v.elapsed_ms);
    (persona::seed(&roll) >> 24).is_multiple_of(n)
}
impl Life {
    fn speaking(&self) -> bool {
        self.line.is_some() || self.outgoing.is_some()
    }
    /// A line of this player's just appeared; whatever it asked for may be answered until then.
    pub(in crate::bots) fn appeared(&mut self, until: u64) {
        if let Some((_, open)) = &mut self.asked {
            *open = until;
        }
        if let Some(gift) = self.gift.as_mut().filter(|g| !g.requested) {
            gift.until = gift.until.max(until);
        }
    }
    fn hush(&mut self) {
        self.line = None;
        self.outgoing = None;
    }
    fn speak(&mut self, v: &PlayerView, meaning: Meaning, to: &str, named: bool) {
        self.line = Some(Line {
            meaning,
            to: to.into(),
            named,
            item: None,
            until: v.elapsed_ms + 8000,
        });
    }
    /// Says yes to an outing.
    pub(in crate::bots) fn agree(&mut self, v: &PlayerView, host: &str) {
        if !self.speaking() {
            self.speak(v, Meaning::Accept, host, false);
        }
    }
    pub(super) fn equipment_due(&self, v: &PlayerView) -> bool {
        !self.gift_active() && !self.speaking() && v.elapsed_ms >= self.next_request
    }
    /// Whether this player is giving something away, other than an offer to `account` that is still only words.
    pub(super) fn giving_elsewhere(&self, account: i32) -> bool {
        self.drop.is_some()
            || (self.gift.as_ref())
                .is_some_and(|g| g.account != account || g.requested || g.equipment.is_none())
    }
    /// Offers someone the gear they asked for, whatever this player was about to say.
    pub(in crate::bots) fn give_asked(
        &mut self,
        v: &PlayerView,
        c: &Content,
        candidate: equipment::Candidate,
    ) -> Result<()> {
        self.hush();
        self.gift = None;
        self.next_request = v.elapsed_ms;
        self.offer_equipment(v, c, candidate, false)
    }
    pub(super) fn offer_equipment(
        &mut self,
        v: &PlayerView,
        c: &Content,
        candidate: equipment::Candidate,
        drop: bool,
    ) -> Result<()> {
        ensure!(
            self.equipment_due(v),
            "equipment generosity already occupied"
        );
        self.next_request = v.elapsed_ms + 60000;
        tracing::info!(
            account = v.session.account,
            ?candidate,
            drop,
            "equipment generosity initial opportunity; not delivery"
        );
        if drop {
            self.drop = Some(candidate);
            return Ok(());
        }
        let item_name = pursuits::market::short_name(candidate.kind, c)?;
        self.speak(v, OfferItem, &candidate.recipient_name, true);
        self.line.as_mut().expect("spoken above").item = Some(item_name.clone());
        self.gift = Some(Gift {
            account: candidate.recipient_account,
            player: candidate.recipient_player,
            name: candidate.recipient_name.clone(),
            giving: true,
            kind: candidate.kind,
            item_name,
            reach: candidate.requested.map_or(2., |_| equipment::EARSHOT),
            until: v.elapsed_ms
                + if candidate.requested.is_some() {
                    30_000
                } else {
                    15_000
                },
            equipment: Some(candidate),
            session: [v.session.world, v.session.player, v.session.character],
            requested: false,
            consent: false,
            acceptance: None,
            cancelled: false,
        });
        Ok(())
    }
    pub(in crate::bots) fn cancel_composition(&mut self) {
        self.hush();
        if let Some(gift) = &mut self.gift {
            gift.cancelled = true;
        }
    }
    /// Where the other stands, while an agreed gift still has to be brought there.
    pub(in crate::bots) fn bring_to(&self, v: &PlayerView) -> Option<Pos> {
        let g = (self.gift.as_ref()).filter(|g| g.consent && g.acceptance.is_none())?;
        let at = v.objects.iter().find(|p| p.id == g.player)?.position;
        (at.distance(v.position) >= 1.5).then_some(at)
    }
    pub(in crate::bots) fn gift_active(&self) -> bool {
        self.gift.is_some() || self.drop.is_some()
    }
    pub(in crate::bots) fn bind(&mut self) {
        *self = Self {
            episodes: std::mem::take(&mut self.episodes),
            voice: std::mem::take(&mut self.voice),
            pleas: std::mem::take(&mut self.pleas),
            ..Self::default()
        };
    }
    pub(crate) fn validate(&self, own: i32) -> Result<()> {
        ensure!(
            self.episodes.len() <= 32
                && self.episodes.iter().all(|e| e.account > 0
                    && e.account != own
                    && !e.name.is_empty()
                    && e.name.len() <= 16
                    && e.own_character > 0
                    && e.amount >= 0),
            "invalid factual acquaintance episodes"
        );
        Ok(())
    }
    pub(in crate::bots) fn remember(
        &mut self,
        v: &PlayerView,
        account: i32,
        name: String,
        interaction: Interaction,
        amount: i32,
    ) {
        let episode = Episode {
            account,
            name,
            own_character: v.session.character,
            interaction,
            amount,
        };
        self.recognized.insert(account);
        let same = |e: &Episode| e.account == account && e.interaction == episode.interaction;
        if (self.episodes.iter().rfind(|e| e.account == account))
            .is_some_and(|e| same(e) && e.own_character == episode.own_character)
        {
            return;
        }
        self.episodes.retain(|e| !same(e));
        tracing::info!(
            account = v.session.account,
            character = v.session.character,
            peer = account,
            ?episode,
            "autonomous factual social episode"
        );
        self.episodes.push_back(episode);
        if self.episodes.len() > 32 {
            // Any heal goes before a rarer moment; talks, only ever had with people, stay longest but not for good.
            let (weakest, _) = (self.episodes.iter().enumerate())
                .min_by_key(|(age, e)| {
                    let talk = e.interaction == Interaction::Talked;
                    age + 64 * usize::from(e.interaction.rare()) + 16 * usize::from(talk)
                })
                .expect("too many episodes");
            self.episodes.remove(weakest);
        }
    }
    /// How many kinds of moments this player shared with another, at most three.
    pub(in crate::bots) fn bond(&self, account: i32) -> usize {
        (self.episodes.iter())
            .filter(|e| {
                e.account == account
                    && !matches!(
                        e.interaction,
                        Interaction::Refused | Interaction::Recognized
                    )
            })
            // Minds saved before Dec 28 2026 can hold many heals from one account.
            .map(|e| &e.interaction)
            .collect::<BTreeSet<_>>()
            .len()
            .min(3)
    }
    pub(in crate::bots) fn known(&self, account: i32) -> bool {
        self.bond(account) > 0
    }
    /// Only help earns being asked for help; asking everyone it met would spam "spare health?".
    fn helped(&self, account: i32) -> bool {
        self.episodes.iter().any(|e| {
            e.account == account
                && matches!(
                    e.interaction,
                    Interaction::HealedBy
                        | Interaction::ReceivedHealth
                        | Interaction::GaveHealth
                        | Interaction::ReceivedEquipment
                        | Interaction::GaveEquipment
                )
        })
    }
    fn wants_health(v: &PlayerView) -> bool {
        health(v) < 2 && v.character.items.iter().skip(4).any(|k| *k < 0)
    }
    fn generous(
        &self,
        v: &PlayerView,
        p: &crate::world::view::VisibleObject,
        willingness: f32,
    ) -> bool {
        health(v) > 2
            && v.character.hp * 4 >= v.character.stats[0] * 3
            && (willingness >= 6. || p.account.is_some_and(|a| self.known(a)))
    }
    fn stands(&self, g: &Gift, v: &PlayerView, willingness: f32, trading: bool) -> bool {
        let reach = if trading { 2. } else { g.reach };
        v.elapsed_ms < g.until
            && v.objects.iter().any(|p| {
                p.id == g.player
                    && p.account == Some(g.account)
                    && p.name == g.name
                    && p.hp > 0
                    && v.position.distance(p.position) < reach
                    && if g.giving {
                        g.equipment.is_some() || self.generous(v, p, willingness)
                    } else {
                        Self::wants_health(v)
                    }
            })
    }
    fn answer(&mut self, v: &PlayerView, request: Request, people: &BTreeSet<i32>) {
        let person = people.contains(&request.player);
        let gift = Gift {
            account: request.account,
            player: request.player,
            name: request.name.clone(),
            giving: request.asks,
            kind: HEALTH,
            item_name: "health".into(),
            equipment: None,
            until: v.elapsed_ms + 30_000,
            reach: reach(people, request.player),
            session: [v.session.world, v.session.player, v.session.character],
            requested: false,
            consent: true,
            acceptance: None,
            cancelled: false,
        };
        if self.stands(&gift, v, request.willingness, false) {
            tracing::info!(
                account = v.session.account,
                peer = request.account,
                giving = request.asks,
                named = request.named,
                "health gift agreed; not delivery"
            );
            self.gift = Some(gift);
            // The trade window tells another bot that its potion is welcome.
            if request.asks || person {
                let meaning = if request.asks { Give } else { Accept };
                self.speak(v, meaning, &request.name, one_in(v, request.player, 4));
            }
        } else if request.named {
            if person && one_in(v, request.player, 2) {
                let meaning = if request.asks { Refuse } else { Decline };
                self.speak(v, meaning, &request.name, false);
            }
            self.remember(v, request.account, request.name, Interaction::Refused, 0);
        }
    }
    pub(in crate::bots) fn receive(
        &mut self,
        packet: &Packet,
        v: &PlayerView,
        own_name: &str,
        willingness: f32,
        people: &BTreeSet<i32>,
        incoming_trade: bool,
    ) -> Result<bool> {
        if incoming_trade && packet.id == wire::TEXT {
            tracing::info!(
                account = v.session.account,
                reason = "active_incoming_trade",
                "canonical social gift uptake declined"
            );
            return Ok(false);
        }
        if self.heal_tick != v.tick {
            self.heal_notice = 0;
            self.heal_origin = None;
        }
        let mut r = Reader::new(&packet.body);
        if packet.id == wire::NOTIFICATION {
            let target = r.i32()?;
            let text = r.utf()?;
            let color = r.i32()? as u32;
            r.done()?;
            if target == v.session.player
                && color == 0xff00ff00
                && let Some(amount) = text.strip_prefix('+')
            {
                self.heal_notice = amount.parse().context("invalid native healing amount")?;
                self.heal_tick = v.tick;
            }
            return Ok(false);
        }
        if packet.id == wire::SHOW_EFFECT {
            let effect = r.u8()?;
            let target = r.i32()?;
            let a = Pos {
                x: r.f32()?,
                y: r.f32()?,
            };
            r.f32()?;
            r.f32()?;
            r.i32()?;
            r.done()?;
            if effect == 1 && target == v.session.player && self.heal_notice > 0 {
                self.heal_origin = Some((a.x, a.y));
            }
            if effect == 5
                && self.heal_notice > 0
                && let Some(origin) = self.heal_origin.take()
            {
                if let Some(p) = v.objects.iter().find(|p| {
                    p.id == target
                        && p.kind == PRIEST
                        && p.position.distance(Pos {
                            x: origin.0,
                            y: origin.1,
                        }) < 0.5
                        && p.hp > 0
                }) && let Some(account) = p.account
                {
                    let amount = self.heal_notice;
                    self.remember(v, account, p.name.clone(), Interaction::HealedBy, amount);
                    let rarely = if people.contains(&p.id) { 3 } else { 15 };
                    if !self.speaking()
                        && self.gift.is_none()
                        && v.elapsed_ms >= self.next_thanks
                        && one_in(v, p.id, rarely)
                    {
                        self.next_thanks = v.elapsed_ms + THANK_AGAIN_MS;
                        let meaning = if one_in(v, account, 3) {
                            ThanksHeal
                        } else {
                            Thanks
                        };
                        self.speak(v, meaning, &p.name, false);
                    }
                }
                self.heal_notice = 0;
            }
            return Ok(false);
        }
        if packet.id == 12 && self.gift.is_some() {
            let result = r.i32()?;
            r.utf()?;
            r.done()?;
            let g = self.gift.take().unwrap();
            self.hush();
            tracing::info!(
                account = v.session.account,
                peer = g.account,
                result,
                "gift ended without a verified transaction receipt"
            );
            return Ok(false);
        }
        if packet.id != wire::TEXT {
            return Ok(false);
        }
        let name = r.utf()?;
        let actor = r.i32()?;
        r.i32()?;
        r.u8()?;
        let recipient = r.utf()?;
        let text = r.utf()?;
        r.utf()?;
        r.done()?;
        if actor == v.session.player || !(recipient.is_empty() || recipient == own_name) {
            return Ok(false);
        }
        let Some(p) = v
            .objects
            .iter()
            .find(|p| p.id == actor && p.name == name && p.hp > 0 && !p.equipped.is_empty())
        else {
            return Ok(false);
        };
        let Some(account) = p.account else {
            return Ok(false);
        };
        let called = phrases::addressed(&text, own_name);
        let named = called.is_some() || recipient == own_name;
        let mut words = called.unwrap_or(text);
        if let Some(asker) = self.heard.as_ref().filter(|r| r.player != actor)
            && matches!(
                phrases::understand(
                    &phrases::addressed(&words, &asker.name).unwrap_or_else(|| words.clone())
                ),
                Some(Give | Accept | OfferHealth)
            )
        {
            tracing::info!(
                account = v.session.account,
                actor,
                "health request left to another player's answer"
            );
            self.heard = None;
        }
        let speaking = self.speaking();
        let gift = self.gift.as_mut().filter(|g| {
            g.account == account
                && g.player == actor
                && g.name == name
                && !g.cancelled
                && v.elapsed_ms < g.until
                && g.session == [v.session.world, v.session.player, v.session.character]
        });
        if let Some(g) = gift.as_ref().filter(|g| g.equipment.is_some()) {
            // "yes ring of defense" agrees to that ring, "yes hp" does not.
            words = words
                .to_lowercase()
                .replacen(&g.item_name.to_lowercase(), "", 1);
        }
        let Some(meaning) = phrases::understand(&words) else {
            return Ok(false);
        };
        if let Some(g) = gift {
            match meaning {
                Refuse | Decline => {
                    g.cancelled = true;
                    self.hush();
                    self.next_request = v.elapsed_ms + 60000;
                    return Ok(true);
                }
                Accept if g.giving && (g.equipment.is_none() || !speaking) => {
                    if !std::mem::replace(&mut g.consent, true) {
                        // Walking over and the clicks of a person take longer than the offer may have left.
                        g.until = v.elapsed_ms + 30_000;
                    }
                    return Ok(true);
                }
                _ => {}
            }
        }
        let asked = self
            .asked
            .is_some_and(|(player, until)| player == actor && v.elapsed_ms < until);
        let asks = match meaning {
            // Route shorthand to real tome policy, not dialogue: https://github.com/OpenRotMG/Open-RotMG-Server/issues/752
            AskHeal if v.character.class == PRIEST => {
                tracing::info!(
                    account = v.session.account,
                    peer = account,
                    "autonomous healing request received"
                );
                return Ok(true);
            }
            Refuse | Decline if asked => {
                self.asked = None;
                return Ok(true);
            }
            AskHealth => true,
            OfferHealth => false,
            Give | Accept if asked => false,
            _ => return Ok(false),
        };
        let mut request = Request {
            asks,
            account,
            player: actor,
            name,
            named: named || asked && !asks,
            willingness,
            due: v.elapsed_ms,
        };
        if self.gift.is_some() {
            return Ok(request.named);
        }
        if request.named {
            self.asked = None;
            self.answer(v, request, people);
            return Ok(true);
        }
        let near = v.position.distance(p.position);
        let able = if asks {
            self.generous(v, p, willingness)
        } else {
            Self::wants_health(v)
        };
        if !able || near >= reach(people, actor) {
            return Ok(false);
        }
        let nearer = v
            .objects
            .iter()
            .filter(|o| {
                o.id != actor
                    && o.id != v.session.player
                    && o.hp > 0
                    && !o.equipped.is_empty()
                    && (o.position.distance(p.position), o.id) < (near, v.session.player)
            })
            .count();
        if nearer > 3 {
            return Ok(false);
        }
        request.due += nearer as u64 * TURN_MS;
        self.heard = Some(request);
        Ok(true)
    }
    /// Every world builds this anew; what `kept` knows outlives it. Live, Dec 28 2026: 29 repeats within 20 minutes.
    pub(in crate::bots) fn keep_pleas(&mut self, kept: &mut Pleas) {
        match self.pleas.next.cmp(&kept.next) {
            std::cmp::Ordering::Less => self.pleas = kept.clone(),
            std::cmp::Ordering::Greater => *kept = self.pleas.clone(),
            // Who is still around changes without another plea.
            std::cmp::Ordering::Equal => kept.begged.clone_from(&self.pleas.begged),
        }
    }
    pub(in crate::bots) fn trying_loadout(&mut self, v: &PlayerView) -> bool {
        if v.character.items[0] < 0 {
            return false;
        }
        let (weapon, since) = *self.private_trial.get_or_insert_with(|| {
            tracing::info!(
                account = v.session.account,
                character = v.session.character,
                weapon = v.character.items[0],
                revision = v.character.inventory_revision,
                "autonomous private loadout trial before next outing"
            );
            (v.character.items[0], v.elapsed_ms)
        });
        weapon == v.character.items[0] && v.elapsed_ms.saturating_sub(since) < 1500
    }
    pub(in crate::bots) fn decide(
        &mut self,
        v: &PlayerView,
        people: &BTreeSet<i32>,
    ) -> Option<Decision> {
        self.pleas.begged.retain(|account, seen| {
            if v.objects.iter().any(|p| p.account == Some(*account)) {
                *seen = v.elapsed_ms;
            }
            v.elapsed_ms < *seen + ASK_AGAIN_MS
        });
        if self.gift.is_none()
            && let Some(request) = self.heard.take_if(|r| v.elapsed_ms >= r.due)
            && v.elapsed_ms < request.due + TURN_MS
        {
            self.answer(v, request, people);
        }
        if self.gift.is_some() {
            return Some(idle());
        }
        // Owner, Nov 2026: bots asked each other for heals and potions in the Nexus, where players did not.
        if v.elapsed_ms >= self.next_request.max(self.pleas.next)
            && !self.speaking()
            && v.map.template.as_deref() != Some("nexus")
            && let Some(p) = v.objects.iter().find(|p| {
                p.hp > 0
                    && p.account
                        .is_some_and(|a| self.helped(a) && !self.pleas.begged.contains_key(&a))
                    && v.position.distance(p.position) < reach(people, p.id)
            })
            && let Some(meaning) = if v.character.hp * 2 < v.character.stats[0] && p.kind == PRIEST
            {
                Some(AskHeal)
            } else {
                (health(v) == 0 && Self::wants_health(v)).then_some(AskHealth)
            }
        {
            self.speak(v, meaning, &p.name, !one_in(v, p.id, 3));
            self.asked = (meaning == AskHealth).then_some((p.id, v.elapsed_ms + 20_000));
            self.pleas.next = v.elapsed_ms + ASK_AGAIN_MS;
            let account = p.account.expect("asked an acquaintance");
            self.pleas.begged.insert(account, v.elapsed_ms);
        }
        // Once per real encounter: bots greeting each other pushed the trade ads out of the chat window.
        if !self.speaking()
            && let Some(p) = v.objects.iter().find(|p| {
                p.hp > 0
                    && people.contains(&p.id)
                    && v.position.distance(p.position) < 10.
                    && p.account
                        .is_some_and(|a| self.known(a) && !self.recognized.contains(&a))
            })
        {
            let account = p.account.unwrap();
            self.recognized.insert(account);
            let last = self.episodes.iter().rfind(|e| e.account == account);
            if last.is_some_and(|e| e.interaction != Interaction::Recognized) && one_in(v, p.id, 3)
            {
                self.speak(v, Greet, &p.name, true);
                self.remember(v, account, p.name.clone(), Interaction::Recognized, 0);
            }
        }
        if v.map.template.as_deref() == Some("nexus")
            && let Some(p) = v
                .objects
                .iter()
                .filter(|p| p.kind == 0x712)
                .max_by_key(|p| p.usable)
        {
            if !p.usable {
                let (portal, since) = *self.waiting.get_or_insert((p.id, v.elapsed_ms));
                if portal != p.id {
                    self.waiting = Some((p.id, v.elapsed_ms));
                }
                if v.elapsed_ms == since {
                    if one_in(v, p.id, 3) {
                        self.speak(v, FullRealm, "", false);
                    }
                    tracing::info!(
                        account = v.session.account,
                        portal = p.id,
                        name = p.name,
                        "autonomous full entrance observed"
                    );
                }
                return Some(idle());
            }
            if self.waiting.take().is_some() {
                tracing::info!(
                    account = v.session.account,
                    portal = p.id,
                    name = p.name,
                    "autonomous vacancy observed; reconsidering Realm entry"
                );
            }
        }
        None
    }
}

fn idle() -> Decision {
    Decision {
        goal: Goal::Wait,
        movement: None,
        aim: None,
        item: None,
        journey: None,
        chat: None,
    }
}

async fn recover_gift_receipt(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
) -> Result<bool> {
    let session = [v.session.world, v.session.player, v.session.character];
    if let Some(g) = brain.mind.social.gift.clone()
        && let Some(acceptance) = g.acceptance.clone()
    {
        ensure!(
            g.matches(&acceptance, v),
            "gift acceptance belongs to another offer/session"
        );
        let verified = app.store.gift_committed(acceptance.clone()).await?;
        let current = app
            .world
            .directory({
                let acceptance = acceptance.clone();
                move |d| {
                    ensure!(
                        d.location(session[1])? == session[0],
                        "gift acceptance world changed"
                    );
                    d.worlds[&session[0]].gift_acceptance_current(&acceptance)
                }
            })
            .await?;
        if verified {
            let settled = app.world.player_view(session[1]).await?;
            ensure!(
                [
                    settled.session.world,
                    settled.session.player,
                    settled.session.character
                ] == session
                    && settled.session.account == acceptance.own.account,
                "gift receipt completion session changed"
            );
            if !settled.lifecycle.busy
                && !settled.lifecycle.quarantined
                && !settled.lifecycle.departing
                && settled.lifecycle.alive
                && settled.character.inventory_revision > acceptance.own.revision
            {
                ensure!(
                    brain.mind.social.gift.as_ref() == Some(&g),
                    "gift offer changed while verifying its receipt"
                );
                brain.mind.social.gift = None;
                brain.mind.social.hush();
                brain.mind.social.remember(
                    &settled,
                    g.account,
                    g.name.clone(),
                    match (g.kind == HEALTH, g.giving) {
                        (true, true) => Interaction::GaveHealth,
                        (true, false) => Interaction::ReceivedHealth,
                        (false, true) => Interaction::GaveEquipment,
                        (false, false) => Interaction::ReceivedEquipment,
                    },
                    1,
                );
                if !g.giving
                    && (brain.holiday.humans.contains(&g.player) || one_in(&settled, g.player, 3))
                {
                    let named = one_in(&settled, g.account, 3);
                    brain.mind.social.speak(&settled, Thanks, &g.name, named);
                }
                tracing::info!(target: crate::lag_log::OUTCOME, account=settled.session.account, peer=g.account, person=brain.holiday.humans.contains(&g.player), kind=g.kind, giving=g.giving, transaction=%acceptance.transaction, "gift exact transaction receipt applied once");
                return Ok(false);
            }
        }
        if !verified && !current {
            tracing::info!(account=v.session.account,peer=g.account,transaction=%acceptance.transaction,"gift native acceptance invalidated before commitment");
            brain.mind.social.gift.as_mut().unwrap().acceptance = None;
        }
        return Ok(verified || current);
    }
    Ok(false)
}

pub(in crate::bots) async fn receive_life(
    app: &crate::server::App,
    brain: &mut Brain,
    packet: &Packet,
    v: &PlayerView,
) -> Result<bool> {
    let session = [v.session.world, v.session.player, v.session.character];
    ensure!(
        session == [brain.session.0, brain.session.1, brain.session.2]
            && v.session.account == brain.mind.account,
        "social packet belongs to a replaced session"
    );
    if matches!(packet.id, 12 | 23 | 67) {
        if packet.id == 12
            && brain
                .mind
                .social
                .gift
                .as_ref()
                .is_some_and(|g| g.acceptance.is_some())
        {
            let mut r = Reader::new(&packet.body);
            r.i32()?;
            r.utf()?;
            r.done()?;
        }
        let protected = recover_gift_receipt(app, brain, v).await?;
        // A legacy result cannot identify the native transaction whose receipt is still pending.
        if packet.id == 12 && protected {
            return Ok(false);
        }
    }
    brain.mind.social.receive(
        packet,
        v,
        &brain.mind.market.name,
        brain.profile.companions,
        &brain.holiday.humans,
        brain.mind.market.incoming.is_some(),
    )
}

pub(in crate::bots) async fn cancel_gift(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
) -> Result<bool> {
    brain.mind.social.drop = None;
    let Some(g) = brain.mind.social.gift.as_mut() else {
        return Ok(false);
    };
    g.cancelled = true;
    if g.kind != HEALTH {
        brain.mind.social.next_request = v.elapsed_ms + 60000;
    }
    // A mutual native accept may already own the commit; keep its receipt binding until completion.
    if !super::revoke_native_market(app, brain).await? {
        return Ok(true);
    }
    if recover_gift_receipt(app, brain, v).await? {
        return Ok(true);
    }
    brain.mind.social.gift = None;
    brain.mind.social.hush();
    brain.mind.market.trade = None;
    Ok(false)
}

pub(in crate::bots) async fn life(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
) -> Result<bool> {
    let binding = [v.session.world, v.session.player, v.session.character];
    ensure!(
        binding == [brain.session.0, brain.session.1, brain.session.2]
            && v.session.account == brain.mind.account
            && brain
                .mind
                .social
                .gift
                .as_ref()
                .is_none_or(|g| g.session == binding),
        "gift action belongs to a replaced session"
    );
    if recover_gift_receipt(app, brain, v).await? {
        return Ok(true);
    }
    if let Some(candidate) = brain.mind.social.drop.take() {
        generosity::drop_equipment(app, brain, v, candidate).await?;
        return Ok(true);
    }
    if brain.mind.social.gift.as_ref().is_some_and(|g| g.cancelled) {
        return cancel_gift(app, brain, v).await;
    }
    let social = &mut brain.mind.social;
    if social.outgoing.is_none()
        && social
            .line
            .take_if(|line| v.elapsed_ms >= line.until)
            .is_some()
    {
        tracing::info!(account = v.session.account, "social line too old to say");
    }
    if v.elapsed_ms >= brain.mind.market.next_message_ms && social.outgoing.is_none() {
        social.outgoing = social.line.as_ref().map(|line| {
            social.voice.say(
                line.meaning,
                brain.profile.identity,
                line.named.then_some(line.to.as_str()),
                line.item.as_deref(),
                &mut brain.rng,
            )
        });
    }
    if v.elapsed_ms >= brain.mind.market.next_message_ms
        && let Some(text) = brain.mind.social.outgoing.clone()
    {
        if !brain.compose(app, v, composer::Source::Gift, &text).await? {
            return Ok(brain.typing());
        }
        let id = v.session.player;
        let revision = v.character.inventory_revision;
        let gift = brain.mind.social.gift.clone();
        let social = brain.mind.social.clone();
        let generosity = brain.profile.companions;
        let check = brain.equipment_check(v, gift.as_ref().and_then(|g| g.equipment.as_ref()));
        let content = app.content.clone();
        let full_realm = phrases::understand(&text) == Some(FullRealm);
        let recipient = (social.line.as_ref())
            .filter(|line| line.meaning != FullRealm)
            .map(|line| line.to.clone());
        let received = app.world.clock.now();
        let published = app
            .world
            .directory(move |d| {
                let current = d.player_view(id)?;
                ensure!(
                    [current.session.world, id, current.session.character] == binding
                        && current.character.inventory_revision == revision,
                    "gift speech session or stock changed"
                );
                ensure!(
                    recipient.as_ref().is_none_or(|name| current
                        .objects
                        .iter()
                        .any(|p| &p.name == name && p.hp > 0)),
                    "gift speech recipient left"
                );
                if full_realm {
                    ensure!(
                        current.objects.iter().any(|p| p.kind == 0x712 && !p.usable),
                        "full entrance speech intention expired"
                    );
                }
                if let Some(g) = gift {
                    if let Some(candidate) = &g.equipment {
                        ensure!(
                            check.current(candidate, &current, &content)?,
                            "equipment speech candidate expired"
                        );
                    }
                    ensure!(
                        !g.cancelled && social.stands(&g, &current, generosity, false),
                        "gift speech intention expired"
                    );
                }
                d.submit_bot_chat(id, text, received)
            })
            .await;
        brain.close_composition(app, published.is_ok()).await?;
        brain.mind.social.hush();
        match published {
            Ok(()) => {
                tracing::info!(
                    account = v.session.account,
                    "canonical gift protocol published without generation"
                );
                brain.mind.market.next_message_ms = v.elapsed_ms + 1500;
            }
            Err(error) => {
                tracing::warn!(account=v.session.account,%error,"social publication rejected; no assent inferred");
                return cancel_gift(app, brain, v).await;
            }
        }
    }
    let Some(mut g) = brain.mind.social.gift.clone() else {
        return Ok(false);
    };
    let trading = brain.mind.market.trade.is_some();
    let allowed = (brain.mind.social).stands(&g, v, brain.profile.companions, trading);
    if !allowed
        || g.equipment
            .as_ref()
            .is_some_and(|candidate| candidate.kind != g.kind)
    {
        return cancel_gift(app, brain, v).await;
    }
    let check = brain.equipment_check(v, g.equipment.as_ref());
    if let Some(candidate) = &g.equipment
        && !check.current(candidate, v, &app.content)?
    {
        return cancel_gift(app, brain, v).await;
    }
    use crate::world::TradeAction;
    let action = if let Some(t) = &mut brain.mind.market.trade {
        if t.peer != g.name || (g.kind != HEALTH && !g.consent) {
            Some(TradeAction::Cancel)
        } else {
            let donor = usize::from(!g.giving);
            let mut offer = [false; 12];
            if let Some(slot) = t.items[donor]
                .iter()
                .enumerate()
                .skip(4)
                .find(|(slot, k)| {
                    **k == g.kind
                        && g.equipment
                            .as_ref()
                            .is_none_or(|candidate| candidate.slot == *slot)
                })
                .map(|(i, _)| i)
            {
                offer[slot] = true;
            }
            if !offer.iter().any(|b| *b) {
                Some(TradeAction::Cancel)
            } else {
                let (mine, theirs) = if g.giving {
                    (offer, [false; 12])
                } else {
                    ([false; 12], offer)
                };
                if !t.changed || t.offers[0] != mine {
                    t.changed = true;
                    t.offers[0] = mine;
                    t.ready = v.time_ms + 3000;
                    Some(TradeAction::Change { offer: mine })
                } else if t.offers[1] == theirs
                    && v.time_ms >= t.ready
                    && v.clock_at >= t.ready_at
                    && g.acceptance.is_none()
                {
                    Some(TradeAction::Accept { mine, theirs })
                } else {
                    None
                }
            }
        }
    } else if !g.requested
        && g.consent
        && !brain.mind.social.speaking()
        && brain
            .mind
            .social
            .stands(&g, v, brain.profile.companions, true)
    {
        g.requested = true;
        Some(TradeAction::Request {
            name: g.name.clone(),
        })
    } else {
        None
    };
    brain.mind.social.gift = Some(g.clone());
    if let Some(action) = action {
        let cancel = matches!(action, TradeAction::Cancel);
        let changed = matches!(action, TradeAction::Change { .. });
        let id = v.session.player;
        let session = [v.session.world, id, v.session.character];
        let content = app.content.clone();
        let result = app
            .world
            .directory(move |d| {
                ensure!(d.location(id)? == session[0], "gift action world changed");
                if let Some(candidate) = &g.equipment {
                    ensure!(
                        g.consent
                            && !g.cancelled
                            && check.current(candidate, &d.player_view(id)?, &content)?,
                        "equipment action candidate expired"
                    );
                }
                d.worlds
                    .get_mut(&session[0])
                    .context("gift world missing")?
                    .autonomous_gift(
                        id,
                        session,
                        g.player,
                        (g.account, g.name),
                        g.giving,
                        g.kind,
                        action,
                    )
            })
            .await;
        match result {
            Ok(outcome) => {
                if let Some(acceptance) = outcome.acceptance {
                    let gift = brain
                        .mind
                        .social
                        .gift
                        .as_mut()
                        .context("gift disappeared during native acceptance")?;
                    ensure!(
                        gift.matches(&acceptance, v),
                        "native gift acceptance counterparty/session changed"
                    );
                    tracing::info!(account=v.session.account,peer=gift.account,transaction=%acceptance.transaction,"gift native acceptance witness bound; not a payment receipt");
                    gift.acceptance = Some(acceptance);
                }
                if let Some(plan) = outcome.plan {
                    crate::server::persist_trade(app, plan).await?;
                } else if changed {
                    let acknowledged = app.world.player_view(id).await?;
                    let t = brain
                        .mind
                        .market
                        .trade
                        .as_mut()
                        .context("gift trade disappeared after offer acknowledgement")?;
                    t.ready = acknowledged.time_ms + 3000;
                    t.ready_at = acknowledged.clock_at + std::time::Duration::from_millis(3000);
                }
            }
            Err(error) => {
                tracing::warn!(account=v.session.account,%error,"guarded gift rejected");
                return cancel_gift(app, brain, v).await;
            }
        }
        if cancel {
            return cancel_gift(app, brain, v).await;
        }
    }
    let walking = brain.plan.owner() == Some(plan::Owner::Gift)
        && brain.mind.market.trade.is_none()
        && brain.mind.social.bring_to(v).is_some();
    Ok(brain.mind.social.gift.is_some() && !walking)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::runtime::tests::actor;
    use crate::world::TradeAction;

    /// A donor with three potions and a guest with none, both at the same spot.
    fn neighbours() -> PlayerView {
        let (_, mut v) = crate::bots::quest_tests::fixture();
        v.character.items[4..7].fill(HEALTH);
        let peer = &mut v.objects[0];
        (peer.account, peer.name, peer.hp) = (Some(2), "Friend".into(), 100);
        (peer.position, peer.equipped) = (v.position, vec![-1; 4]);
        v
    }
    fn hears(life: &mut Life, v: &PlayerView, people: &BTreeSet<i32>, text: &str) -> bool {
        let speaker = &v.objects[0];
        let mut w = wire::Writer::new();
        w.utf(&speaker.name).i32(speaker.id).i32(0).u8(5);
        w.utf("").utf(text).utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: w.0,
        };
        life.receive(&packet, v, "Donor", 7., people, false)
            .unwrap()
    }
    fn meaning(life: &Life) -> Option<Meaning> {
        life.line.as_ref().map(|l| l.meaning)
    }

    #[test]
    fn rare_moments_and_talks_outlast_a_stream_of_heals() {
        let v = neighbours();
        let mut life = Life::default();
        let mut meet = |account, interaction| {
            life.remember(&v, account, "Peer".into(), interaction, 1);
        };
        meet(50, Interaction::Talked);
        meet(2, Interaction::GaveHealth);
        for round in 0..10 {
            for priest in 100..140 {
                meet(priest + round % 2 * 40, Interaction::HealedBy);
            }
        }
        for peer in 200..215 {
            meet(peer, Interaction::Adventured);
        }
        assert_eq!(life.episodes.len(), 32);
        for account in [50, 2, 200] {
            assert!(life.known(account), "{account}");
        }
        for peer in 300..400 {
            life.remember(&v, peer, "Peer".into(), Interaction::BeatBoss, 0);
        }
        assert!(life.known(50) && !life.known(200));
        for person in 500..600 {
            life.remember(&v, person, "Peer".into(), Interaction::Talked, 0);
        }
        life.remember(&v, 700, "Peer".into(), Interaction::BeatBoss, 0);
        assert!(
            life.known(700),
            "old acquaintances do not crowd out every new bot"
        );
        assert_eq!(life.episodes.len(), 32);
        for _ in 0..3 {
            life.remember(&v, 700, "Peer".into(), Interaction::HealedBy, 9);
        }
        assert!(life.bond(700) <= 2, "the same moment twice counts once");
    }

    #[test]
    fn bots_ask_a_friend_for_help_outside_the_nexus_and_only_when_out() {
        for (template, potions, hp, asks) in [
            ("nexus", 0, 1, None),
            ("realm", 0, 1, Some(AskHeal)),
            ("realm", 0, 500, Some(AskHealth)),
            ("realm", 1, 500, None),
        ] {
            let mut v = neighbours();
            v.objects[0].kind = PRIEST;
            v.map.template = Some(template.into());
            v.character.hp = hp;
            v.character.items[4..].fill(-1);
            v.character.items[4..4 + potions].fill(HEALTH);
            let mut life = Life::default();
            life.remember(&v, 2, "Friend".into(), Interaction::HealedBy, 50);
            life.decide(&v, &BTreeSet::new());
            assert_eq!(meaning(&life), asks, "{template} {potions} {hp}");
            life.hush();
            v.elapsed_ms += 60_000;
            life.decide(&v, &BTreeSet::new());
            assert_eq!(meaning(&life), None, "asks again within a minute");
        }
    }

    #[test]
    fn a_player_is_asked_for_health_once_per_encounter_and_not_for_twenty_minutes_after() {
        let mut v = neighbours();
        v.map.template = Some("realm".into());
        v.character.items[4..].fill(-1);
        let mut kept = Pleas::default();
        let (start, mut asked) = (v.elapsed_ms, vec![]);
        for minute in 0..120 {
            v.elapsed_ms = start + minute * 60_000;
            // Together for 50 minutes, apart for 10, together for 10, apart for 25.
            let together = matches!(minute, 0..50 | 60..70 | 95..);
            v.objects[0].account = together.then_some(2);
            // Another world every minute.
            let mut life = Life::default();
            life.remember(&v, 2, "Friend".into(), Interaction::HealedBy, 50);
            life.bind();
            life.keep_pleas(&mut kept);
            life.decide(&v, &BTreeSet::new());
            if meaning(&life) == Some(AskHealth) {
                asked.push(minute);
            }
            life.keep_pleas(&mut kept);
        }
        assert_eq!(asked, [0, 95]);
    }

    #[test]
    fn people_are_greeted_at_most_once_per_encounter_and_bots_never() {
        let mut v = neighbours();
        let person = BTreeSet::from([v.objects[0].id]);
        let mut greeted = 0;
        for minute in 0..60 {
            v.elapsed_ms = minute * 60_000;
            let mut life = Life::default();
            life.remember(&v, 2, "Friend".into(), Interaction::HealedBy, 50);
            life.bind();
            life.next_request = u64::MAX;
            life.decide(&v, &BTreeSet::new());
            assert_eq!(meaning(&life), None, "bots do not greet bots");
            life.decide(&v, &person);
            let spoke = meaning(&life) == Some(Greet);
            greeted += usize::from(spoke);
            life.bind();
            life.decide(&v, &person);
            assert!(!spoke || meaning(&life).is_none(), "greeted twice");
        }
        assert!((8..=35).contains(&greeted), "{greeted} of 60");
    }

    #[test]
    fn a_nearby_person_asking_in_any_words_is_offered_a_potion() {
        let v = neighbours();
        let person = BTreeSet::from([v.objects[0].id]);
        for text in [
            "hp pot?",
            "Donor got a spare hp",
            "any1 got hp",
            "HP PLZ",
            "spare hp donor?",
            "Donor, spare health?",
        ] {
            let mut life = Life::default();
            assert!(hears(&mut life, &v, &person, text), "{text}");
            life.decide(&v, &person);
            let gift = life.gift.as_ref().unwrap_or_else(|| panic!("{text}"));
            assert!(gift.giving && gift.consent, "{text}");
            assert_eq!(meaning(&life), Some(Give), "{text}");
        }
        for text in ["other got hp?", "s> hp for def", "nice hp", "u need hp?"] {
            let mut life = Life::default();
            hears(&mut life, &v, &person, text);
            life.decide(&v, &person);
            assert!(life.gift.is_none(), "{text}");
        }
    }

    #[test]
    fn a_request_to_nobody_is_left_to_the_nearest_and_dropped_once_answered() {
        let mut v = neighbours();
        v.position.x += 1.;
        let person = BTreeSet::from([v.objects[0].id]);
        let mut nearer = neighbours().objects.remove(0);
        (nearer.id, nearer.account, nearer.name) = (77, Some(77), "Nearer".into());
        nearer.position.x += 0.5;
        v.objects.push(nearer);
        let mut life = Life::default();
        assert!(hears(&mut life, &v, &person, "any1 got hp?"));
        life.decide(&v, &person);
        assert!(life.gift.is_none(), "the nearer player goes first");
        let mut answered = life.clone();
        v.elapsed_ms += TURN_MS;
        life.decide(&v, &person);
        assert!(life.gift.is_some(), "nobody answered");
        v.objects.swap(0, 1);
        hears(&mut answered, &v, &person, "here friend");
        answered.decide(&v, &person);
        assert!(answered.gift.is_none(), "Nearer already answered");
    }

    #[test]
    fn sure_answers_only_the_bot_that_asked_and_refusals_are_mostly_silent() {
        let mut v = neighbours();
        v.character.items[4..].fill(-1);
        let person = BTreeSet::from([v.objects[0].id]);
        let mut life = Life::default();
        assert!(!hears(&mut life, &v, &person, "sure"));
        life.remember(&v, 2, "Friend".into(), Interaction::GaveHealth, 1);
        life.decide(&v, &person);
        assert_eq!(meaning(&life), Some(AskHealth));
        life.hush();
        assert!(hears(&mut life, &v, &person, "sure"));
        assert!(life.gift.as_ref().is_some_and(|g| !g.giving && g.consent));

        for people in [BTreeSet::new(), person] {
            let mut refusals = 0;
            for second in 0..60 {
                v.elapsed_ms = second * 1000;
                let mut life = Life::default();
                assert!(hears(&mut life, &v, &people, "donor hp?"));
                assert!(life.gift.is_none());
                refusals += usize::from(meaning(&life) == Some(Refuse));
            }
            if people.is_empty() {
                assert_eq!(refusals, 0, "bots do not tell bots no");
            } else {
                assert!((10..=50).contains(&refusals), "{refusals} of 60");
            }
        }
    }

    #[tokio::test]
    async fn gift_kind_health_history_requires_commit_and_applies_once() {
        let (dir, app) = crate::server::test_app();
        let (_owner, id, _output, mut brain) = actor(
            &app,
            "gift-health",
            "Donor",
            [HEALTH, -1, -1, -1, -1, -1, -1, -1],
        )
        .await;
        let (_peer_owner, peer, _peer_output, _) =
            actor(&app, "gift-health-peer", "Recipient", [-1; 8]).await;
        let view = app.world.player_view(id).await.unwrap();
        let recipient = app.world.player_view(peer).await.unwrap();
        let session = [view.session.world, id, view.session.character];
        let binding = (recipient.session.account, "Recipient".to_owned());
        let mut mine = [false; 12];
        mine[4] = true;
        let theirs = [false; 12];
        let setup_binding = binding.clone();
        app.world
            .directory(move |d| {
                let w = d.worlds.get_mut(&session[0]).unwrap();
                w.players.get_mut(&peer).unwrap().pos = w.players[&id].pos;
                w.updates(id, true)?;
                w.updates(peer, true)?;
                w.request_trade(peer, w.players[&id].character.name.clone())?;
                w.autonomous_gift(
                    id,
                    session,
                    peer,
                    setup_binding.clone(),
                    true,
                    HEALTH,
                    TradeAction::Request {
                        name: setup_binding.1.clone(),
                    },
                )?;
                w.autonomous_gift(
                    id,
                    session,
                    peer,
                    setup_binding,
                    true,
                    HEALTH,
                    TradeAction::Change { offer: mine },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(3050)).await;
        let witness = app
            .world
            .directory(move |d| {
                Ok(d.worlds
                    .get_mut(&session[0])
                    .unwrap()
                    .autonomous_gift(
                        id,
                        session,
                        peer,
                        binding,
                        true,
                        HEALTH,
                        TradeAction::Accept { mine, theirs },
                    )?
                    .acceptance
                    .unwrap())
            })
            .await
            .unwrap();
        let gift = Gift {
            account: recipient.session.account,
            player: peer,
            name: witness.peer_name.clone(),
            giving: true,
            kind: HEALTH,
            item_name: "health".into(),
            equipment: None,
            until: view.time_ms + 30000,
            reach: 2.,
            session,
            requested: true,
            consent: true,
            acceptance: Some(witness.clone()),
            cancelled: false,
        };
        let mut other_kind = witness;
        other_kind.kind = 0xa97;
        assert!(!gift.matches(&other_kind, &view));
        brain.mind.social.gift = Some(gift);
        assert!(recover_gift_receipt(&app, &mut brain, &view).await.unwrap());
        assert!(brain.mind.social.episodes.is_empty());
        let plan = app
            .world
            .directory(move |d| {
                Ok(d.worlds
                    .get_mut(&session[0])
                    .unwrap()
                    .accept_trade(peer, theirs, mine)?
                    .unwrap())
            })
            .await
            .unwrap();
        crate::server::persist_trade(&app, plan).await.unwrap();
        let settled = app.world.player_view(id).await.unwrap();
        assert!(
            !recover_gift_receipt(&app, &mut brain, &settled)
                .await
                .unwrap()
        );
        assert!(brain.mind.social.gift.is_none());
        assert_eq!(brain.mind.social.episodes.len(), 1);
        assert_eq!(
            brain.mind.social.episodes[0].interaction,
            Interaction::GaveHealth
        );
        assert!(
            !recover_gift_receipt(&app, &mut brain, &settled)
                .await
                .unwrap()
        );
        assert_eq!(brain.mind.social.episodes.len(), 1);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
#[path = "life/equipment_tests.rs"]
mod equipment_tests;
