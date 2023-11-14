use super::*;

use crate::world::view::PlayerMarker;
use serde::Serialize;

/// How long a person is left alone by all bots together after one asked them along.
const INVITE_AGAIN_MS: u64 = 30 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Purpose {
    Equipment,
    Experience,
    Godlands,
    /// A dungeon for its potion, to drink or to pay for an item with.
    Run {
        portal: u16,
        item: Option<i32>,
    },
}
impl Purpose {
    pub(super) fn suggested(activity: calls::Activity) -> Option<Self> {
        match activity {
            calls::Activity::Gods => Some(Self::Godlands),
            calls::Activity::Dungeon(portal) => Some(Self::Run { portal, item: None }),
            _ => None,
        }
    }
    /// The plan and the reason for it, for "why?".
    pub(super) fn describe(self, c: &Content) -> String {
        match self {
            Self::Equipment => "look for better gear together, because yours is bad".into(),
            Self::Experience => "level up together, because you want to be level 20".into(),
            Self::Godlands => {
                "farm gods in the Godlands together, because they give potions and fame".into()
            }
            Self::Run { portal, item } => {
                let place = crate::dungeon::DUNGEONS.iter().find(|d| d.0 == portal);
                let place = place.expect("runs lead to dungeons").2;
                let Some(potion) = calls::reward(portal) else {
                    return format!("do {place} together");
                };
                let potion = &c.objects[&(potion as u16)].name;
                let why = item.map_or("is still missing from your stats".into(), |item| {
                    format!(
                        "helps pay for the {} you want",
                        c.objects[&(item as u16)].name
                    )
                });
                format!("do {place} together, because its {potion} {why}")
            }
        }
    }
    pub(super) fn public_ready(self, p: &crate::world::view::VisibleObject, c: &Content) -> bool {
        let (level, hp, tier) = match self {
            Self::Equipment => return true,
            Self::Experience => return p.level.is_some_and(|l| l < 20),
            Self::Run { portal: 0x717, .. } => (2, 0, 0),
            Self::Run { portal: 0x718, .. } => (14, 350, 4),
            Self::Godlands | Self::Run { .. } => (20, 500, 6),
        };
        p.level.is_some_and(|l| l >= level)
            && p.max_hp >= hp
            && p.hp * 4 >= p.max_hp * 3
            && p.equipped
                .first()
                .is_some_and(|k| *k >= 0 && c.objects[&(*k as u16)].tier.is_none_or(|t| t >= tier))
    }
    pub(super) fn unready(self, v: &PlayerView, c: &Content) -> Option<&'static str> {
        // Whoever stands among the gods is farming already, so there is nothing to get ready for.
        let there = self == Self::Godlands && bands::in_godlands(v, v.position);
        (unready(v, c).filter(|_| !there)).or_else(|| (!self.suits(v, c)).then_some("too_weak"))
    }
    /// Whether that player looks fit to come.
    fn fits(self, v: &PlayerView, p: &crate::world::view::VisibleObject, c: &Content) -> bool {
        self.public_ready(p, c)
            || self == Self::Godlands
                && p.level == Some(20)
                && p.hp > 0
                && bands::in_godlands(v, p.position)
    }
    pub(super) fn suits(self, v: &PlayerView, c: &Content) -> bool {
        match self {
            Self::Run { portal, .. } => {
                v.character.items[0] >= 0 && progression::ready(v, c, portal)
            }
            Self::Godlands => v.character.level == 20,
            Self::Equipment | Self::Experience => true,
        }
    }
    /// Why this player and `person` can't do this together, for the one who has to say so.
    pub(super) fn obstacle(
        self,
        v: &PlayerView,
        c: &Content,
        person: &VisibleObject,
    ) -> Option<String> {
        if !self.suits(v, c) {
            Some("you are not ready for that yet".into())
        } else if self == Self::Experience || self.public_ready(person, c) {
            None
        } else if person.hp * 4 < person.max_hp * 3 {
            Some(format!("{} is hurt", person.name))
        } else {
            Some(format!("{} is not strong enough for that", person.name))
        }
    }
    pub(super) fn portal(self) -> Option<u16> {
        match self {
            Self::Equipment | Self::Experience => Some(0x717),
            Self::Run { portal, .. } => Some(portal),
            Self::Godlands => None,
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Member {
    pub account: i32,
    pub name: String,
}
#[derive(Clone, Debug)]
pub(super) struct Adventure {
    pub members: Vec<Member>,
    pub purpose: Purpose,
    pub until: u64,
    pub finished: bool,
    /// The person who said yes; the others stay with them.
    pub guest: Option<i32>,
    /// Who asked them, and speaks for the others.
    pub host: i32,
    /// How often members looked around on the way, and how often they saw everyone.
    pub looks: (u64, u64),
    /// Who needs what from this outing.
    pub wish: Option<(i32, String)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Seeking,
    Preparing,
    Adventuring,
    Regrouping,
    Finished,
}
/// Level and dungeon clears, whose growth can meet an outing's goal.
pub(super) type Earned = (i32, [u64; crate::dungeon::DUNGEONS.len()]);

impl Adventure {
    fn ended(&self, reason: &str) {
        let (looks, together) = self.looks;
        tracing::info!(
            members = ?self.members,
            purpose = ?self.purpose,
            finished = self.finished,
            reason,
            looks,
            together_percent = together * 100 / looks.max(1),
            wish = ?self.wish,
            "autonomous adventure ended"
        );
    }
    pub(super) fn leader(&self) -> i32 {
        self.guest.unwrap_or(self.members[0].account)
    }
    /// The level of the weakest companion in sight; with a person along only theirs counts.
    pub(super) fn weakest(&self, v: &PlayerView) -> Option<i32> {
        let companions = self
            .members
            .iter()
            .map(|m| m.account)
            .filter(|a| *a != v.session.account && self.guest.is_none_or(|guest| guest == *a));
        companions
            .filter_map(|a| v.objects.iter().find(|o| o.account == Some(a))?.level)
            .min()
    }
    pub(super) fn met(&self, v: &PlayerView, before: &Earned) -> bool {
        let cleared = crate::dungeon::DUNGEONS
            .iter()
            .position(|d| Some(d.0) == self.purpose.portal())
            .is_some_and(|i| v.character.clears[i] > before.1[i]);
        cleared || self.purpose == Purpose::Experience && before.0 < 20 && v.character.level >= 20
    }
    pub(super) fn phase(&self, v: &PlayerView) -> Phase {
        if self.finished {
            Phase::Finished
        } else if matches!(v.map.template.as_deref(), Some("nexus") | Some("vault")) {
            Phase::Preparing
        } else if self.members.iter().any(|m| {
            m.account != v.session.account
                && !v.objects.iter().any(|o| o.account == Some(m.account))
        }) {
            Phase::Regrouping
        } else {
            Phase::Adventuring
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Offer {
    pub from: Member,
    pub to: Member,
    pub purpose: Purpose,
    pub until: u64,
    pub(super) answer_started: bool,
    /// What the invited one just said it wants, when this is how to get it.
    pub wish: Option<String>,
}
impl Offer {
    /// How an invitation to a person ended; bots answer each other all the time.
    fn ended(&self, bots: &BTreeSet<i32>, answer: &'static str) {
        if !bots.contains(&self.to.account) {
            tracing::info!(target: crate::lag_log::OUTCOME, account=self.from.account, person=self.to.account,
                purpose=?self.purpose, answer, "invitation to a person ended");
        }
    }
}
#[derive(Clone, Debug)]
pub(super) enum Plan {
    Invite { peer: Member, purpose: Purpose },
    Answer(Offer),
}
impl Plan {
    pub(super) fn validate_owner(&self, owner: i32) -> Result<()> {
        match self {
            Self::Invite { peer, .. } => ensure!(
                owner > 0 && peer.account > 0 && owner != peer.account,
                "invalid invitation owner or recipient"
            ),
            Self::Answer(offer) => ensure!(
                offer.from.account > 0
                    && offer.to.account > 0
                    && offer.from.account != offer.to.account
                    && (owner == offer.from.account || owner == offer.to.account),
                "invitation does not belong to controller"
            ),
        }
        Ok(())
    }
}
/// A person's offer and the bot that took it up.
#[derive(Clone)]
pub(super) struct Deal {
    pub bot: i32,
    pub dealer: String,
    pub person: String,
    pub text: String,
    /// What the bot gives and what the person pays, once that is agreed.
    pub terms: Option<[String; 2]>,
    pub until: u64,
    pub made: std::time::Instant,
    /// What the bot told the person, and when.
    pub said: Option<(String, u64)>,
}
#[derive(Default)]
pub(crate) struct Society {
    actors: BTreeSet<i32>,
    /// Bots here to trade even without a seat go along with people, not with other bots.
    traders: BTreeSet<i32>,
    offers: Vec<Offer>,
    trips: Vec<Adventure>,
    pub(super) cooldown: BTreeMap<i32, u64>,
    friends: BTreeMap<i32, BTreeSet<i32>>,
    ignored: BTreeMap<i32, BTreeSet<i32>>,
    next_call: u64,
    pub(super) speech: dialogue::PublicSpeech,
    pub(super) yielding: BTreeSet<i32>,
    /// The bot each person is talking with, so only one of them answers.
    talking: BTreeMap<i32, (i32, u64)>,
    /// The offers of each person that a bot took up, by what was offered.
    deals: BTreeMap<(i32, String), Deal>,
    /// Invitations each person got since they last said anything, and from when the next is welcome.
    invited: BTreeMap<i32, (u8, u64)>,
    /// Bots that would walk out on whoever starts talking to them now.
    leaving: BTreeSet<i32>,
    pub(super) refusals: refusals::Refusals,
    pub(super) pleas: BTreeMap<i32, social::Pleas>,
    pub(super) chatter: chatter::Stage,
}
impl Society {
    pub(super) fn register(
        &mut self,
        account: i32,
        lists: crate::store::AccountLists,
        profile: &Profile,
    ) {
        self.actors.insert(account);
        if profile.seated {
            // Nobody invites a trader on an outing, and it invites nobody.
            self.cooldown.insert(account, u64::MAX);
        } else if profile.role == persona::Role::Trader {
            self.traders.insert(account);
        }
        // Ordinary lock lists survive avatar death and already participate in release backups.
        self.friends
            .insert(account, lists[0].iter().copied().take(4).collect());
        self.ignored.insert(account, lists[1].clone());
    }
    pub(super) fn inhabitant(&self, account: i32) -> bool {
        self.actors.contains(&account)
    }
    /// What this plan is an answer to.
    pub(super) fn wish(&self, plan: &Plan, now: u64) -> Option<String> {
        match plan {
            Plan::Invite { peer, purpose } => (self.chatter.wish(peer.account, now))
                .filter(|_| *purpose == Purpose::Godlands)
                .cloned(),
            Plan::Answer(offer) => offer.wish.clone(),
        }
    }
    pub(super) fn invites_person(&self, plan: &Plan) -> bool {
        matches!(plan, Plan::Invite { peer, .. } if !self.inhabitant(peer.account))
    }
    /// Live, Dec 28 2026: one silent person got 37 of 41 invitations in three hours.
    fn invitable(&self, person: i32, now: u64) -> bool {
        let invited = self.invited.get(&person);
        // A restart forgets who was asked just before it; `now` counts from there.
        now >= INVITE_AGAIN_MS
            && invited.is_none_or(|(unanswered, next)| *unanswered < 2 && *next <= now)
    }
    /// This person said something in public or to a bot.
    pub(crate) fn heard_from(&mut self, person: i32) {
        if let Some((unanswered, _)) = self.invited.get_mut(&person) {
            *unanswered = 0;
        }
    }
    pub(super) fn talk(&mut self, person: i32, bot: i32, until: u64) {
        self.release(bot);
        self.talking.insert(person, (bot, until));
    }
    /// Picks a talk up again in the next world, unless the person found someone else to talk to.
    pub(super) fn resume(&mut self, person: i32, bot: i32, until: u64) {
        let talk = self.talking.entry(person).or_insert((bot, until));
        if talk.1 < until {
            *talk = (bot, until);
        }
    }
    /// Lets another bot answer whoever this one was talking with.
    pub(super) fn release(&mut self, bot: i32) {
        self.talking.retain(|_, (b, _)| *b != bot);
    }
    /// Traders at their seat are on cooldown for good.
    pub(super) fn seated(&self, bot: i32) -> bool {
        self.cooldown.get(&bot) == Some(&u64::MAX)
    }
    pub(super) fn set_leaving(&mut self, bot: i32, leaving: bool) {
        if leaving {
            self.leaving.insert(bot);
        } else {
            self.leaving.remove(&bot);
        }
    }
    pub(super) fn leaving(&self, bot: i32) -> bool {
        self.leaving.contains(&bot)
    }
    pub(super) fn partner(&self, person: i32, now: u64) -> Option<i32> {
        self.talking
            .get(&person)
            .filter(|(_, until)| *until > now)
            .map(|(bot, _)| *bot)
    }
    pub(super) fn deal(&mut self, person: i32, deal: Deal) {
        self.deals.insert((person, deal.text.clone()), deal);
    }
    /// Who has this offer. Live, Dec 28 2026: a person's next offer hid the last, so others took that up again.
    pub(super) fn dealer(&self, person: i32, text: &str, now: u64) -> Option<&Deal> {
        let deal = self.deals.get(&(person, text.to_owned()));
        deal.filter(|deal| deal.until > now)
    }
    /// They are still at it, so nobody else takes the offer up.
    pub(super) fn keep_deal(&mut self, person: i32, text: &str, until: u64) {
        if let Some(deal) = self.deals.get_mut(&(person, text.to_owned())) {
            deal.until = until.max(deal.until);
        }
    }
    /// The last offer of the person called `name` that a bot is dealing with.
    pub(super) fn deal_with(&self, name: &str, now: u64) -> Option<&Deal> {
        let deals = self.deals.values();
        (deals.filter(|d| d.person == name && d.until > now)).max_by_key(|d| d.made)
    }
    pub(super) fn drop_deal(&mut self, person: i32, bot: i32) {
        self.deals.retain(|(p, _), d| *p != person || d.bot != bot);
    }
    /// The offer is met: nobody else takes it up, but the same words later are a new one.
    pub(super) fn close_deal(&mut self, person: i32, until: u64) {
        for ((p, _), deal) in &mut self.deals {
            if *p == person {
                deal.until = until.min(deal.until);
            }
        }
    }
    /// What `bot` agreed to has been traded or called off.
    pub(super) fn end_terms(&mut self, bot: i32) {
        for deal in self.deals.values_mut().filter(|d| d.bot == bot) {
            deal.terms = None;
        }
    }
    pub(super) fn friend(&self, account: i32, peer: i32) -> bool {
        self.friends
            .get(&account)
            .is_some_and(|f| f.contains(&peer))
    }
    pub(super) fn unregister(&mut self, account: i32) {
        self.leave(account);
        self.actors.remove(&account);
        self.traders.remove(&account);
        self.friends.remove(&account);
        self.ignored.remove(&account);
        self.cooldown.remove(&account);
        self.release(account);
        self.deals.retain(|_, deal| deal.bot != account);
        self.leaving.remove(&account);
        self.yielding.remove(&account);
        self.chatter.forget(account);
    }
    pub(super) fn leave(&mut self, account: i32) {
        let actors = &self.actors;
        for offer in
            (self.offers).extract_if(.., |o| [o.from.account, o.to.account].contains(&account))
        {
            offer.ended(actors, "withdrawn");
        }
        for trip in &mut self.trips {
            trip.members.retain(|p| p.account != account);
            trip.guest = trip.guest.filter(|guest| *guest != account);
            if trip.host == account
                && let Some(next) = (trip.members.iter()).find(|p| actors.contains(&p.account))
            {
                trip.host = next.account;
            }
        }
        // Alone is no outing, and "cant im with" nobody is no reason.
        self.trips.retain(|t| {
            let on = t.members.len() > 1 && t.members.iter().any(|p| actors.contains(&p.account));
            if !on {
                t.ended("split_up");
            }
            on
        });
        tracing::info!(account, "autonomous adventure released");
    }
    fn expire(&mut self, now: u64) {
        for offer in self.offers.extract_if(.., |o| o.until <= now) {
            offer.ended(&self.actors, "unanswered");
        }
        self.trips.retain(|t| {
            if t.until <= now {
                t.ended("time_up");
            }
            t.until > now
        });
    }
    pub(super) fn group(&mut self, account: i32, now: u64) -> Option<Adventure> {
        self.expire(now);
        self.trips
            .iter()
            .find(|t| t.members.iter().any(|p| p.account == account))
            .cloned()
    }
    /// Counts how much of an outing its members spend in sight of each other, outside the Nexus and Vault.
    pub(super) fn watch(&mut self, v: &PlayerView) {
        let own = |member: &Member| member.account == v.session.account;
        if let Some(trip) = self.trips.iter_mut().find(|t| t.members.iter().any(own)) {
            let phase = trip.phase(v);
            trip.looks.0 += u64::from(matches!(phase, Phase::Adventuring | Phase::Regrouping));
            trip.looks.1 += u64::from(phase == Phase::Adventuring);
        }
    }
    /// The bot that asked this person along on the outing they are on.
    pub(super) fn host(&self, person: i32) -> Option<i32> {
        let trip = self
            .trips
            .iter()
            .find(|t| t.guest == Some(person) && !t.finished)?;
        Some(trip.host)
    }
    fn occupied(&self, account: i32) -> bool {
        self.trips
            .iter()
            .any(|t| t.members.iter().any(|m| m.account == account))
    }
    pub(super) fn outgoing(&mut self, account: i32, now: u64) -> Option<Offer> {
        self.expire(now);
        self.offers
            .iter()
            .find(|o| o.from.account == account)
            .cloned()
    }
    /// What this player would do with a person who asks to come along, or why it won't, for it to say.
    pub(super) fn takes_along(
        &self,
        brain: &Brain,
        v: &PlayerView,
        c: &Content,
        person: &VisibleObject,
    ) -> Result<std::result::Result<Purpose, String>> {
        if let Some(why) = brain.promised(v, &person.name) {
            return Ok(Err(why));
        }
        let own = |t: &&Adventure| {
            !t.finished && (t.members.iter()).any(|m| m.account == v.session.account)
        };
        let trip = self.trips.iter().find(own);
        if let Some(trip) = trip {
            let guest = trip.members.iter().find(|m| Some(m.account) == trip.guest);
            if let Some(guest) = guest.filter(|g| Some(g.account) != person.account) {
                return Ok(Err(format!("you are playing with {}", guest.name)));
            }
        }
        // Whoever needs nothing more still farms.
        let purpose = match trip {
            Some(trip) => trip.purpose,
            None => brain.ambition(v, c)?.unwrap_or(Purpose::Godlands),
        };
        Ok(match purpose.obstacle(v, c, person) {
            Some(why) => Err(format!("{why}: you want to {}", purpose.describe(c))),
            None => Ok(purpose),
        })
    }
    /// The invitation the two are talking about, kept open while they do, and where they would rather go.
    pub(super) fn discuss(
        &mut self,
        account: i32,
        person: i32,
        elsewhere: Option<Purpose>,
        now: u64,
    ) -> Option<Offer> {
        self.expire(now);
        let offer = self
            .offers
            .iter_mut()
            .find(|o| o.from.account == account && o.to.account == person)?;
        offer.until = now + 60000;
        // Naming the same place again keeps the reason for going there.
        offer.purpose = elsewhere
            .filter(|p| p.portal() != offer.purpose.portal())
            .unwrap_or(offer.purpose);
        Some(offer.clone())
    }
    /// A person asked this bot along, which is an outing like any other from here on.
    pub(super) fn come_along(&mut self, bot: Member, person: Member, purpose: Purpose, now: u64) {
        let with = |t: &Adventure| t.guest == Some(person.account) && !t.finished;
        if !(self.trips.iter())
            .any(|t| with(t) && t.members.iter().any(|m| m.account == bot.account))
        {
            self.leave(bot.account);
        }
        tracing::info!(
            target: crate::lag_log::OUTCOME,
            account = bot.account,
            peer = person.account,
            ?purpose,
            "autonomous adventure joined for a person who asked"
        );
        if let Some(trip) = self.trips.iter_mut().find(|t| with(t)) {
            trip.purpose = purpose;
            if !trip.members.iter().any(|m| m.account == bot.account) {
                trip.members.push(bot);
            }
            return;
        }
        self.leave(person.account);
        self.trips.push(Adventure {
            host: bot.account,
            guest: Some(person.account),
            members: vec![bot, person],
            purpose,
            until: now + 3_600_000,
            finished: false,
            looks: (0, 0),
            wish: None,
        });
    }
    /// Takes an outing already under way somewhere else.
    pub(super) fn redirect(&mut self, account: i32, purpose: Purpose) {
        let trip = self
            .trips
            .iter_mut()
            .find(|t| t.members.iter().any(|m| m.account == account));
        if let Some(trip) = trip {
            tracing::info!(account, from = ?trip.purpose, to = ?purpose, "autonomous adventure redirected");
            trip.purpose = purpose;
        }
    }
    pub(super) fn next(
        &mut self,
        brain: &Brain,
        v: &PlayerView,
        content: &Content,
        language: bool,
    ) -> Result<Option<Plan>> {
        let now = v.elapsed_ms;
        self.expire(now);
        if brain.agreement.is_some() || v.lifecycle.busy {
            return Ok(None);
        }
        let controlled = self.actors.contains(&v.session.account);
        if let Some(o) = self
            .offers
            .iter_mut()
            .find(|o| o.to.account == v.session.account && controlled && !o.answer_started)
        {
            if !v.objects.iter().any(|p| {
                p.account == Some(o.from.account) && p.position.distance(v.position) <= 12.
            }) {
                return Ok(None);
            }
            o.answer_started = true;
            self.cooldown.insert(v.session.account, now + 90000);
            let plan = Plan::Answer(o.clone());
            if let Some(refusal) = brain.unwilling(v, o.purpose) {
                let owner = o.to.clone();
                tracing::info!(
                    account = owner.account,
                    peer = o.from.account,
                    refusal,
                    "adventure plan settled without wording"
                );
                self.apply(owner, plan, false, now);
                return Ok(None);
            }
            return Ok(Some(plan));
        }
        if now < self.next_call
            || self
                .cooldown
                .get(&v.session.account)
                .is_some_and(|t| *t > now)
            || self
                .offers
                .iter()
                .any(|o| o.from.account == v.session.account)
        {
            return Ok(None);
        }
        let trip = self
            .trips
            .iter()
            .find(|t| t.members.iter().any(|m| m.account == v.session.account));
        // Nobody can look after two people at once.
        if trip.is_some_and(|t| t.finished || t.guest.is_some() || t.members.len() >= 6) {
            return Ok(None);
        }
        let purpose = match trip {
            Some(trip) => Some(trip.purpose),
            None => brain.ambition(v, content)?,
        };
        let Some(purpose) = purpose else {
            return Ok(None);
        };
        // Whatever else a farmer wants, with other bots it farms gods.
        let farmer = trip.is_none() && brain.prefers_godlands(v);
        let wished = |a: Option<i32>| a.is_some_and(|a| self.chatter.wish(a, now).is_some());
        let helps = trip.is_none_or(|t| t.purpose == Purpose::Godlands)
            && Purpose::Godlands.suits(v, content)
            && v.objects.iter().any(|p| {
                wished(p.account)
                    && !p.account.is_some_and(|a| self.occupied(a))
                    && Purpose::Godlands.fits(v, p, content)
                    && p.position.distance(v.position) <= 10.
            });
        let shared = if farmer || helps {
            Purpose::Godlands
        } else {
            purpose
        };
        let bots = brain.unwilling(v, shared).is_none()
            && shared.unready(v, content).is_none()
            && !self.traders.contains(&v.session.account);
        let language = language && unready(v, content).is_none();
        let wish = |a: Option<i32>| {
            let bot = a.is_some_and(|a| self.actors.contains(&a));
            if bot { shared } else { purpose }
        };
        let Some(peer) = v
            .objects
            .iter()
            .filter(|p| {
                p.account.is_some_and(|a| {
                    a != v.session.account
                        && !self.occupied(a)
                        && (self.chatter.wish(a, now).is_some()
                            || self.cooldown.get(&a).is_none_or(|until| *until <= now))
                        && (bots
                            && self.actors.contains(&a)
                            && !self.traders.contains(&a)
                            // Level 20s have gods to farm.
                            && (v.character.level == 20 || p.level != Some(20))
                            || language
                                && !self.actors.contains(&a)
                                && self.invitable(a, now)
                                && (brain.conversing(a, now) || brain.lingering(p.id, now)))
                }) && !self
                    .ignored
                    .get(&v.session.account)
                    .is_some_and(|list| p.account.is_some_and(|a| list.contains(&a)))
                    && wish(p.account).fits(v, p, content)
                    && p.hp > 0
                    && p.position.distance(v.position) <= 10.
                    && !self.offers.iter().any(|o| {
                        Some(o.to.account) == p.account || Some(o.from.account) == p.account
                    })
            })
            .max_by_key(|p| {
                let a = p.account.expect("filtered identity");
                let friend = usize::from(self.friend(v.session.account, a));
                let bond = brain.mind.social.bond(a).max(friend) as u64;
                let variation = ((now / 90000)
                    ^ (a as u64).wrapping_mul(2654435761)
                    ^ v.session.account as u64)
                    % 64;
                let wishes = self.chatter.wish(a, now).is_some();
                (wishes, 24 * bond + variation, std::cmp::Reverse(p.id))
            })
        else {
            return Ok(None);
        };
        let purpose = wish(peer.account);
        self.next_call = now + 5000;
        self.cooldown.insert(v.session.account, now + 90000);
        Ok(Some(Plan::Invite {
            peer: Member {
                account: peer.account.expect("filtered identity"),
                name: peer.name.clone(),
            },
            purpose,
        }))
    }
    pub(super) fn validate(&self, owner: i32, plan: &Plan, now: u64) -> Result<()> {
        plan.validate_owner(owner)?;
        let purpose = match plan {
            Plan::Invite { purpose, .. } => *purpose,
            Plan::Answer(o) => o.purpose,
        };
        let organizer = match plan {
            Plan::Invite { .. } => owner,
            Plan::Answer(o) => o.from.account,
        };
        ensure!(
            self.trips
                .iter()
                .find(|t| t.members.iter().any(|m| m.account == organizer))
                .is_none_or(|t| !t.finished
                    && t.guest.is_none()
                    && t.members.len() < 6
                    && t.purpose == purpose),
            dialogue::Obsolete("outing_no_longer_recruiting")
        );
        match plan {
            Plan::Invite { peer, .. } => ensure!(
                !self.occupied(peer.account)
                    && (self.inhabitant(peer.account)
                        || self.invitable(peer.account, now)
                        || self.chatter.wish(peer.account, now).is_some())
                    && !self.offers.iter().any(|o| o.until > now
                        && [o.from.account, o.to.account]
                            .iter()
                            .any(|a| *a == owner || *a == peer.account)),
                dialogue::Obsolete("invitation_no_longer_available")
            ),
            Plan::Answer(offer) => ensure!(
                self.offers
                    .iter()
                    .any(|o| o.from.account == offer.from.account
                        && o.to.account == offer.to.account
                        && o.until == offer.until
                        && o.purpose == offer.purpose
                        && o.until > now)
                    && !self.occupied(offer.to.account),
                dialogue::Obsolete("invitation_expired_or_committed_elsewhere")
            ),
        }
        Ok(())
    }
    pub(super) fn apply(&mut self, owner: Member, plan: Plan, joined: bool, now: u64) {
        match plan {
            Plan::Invite { peer, purpose } => {
                tracing::info!(
                    account = owner.account,
                    peer = peer.account,
                    ?purpose,
                    "autonomous adventure offered"
                );
                if !self.inhabitant(peer.account) {
                    let (unanswered, next) = self.invited.entry(peer.account).or_default();
                    *unanswered += 1;
                    *next = now + INVITE_AGAIN_MS;
                }
                // Bots answer at once, and whoever asked stands still until then.
                let wish = self.wish(
                    &Plan::Invite {
                        peer: peer.clone(),
                        purpose,
                    },
                    now,
                );
                let patience = if self.inhabitant(peer.account) {
                    5000
                } else {
                    60000
                };
                self.offers.push(Offer {
                    from: owner,
                    to: peer,
                    purpose,
                    until: now + patience,
                    answer_started: false,
                    wish,
                });
            }
            Plan::Answer(offer) => {
                self.offers.retain(|o| {
                    o.from.account != offer.from.account && o.to.account != offer.to.account
                });
                offer.ended(&self.actors, if joined { "accepted" } else { "declined" });
                let guest = Some(offer.to.account).filter(|a| !self.actors.contains(a));
                if joined {
                    tracing::info!(account=offer.from.account,peer=offer.to.account,?offer.purpose,"autonomous adventure joined");
                    if guest.is_some() && offer.purpose == Purpose::Godlands {
                        // One bot goes with the person; the others stay with the train.
                        self.leave(offer.from.account);
                    }
                    // Potions to pay with take longer to find than ten minutes.
                    let until = now
                        + match (guest, &offer.wish) {
                            (Some(_), _) => 3_600_000,
                            (None, Some(_)) => 1_800_000,
                            (None, None) => 600_000,
                        };
                    let wish = offer.wish.map(|item| (offer.to.account, item));
                    if let Some(trip) = self
                        .trips
                        .iter_mut()
                        .find(|t| t.members.iter().any(|p| p.account == offer.from.account))
                    {
                        if guest.is_some() {
                            // A new promise must not expire with the bots' earlier plan.
                            (trip.guest, trip.host, trip.until) =
                                (guest, offer.from.account, until);
                        }
                        if wish.is_some() {
                            (trip.wish, trip.until) = (wish, trip.until.max(until));
                        }
                        trip.members.push(offer.to);
                    } else {
                        self.trips.push(Adventure {
                            host: offer.from.account,
                            members: vec![offer.from, offer.to],
                            purpose: offer.purpose,
                            until,
                            finished: false,
                            guest,
                            looks: (0, 0),
                            wish,
                        });
                    }
                } else {
                    if let Some(person) = guest {
                        self.cooldown.insert(person, now + 600000);
                    }
                    tracing::info!(account = owner.account, "autonomous adventure declined");
                }
            }
        }
    }
    /// Wording is presentation only: without it the outing still happens, with no canned speech.
    pub(super) fn settle_silently(
        &mut self,
        owner: Member,
        plan: Plan,
        v: &PlayerView,
        c: &Content,
    ) -> bool {
        let (purpose, peer) = match &plan {
            Plan::Invite { peer, purpose } => (*purpose, peer.account),
            Plan::Answer(o) => (o.purpose, o.from.account),
        };
        let partner = v.objects.iter().find(|p| p.account == Some(peer));
        let refusal = purpose.unready(v, c).or_else(|| match partner {
            None => Some("partner_out_of_sight"),
            Some(p) => (!purpose.fits(v, p, c)).then_some("partner_too_weak"),
        });
        if let Err(error) = self.validate(owner.account, &plan, v.elapsed_ms) {
            tracing::info!(account = owner.account, peer, %error, "silent adventure plan obsolete");
            return false;
        } else if refusal.is_none() || matches!(plan, Plan::Answer(_)) {
            tracing::info!(
                account = owner.account,
                peer,
                ?purpose,
                refusal,
                "adventure plan settled without wording"
            );
            self.apply(owner, plan, refusal.is_none(), v.elapsed_ms);
        }
        refusal.is_none()
    }
    pub(super) fn remember(&mut self, account: i32, peer: i32, profile: &Profile) -> bool {
        // Some make friends easily and some never do.
        let most = persona::seed(profile.identity) as usize % 4;
        let friends = self
            .friends
            .get_mut(&account)
            .expect("registered social account");
        if friends.contains(&peer) || friends.len() >= most {
            return false;
        }
        friends.insert(peer);
        true
    }
    pub(super) fn completed(&mut self, account: i32, v: &PlayerView, before: &Earned) -> Vec<i32> {
        let Some(trip) = self
            .trips
            .iter_mut()
            .find(|t| t.members.iter().any(|p| p.account == account))
        else {
            return vec![];
        };
        if !v.lifecycle.alive || v.lifecycle.death_pending || !trip.met(v, before) {
            return vec![];
        }
        let peers: Vec<_> = trip
            .members
            .iter()
            .filter(|p| {
                p.account != account
                    && v.objects
                        .iter()
                        .any(|o| o.account == Some(p.account) && o.hp > 0)
            })
            .map(|p| p.account)
            .collect();
        trip.finished = true;
        trip.until = trip.until.min(v.elapsed_ms + 10000);
        tracing::info!(account, ?peers, "autonomous adventure objective cleared");
        peers
    }
}
#[cfg(test)]
#[test]
fn all_bots_together_invite_a_person_every_half_hour_and_a_silent_one_twice() {
    const MINUTE: u64 = 60_000;
    let member = |account| Member {
        account,
        name: format!("P{account}"),
    };
    for (peer, speaks, expected) in [
        // A restart at minute 0 forgot whom bots had just asked, so people are first left alone.
        (50, false, vec![30, 60]),
        (50, true, vec![30, 60, 90, 120]),
        // Bots ask each other without words, as often as before.
        (9, false, (0..=120).step_by(5).collect()),
    ] {
        let mut society = Society::default();
        society.actors.extend(1..10);
        let mut asked = vec![];
        for minute in (0..=120).step_by(5) {
            let now = minute * MINUTE;
            society.expire(now);
            let owner = member(1 + minute as i32 / 5 % 8);
            let plan = Plan::Invite {
                peer: member(peer),
                purpose: Purpose::Equipment,
            };
            if society.validate(owner.account, &plan, now).is_ok() {
                society.apply(owner, plan, false, now);
                asked.push(minute);
                if speaks {
                    society.heard_from(peer);
                }
            }
        }
        assert_eq!(asked, expected, "speaks: {speaks}");
    }
}
#[cfg(test)]
#[test]
fn of_two_people_the_better_known_one_is_more_likely_to_get_the_invitation() {
    let (c, mut v) = quest_tests::fixture();
    v.objects.clear();
    v.character.items[0] = -1;
    for id in [50, 60] {
        let mut p = quest_tests::fixture().1.objects.remove(0);
        (p.id, p.account, p.name) = (id, Some(id), format!("P{id}"));
        (p.kind, p.hp, p.position) = (v.character.class, 100, v.position);
        v.objects.push(p);
    }
    use social::Interaction::*;
    let moments = [Talked, Adventured, BeatBoss];
    let invited = [0, 1, 3].map(|shared| {
        let mut brain = Brain::new(ARCHETYPES[0], &v);
        brain.company = [(50, 0), (60, 0)].into();
        for moment in &moments[..shared] {
            (brain.mind.social).remember(&v, 60, "P60".into(), moment.clone(), 0);
        }
        let mut chosen = 0;
        for window in 1..=64 {
            v.elapsed_ms = INVITE_AGAIN_MS + window * 90_000;
            let plan = Society::default().next(&brain, &v, &c, true);
            let Ok(Some(Plan::Invite { peer, .. })) = plan else {
                panic!("nobody invited: {plan:?}")
            };
            chosen += usize::from(peer.account == 60);
        }
        chosen
    });
    assert!(
        (16..=48).contains(&invited[0]) && invited[0] < invited[1] && invited[2] == 64,
        "{invited:?}"
    );
}
#[cfg(test)]
#[test]
fn godlands_farmer_does_not_start_or_accept_a_speed_outing() {
    let (c, mut v) = quest_tests::fixture();
    v.character.level = 20;
    v.character.items[2] = 2656;
    let target = &mut v.objects[0];
    target.kind = v.character.class;
    target.position = center((12, 10));
    target.account = Some(2);
    target.level = Some(20);
    target.hp = 500;
    target.max_hp = 500;
    target.equipped.clone_from(&v.character.items);
    let mut society = Society::default();
    society.actors.extend([1, 2]);
    let mut brain = Brain::new(ARCHETYPES[0], &v);
    brain.crowd.bands.observe(
        &v,
        &c,
        &mut brain.mind.godlands,
        true,
        brain.profile.identity,
    );
    assert!(progression::ready(&v, &c, 0x718));
    let plan = society.next(&brain, &v, &c, false).unwrap();
    assert!(
        matches!(
            plan,
            Some(Plan::Invite {
                purpose: Purpose::Godlands,
                ..
            })
        ),
        "{plan:?}"
    );
    for (account, person) in [(2, false), (3, true)] {
        let peer = Member {
            account,
            name: "Peer".into(),
        };
        let purpose = Purpose::Equipment;
        assert_eq!(
            society.invites_person(&Plan::Invite { peer, purpose }),
            person
        );
    }
    society.apply(
        Member {
            account: 2,
            name: "Peer".into(),
        },
        Plan::Invite {
            peer: Member {
                account: 1,
                name: "Farmer".into(),
            },
            purpose: Purpose::Run {
                portal: 0x718,
                item: None,
            },
        },
        false,
        v.elapsed_ms,
    );
    assert!(society.next(&brain, &v, &c, false).unwrap().is_none());
    assert!(society.offers.is_empty() && society.trips.is_empty());
}

/// Why a player cannot set out right now.
fn unready(v: &PlayerView, content: &Content) -> Option<&'static str> {
    let own = &v.character;
    let fighting = v.objects.iter().any(|o| {
        content.objects[&o.kind].enemy && o.hp > 0 && o.position.distance(v.position) < 6.
    });
    [
        (
            !matches!(v.map.template.as_deref(), Some("realm" | "nexus")),
            "in_a_dungeon",
        ),
        (own.hp * 4 < own.stats[0] * 3, "low_health"),
        (fighting, "enemy_close"),
    ]
    .into_iter()
    .find_map(|(so, reason)| so.then_some(reason))
}
impl Brain {
    /// What this player's present goal needs company for.
    fn ambition(&self, v: &PlayerView, c: &Content) -> Result<Option<Purpose>> {
        let own = &v.character;
        if [0, 2].iter().any(|s| {
            own.items[*s] < 0
                || c.objects[&(own.items[*s] as u16)]
                    .tier
                    .is_some_and(|t| t < 4)
        }) {
            return Ok(Some(Purpose::Equipment));
        }
        let runs = || calls::RUNS.iter().filter(|r| progression::ready(v, c, r.0));
        let (market, future) = (&self.mind.market, self.mind.future_class);
        if let item @ Some(_) = self.mind.item_target() {
            for (portal, potion) in runs() {
                if market.needs_resource(v, c, future, *potion)? {
                    let portal = *portal;
                    return Ok(Some(Purpose::Run { portal, item }));
                }
            }
        }
        if own.level < 20 {
            return Ok(Some(Purpose::Experience));
        }
        if self.prefers_godlands(v) {
            return Ok(Some(Purpose::Godlands));
        }
        for (portal, potion) in runs() {
            let stat = progression::potion_index(c, *potion)?.context("run without a stat")?;
            if own.base_stats[stat] < c.classes[&own.class].caps[stat] {
                return Ok(Some(Purpose::Run {
                    portal: *portal,
                    item: None,
                }));
            }
        }
        Ok(None)
    }
    /// Why this player goes nowhere with other bots now. Members keep up with each other, so any other outing would take
    /// a farmer off the train, and the others would stand around while one trades.
    fn unwilling(&self, v: &PlayerView, purpose: Purpose) -> Option<&'static str> {
        let errand = matches!(
            self.plan.owner(),
            Some(plan::Owner::Trade | plan::Owner::Bank)
        );
        if self.prefers_godlands(v) && purpose != Purpose::Godlands {
            Some("prefers_godlands")
        } else {
            errand.then_some("on_an_errand")
        }
    }
    /// Whether this player would farm gods with `p` for what `p` needs.
    pub(super) fn earns_with(
        &self,
        v: &PlayerView,
        c: &Content,
        p: &VisibleObject,
        society: &Society,
    ) -> bool {
        let gods = Purpose::Godlands;
        !self.profile.seated
            && self.agreement.is_none()
            && self.guest().is_none()
            && self.unwilling(v, gods).is_none()
            && gods.unready(v, c).is_none()
            && gods.fits(v, p, c)
            && p.account.is_some_and(|a| !society.occupied(a))
    }
    pub(super) fn outing(&self) -> Option<&Adventure> {
        self.group.as_ref().filter(|g| !g.finished)
    }
    /// Farming gods with other bots. The train keeps them together, so nobody is held to more than that.
    pub(super) fn farming_together(&self) -> bool {
        (self.outing()).is_some_and(|g| g.guest.is_none() && g.purpose == Purpose::Godlands)
    }
    /// The person this player is out with.
    pub(super) fn guest(&self) -> Option<i32> {
        self.outing()?.guest
    }
    /// Whom this player keeps up with: the person along, otherwise the first member, who follows nobody.
    pub(super) fn leader(&self) -> Option<i32> {
        self.outing()
            .map(Adventure::leader)
            .filter(|a| *a != self.mind.account)
    }
    pub(super) fn leader_seen<'a>(&self, v: &'a PlayerView) -> Option<&'a PlayerMarker> {
        let leader = self.leader()?;
        v.player_markers.iter().find(|m| m.account == leader)
    }
    /// The bot furthest behind, for whom the bot in the lead holds a door. Those closer see it go in.
    pub(super) fn straggler(&self, v: &PlayerView) -> Option<(i32, Pos)> {
        // Nobody waits among the gods; whoever of the farmers wants to come sees it go in.
        let waits = !self.farming_together() || v.map.template.as_deref() == Some("nexus");
        let trip = (self.outing()).filter(|_| waits && self.leader().is_none())?;
        (v.player_markers.iter())
            .filter(|m| {
                m.id != v.session.player && trip.members.iter().any(|p| p.account == m.account)
            })
            .map(|m| (m.id, m.position))
            .max_by(|a, b| {
                let away = |p: Pos| p.distance(v.position);
                away(a.1).total_cmp(&away(b.1))
            })
            .filter(|(_, at)| at.distance(v.position) > escort::LEASH)
    }
    /// The dungeon whose openers this player hunts.
    pub(super) fn seeking(&self, v: &PlayerView) -> Option<u16> {
        match &self.group {
            Some(Adventure {
                purpose: Purpose::Run { portal, .. },
                finished: false,
                ..
            }) => Some(*portal),
            _ => (!self.prefers_godlands(v)
                && self.mind.intentions.as_ref().is_some_and(|i| i.speed()))
            .then_some(0x718),
        }
    }
    pub(super) fn adventure_request(
        &self,
        plan: Plan,
        v: &PlayerView,
        content: &Content,
        friend: bool,
        wish: Option<&str>,
    ) -> Result<dialogue::Request> {
        let Plan::Invite { peer, purpose } = &plan else {
            anyhow::bail!("bots answer each other's invitations without words");
        };
        let actor = v
            .objects
            .iter()
            .find(|o| o.account == Some(peer.account))
            .context("invitation peer no longer visible")?;
        let allowed = [dialogue::Intent::Invite];
        let memories = self.memories(peer.account, friend);
        let peer_now = conversation::Peer::seen(actor)?;
        let mut plan_facts = format!(
            "You want to {} and {} is right here. You have not asked yet, so nothing is agreed.\n",
            purpose.describe(content),
            peer.name
        );
        if let Some(item) = wish {
            plan_facts += &format!(
                "{} just said they need a {item}. You have none, but the potions gods drop would pay for one. Ask them along for that and say so.\n",
                peer.name
            );
        }
        let scene = self.scene(
            v,
            content,
            &peer_now,
            &memories,
            &allowed,
            conversation::Audience::Public(Some(plan_facts)),
        )?;
        // Whoever asked is waiting for this; nobody waits for any other invitation.
        let asked = wish.is_some() && self.holiday.humans.contains(&actor.id);
        let payload = serde_json::json!({"scene":scene,"speaker":{"name":peer.name},"allowed_intents":allowed,"automatic":!asked,"message":""});
        Ok(dialogue::Request {
            speaker: actor.id,
            name: peer.name.clone(),
            session: self.session,
            created: std::time::Instant::now(),
            heard: self.attention.spent,
            payload,
            plan: Some(plan),
            answer: None,
            whisper: false,
        })
    }
}

#[cfg(test)]
mod tests;
