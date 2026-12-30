use super::*;
use social::phrases::{self, Meaning};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Activity {
    Help,
    Gods,
    Demon,
    Sphinx,
    Dungeon(u16),
}

// A call and a portal in sight should suggest the same reward.
pub(super) const RUNS: &[(u16, i32)] = &[
    (0x718, 0xa21),
    (0x71b, 0xa34),
    (0x71a, 0xa35),
    (0x70c, 0xa4c),
    (0x730, 0xaea),
    (crate::dungeon::tomb::PORTAL, 0xae9),
];
/// How long a caller holds the door for someone who said they were coming.
/// Dungeon portals close after 30 seconds, some of which have already passed.
pub(super) const HOLD_MS: u64 = 20_000;
/// One train caller is enough for a Realm.
const TRAIN_QUIET_MS: u64 = 900_000;
/// A dungeon call draws at least this many of those it suits.
const COMPANY: usize = 2;
/// Reasons that pass while a portal still stands: the call is weighed again until it closes.
/// Live, Dec 28 2026: none of 1,420 decisions on a dungeon call was a yes, and most of the able were merely hurt.
const PASSING: [&str; 5] = [
    "health_or_weapon",
    "lifecycle_or_map",
    "cooldown_or_recovering",
    "nearby_combat_or_danger",
    "useful_loot",
];

/// The stat potion a dungeon is run for.
pub(super) fn reward(portal: u16) -> Option<i32> {
    let run = RUNS.iter().find(|(dungeon, _)| *dungeon == portal)?;
    Some(run.1)
}

/// The dungeons run for this stat potion.
pub(super) fn sources(potion: i32) -> impl Iterator<Item = &'static str> {
    let runs = RUNS.iter().filter(move |(_, reward)| *reward == potion);
    runs.filter_map(|(portal, _)| phrases::dungeon_name(*portal))
}

pub(super) fn announcement(portal: u16) -> Option<&'static str> {
    phrases::usual(Meaning::Call(Activity::Dungeon(portal)))
}

pub(super) fn announced_portal(call: &str) -> Option<u16> {
    match phrases::understand(call) {
        Some(Meaning::Call(Activity::Dungeon(portal))) => Some(portal),
        _ => None,
    }
}

