use super::*;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Purpose {
    Equipment,
    Experience,
    Speed,
}
impl Purpose {
    fn description(self) -> &'static str {
        match self {
            Self::Equipment => "look for better gear together",
            Self::Experience => "level up together",
            Self::Speed => "hunt for a Snake Pit and earn a Speed potion",
        }
    }
    pub(super) fn public_ready(self, p: &crate::world::view::VisibleObject, c: &Content) -> bool {
        self != Self::Speed
            || (p.level.is_some_and(|l| l >= 14)
                && p.max_hp >= 350
                && p.hp * 4 >= p.max_hp * 3
                && p.equipped.first().is_some_and(|k| {
                    *k >= 0 && c.objects[&(*k as u16)].tier.is_some_and(|t| t >= 4)
                }))
    }
    pub(super) fn ready(self, v: &PlayerView, c: &Content) -> bool {
        ready(v, c) && (self != Self::Speed || progression::ready(v, c, self.portal()))
    }
    pub fn portal(self) -> u16 {
        match self {
            Self::Equipment | Self::Experience => 0x717,
            Self::Speed => 0x718,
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
impl Adventure {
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
    /// `None` for an invitation settled without wording; its answer stays silent too.
    pub text: Option<String>,
    pub(super) answer_started: bool,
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
#[derive(Default)]
pub(crate) struct Society {
    actors: BTreeSet<i32>,
    offers: Vec<Offer>,
    trips: Vec<Adventure>,
    cooldown: BTreeMap<i32, u64>,
    friends: BTreeMap<i32, BTreeSet<i32>>,
    ignored: BTreeMap<i32, BTreeSet<i32>>,
    next_call: u64,
    pub(super) speech: dialogue::PublicSpeech,
    pub(super) yielding: BTreeSet<i32>,
}
impl Society {
    pub(super) fn register(&mut self, account: i32, lists: crate::store::AccountLists) {
        self.actors.insert(account);
        // Ordinary lock lists survive avatar death and already participate in release backups.
        self.friends
            .insert(account, lists[0].iter().copied().take(4).collect());
        self.ignored.insert(account, lists[1].clone());
    }
    pub(super) fn inhabitant(&self, account: i32) -> bool {
        self.actors.contains(&account)
    }
    pub(super) fn unregister(&mut self, account: i32) {
        self.leave(account);
        self.actors.remove(&account);
        self.friends.remove(&account);
        self.ignored.remove(&account);
        self.cooldown.remove(&account);
        self.yielding.remove(&account);
    }
    pub(super) fn leave(&mut self, account: i32) {
        self.offers
            .retain(|o| o.from.account != account && o.to.account != account);
        for trip in &mut self.trips {
            trip.members.retain(|p| p.account != account);
        }
        self.trips.retain(|t| !t.members.is_empty());
        tracing::info!(account, "autonomous adventure released");
    }
    fn expire(&mut self, now: u64) {
        self.offers.retain(|o| o.until > now);
        self.trips.retain(|t| {
            if t.until <= now {
                tracing::info!(
                    members = ?t.members,
                    finished = t.finished,
                    "autonomous adventure expired"
                );
                false
            } else {
                true
            }
        });
    }
    pub(super) fn group(&mut self, account: i32, now: u64) -> Option<Adventure> {
        self.expire(now);
        self.trips
            .iter()
            .find(|t| t.members.iter().any(|p| p.account == account))
            .cloned()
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
    pub(super) fn next(
        &mut self,
        brain: &Brain,
        v: &PlayerView,
        content: &Content,
        language: bool,
    ) -> Option<Plan> {
        let now = v.elapsed_ms;
        self.expire(now);
        if brain.agreement.is_some() || v.lifecycle.busy {
            return None;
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
                return None;
            }
            o.answer_started = true;
            self.cooldown.insert(v.session.account, now + 90000);
            let plan = Plan::Answer(o.clone());
            if o.purpose == Purpose::Speed && brain.prefers_godlands(v) {
                let owner = o.to.clone();
                self.apply(owner, plan, false, None, now);
                return None;
            }
            return Some(plan);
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
            || !ready(v, content)
        {
            return None;
        }
        let trip = self
            .trips
            .iter()
            .find(|t| t.members.iter().any(|m| m.account == v.session.account));
        if trip.is_some_and(|t| t.finished || t.members.len() >= 6) {
            return None;
        }
        let purpose = if let Some(trip) = trip {
            trip.purpose
        } else if [0, 2].iter().any(|s| {
            v.character.items[*s] < 0
                || content.objects[&(v.character.items[*s] as u16)]
                    .tier
                    .is_some_and(|t| t < 4)
        }) {
            Purpose::Equipment
        } else if v.character.level < 14 {
            Purpose::Experience
        } else if !brain.prefers_godlands(v)
            && progression::ready(v, content, 0x718)
            && v.character.base_stats[4] < content.classes[&v.character.class].caps[4]
        {
            Purpose::Speed
        } else {
            return None;
        };
        let peer = v
            .objects
            .iter()
            .filter(|p| {
                p.account.is_some_and(|a| {
                    a != v.session.account
                        && !self.occupied(a)
                        && self.cooldown.get(&a).is_none_or(|until| *until <= now)
                        && (language || self.actors.contains(&a))
                }) && !self
                    .ignored
                    .get(&v.session.account)
                    .is_some_and(|list| p.account.is_some_and(|a| list.contains(&a)))
                    && purpose.public_ready(p, content)
                    && p.hp > 0
                    && p.position.distance(v.position) <= 10.
                    && !self.offers.iter().any(|o| {
                        Some(o.to.account) == p.account || Some(o.from.account) == p.account
                    })
            })
            .max_by_key(|p| {
                let a = p.account.expect("filtered identity");
                let familiar = self
                    .friends
                    .get(&v.session.account)
                    .is_some_and(|f| f.contains(&a));
                let variation = ((now / 90000)
                    ^ (a as u64).wrapping_mul(2654435761)
                    ^ v.session.account as u64)
                    % 64;
                (
                    (if familiar { 24 } else { 0 }) + variation,
                    std::cmp::Reverse(p.id),
                )
            })?;
        self.next_call = now + 5000;
        self.cooldown.insert(v.session.account, now + 90000);
        Some(Plan::Invite {
            peer: Member {
                account: peer.account.expect("filtered identity"),
                name: peer.name.clone(),
            },
            purpose,
        })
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
                .is_none_or(|t| !t.finished && t.members.len() < 6 && t.purpose == purpose),
            dialogue::Obsolete("outing_no_longer_recruiting")
        );
        match plan {
            Plan::Invite { peer, .. } => ensure!(
                !self.occupied(peer.account)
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
    pub(super) fn apply(
        &mut self,
        owner: Member,
        plan: Plan,
        joined: bool,
        text: Option<String>,
        now: u64,
    ) {
        match plan {
            Plan::Invite { peer, purpose } => {
                tracing::info!(
                    account = owner.account,
                    peer = peer.account,
                    ?purpose,
                    ?text,
                    "autonomous adventure offered"
                );
                self.offers.push(Offer {
                    from: owner,
                    to: peer,
                    purpose,
                    until: now + 60000,
                    text,
                    answer_started: false,
                });
            }
            Plan::Answer(offer) => {
                self.offers.retain(|o| {
                    o.from.account != offer.from.account && o.to.account != offer.to.account
                });
                if joined {
                    tracing::info!(account=offer.from.account,peer=offer.to.account,?offer.purpose,"autonomous adventure joined");
                    if let Some(trip) = self
                        .trips
                        .iter_mut()
                        .find(|t| t.members.iter().any(|p| p.account == offer.from.account))
                    {
                        trip.members.push(offer.to);
                    } else {
                        self.trips.push(Adventure {
                            members: vec![offer.from, offer.to],
                            purpose: offer.purpose,
                            until: now + 600000,
                            finished: false,
                        });
                    }
                } else {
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
    ) {
        let (purpose, peer) = match &plan {
            Plan::Invite { peer, purpose } => (*purpose, peer.account),
            Plan::Answer(o) => (o.purpose, o.from.account),
        };
        let ready = purpose.ready(v, c)
            && v.objects
                .iter()
                .any(|p| p.account == Some(peer) && purpose.public_ready(p, c));
        if let Err(error) = self.validate(owner.account, &plan, v.elapsed_ms) {
            tracing::info!(account = owner.account, peer, %error, "silent adventure plan obsolete");
        } else if ready || matches!(plan, Plan::Answer(_)) {
            tracing::info!(
                account = owner.account,
                peer,
                ?purpose,
                ready,
                "adventure plan settled without wording"
            );
            self.apply(owner, plan, ready, None, v.elapsed_ms);
        }
    }
    pub(super) fn remember(&mut self, account: i32, peer: i32) -> bool {
        let friends = self
            .friends
            .get_mut(&account)
            .expect("registered social account");
        if friends.contains(&peer) || friends.len() >= 4 {
            return false;
        }
        friends.insert(peer);
        true
    }
    pub(super) fn completed(
        &mut self,
        account: i32,
        v: &PlayerView,
        previous: [u64; 2],
    ) -> Vec<i32> {
        let Some(trip) = self
            .trips
            .iter_mut()
            .find(|t| t.members.iter().any(|p| p.account == account))
        else {
            return vec![];
        };
        let n = usize::from(trip.purpose == Purpose::Speed);
        if !v.lifecycle.alive
            || v.lifecycle.death_pending
            || [v.character.pirate_caves, v.character.snake_pits][n] <= previous[n]
        {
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
    assert!(society.next(&brain, &v, &c, false).is_none());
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
            purpose: Purpose::Speed,
        },
        false,
        None,
        v.elapsed_ms,
    );
    assert!(society.next(&brain, &v, &c, false).is_none());
    assert!(society.offers.is_empty() && society.trips.is_empty());
}

pub(super) fn ready(v: &PlayerView, content: &Content) -> bool {
    v.character.level >= 1
        && matches!(v.map.template.as_deref(), Some("realm") | Some("nexus"))
        && v.character.hp * 4 >= v.character.stats[0] * 3
        && v.character.mp * 3 >= v.character.stats[1]
        && !v.objects.iter().any(|o| {
            content.objects[&o.kind].enemy && o.hp > 0 && o.position.distance(v.position) < 6.
        })
}
impl Brain {
    pub(super) fn adventure_request(
        &self,
        plan: Plan,
        v: &PlayerView,
        content: &Content,
    ) -> Result<dialogue::Request> {
        let (peer, intents, event) = match &plan {
            Plan::Invite { peer, purpose } => (
                peer,
                vec![dialogue::Intent::Invite],
                format!(
                    "Invite {} to {}. This is your own plan, not a player command. Begin with the intended recipient's name followed by comma and space, once. Do not claim they already agreed.",
                    peer.name,
                    purpose.description()
                ),
            ),
            Plan::Answer(o) => (
                &o.from,
                vec![if o.purpose.ready(v, content) {
                    dialogue::Intent::Join
                } else {
                    dialogue::Intent::Decline
                }],
                format!(
                    "{} invited you: {}. Join means share the activity while making your own travel and combat choices. Decline if not ready.",
                    o.from.name,
                    o.text
                        .as_deref()
                        .context("unspoken invitation has no verbal answer")?
                ),
            ),
        };
        let actor = v
            .objects
            .iter()
            .find(|o| o.account == Some(peer.account))
            .context("invitation peer no longer visible")?;
        let payload = serde_json::json!({"bot":{"name":self.mind.market.name.as_str(),"world":v.map.name,"level":v.character.level,"hp":v.character.hp,"max_hp":v.character.stats[0],"mp":v.character.mp,"priorities":{"recovery":self.profile.recovery,"resources":self.profile.resources,"companions":self.profile.companions}},"speaker":{"name":peer.name,"level":actor.level},"allowed_intents":intents,"automatic":true,"message":event});
        Ok(dialogue::Request {
            speaker: actor.id,
            name: peer.name.clone(),
            session: self.session,
            created: std::time::Instant::now(),
            payload,
            plan: Some(plan),
        })
    }
}
