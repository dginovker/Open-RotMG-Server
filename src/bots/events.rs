use super::*;
use serde::{Deserialize, Serialize};

fn pickup_world(template: Option<&str>) -> Option<&'static str> {
    // Keep the saved pickup evidence format compatible with earlier residents.
    Some(match template {
        Some("oryx-castle") => "Oryx's Castle",
        Some("oryx-chamber") => "Oryx's Chamber",
        Some("wine-cellar") => "Wine Cellar",
        Some("mad-lab") => "Mad Lab",
        _ => return None,
    })
}
pub(super) fn shared(template: Option<&str>) -> bool {
    pickup_world(template).is_some()
}
pub(super) fn objective(kind: u16) -> bool {
    crate::endgame::GUARDIANS.contains(&kind)
        || matches!(
            kind,
            0xd7c | crate::endgame::ORYX | crate::endgame::ORYX2 | crate::dungeon::lab::BOSS
        )
}
pub(super) fn equipped(v: &PlayerView, c: &Content) -> bool {
    v.character.level >= 20
        && v.character.stats[0] >= 500
        && v.character.stats[3] >= 10
        && v.character.items[0] >= 0
        && c.objects[&(v.character.items[0] as u16)]
            .tier
            .is_some_and(|tier| tier >= 7)
}
pub(super) fn ready(v: &PlayerView, c: &Content) -> bool {
    equipped(v, c)
        && v.character.hp * 4 >= v.character.stats[0] * 3
        && (v.character.mp * 3 >= v.character.stats[1]
            || v.character
                .items
                .iter()
                .skip(4)
                .filter(|k| **k == 0xa22)
                .count()
                >= 2)
}
fn readiness_ability(v: &PlayerView, c: &Content) -> Result<bool> {
    if v.character.class != crate::content::PRIEST
        || v.character.items[1] < 0
        || v.character.hp * 4 >= v.character.stats[0] * 3
        || v.character.conditions & crate::condition::bit(crate::condition::QUIET) != 0
    {
        return Ok(false);
    }
    let tome = c.get(v.character.items[1] as u16)?;
    Ok(tome.activate == "HealNova"
        && v.character.mp >= tome.mana_cost
        && (v.character.conditions & crate::condition::bit(crate::condition::SICK) == 0
            || tome
                .abilities
                .iter()
                .any(|a| matches!(a, crate::content::Ability::Cleanse { .. }))))
}
fn readiness_item(v: &PlayerView, c: &Content) -> Result<Option<Action>> {
    if readiness_ability(v, c)? && v.time_ms >= v.character.ability_ready_ms {
        return Ok(Some(Action::Use {
            slot: 1,
            x: v.position.x,
            y: v.position.y,
        }));
    }
    for (slot, kind) in v
        .character
        .items
        .iter()
        .enumerate()
        .skip(4)
        .filter(|(_, k)| **k >= 0)
    {
        let item = c.get(*kind as u16)?;
        let hp = item.activate == "Heal"
            && v.character.hp * 4 < v.character.stats[0] * 3
            && v.character.conditions & crate::condition::bit(crate::condition::SICK) == 0;
        let mp = item.activate == "Magic"
            && v.character.mp * 3 < v.character.stats[1]
            && v.character.conditions & crate::condition::bit(crate::condition::QUIET) == 0;
        let cleanse = item
            .consumable_effects
            .iter()
            .any(|e| matches!(e, crate::content::ConsumableEffect::Cleanse))
            && (v.character.hp * 4 < v.character.stats[0] * 3
                && v.character.conditions & crate::condition::bit(crate::condition::SICK) != 0
                || v.character.mp * 3 < v.character.stats[1]
                    && v.character.conditions & crate::condition::bit(crate::condition::QUIET)
                        != 0);
        if item.consumable && (item.heal > 0 && (hp || mp) || cleanse) {
            return Ok(Some(Action::Use {
                slot,
                x: v.position.x,
                y: v.position.y,
            }));
        }
    }
    Ok(None)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Pickup {
    character: i32,
    world: String,
    kind: i32,
    revision: i32,
}
#[derive(Clone, Debug, PartialEq)]
struct Outing {
    world: i32,
    character: i32,
    boss: Option<(i32, f32, f32)>,
    objective: Option<(i32, f32, f32, u64)>,
    opening: Option<(i32, u64)>,
    clear: Option<u64>,
    exits: BTreeSet<i32>,
    pending: Option<(usize, i32, i32)>,
    loot: Vec<i32>,
    reported: bool,
    requested: bool,
    status_reported: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Events {
    pub(crate) knows_blue: bool,
    pickups: VecDeque<Pickup>,
    #[serde(skip)]
    outing: Option<Outing>,
    #[serde(skip)]
    advice: bool,
}
impl Events {
    #[cfg(test)]
    pub(super) fn postclear_observed(&self, v: &PlayerView) -> bool {
        self.outing.as_ref().is_some_and(|o| {
            o.world == v.session.world && o.character == v.session.character && o.clear.is_some()
        })
    }

    pub(super) fn bind(&mut self) {
        self.outing = None;
        self.advice = false;
    }
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.pickups.len() <= 16
                && self.pickups.iter().all(|p| p.character > 0
                    && matches!(
                        p.world.as_str(),
                        "Oryx's Castle" | "Oryx's Chamber" | "Wine Cellar" | "Mad Lab"
                    )
                    && (0..=65535).contains(&p.kind)
                    && p.revision > 0),
            "invalid own event pickup evidence"
        );
        Ok(())
    }
    pub(super) fn receive(&mut self, packet: &Packet, v: &PlayerView, name: &str) -> Result<()> {
        if packet.id != wire::TEXT || v.map.template.as_deref() != Some("mad-lab") {
            return Ok(());
        }
        let mut r = Reader::new(&packet.body);
        let speaker = r.utf()?;
        let actor = r.i32()?;
        r.i32()?;
        r.u8()?;
        let recipient = r.utf()?;
        let text = r.utf()?;
        r.utf()?;
        r.done()?;
        if actor != v.session.player
            && (recipient.is_empty() || recipient == name)
            && v.objects
                .iter()
                .any(|p| p.id == actor && p.name == speaker && p.account.is_some() && p.hp > 0)
        {
            if text == BLUE_WATER {
                self.knows_blue = true;
                tracing::info!(
                    account = v.session.account,
                    actor,
                    "autonomous received Lab remedy advice"
                );
            } else if self.knows_blue && text == HEXED {
                self.advice = true;
            }
        }
        Ok(())
    }
    pub(super) fn observe(&mut self, v: &PlayerView) {
        if !shared(v.map.template.as_deref()) || !v.lifecycle.alive {
            self.outing = None;
            return;
        }
        if self
            .outing
            .as_ref()
            .is_none_or(|o| o.world != v.session.world || o.character != v.session.character)
        {
            self.outing = Some(Outing {
                world: v.session.world,
                character: v.session.character,
                boss: None,
                objective: None,
                opening: None,
                clear: None,
                exits: BTreeSet::new(),
                pending: None,
                loot: vec![],
                reported: false,
                requested: false,
                status_reported: false,
            });
            tracing::info!(account=v.session.account,character=v.session.character,world=%v.map.name,"autonomous shared event observed");
        }
        let o = self.outing.as_mut().unwrap();
        if let Some(target) = v
            .objects
            .iter()
            .filter(|p| objective(p.kind) && p.hp > 0)
            .max_by_key(|p| {
                (
                    p.kind == 0xd7c,
                    std::cmp::Reverse((v.position.distance(p.position) * 10.) as i32),
                )
            })
        {
            if o.objective.is_none_or(|(id, _, _, _)| id != target.id) {
                tracing::info!(
                    account = v.session.account,
                    object = target.id,
                    x = target.position.x,
                    y = target.position.y,
                    "autonomous shared objective area observed"
                );
            }
            o.objective = Some((target.id, target.position.x, target.position.y, v.time_ms));
        } else if o.objective.is_some_and(|(_, x, y, seen)| {
            // Dr Terrible never leaves his room, and no quest arrow would lead a player who backed off to him again.
            v.time_ms.saturating_sub(seen) > 15000 && v.map.template.as_deref() != Some("mad-lab")
                || v.position.distance(Pos { x, y }) < 10.
        }) {
            tracing::info!(
                account = v.session.account,
                "autonomous shared objective missing or expired; abandoning remembered area"
            );
            o.objective = None;
        }
        let boss = match v.map.template.as_deref() {
            Some("oryx-chamber") => Some(crate::endgame::ORYX),
            Some("wine-cellar") => Some(crate::endgame::ORYX2),
            Some("mad-lab") => Some(crate::dungeon::lab::BOSS),
            _ => None,
        };
        if let Some(boss) = v.objects.iter().find(|p| Some(p.kind) == boss && p.hp > 0) {
            o.boss = Some((boss.id, boss.position.x, boss.position.y));
        }
        let exits = v
            .objects
            .iter()
            .filter(|p| p.usable && matches!(p.kind, 0x71d | 0x721 | 0x700 | 0x712));
        // A pre-existing exit or a still-live boss cannot witness completion.
        for exit in exits {
            if o.boss.is_some()
                && o.clear.is_none()
                && !v.objects.iter().any(|p| objective(p.kind) && p.hp > 0)
                && !o.exits.contains(&exit.id)
                && o.exits.len() < 16
            {
                o.clear = Some(v.time_ms);
                tracing::info!(account=v.session.account,world=%v.map.name,exit=exit.id,"autonomous shared clear cue observed");
            }
            if o.exits.len() < 16 {
                o.exits.insert(exit.id);
            }
        }
    }

    pub(super) fn remedy<'a>(
        &self,
        v: &'a PlayerView,
    ) -> Option<&'a crate::world::view::VisibleObject> {
        (self.knows_blue
            && v.map.template.as_deref() == Some("mad-lab")
            && v.character.conditions & crate::condition::bit(crate::condition::HEXED) != 0)
            .then(|| {
                v.objects
                    .iter()
                    .filter(|p| p.kind == crate::dungeon::lab::DEHEXXER)
                    .min_by(|a, b| {
                        a.position
                            .distance(v.position)
                            .total_cmp(&b.position.distance(v.position))
                    })
            })
            .flatten()
    }
    pub(super) fn area(&self, v: &PlayerView) -> Option<Pos> {
        self.outing
            .as_ref()
            .filter(|o| {
                o.world == v.session.world
                    && o.character == v.session.character
                    && o.clear.is_none()
            })
            .and_then(|o| o.objective)
            .map(|(_, x, y, _)| Pos { x, y })
    }
    pub(super) fn committed(&mut self, v: &PlayerView) -> Result<()> {
        if let Some(o) = &mut self.outing
            && let Some((slot, kind, revision)) = o.pending.take()
        {
            ensure!(
                o.world == v.session.world
                    && o.character == v.session.character
                    && v.character.inventory_revision > revision
                    && v.character.items[slot] == kind,
                "committed event pickup does not match own guarded action"
            );
            let pickup = Pickup {
                character: v.session.character,
                world: pickup_world(v.map.template.as_deref())
                    .context("event pickup has no observed world template")?
                    .into(),
                kind,
                revision: v.character.inventory_revision,
            };
            tracing::info!(
                account = v.session.account,
                ?pickup,
                "autonomous own event loot committed"
            );
            self.pickups.push_back(pickup);
            if self.pickups.len() > 16 {
                self.pickups.pop_front();
            }
            o.loot.push(kind);
            if o.loot.len() > 8 {
                o.loot.remove(0);
            }
        }
        Ok(())
    }
    pub(super) fn rejected(&mut self) {
        if let Some(o) = &mut self.outing {
            o.pending = None;
        }
    }
    pub(super) fn collecting(&mut self, v: &PlayerView, action: &Action) {
        if let Some(o) = &mut self.outing
            && let Action::Swap { from, to } = action
            && from.object != v.session.player
            && to.object == v.session.player
        {
            o.pending = Some((to.slot, from.kind, v.character.inventory_revision));
        }
    }
    pub(super) fn decide(
        &mut self,
        v: &PlayerView,
        c: &Content,
        grid: &Grid,
        profile: Profile,
        allow_idle: bool,
    ) -> Result<Option<Decision>> {
        if !shared(v.map.template.as_deref()) {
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
        if !equipped(v, c) {
            d.goal = Goal::Recover;
            d.journey = Some(Journey::Nexus);
            tracing::info!(account=v.session.account,world=%v.map.name,"autonomous shared event declined; own equipment not ready");
            return Ok(Some(d));
        }
        if v.objects
            .iter()
            .any(|p| p.usable && matches!(p.kind, 0xd7b | 0x700))
            && !ready(v, c)
        {
            d.goal = Goal::Recover;
            if let Some(item) = readiness_item(v, c)? {
                d.item = Some(item);
                return Ok(Some(d));
            }
            let ability_pending = readiness_ability(v, c)?;
            let opening_active = self
                .outing
                .as_ref()
                .and_then(|o| o.opening)
                .is_some_and(|(_, began)| v.time_ms.saturating_sub(began) < 30000);
            if ability_pending || opening_active {
                return Ok(Some(d));
            }
            d.journey = Some(Journey::Nexus);
            let entrance = v
                .objects
                .iter()
                .find(|p| p.usable && matches!(p.kind, 0xd7b | 0x700))
                .unwrap();
            tracing::info!(account=v.session.account,character=v.session.character,world=%v.map.name,tick=v.tick,time_ms=v.time_ms,
                hp=v.character.hp,max_hp=v.character.stats[0],mp=v.character.mp,max_mp=v.character.stats[1],
                conditions=v.character.conditions,ability_ready_ms=v.character.ability_ready_ms,
                held_health=v.character.items.iter().skip(4).filter(|k|**k==0xa22).count(),
                held_magic=v.character.items.iter().skip(4).filter(|k|**k==0xa23).count(),
                entrance=entrance.id,kind=entrance.kind,usable=entrance.usable,ready=false,pending=v.lifecycle.busy,
                items=%serde_json::to_string(&v.character.items)?,remedy_available=false,
                ability_pending,opening_active,"autonomous next event declined; own readiness spent");
            return Ok(Some(d));
        }
        let remedy = self.remedy(v);
        let o = self
            .outing
            .as_mut()
            .context("shared event observation missing")?;
        let hexed = v.character.conditions & crate::condition::bit(crate::condition::HEXED) != 0;
        if let Some(blue) = remedy
            && let Some(next) = grid.towards(v.position, blue.position)
        {
            d.goal = Goal::Remedy(blue.id);
            d.movement = Some(next);
            return Ok(Some(d));
        }
        if hexed && !o.status_reported {
            d.chat = Some(HEXED);
            o.status_reported = true;
            return Ok(Some(d));
        }
        if self.advice {
            self.advice = false;
            d.chat = Some(BLUE_WATER);
            return Ok(Some(d));
        }
        if !idle_safe(v, c) {
            return Ok(None);
        }
        if v.map.template.as_deref() == Some("oryx-chamber")
            && !v.objects.iter().any(|p| p.kind == 0x700 && p.usable)
            && let Some(locked) = v
                .objects
                .iter()
                .find(|p| p.kind == crate::endgame::LOCKED_CELLAR)
            && let Some(slot) = v
                .character
                .items
                .iter()
                .position(|k| *k == i32::from(crate::endgame::INCANTATION))
        {
            let (portal, began) = *o.opening.get_or_insert_with(|| {
                tracing::info!(
                    account = v.session.account,
                    portal = locked.id,
                    slot,
                    "autonomous held Cellar opening considered"
                );
                (locked.id, v.time_ms)
            });
            if portal != locked.id
                || v.time_ms.saturating_sub(began) >= 30000
                || v.character.hp * 4 < v.character.stats[0] * 3
            {
                d.journey = Some(Journey::Nexus);
                tracing::info!(
                    account = v.session.account,
                    portal,
                    elapsed = v.time_ms.saturating_sub(began),
                    "autonomous Cellar opening abandoned; opportunity or readiness expired"
                );
            } else if v.position.distance(locked.position) > 3. {
                d.goal = Goal::Portal(locked.id);
                d.movement = grid.next(v.position, locked.position);
                if d.movement.is_none() {
                    d.journey = Some(Journey::Nexus);
                    tracing::info!(
                        account = v.session.account,
                        portal,
                        "autonomous observed Cellar opening has no known route; leaving"
                    );
                }
            } else if ready(v, c) {
                d.item = Some(Action::Use {
                    slot,
                    x: v.position.x,
                    y: v.position.y,
                });
            } else {
                d.goal = Goal::Recover;
            }
            return Ok(Some(d));
        }
        if !allow_idle {
            return Ok(None);
        }
        let Some(clear) = o.clear else {
            return Ok(None);
        };
        if o.pending.is_some() {
            return Ok(None);
        }
        let mut loot_waiting = false;
        for bag in v
            .objects
            .iter()
            .filter(|p| c.objects[&p.kind].class == "Container")
        {
            loot_waiting |= progression::pickup(v, c, bag, None, None)?.is_some();
        }
        if loot_waiting {
            return Ok(None);
        }
        let elapsed = v.time_ms.saturating_sub(clear);
        let audience = audience(v);
        if !o.reported
            && audience
            && speaks(profile)
            && elapsed >= 700 + persona::seed(profile.identity) % 1100
            && report(o, v, c).is_some()
        {
            d.chat = report(o, v, c);
            o.reported = true;
            return Ok(Some(d));
        }
        let linger = linger(v, c, profile);
        if elapsed < linger {
            return Ok(Some(d));
        }
        if !v
            .objects
            .iter()
            .any(|p| p.usable && matches!(p.kind, 0x71d | 0x712 | 0x700))
        {
            d.journey = Some(Journey::Nexus);
            #[cfg(test)]
            tracing::info!(normal_view=%serde_json::to_string(v)?,clear_world=o.world,clear_character=o.character,clear_time_ms=clear,boss=?o.boss,pending=o.pending.is_some(),applicable_remedy=readiness_item(v,c)?.is_some(),loot_waiting,live_objective=v.objects.iter().any(|p|objective(p.kind)&&p.hp>0),"autonomous postclear own-view branch witness");
            return Ok(Some(d));
        }
        Ok(None)
    }
}

