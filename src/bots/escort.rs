//! A person who said yes is waited for, followed through portals and let go only with a word.
use super::*;

/// How long a trade, the Vault or dawdling may hold up an outing.
pub(super) const PATIENCE_MS: u64 = 120_000;
const LOADING_MS: u64 = 20_000;
const OUTING_MS: u64 = 1_200_000;
const BESIDE: f32 = 5.;
const HANDOUT_MS: u64 = 30_000;
/// How long someone who asked waits while this player only dodges or drinks; the model takes up to 3 seconds of it anyway.
const DODGING: std::time::Duration = std::time::Duration::from_secs(4);
pub(super) const HEALTH: i32 = 0xa22;

#[derive(Clone, Default)]
pub(super) struct Escort {
    guest: Option<i32>,
    started: u64,
    /// Time spent in the same world, counted until then.
    together: u64,
    counted: u64,
    stalled: Option<(u64, Option<Pos>)>,
    limit: Option<u8>,
    told: bool,
    pub died: bool,
    /// The dungeon portal they went through or stand at.
    door: Option<i32>,
    next_handout: u64,
}
impl Escort {
    pub(super) fn refuse(&mut self, v: &PlayerView, portal: u16) {
        let door = v.objects.iter().find(|p| p.usable && p.kind == portal);
        self.door = door.map(|p| p.id).or(self.door);
    }
}
/// What to tell the person, and why the outing is over if it is.
pub(super) struct Word {
    pub lines: &'static [&'static str],
    pub over: Option<&'static str>,
}

/// The most dangerous ground a person of this level lives through.
fn band(level: i32) -> u8 {
    match level {
        20.. => 4,
        15.. => 3,
        10.. => 2,
        5.. => 1,
        _ => 0,
    }
}

impl Brain {
    pub(super) fn escort(&mut self, v: &PlayerView) -> Option<Word> {
        let now = v.elapsed_ms;
        if self.guest_seen(v).is_some() {
            self.escort.together += now.saturating_sub(self.escort.counted);
        }
        self.escort.counted = now;
        let guest = self.guest();
        if guest != self.escort.guest {
            if self.escort.guest.is_some() {
                let finished = self.group.as_ref().is_some_and(|g| g.finished);
                self.end_outing(v, if finished { "goal_met" } else { "left" });
                self.calls.guest = None;
                self.portal = None;
            }
            self.escort = Escort {
                guest,
                started: now,
                counted: now,
                ..Escort::default()
            };
        }
        self.crowd.bands.guest = self.escort.limit;
        let guest = guest?;
        let seen = self.guest_seen(v).map(|m| m.position);
        let escort = &mut self.escort;
        if let Some(p) = v.objects.iter().find(|o| o.account == Some(guest)) {
            if let Some(level) = p.level {
                escort.limit = Some(band(level));
                self.crowd.bands.guest = escort.limit;
            }
            escort.died |= p.hp <= 0;
        }
        let nexus = v.map.template.as_deref() == Some("nexus");
        // A trade window is private. A partner standing still or gone from sight
        // gets the same grace whether trading, banking or just typing.
        if nexus || seen.is_none() {
            let (since, last) = escort.stalled.get_or_insert((now, seen));
            if seen.is_some_and(|p| last.is_none_or(|q| p.distance(q) > 1.)) {
                *since = now;
            }
            *last = match (*last, seen) {
                (Some(q), Some(p)) if p.distance(q) <= 1. => Some(q),
                _ => seen,
            };
        } else {
            escort.stalled = None;
        }
        if self
            .group
            .as_ref()
            .is_none_or(|g| g.host != v.session.account)
        {
            return None;
        }
        let over = |reason, lines| {
            Some(Word {
                lines,
                over: Some(reason),
            })
        };
        if escort.died {
            return over("person_died", &["rip", "noo rip", "aw rip"]);
        }
        if now - escort.started > OUTING_MS && !Self::in_dungeon(v) {
            return over("outing_over", &["gtg gg", "gg gtg", "k gtg was fun"]);
        }
        let (since, _) = escort.stalled?;
        if now - since >= PATIENCE_MS {
            return over(
                "person_elsewhere",
                &["k im goin cya", "nvm gtg cya", "ima go cya"],
            );
        }
        if !escort.told && now - since >= if nexus { 3000 } else { LOADING_MS } {
            escort.told = true;
            return Some(Word {
                lines: if nexus {
                    &["k ill wait", "np ill wait", "ill wait here"]
                } else {
                    &["where r u", "u coming?"]
                },
                over: None,
            });
        }
        None
    }