struct Seen {
    world: i32,
    account: i32,
    activity: Activity,
    until: u64,
}
struct Opportunity {
    world: i32,
    actor: i32,
    account: i32,
    name: String,
    activity: Activity,
    until: u64,
    /// Leaves it to others until then, and steps in only when too few come.
    reserve: Option<u64>,
}
impl Opportunity {
    /// Public identity, not the claimed activity, authorizes the ordinary target lookup.
    fn caller<'a>(&self, v: &'a PlayerView) -> Option<&'a crate::world::view::PlayerMarker> {
        let named = |p: &&crate::world::view::PlayerMarker| {
            p.id == self.actor && p.account == self.account && p.name == self.name
        };
        (v.player_markers.iter().find(named)).filter(|_| self.world == v.session.world)
    }
}
#[derive(Default)]
pub(super) struct Calls {
    seen: VecDeque<Seen>,
    opportunity: Option<Opportunity>,
    answering: Option<(i32, u16, u64)>,
    /// The person this caller holds the door for.
    pub(super) guest: Option<i32>,
    /// The world where someone called the train, and until when that is enough.
    train: Option<(i32, u64)>,
    /// The callers so far who are people.
    people: BTreeSet<i32>,
    pub(super) last: Option<serde_json::Value>,
    /// What this player made of people's calls, until the others hear of it: whose call, for what, and the answer.
    answers: Vec<(i32, &'static str, refusals::Answer)>,
    /// Whose call this player just set off for.
    set_off: Option<(i32, &'static str)>,
}
impl Calls {
    fn record(
        &mut self,
        v: &PlayerView,
        actor: i32,
        activity: Activity,
        status: &str,
        reason: &str,
        motive: Option<&str>,
    ) {
        self.last = Some(serde_json::json!({"actor":actor,"world":v.session.world,
            "observed_ms":v.elapsed_ms,"activity":format!("{activity:?}"),
            "status":status,"reason":reason,"motive":motive}));
        macro_rules! decided {
            ($target:expr) => {
                tracing::info!(
                    target: $target,
                    account = v.session.account,
                    actor,
                    person = self.people.contains(&actor),
                    world = v.session.world,
                    ?activity,
                    status,
                    reason,
                    motive,
                    "public activity call decision"
                )
            };
        }
        // Train calls are four times as many.
        if matches!(activity, Activity::Dungeon(_)) {
            decided!(crate::lag_log::OUTCOME)
        } else {
            decided!(module_path!())
        }
    }
    pub(super) fn observe(&mut self, v: &PlayerView) {
        self.seen
            .retain(|s| s.world == v.session.world && v.elapsed_ms < s.until);
        if self
            .opportunity
            .as_ref()
            .is_some_and(|o| o.world != v.session.world || v.elapsed_ms >= o.until)
        {
            let o = self.opportunity.take().expect("expired call exists");
            self.record(
                v,
                o.actor,
                o.activity,
                "expired",
                if o.reserve.is_some() {
                    "never_ready_and_needed"
                } else {
                    "world_changed_or_expired"
                },
                None,
            );
        }
    }
}
impl Brain {
    /// The call in this player's own words; nothing when the Realm already heard about the train.
    pub(super) fn word_call(&mut self, v: &PlayerView, text: &str) -> Option<String> {
        let Some(meaning @ Meaning::Call(activity)) = phrases::understand(text) else {
            return Some(text.to_owned());
        };
        if activity == Activity::Gods
            && (self.calls.train)
                .is_some_and(|(world, until)| world == v.session.world && v.elapsed_ms < until)
        {
            return None;
        }
        let voice = &mut self.mind.social.voice;
        Some(voice.say(meaning, self.profile.identity, None, None, &mut self.rng))
    }

    /// "wait im coming" keeps a caller at its portal, and "nvm" sends it in.
    pub(super) fn hold_door(
        &mut self,
        actor: i32,
        text: &str,
        v: &PlayerView,
        society: &adventures::Society,
    ) -> bool {
        let Some((portal, until)) = self.portal else {
            return false;
        };
        let person = |m: &&crate::world::view::PlayerMarker| {
            m.id == actor && m.id != v.session.player && !society.inhabitant(m.account)
        };
        let Some(guest) = v.player_markers.iter().find(person) else {
            return false;
        };
        if until == u64::MAX || v.time_ms >= until {
            return false;
        }
        let me = self.mind.market.name.as_str();
        let words = phrases::addressed(text, me).unwrap_or_else(|| text.to_owned());
        match phrases::understand(&words) {
            Some(Meaning::Coming | Meaning::WaitHere) => {
                let hasty = self.profile.role == persona::Role::Rusher
                    && !self.mind.social.known(guest.account);
                let hold = match self.guest() {
                    Some(partner)
                        if partner == guest.account
                            && v.map.template.as_deref() == Some("nexus") =>
                    {
                        escort::PATIENCE_MS
                    }
                    _ if hasty => HOLD_MS / 2,
                    _ => HOLD_MS,
                };
                self.portal = Some((portal, v.time_ms + hold));
                let lines = if hasty {
                    ["hurry", "hurry up", "10 sec"]
                } else {
                    ["k", "k waiting", "ok hurry"]
                };
                self.remark(v, &lines);
                self.calls.guest = Some(actor);
                tracing::info!(
                    player = v.session.player,
                    guest = actor,
                    portal,
                    hold,
                    "dungeon door held for a person"
                );
            }
            Some(Meaning::Release) if self.guest() == Some(guest.account) => {
                // Let the conversation end the outing too, not just the door hold.
                self.enter_now(v, "partner_ready_or_leaving");
                return false;
            }
            Some(Meaning::Release) if self.calls.guest == Some(actor) => {
                self.enter_now(v, "guest_changed_mind")
            }
            _ => return false,
        }
        true
    }
    pub(super) fn holding_door(&self) -> bool {
        self.calls.guest.is_some()
    }
    pub(super) fn one_of(&mut self, lines: &[&str]) -> String {
        let line = lines[self.rng.gen_range(0..lines.len())];
        if phrases::Habits::of(self.profile.identity).shouts {
            line.to_uppercase()
        } else {
            line.into()
        }
    }
    pub(super) fn remark(&mut self, v: &PlayerView, lines: &[&str]) {
        self.remark = Some((self.one_of(lines), v.time_ms + 5000));
    }
    fn enter_now(&mut self, v: &PlayerView, reason: &'static str) {
        self.calls.guest = None;
        self.stop_chatting(v.elapsed_ms);
        if let Some((_, until)) = &mut self.portal {
            *until = v.time_ms;
        }
        tracing::info!(
            player = v.session.player,
            reason,
            "dungeon door no longer held"
        );
    }
    pub(super) fn meet_guest(&mut self, v: &PlayerView) {
        let (Some(guest), Some((portal, until))) = (self.calls.guest, self.portal) else {
            return;
        };
        if !v.objects.iter().any(|o| o.id == portal && o.usable) {
            self.enter_now(v, "door_closed");
            self.remark(v, &["it closed", "aw it closed", "too late it closed"]);
            return;
        }
        match v.player_markers.iter().find(|m| m.id == guest) {
            None => self.enter_now(v, "guest_left"),
            Some(m) if m.position.distance(v.position) <= crowds::FOLLOW_REACH => {
                self.enter_now(v, "guest_arrived");
                self.remark(v, &["go", "lets go", "k go"]);
            }
            Some(_) if v.time_ms >= until => {
                self.enter_now(v, "guest_late");
            }
            Some(_) => {}
        }
    }

    pub(super) fn answering(&self, v: &PlayerView, portal: u16) -> bool {
        self.calls.answering.is_some_and(|(world, kind, until)| {
            world == v.session.world && kind == portal && v.elapsed_ms < until
        })
    }

    pub(super) fn potion_run(
        &self,
        v: &PlayerView,
        c: &Content,
        p: &VisibleObject,
    ) -> Result<bool> {
        if !RUNS.iter().any(|r| r.0 == p.kind)
            || !(progression::ready(v, c, p.kind)
                || self.answering(v, p.kind) && progression::dungeon_ready(v, c, p.kind))
            || self.committed(v)
            || self.mind.market.incoming.is_some()
        {
            return Ok(false);
        }
        if !progression::has_room(v, c, p.kind, self.mind.future_class, &self.mind.market)? {
            return Ok(false);
        }
        // A train shouldn't empty into one portal. Keep the same choice while it stays in sight.
        if !self.answering(v, p.kind)
            && self.crowd.near(v, p.position) >= 3
            && (v.session.account ^ p.id) & 3 != 0
        {
            return Ok(false);
        }
        Ok(self.call_motive(v, c, Activity::Dungeon(p.kind))?.is_some())
    }

    fn call_motive(
        &self,
        v: &PlayerView,
        c: &Content,
        activity: Activity,
    ) -> Result<Option<&'static str>> {
        let portal = match activity {
            Activity::Help => return Ok(Some("company_or_known_caller")),
            Activity::Gods | Activity::Demon | Activity::Sphinx => {
                return Ok(Some("suitable_realm_combat"));
            }
            Activity::Dungeon(portal) => portal,
        };
        let Some(potion) = reward(portal) else {
            // The rest are run for what drops in them, a Pirate Cave only while leveling.
            let worth_it = portal != 0x717 || v.character.level < 20;
            return Ok(worth_it.then_some("dungeon_loot"));
        };
        let stat =
            progression::potion_index(c, potion)?.context("run reward isn't a stat potion")?;
        if v.character.base_stats[stat] < c.classes[&v.character.class].caps[stat] {
            return Ok(Some("max_stat"));
        }
        if portal == crate::dungeon::tomb::PORTAL && !v.character.items[4..].contains(&potion) {
            return Ok(Some("life_for_trade"));
        }
        Ok(self
            .mind
            .market
            .needs_resource(v, c, self.mind.future_class, potion)?
            .then_some("potion_for_unfunded_item"))
    }
    fn call_rejection(
        &self,
        v: &PlayerView,
        c: &Content,
        activity: Activity,
        caller: i32,
    ) -> Result<Option<&'static str>> {
        if !v.map.allow_teleport
            || !v.lifecycle.alive
            || v.lifecycle.busy
            || v.lifecycle.death_pending
            || v.lifecycle.departing
            || v.lifecycle.quarantined
            || !matches!(v.lifecycle.output, OutputState::Live)
        {
            return Ok(Some("lifecycle_or_map"));
        }
        // Asked before what passes: live, Dec 29 2026, a bot said "omw" while its teleport cooled down and never was fit to go.
        if let Activity::Dungeon(portal) = activity
            && progression::unfit(v, c, portal).is_some()
        {
            return Ok(Some("activity_readiness"));
        }
        if v.character.items[0] < 0 || v.character.hp * 4 < v.character.stats[0] * 3 {
            return Ok(Some("health_or_weapon"));
        }
        if v.time_ms < self.next_teleport
            || v.tick < self.recover_until
            || matches!(self.goal, Goal::Recover | Goal::Dodge | Goal::Remedy(_))
        {
            return Ok(Some("cooldown_or_recovering"));
        }
        if self.committed(v) || self.mind.market.incoming.is_some() {
            return Ok(Some("ordinary_commitment"));
        }
        let gathers = matches!(activity, Activity::Dungeon(_));
        if !(v.map.template.as_deref() == Some("realm")
            || !gathers && v.map.template.as_deref() == Some("nexus"))
            || matches!(self.goal, Goal::Portal(id) if v.objects.iter().any(|p| p.id == id && p.usable))
        {
            return Ok(Some("ordinary_dungeon_or_world"));
        }
        if !self.plan.idle() {
            return Ok(Some("current_errand"));
        }
        if self
            .mind
            .market
            .resources(v, c, self.mind.future_class)?
            .is_some_and(|p| {
                matches!(
                    p.state,
                    pursuits::market::acquisition::AcquisitionState::Funded { .. }
                )
            })
        {
            return Ok(Some("funded_item_purchase"));
        }
        let interested = match activity {
            Activity::Help => {
                (self.profile.companions >= 6. || self.mind.social.known(caller))
                    && progression::ready(v, c, 0x717)
            }
            // Fame trains draw ambitious players below level 20 too, once their gear can take the Godlands.
            Activity::Gods | Activity::Demon => {
                v.map.template.as_deref() == Some("realm")
                    && progression::ready(v, c, 0x718)
                    && (v.character.level == 20 || self.ambitious())
            }
            Activity::Sphinx => v.map.template.as_deref() == Some("realm") && events::ready(v, c),
            Activity::Dungeon(portal) => progression::dungeon_ready(v, c, portal),
        };
        if !interested {
            return Ok(Some("activity_readiness"));
        }
        if self.call_motive(v, c, activity)?.is_none() {
            return Ok(Some("no_potion_need"));
        }
        if let Activity::Dungeon(portal) = activity
            && !progression::has_room(v, c, portal, self.mind.future_class, &self.mind.market)?
        {
            return Ok(Some("no_reward_space"));
        }
        let weapon = c.get(v.character.items[0] as u16)?;
        let projectile = weapon
            .projectiles
            .get(&0)
            .context("weapon projectile missing")?;
        let range = projectile.speed * projectile.lifetime / 10000.;
        if v.objects.iter().any(|o| {
            if o.hp <= 0 || !c.objects[&o.kind].enemy {
                return false;
            }
            let distance = o.position.distance(v.position);
            let can_fight = progression::can_fight(v, c, o);
            let engaged = matches!(&self.goal, Goal::Fight(target) | Goal::Hunt(target) if *target == o.id)
                && distance < range * 1.3;
            // Seeing the advertised activity is not itself an ongoing fight.
            distance <= 5.
                || (!can_fight && distance < 8.)
                || (can_fight && progression::vulnerable(o) && (distance < range || engaged))
        }) {
            return Ok(Some("nearby_combat_or_danger"));
        }
        for bag in v
            .objects
            .iter()
            .filter(|o| c.objects[&o.kind].class == "Container")
        {
            if progression::pickup(v, c, bag, self.mind.future_class, Some(&self.mind.market))?
                .is_some()
            {
                return Ok(Some("useful_loot"));
            }
        }
        Ok(None)
    }
    /// Ground this player would teleport onto. Whoever is fit for the dungeon is fit for the ground its portal opens
    /// on; below level 20 not when that is known to be too much.
    fn reachable(&self, v: &PlayerView, c: &Content, activity: Activity, p: Pos) -> bool {
        let bands = &self.crowd.bands;
        let fit = progression::ready(v, c, 0x718);
        if bands::in_godlands(v, p) && !fit {
            return false;
        }
        bands.teleportable(v, p)
            || self.ambitious() && self.crowd.near(v, p) >= 3 && (fit || bands.survivable(v, p))
            || matches!(activity, Activity::Dungeon(portal) if progression::dungeon_ready(v, c, portal))
                && (v.character.level >= 20 || bands.survivable(v, p) && !bands::in_godlands(v, p))
    }
    /// What this player says about not coming, if it is something others would say. Only dungeons are talked about.
    fn call_excuse(
        &self,
        v: &PlayerView,
        c: &Content,
        activity: Activity,
        reason: &str,
    ) -> Result<Option<refusals::Answer>> {
        let Activity::Dungeon(portal) = activity else {
            return Ok(None);
        };
        let name = phrases::dungeon_name(portal).context("call for an unnamed dungeon")?;
        let no = |rank, lines: &[&str]| Ok(Some(refusals::Answer::no(rank, lines)));
        let unfit = progression::unfit(v, c, portal);
        match reason {
            "no_potion_need" => match reward(portal) {
                Some(potion) => {
                    let stat = pursuits::market::short_name(potion, c)?;
                    let maxed = [
                        format!("maxed {stat} already"),
                        format!("alrdy maxed {stat}"),
                        format!("dont need {stat}"),
                    ];
                    no(0, &maxed.each_ref().map(String::as_str))
                }
                None => no(0, &[&format!("{name} lol no"), "nah 2 easy"]),
            },
            "no_reward_space" => no(2, &["bag full", "inv full sry", "full inv"]),
            "ordinary_commitment" if self.group.is_some() || self.companion.is_some() => {
                no(3, &["with some1 rn", "busy w some1"])
            }
            "activity_readiness" if unfit.is_some() => no(4, &[unfit.as_deref().expect("checked")]),
            "activity_readiness" if v.character.hp * 4 >= v.character.stats[0] * 3 => {
                no(3, &["no mp", "need mp first"])
            }
            "unsafe_realm_destination" => no(6, &["id die there", "2 scary for me"]),
            _ => Ok(None),
        }
    }
    pub(super) fn receive_call(
        &mut self,
        v: &PlayerView,
        c: &Content,
        actor: i32,
        name: &str,
        recipient: &str,
        text: &str,
    ) -> Result<()> {
        let person = self.mind.market.people.contains(&actor);
        let activity = match phrases::understand(text) {
            Some(Meaning::Call(activity)) => activity,
            _ => match phrases::called_dungeon(text).filter(|_| person) {
                Some(portal) => Activity::Dungeon(portal),
                None => return Ok(()),
            },
        };
        if actor == v.session.player
            || !person && matches!(activity, Activity::Dungeon(portal) if reward(portal).is_none())
        {
            return Ok(());
        }
        if person {
            self.calls.people.insert(actor);
        }
        if activity == Activity::Gods && recipient.is_empty() {
            self.calls.train = Some((v.session.world, v.elapsed_ms + TRAIN_QUIET_MS));
        }
        if !recipient.is_empty()
            || actor <= 0
            || self.session != (v.session.world, v.session.player, v.session.character)
        {
            self.calls.record(
                v,
                actor,
                activity,
                "declined",
                "not_public_or_current_session",
                None,
            );
            return Ok(());
        }
        self.weigh_call(v, c, actor, name, activity, person)
    }
    /// What this player says to a person who asked it, not everyone, along to a dungeon. A yes starts the outing.
    pub(super) fn asked_along(
        &mut self,
        v: &PlayerView,
        c: &Content,
        (account, name): (i32, &str),
        portal: u16,
        society: &mut adventures::Society,
    ) -> Result<String> {
        let activity = Activity::Dungeon(portal);
        let marker = v.player_markers.iter().find(|m| m.account == account);
        // Whoever has just gone in was heard a moment too late, but the door is still there.
        let door = v.dungeon_entries.iter().find(|e| {
            e.account == account && e.portal_kind == portal && e.expires_ms > v.elapsed_ms
        });
        let door = door.and_then(|e| v.objects.iter().find(|p| p.id == e.portal && p.usable));
        let at = marker.map(|m| m.position).or(door.map(|p| p.position));
        let room = progression::has_room(v, c, portal, self.mind.future_class, &self.mind.market)?;
        let together = self.guest() == Some(account);
        let afar = |at: Pos| at.distance(v.position) > 12. && !self.dares(v, c, Some(portal), at);
        // A partner comes along whether or not there is anything in it for them.
        let bound = self.bound(v, account, society);
        let unfit = progression::unfit(v, c, portal);
        let template = v.map.template.as_deref();
        let reason = if bound.is_some() {
            Some("occupied")
        } else if unfit.is_some() {
            Some("unfit")
        } else if !together && self.call_motive(v, c, activity)?.is_none() {
            Some("no_potion_need")
        } else if !together && !room {
            Some("no_reward_space")
        } else if at.is_some_and(afar) {
            Some("unsafe_realm_destination")
        } else if at.is_none() || !matches!(template, Some("realm" | "nexus")) {
            Some("elsewhere")
        } else {
            None
        };
        let excuse = match reason {
            Some(reason) => self.call_excuse(v, c, activity, reason)?,
            None => None,
        };
        let lines = if let Some(why) = bound {
            vec![why.to_owned()]
        } else if let Some(why) = unfit {
            // Said now, so not once more when they stand at it.
            self.escort.refuse(v, portal);
            let wait = if together { ", ill wait here" } else { "" };
            vec![format!("cant {why}{wait}"), format!("nah {why}{wait}")]
        } else if let Some(refusals::Answer::No { lines, .. }) = excuse {
            lines
        } else {
            let lines: &[&str] = match (template, at) {
                (Some("nexus"), None) => &["im in nexus", "in nexus rn"],
                (Some("vault"), _) => &["im in my vault", "in vault rn"],
                (Some("realm"), None) => &["not in ur realm", "diff realm sry"],
                (Some("realm" | "nexus"), Some(at)) => {
                    let purpose = adventures::Purpose::Run { portal, item: None };
                    let member = |account, name: &str| adventures::Member {
                        account,
                        name: name.into(),
                    };
                    let me = member(v.session.account, &self.mind.market.name);
                    society.come_along(me, member(account, name), purpose, v.elapsed_ms);
                    // The outing replaces an earlier "follow me".
                    (self.agreement, self.companion) = (None, None);
                    if v.character.hp * 4 < v.character.stats[0] * 3 {
                        &["k need hp first", "yea 1 sec need hp", "k lemme heal 1st"]
                    } else if !progression::dungeon_ready(v, c, portal) {
                        &["k need mp first", "yea 1 sec no mp"]
                    } else if at.distance(v.position) > 12. {
                        &["omw", "k omw", "yea omw"]
                    } else {
                        &["k", "sure", "k lets go", "yea lets go"]
                    }
                }
                _ => &["in a dungeon rn", "after this dungeon"],
            };
            lines.iter().map(|line| (*line).to_owned()).collect()
        };
        let answer = lines.into_iter().choose(&mut self.rng);
        let answer = answer.context("no answer to a person who asked")?;
        tracing::info!(
            target: crate::lag_log::OUTCOME,
            account = v.session.account,
            person = account,
            portal,
            reason,
            length = answer.len(),
            "bot asked along to a dungeon"
        );
        Ok(answer)
    }
    /// What keeps this player from going anywhere with this person. Other bots are left for them.
    fn bound(
        &self,
        v: &PlayerView,
        account: i32,
        society: &adventures::Society,
    ) -> Option<&'static str> {
        let person = |a: i32| a != account && !society.inhabitant(a);
        if self.profile.seated {
            Some("nah im trading here")
        } else if self.mind.market.engaged() || self.mind.social.gift_active() {
            Some("cant im trading")
        } else if self.guest().is_some_and(person)
            || (self.offered.as_ref())
                .is_some_and(|o| o.until > v.elapsed_ms && person(o.to.account))
            || (self.agreement.as_ref()).is_some_and(|a| {
                v.time_ms < self.invitation_until
                    && !v
                        .objects
                        .iter()
                        .any(|p| p.name == a.partner && p.account == Some(account))
            })
        {
            Some("cant im with some1 rn")
        } else {
            None
        }
    }
    /// Decides on a call.
    fn weigh_call(
        &mut self,
        v: &PlayerView,
        c: &Content,
        actor: i32,
        name: &str,
        activity: Activity,
        person: bool,
    ) -> Result<()> {
        // The whole Realm reads the chat, and anyone can teleport to a name in it.
        let Some(peer) = v.player_markers.iter().find(|p| {
            p.id == actor && p.name == name && p.account > 0 && p.account != v.session.account
        }) else {
            self.calls
                .record(v, actor, activity, "declined", "unbound_speaker", None);
            return Ok(());
        };
        let caller = peer.account;
        self.calls.observe(v);
        if self
            .calls
            .seen
            .iter()
            .any(|s| s.world == v.session.world && s.account == caller && s.activity == activity)
        {
            return Ok(());
        }
        if self.calls.seen.len() >= 32 {
            self.calls
                .record(v, actor, activity, "declined", "dedup_capacity", None);
            return Ok(());
        }
        let until = |ms| (v.elapsed_ms.checked_add(ms)).context("public call deadline overflow");
        self.calls.seen.push_back(Seen {
            world: v.session.world,
            account: caller,
            activity,
            until: until(60_000)?,
        });
        let near = peer.position.distance(v.position) <= 7.;
        let gathers = matches!(activity, Activity::Dungeon(_));
        let mut rejection = if self.calls.opportunity.is_some() {
            Some("another_call_pending")
        } else if near && !gathers {
            Some("already_near_caller")
        } else {
            match self.call_rejection(v, c, activity, caller)? {
                None if !near && !self.reachable(v, c, activity, peer.position) => {
                    Some("unsafe_realm_destination")
                }
                rejection => rejection,
            }
        };
        let passing = gathers && rejection.is_some_and(|reason| PASSING.contains(&reason));
        let bond = self.mind.social.bond(caller);
        let keen = self.rng.gen_bool(0.5 + 0.15 * bond as f64);
        if (rejection.is_none() || passing) && !keen && !gathers {
            rejection = Some("chance");
        }
        let motive = if matches!(activity, Activity::Dungeon(_)) || rejection.is_none() {
            self.call_motive(v, c, activity)?
        } else {
            None
        };
        if let Some(reason) = rejection.filter(|reason| *reason == "chance" || !passing) {
            self.calls
                .record(v, actor, activity, "declined", reason, motive);
            if person && let Some(excuse) = self.call_excuse(v, c, activity, reason)? {
                self.tell_others(caller, activity, excuse);
            }
            return Ok(());
        }
        let reason = rejection.unwrap_or(if bond > 0 {
            "ready_for_someone_known"
        } else {
            "ready_interested"
        });
        // Half of those it suits go at once; the others when that turns out too few, like whoever is hurt or busy.
        let reserve = if gathers && !keen {
            Some(v.elapsed_ms + self.rng.gen_range(1500..3000))
        } else {
            passing.then_some(v.elapsed_ms)
        };
        self.calls.opportunity = Some(Opportunity {
            world: v.session.world,
            actor,
            account: caller,
            name: name.into(),
            activity,
            until: until(30_000)?,
            reserve,
        });
        if reserve.is_none() {
            self.tell_others(caller, activity, refusals::Answer::Coming);
        }
        let status = if reserve.is_some() {
            "reserve"
        } else {
            "accepted"
        };
        self.calls
            .record(v, actor, activity, status, reason, motive);
        Ok(())
    }
    fn tell_others(&mut self, caller: i32, activity: Activity, answer: refusals::Answer) {
        if let Activity::Dungeon(portal) = activity
            && let Some(name) = phrases::dungeon_name(portal)
        {
            self.calls.answers.push((caller, name, answer));
        }
    }
    /// Shares this player's answers to people's calls, and says something when that fell to it.
    pub(super) fn own_up(
        &mut self,
        v: &PlayerView,
        c: &Content,
        society: &mut adventures::Society,
    ) -> Result<()> {
        let (me, now) = (v.session.account, v.elapsed_ms);
        (self.mind.social).keep_pleas(society.pleas.entry(me).or_default());
        let heard = &mut society.refusals;
        for (person, words, answer) in std::mem::take(&mut self.calls.answers) {
            heard.weigh(person, words, (me, answer), now);
        }
        if let Some(mut o) = self.calls.opportunity.take() {
            if let Activity::Dungeon(portal) = o.activity
                && let Some(words) = phrases::dungeon_name(portal)
                && o.reserve
                    .is_none_or(|at| now >= at && heard.coming(o.account, words) < COMPANY)
            {
                // Only who can set off right now counts as coming, or the hurt would keep the ready at home.
                let obstacle = self.obstacle(v, c, &o)?;
                if o.reserve.is_some() && obstacle.is_none() {
                    o.reserve = None;
                    heard.weigh(o.account, words, (me, refusals::Answer::Coming), now);
                    self.calls
                        .record(v, o.actor, o.activity, "stepped_in", "too_few_coming", None);
                } else if let Some(reason) = obstacle
                    && o.reserve.is_none()
                    && heard.stay(o.account, words, me)
                {
                    o.reserve = Some(now);
                    self.calls
                        .record(v, o.actor, o.activity, "held_up", reason, None);
                }
            }
            self.calls.opportunity = Some(o);
        }
        if let Some((person, words)) = self.calls.set_off.take()
            && heard.set_off(person, words)
        {
            self.remark(v, &["omw", "coming", "k omw"]);
        }
        if self.remark.is_none()
            && let Some(line) = heard.speak(me, now, &mut self.rng)
        {
            self.remark(v, &[&line]);
        }
        Ok(())
    }
    /// Why this player could not set off for the call right now.
    fn obstacle(
        &self,
        v: &PlayerView,
        c: &Content,
        o: &Opportunity,
    ) -> Result<Option<&'static str>> {
        const LOST: Option<&str> = Some("identity_safety_or_distance_changed");
        let Some(caller) = o.caller(v) else {
            return Ok(LOST);
        };
        let beside = caller.position.distance(v.position) <= 7.;
        if beside && !matches!(o.activity, Activity::Dungeon(_)) {
            return Ok(LOST);
        }
        // Being hurt passes, so it is asked before the ground: only the fit are fit for ground they never saw.
        Ok(match self.call_rejection(v, c, o.activity, o.account)? {
            None if !beside && !self.reachable(v, c, o.activity, caller.position) => LOST,
            rejection => rejection,
        })
    }
    pub(super) fn just_set_off(&self) -> bool {
        self.calls.set_off.is_some()
    }
    pub(super) fn call_target(&mut self, v: &PlayerView, c: &Content) -> Result<Option<i32>> {
        self.calls.observe(v);
        let Some(o) = self.calls.opportunity.take_if(|o| o.reserve.is_none()) else {
            return Ok(None);
        };
        let gathers = matches!(o.activity, Activity::Dungeon(_));
        let person = self.mind.market.people.contains(&o.actor);
        let rejection = self.obstacle(v, c, &o)?;
        let motive = if matches!(o.activity, Activity::Dungeon(_)) || rejection.is_none() {
            self.call_motive(v, c, o.activity)?
        } else {
            None
        };
        if let Some(reason) = rejection {
            if PASSING.contains(&reason) && gathers {
                self.calls.opportunity = Some(o);
                return Ok(None);
            }
            self.calls
                .record(v, o.actor, o.activity, "declined", reason, motive);
            if person && let Some(excuse) = self.call_excuse(v, c, o.activity, reason)? {
                self.tell_others(o.account, o.activity, excuse);
            }
            return Ok(None);
        }
        self.calls.record(
            v,
            o.actor,
            o.activity,
            "dispatched",
            "ordinary_teleport_requested_not_joined",
            motive,
        );
        if let Activity::Dungeon(portal) = o.activity {
            self.calls.answering = Some((o.world, portal, o.until));
            if person {
                self.calls.set_off = phrases::dungeon_name(portal).map(|name| (o.account, name));
            }
        }
        let beside = (o.caller(v)).is_some_and(|p| p.position.distance(v.position) <= 7.);
        // Beside the caller there is nowhere to teleport; the portal is walked into like any other.
        Ok((!beside).then_some(o.actor))
    }
}

#[cfg(test)]
mod tests;