/// Other bots in the Lab act on these two, so they are matched whole.
pub(super) const HEXED: &str = "help im hexed";
pub(super) const BLUE_WATER: &str = "go in blue water";

pub(super) fn loot_report(text: &str) -> bool {
    matches!(text, "got wis" | "got a drop" | "no loot :(")
}
fn audience(v: &PlayerView) -> bool {
    v.objects.iter().any(|p| {
        p.account.is_some_and(|a| a != v.session.account)
            && p.hp > 0
            && v.position.distance(p.position) < 12.
    })
}
fn idle_safe(v: &PlayerView, c: &Content) -> bool {
    v.lifecycle.alive
        && !v.lifecycle.death_pending
        && !v.lifecycle.busy
        && !v.lifecycle.departing
        && !v.lifecycle.quarantined
        && matches!(v.lifecycle.output, OutputState::Live)
        && v.projectiles.is_empty()
        && v.tiles
            .iter()
            .find(|t| (t.x, t.y) == tile(v.position))
            .is_some_and(|t| !c.hazards.contains_key(&t.ground))
        && v.character.hp * 4 >= v.character.stats[0] * 3
        && !v.objects.iter().any(|p| {
            p.hp > 0
                && (objective(p.kind)
                    || c.objects[&p.kind].enemy && v.position.distance(p.position) < 12.)
        })
}
fn speaks(profile: Profile) -> bool {
    persona::seed(profile.identity) % 10 < profile.companions.clamp(0., 8.) as u64
}
fn linger(v: &PlayerView, c: &Content, profile: Profile) -> u64 {
    if !ready(v, c) {
        return 900;
    }
    let seed = persona::seed(profile.identity);
    let inspecting = seed.is_multiple_of(2)
        && v.character
            .items
            .iter()
            .skip(4)
            .any(|k| *k >= 0 && c.objects[&(*k as u16)].tier.is_some());
    // Whoever has something to say about it stays until that is typed.
    let words = if speaks(profile) { 8000 } else { 0 };
    1200 + (seed >> 8) % 3200 + words + if inspecting { 1800 } else { 0 }
}
fn report(o: &Outing, v: &PlayerView, c: &Content) -> Option<&'static str> {
    if o.loot.contains(&0xa35) {
        Some("got wis")
    } else if !o.loot.is_empty() {
        Some("got a drop")
    } else if o
        .boss
        .is_some_and(|(_, x, y)| v.position.distance(Pos { x, y }) < 6.)
        && !v.objects.iter().any(|p| {
            c.objects[&p.kind].class == "Container"
                && o.boss
                    .is_some_and(|(_, x, y)| p.position.distance(Pos { x, y }) < 3.)
        })
    {
        Some("no loot :(")
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub(super) struct Speech {
    session: (i32, i32, i32),
    clear: u64,
    goal: Option<(u64, i32)>,
    pub(super) text: String,
}
impl Events {
    pub(super) fn speech(
        &mut self,
        v: &PlayerView,
        c: &Content,
        profile: Profile,
        goal: Option<(u64, i32)>,
        chat: Option<&str>,
    ) -> Result<Option<Speech>> {
        let Some(o) = &mut self.outing else {
            return Ok(None);
        };
        let Some(clear) = o.clear else {
            return Ok(None);
        };
        let (goal, text) = if let Some(text) = chat.filter(|text| Some(*text) == report(o, v, c)) {
            (None, text.to_owned())
        } else if chat.is_none()
            && !o.requested
            && speaks(profile)
            && persona::seed(profile.identity).is_multiple_of(4)
            && v.time_ms.saturating_sub(clear) >= 1000
            && let Some((id, target)) = goal
        {
            o.requested = true;
            (
                Some((id, target)),
                format!("need {}", pursuits::market::short_name(target, c)?),
            )
        } else {
            return Ok(None);
        };
        crate::world::chat::validate(&text)?;
        Ok(Some(Speech {
            session: (v.session.world, v.session.player, v.session.character),
            clear,
            goal,
            text,
        }))
    }
}
impl Speech {
    pub(super) fn valid(
        &self,
        events: &Events,
        v: &PlayerView,
        c: &Content,
        profile: Profile,
        goal: Option<(u64, i32)>,
    ) -> Result<bool> {
        let Some(o) = &events.outing else {
            return Ok(false);
        };
        if self.session != (v.session.world, v.session.player, v.session.character)
            || o.world != v.session.world
            || o.character != v.session.character
            || o.clear != Some(self.clear)
            || !idle_safe(v, c)
            || !audience(v)
            || o.pending.is_some()
            || v.time_ms.saturating_sub(self.clear) >= linger(v, c, profile)
        {
            return Ok(false);
        }
        for bag in v
            .objects
            .iter()
            .filter(|p| c.objects[&p.kind].class == "Container")
        {
            if progression::pickup(v, c, bag, None, None)?.is_some() {
                return Ok(false);
            }
        }
        Ok(if let Some((_, target)) = self.goal {
            goal == self.goal
                && !v.character.items.contains(&target)
                && !(v.map.template.as_deref() == Some("vault")
                    && v.objects
                        .iter()
                        .any(|p| p.kind == 0x504 && p.contents.contains(&target)))
        } else {
            report(o, v, c) == Some(self.text.as_str())
        })
    }
}

#[cfg(test)]
mod tests;