    /// Forgets the person this player was out with.
    pub(super) fn end_outing(&mut self, v: &PlayerView, reason: &'static str) {
        let escort = std::mem::take(&mut self.escort);
        if let Some(guest) = escort.guest {
            tracing::info!(target: crate::lag_log::OUTCOME, account=v.session.account, guest, reason,
                seconds=(v.elapsed_ms - escort.started) / 1000, together_seconds=escort.together / 1000,
                "outing with a person ended");
        }
    }
    pub(super) fn in_danger(&self) -> bool {
        self.activity == Activity::Survive
    }
    /// Typing holds a player still and its potions back. Someone minding company has more to say in a fight, so there it
    /// dodges and heals first; whoever survives never types.
    pub(super) fn hands_full(&self) -> bool {
        let company = self.guest().is_some() || self.holding_door() || self.agreement.is_some();
        self.in_danger() || self.pressed && company
    }
    /// Nobody can steer while the chat box is open, so a dodge or a potion comes before a reply. Where shots never stop
    /// that ate the whole answer, so it is typed anyway once `DODGING` is over, unless this player is hurt.
    pub(super) fn holds(&self, request: &dialogue::Request) -> bool {
        let hurt = self.last_tick.is_some_and(|tick| tick < self.recover_until);
        self.in_danger() || self.pressed && (hurt || request.created.elapsed() < DODGING)
    }
    /// Who drops out of the outing on a "bye": the person, for all bots with them, or else just this bot.
    pub(super) fn parting(&self, v: &PlayerView, speaker: i32) -> i32 {
        let guest = self.guest().filter(|guest| {
            (v.objects.iter()).any(|p| p.id == speaker && p.account == Some(*guest))
        });
        guest.unwrap_or(v.session.account)
    }
    /// A disappearance alone can't identify an entrance, especially between adjacent Realm portals.
    fn guest_door(&self, v: &PlayerView) -> Option<(i32, Pos)> {
        let guest = self.guest()?;
        let entry = v.dungeon_entries.iter().rev().find(|e| {
            e.account == guest
                && e.source_world == v.session.world
                // Whoever says yes may be through the door before the answer is worded.
                && e.observed_ms + dialogue::PATIENCE.as_millis() as u64 >= self.escort.started
                && e.expires_ms > v.elapsed_ms
        });
        // Whoever heals first still knows which door they were asked through.
        let agreed = self.group.as_ref()?.purpose.portal();
        let door = v.objects.iter().find(|p| {
            p.usable
                && match entry {
                    Some(e) => p.id == e.portal && p.kind == e.portal_kind,
                    None => self.escort.door == Some(p.id) && agreed == Some(p.kind),
                }
        })?;
        Some((door.id, door.position))
    }
    pub(super) fn accompany(
        &self,
        v: &PlayerView,
        s: &Scene,
        decision: &Decision,
    ) -> Option<Decision> {
        self.guest()?;
        if self.mind.market.engaged() || self.agreement.is_some() {
            return None;
        }
        let mut d = Decision {
            goal: Goal::Gather(v.session.player),
            movement: None,
            aim: None,
            item: decision.item.clone(),
            journey: None,
            chat: None,
        };
        match v.map.template.as_deref() {
            Some("vault") => d.journey = Some(Journey::Nexus),
            Some("nexus") => match self.guest_seen(v) {
                Some(guest) => {
                    let distance = guest.position.distance(v.position);
                    let on_way = v.objects.iter().any(|p| {
                        p.kind == 0x712
                            && p.usable
                            && p.position.distance(guest.position) < p.position.distance(v.position)
                    });
                    if (on_way || guest.position.y + 3. < v.position.y) && distance > BESIDE {
                        d.goal = Goal::Follow(guest.id);
                        d.movement = s.grid.towards(v.position, guest.position);
                    } else if distance
                        <= if matches!(self.goal, Goal::Gather(_)) {
                            BESIDE
                        } else {
                            6.
                        }
                        || v.objects.iter().any(|p| {
                            p.kind == 0x712 && p.usable && p.position.distance(v.position) <= 2.
                        })
                    {
                        if v.objects.iter().any(|p| p.kind == 0x712 && p.usable) {
                            return None;
                        }
                        // The Realm entrances are north of the courtyard, often just off the minimap.
                        let north = Pos {
                            x: v.position.x,
                            y: v.position.y - 4.,
                        };
                        d.movement = s.grid.towards(v.position, north);
                    }
                }
                None => {
                    if let Some((portal, at)) = self.guest_door(v).filter(|_| s.health >= 0.75) {
                        d.goal = Goal::Portal(portal);
                        if v.position.distance(at) <= 2. {
                            d.journey = Some(Journey::Portal(portal));
                        } else {
                            d.movement = s.grid.towards(v.position, at);
                        }
                    }
                }
            },
            _ => return None,
        }
        Some(d)
    }

    /// Where the person matters more than this player's own hunt.
    pub(super) fn keep_near(
        &mut self,
        v: &PlayerView,
        c: &Content,
        s: &Scene,
        choices: &mut Vec<(f32, Goal, Pos)>,
        decision: &mut Decision,
    ) {
        let dungeon = Self::in_dungeon(v);
        if self.guest().is_none() || !dungeon && v.map.template.as_deref() != Some("realm") {
            return;
        }
        choices.retain(|(_, goal, at)| {
            !matches!(goal, Goal::Hunt(_) | Goal::Venture) || self.crowd.bands.survivable(v, *at)
        });
        let Some(guest) = self.guest_seen(v) else {
            // Stay at the arrival point while they load instead of taking a second portal.
            choices.retain(|(_, goal, _)| !matches!(goal, Goal::Portal(_)));
            // Whoever is hurt heals before following anyone anywhere.
            choices.push(match self.guest_door(v).filter(|_| s.health >= 0.75) {
                Some((portal, at))
                    if v.objects.iter().any(|o| {
                        o.id == portal && o.usable && progression::dungeon_ready(v, c, o.kind)
                    }) =>
                {
                    (104., Goal::Portal(portal), at)
                }
                // They are on their way in, or back out of a dungeon this player cannot enter.
                _ => (96., Goal::Gather(v.session.player), v.position),
            });
            return;
        };
        let (id, at) = (guest.id, guest.position);
        let distance = at.distance(v.position);
        let hurt = (v.objects.iter()).any(|o| o.id == id && o.hp > 0 && o.hp * 2 < o.max_hp);
        // Below this a player needs its potions and its distance itself.
        if hurt && s.health >= 0.65 {
            let foe = (s.enemies.iter())
                .filter(|e| e.position.distance(at) < 8. && progression::vulnerable(e))
                .filter(|e| progression::can_fight(v, c, e))
                .min_by(|a, b| a.position.distance(at).total_cmp(&b.position.distance(at)));
            if let Some(foe) = foe {
                choices.push((150., Goal::Fight(foe.id), foe.position));
            }
            if distance <= BESIDE
                && decision.item.is_none()
                && v.elapsed_ms >= self.escort.next_handout
                && v.character.items[4..]
                    .iter()
                    .filter(|k| **k == HEALTH)
                    .count()
                    > 2
            {
                let slot = 4
                    + (v.character.items[4..].iter())
                        .position(|k| *k == HEALTH)
                        .expect("counted potions");
                decision.item = Some(Action::Drop { slot: own(v, slot) });
            }
        }
        let goal = Goal::Follow(id);
        let leash = if self.goal == goal {
            crowds::FOLLOW_REACH
        } else {
            12.
        };
        // In a dungeon whatever is at hand comes before catching up.
        let occupied = dungeon
            && (s.health < 0.75
                || choices.iter().any(|(score, goal, at)| match goal {
                    Goal::Fight(_) => *score > 60. && at.distance(v.position) < s.range,
                    Goal::Loot(_) => at.distance(v.position) < 8.,
                    _ => false,
                }));
        if distance > leash && !occupied && self.dares(v, c, self.heading_for(), at) {
            // The way to a dungeon's boss scores 105 once a player is on it.
            choices.push((if dungeon { 106. } else { 96. }, goal, at));
        }
    }
    // Opening chat on the same turn as the drop suppresses the inventory input.
    pub(super) fn dropped_health(&mut self, v: &PlayerView) {
        self.escort.next_handout = v.elapsed_ms + HANDOUT_MS;
        self.remark(v, &["take hp", "hp here", "take this"]);
    }
    /// A potion put down for someone hurt is theirs.
    pub(super) fn handed_out(
        &self,
        v: &PlayerView,
        bag: &crate::world::view::VisibleObject,
    ) -> bool {
        v.elapsed_ms < self.escort.next_handout && bag.contents.contains(&HEALTH)
    }
    /// Whether this player goes where its company is. A level 20 up to their dungeon is up to the ground they stand on.
    pub(super) fn dares(&self, v: &PlayerView, c: &Content, portal: Option<u16>, at: Pos) -> bool {
        self.crowd.bands.survivable(v, at)
            || v.character.level == 20
                && portal.is_some_and(|p| p != 0x717 && progression::unfit(v, c, p).is_none())
    }
    /// The dungeon the outing is for.
    fn heading_for(&self) -> Option<u16> {
        self.group.as_ref()?.purpose.portal()
    }
    /// What to say to the person who stands at a dungeon this player can't enter, or not yet, once for each door.
    pub(super) fn at_their_door(&mut self, v: &PlayerView, c: &Content) -> Option<String> {
        let at = self.guest_seen(v)?.position;
        if v.map.template.as_deref() != Some("realm") {
            return None;
        }
        let door = v.objects.iter().find(|p| {
            p.usable
                && p.position.distance(at) <= 4.
                && crate::dungeon::DUNGEONS.iter().any(|d| d.0 == p.kind)
        })?;
        if self.escort.door.replace(door.id) == Some(door.id) {
            return None;
        }
        progression::unfit(v, c, door.kind)
            .map(|why| format!("cant {why}, ill wait here"))
            .or_else(|| {
                (v.character.hp * 4 < v.character.stats[0] * 3).then(|| "1 sec need hp".into())
            })
    }
    /// Too far behind to walk back to.
    pub(super) fn guest_afar(&self, v: &PlayerView, c: &Content, s: &Scene) -> Option<i32> {
        let guest = self.guest_seen(v)?;
        (guest.position.distance(v.position) > 24.
            && v.map.allow_teleport
            && v.map.template.as_deref() != Some("nexus")
            && v.time_ms >= self.next_teleport
            && s.health >= 0.75
            && peaceful(&s.enemies, v.position)
            && self.dares(v, c, self.heading_for(), guest.position))
        .then_some(guest.id)
    }
}
