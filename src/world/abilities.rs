use super::*;
use crate::content::{
    Ability, Object,
    game::{AdmissionRole, DeploymentKind, GameData, NativeService},
};

const THROW_MS: u64 = 1500;
const MAX_ACTIVE: usize = 256;

#[derive(Default)]
pub(super) struct State {
    thrown: Vec<Thrown>,
    poisons: Vec<Poison>,
    pub(super) objects: BTreeMap<i32, Deployed>,
    // Lethal area hits refused by terminal backpressure; retried every tick, never dropped.
    owed: Vec<OwedHit>,
}
struct OwedHit {
    owner: Option<i32>,
    target: i32,
    damage: i32,
    piercing: bool,
    effects: Vec<(u8, u64)>,
}
struct Thrown {
    owner: i32,
    position: Pos,
    at: u64,
    effect: Ability,
    deployment: Option<CastDeployment>,
}
struct CastDeployment {
    game: Arc<GameData>,
    item: u16,
    activation: usize,
    kind: DeploymentKind,
    target: u16,
    entity: i32,
    character: i32,
    expires: u64,
}
struct Poison {
    owner: i32,
    start: u64,
    duration: u64,
    tick: u64,
    targets: Vec<(i32, i32, i32)>,
}
pub(super) struct Deployed {
    owner: i32,
    until: u64,
    pulse: u64,
    kind: Deployment,
}
enum Deployment {
    Trap {
        radius: f32,
        damage: i32,
        effect: u8,
        duration: u64,
    },
    Decoy {
        angle: f32,
        speed: f32,
        moving_until: u64,
    },
    Bomb,
}
impl World {
    pub(super) fn pending_deployments(&self) -> usize {
        self.ability_state
            .thrown
            .iter()
            .filter(|t| t.deployment.is_some())
            .count()
    }
    // Client getTimer cooldowns continue during skipped physics ticks: https://github.com/moistosaurus/realm-cli/blob/a13c855dc5e09ee301fd0a66fcd303cfb5dff74e/src/com/company/assembleegameclient/objects/Player.as#L899-L917
    pub(super) fn ability_clock_ms(&self) -> Result<u64> {
        Ok(self
            .clock
            .now()
            .checked_duration_since(self.attack_epoch)
            .context("ability clock regressed")?
            .as_millis() as u64)
    }

    fn validate_ability(&self, id: i32, slot: Slot, item: &Object, pos: Pos) -> Result<(u64, u64)> {
        let now = self.ability_clock_ms()?;
        let p = &self.players[&id];
        ensure!(
            p.persistence_failure.is_none(),
            "ability caster is unavailable"
        );
        ensure!(
            p.character.alive
                && !p.death_pending
                && !p.departing
                && p.live_actions_unlocked()
                && !p.paused,
            controller("ability caster is unavailable")
        );
        ensure!(
            slot.object == id && slot.kind == item.kind as i32 && p.character.items[1] == slot.kind,
            controller("ability item does not match equipped item")
        );
        ensure!(
            slot.slot == 1 && item.slot_type == self.content.get(p.character.class)?.slots[1],
            controller("ability must be equipped by a compatible class")
        );
        ensure!(
            p.tx.as_ref()
                .is_none_or(|tx| !tx.lost.borrow().is_some() && !tx.packets.is_closed()),
            controller("ability connection is closed")
        );
        ensure!(
            p.conditions(self.now) & crate::condition::bit(crate::condition::QUIET) == 0,
            controller("cannot cast while Quiet")
        );
        ensure!(
            p.character.mp >= item.mana_cost,
            controller("not enough mana")
        );
        ensure!(now >= p.ability_ready_ms, controller("ability cooldown"));
        let reach = item
            .abilities
            .iter()
            .filter_map(|a| {
                if let Ability::Teleport { distance } = a {
                    Some(*distance)
                } else {
                    None
                }
            })
            .fold(15., f32::max);
        ensure!(
            pos.x.is_finite()
                && pos.y.is_finite()
                && p.pos.distance(pos) <= reach
                && self.map.cell(pos.x, pos.y).is_some(),
            controller("invalid ability target or target too far")
        );
        let ability_ready_ms = now
            .checked_add(item.cooldown_ms)
            .context("ability cooldown overflow")?;
        Ok((now, ability_ready_ms))
    }
    fn spend_ability(&mut self, id: i32, item: &Object, pos: Pos, now: u64, ability_ready_ms: u64) {
        let p = self.players.get_mut(&id).unwrap();
        p.character.mp -= item.mana_cost;
        p.character.lifetime.ability_used = true;
        p.ability_ready_ms = ability_ready_ms;
        tracing::info!(
            player = id,
            item = item.kind,
            mana_cost = item.mana_cost,
            cooldown_ms = item.cooldown_ms,
            ability_clock_ms = now,
            simulation_time_ms = self.now,
            target_x = pos.x,
            target_y = pos.y,
            "ability activated"
        );
    }
    fn ability_allies(&self, id: i32, range: Option<f32>) -> Vec<i32> {
        let origin = self.players[&id].pos;
        self.players
            .iter()
            .filter(|(target, p)| {
                p.character.alive
                    && !p.death_pending
                    && !p.departing
                    && !p.paused
                    && p.persistence_failure.is_none()
                    && match range {
                        Some(r) => origin.distance(p.pos) <= r,
                        None => **target == id,
                    }
            })
            .map(|(id, _)| *id)
            .collect()
    }
    fn ability_enemies(&self, pos: Pos, radius: f32) -> Vec<i32> {
        self.ability_targets(pos, radius, &[])
    }
    fn ability_targets(&self, pos: Pos, radius: f32, zero_hp_kinds: &[u16]) -> Vec<i32> {
        let mut ids: Vec<_> = self
            .near_entities(
                Pos {
                    x: pos.x - radius,
                    y: pos.y - radius,
                },
                Pos {
                    x: pos.x + radius,
                    y: pos.y + radius,
                },
            )
            .filter(|e| {
                (e.hp > 0 || e.hp == 0 && zero_hp_kinds.contains(&e.kind))
                    && self.content.objects[&e.kind].enemy
                    && e.pos.distance(pos) <= radius
            })
            .map(|e| e.id)
            .collect();
        ids.sort_unstable();
        ids
    }
    fn ability_effect(&self, kind: u8, owner: i32, a: Pos, b: Pos, color: u32) {
        let mut out = Writer::new();
        out.u8(kind)
            .i32(owner)
            .f32(a.x)
            .f32(a.y)
            .f32(b.x)
            .f32(b.y)
            .u32(color);
        // Measured from the effect itself: chain segments and landed throws can outlive or lack a player owner.
        // Nova (5) and ring (10) carry their radius in the first point and the centre in the second.
        let at = if matches!(kind, 5 | 10) { b } else { a };
        for p in self.players.values().filter(|p| p.sees_effect(owner, at)) {
            send(p, wire::SHOW_EFFECT, out.0.clone());
        }
    }
    pub(super) fn activate_ability(
        &mut self,
        id: i32,
        slot: Slot,
        item: &Object,
        pos: Pos,
    ) -> Result<()> {
        let player = self.players.get(&id).context("ability owner absent")?;
        ensure!(
            slot.object == id
                && slot.slot == 1
                && player.character.items.get(1) == Some(&slot.kind)
                && slot.kind == i32::from(item.kind),
            "ability source is not current equipped inventory"
        );
        let game = self
            .content
            .game
            .as_ref()
            .context("ability GameData absent")?
            .clone();
        let item = game
            .properties
            .get(&u16::try_from(slot.kind)?)
            .context("equipped ability lacks selected canonical properties")?;
        game.admission(
            item.kind,
            AdmissionRole::Native(NativeService::Inventory),
            "equipped native ability",
        )?;
        let (cast_ms, ready_ms) = self.validate_ability(id, slot, item, pos)?;
        ensure!(
            item.abilities.len() == item.activations,
            "ability activation count mismatch"
        );
        ensure!(
            self.ability_state.thrown.len()
                + self.ability_state.poisons.len()
                + self.ability_state.objects.len()
                + item.abilities.len()
                <= MAX_ACTIVE,
            controller("active ability budget exhausted")
        );
        let origin = self.players[&id].pos;
        let mut deployments = BTreeMap::new();
        for (activation, effect) in item.abilities.iter().enumerate() {
            if let Some(kind) = DeploymentKind::of_ability(effect) {
                let target = game
                    .deployment_binding(kind, "equipped native activation")?
                    .kind;
                game.deployment_admission(
                    target,
                    item,
                    activation,
                    kind,
                    "equipped native activation",
                )?;
                let duration = match effect {
                    Ability::Trap { .. } => THROW_MS + 10_000,
                    Ability::Decoy { duration, .. } => *duration,
                    Ability::SpiritBomb => 3000,
                    _ => unreachable!(),
                };
                let expires = self
                    .now
                    .checked_add(duration)
                    .context("deployment deadline overflow")?;
                if let Ability::Decoy { angle, .. } = effect {
                    let speed = self.players[&id].speed(&self.content, self.now)? * 1000.;
                    ensure!(
                        angle.is_finite() && speed.is_finite() && speed >= 0.,
                        "invalid selected decoy trajectory"
                    );
                }
                let destination = if kind == DeploymentKind::Trap {
                    pos
                } else {
                    origin
                };
                self.xml_preflight_position(target, destination)?;
                // Thrown traps land anywhere on the map, trees and walls included: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.UseItem.cs#L463-L483
                ensure!(
                    kind == DeploymentKind::Trap
                        || self.xml_placeable(target, destination, &[], None)?,
                    controller("deployment placement blocked")
                );
                deployments.insert(activation, (kind, target, expires));
            }
            match effect {
                Ability::Shoot => {
                    ensure!(
                        (1..=5).contains(&item.shots)
                            && item.activations == 1
                            && item.projectiles.contains_key(&0),
                        "unsupported ability projectile layout"
                    );
                }
                Ability::Nova => {
                    ensure!(
                        item.projectiles.contains_key(&0),
                        "ability has no projectile zero"
                    );
                }
                Ability::Teleport { distance } => {
                    ensure!(
                        origin.distance(pos) <= *distance && self.walkable(pos),
                        controller("teleport target is blocked or outside ability range")
                    );
                    // Rooms that room sight keeps undiscovered stay closed to blinks until their doors open.
                    ensure!(
                        self.room_sight_allows(origin, pos),
                        controller("teleport target is out of sight")
                    );
                }
                _ => {}
            }
        }
        ensure!(
            self.xml_live_count() + deployments.len() <= xml::ACTOR_LIMIT,
            controller("deployment shared actor capacity exhausted").context(format!(
                "deployment shared actor capacity exhausted: live={} requested={} limit={}",
                self.xml_live_count(),
                deployments.len(),
                xml::ACTOR_LIMIT
            ))
        );
        let ids = self.xml_reserve_ids(deployments.len())?;
        let mut reserved = BTreeMap::new();
        for ((activation, (kind, target, expires)), entity) in deployments.into_iter().zip(ids) {
            reserved.insert(
                activation,
                CastDeployment {
                    game: game.clone(),
                    item: item.kind,
                    activation,
                    kind,
                    target,
                    entity,
                    character: self.players[&id].character.id,
                    expires,
                },
            );
        }
        self.cancel_trade(id, "Trade cancelled by equipped ability activation.");
        self.spend_ability(id, item, pos, cast_ms, ready_ms);
        let heading = if item
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Decoy { .. }))
        {
            // Legacy decoys follow recent movement, or pick a random heading: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/Decoy.cs#L34-L47
            Some(match self.players[&id].last_motion {
                Some((angle, at)) if self.now - at <= 100 => angle,
                _ => self.rng.gen_range(0. ..std::f32::consts::TAU),
            })
        } else {
            None
        };
        // Preserve XML order: Purification heals before removing Sick (selected objects.xml, Tome of Purification 0xc09).
        for (activation, effect) in item.abilities.iter().enumerate() {
            tracing::debug!(
                player = id,
                item = item.kind,
                ?effect,
                "ability activation applied"
            );
            match *effect {
                // Native clients report their own ability projectiles; other controllers have no client.
                Ability::Shoot if self.players[&id].controller != Controller::Human => {
                    self.ability_shots(id, item, origin, pos)?
                }
                Ability::Shoot => {}
                Ability::Nova => self.ability_nova(id, item, pos)?,
                Ability::Heal { amount, range } => {
                    self.heal_ability(id, item, amount, range, None)?
                }
                Ability::Condition {
                    effect,
                    duration,
                    range,
                } => {
                    for target in self.ability_allies(id, range) {
                        self.apply_condition(target, effect, duration)?;
                    }
                }
                Ability::Clear {
                    effect,
                    check,
                    range,
                } => {
                    for target in self.ability_allies(id, Some(range)) {
                        let p = self.players.get_mut(&target).unwrap();
                        if check
                            .is_none_or(|c| p.conditions(self.now) & crate::condition::bit(c) != 0)
                        {
                            p.statuses.remove(&effect);
                        }
                    }
                }
                Ability::Cleanse { range } => {
                    for target in self.ability_allies(id, Some(range)) {
                        self.players
                            .get_mut(&target)
                            .unwrap()
                            .statuses
                            .retain(|effect, _| !matches!(effect, 2..=11 | 14 | 16 | 27 | 28));
                    }
                }
                Ability::Poison { .. } | Ability::Trap { .. } => {
                    self.ability_effect(
                        4,
                        id,
                        pos,
                        origin,
                        if matches!(effect, Ability::Poison { .. }) {
                            0xffddff00
                        } else {
                            0xff9000ff
                        },
                    );
                    self.ability_state.thrown.push(Thrown {
                        owner: id,
                        position: pos,
                        at: self.now + THROW_MS,
                        effect: effect.clone(),
                        deployment: reserved.remove(&activation),
                    });
                }
                Ability::Drain { radius, damage } => {
                    self.ability_effect(7, id, pos, origin, 0xffff0000);
                    self.ability_effect(
                        8,
                        id,
                        pos,
                        Pos {
                            x: pos.x + radius,
                            y: pos.y,
                        },
                        0xffff0000,
                    );
                    // Kills journal XP and mark recipients pending; heal eligibility is decided before the drain.
                    let eligible: Vec<i32> = self
                        .players
                        .iter()
                        .filter(|(_, p)| super::cooperative::ready(p))
                        .map(|(id, _)| *id)
                        .collect();
                    let mut total = 0;
                    for target in self.ability_enemies(pos, radius) {
                        total += self.area_hit(Some(id), target, damage, false, &[])?;
                    }
                    // Keep the heal centered on the caster, as the period guide specifies: https://web.archive.org/web/20120519012136id_/http://forums.wildshadow.com/wiki/realm-mad-god/class-guide-necromancer
                    if total > 0 {
                        self.heal_ability(id, item, total, radius, Some(&eligible))?;
                    }
                }
                Ability::Stasis { duration } => {
                    self.ability_effect(
                        12,
                        id,
                        pos,
                        Pos {
                            x: pos.x + 3.,
                            y: pos.y,
                        },
                        0xffffffff,
                    );
                    // Zero-HP edge turrets are indestructible, not dead: https://anticosmic.blogspot.com/2013/02/the-mystic-way.html
                    for target in self.ability_targets(pos, 3., &[0xd31, 0xd32, 0xd33]) {
                        let flags = self.entities[&target].conditions(self.now);
                        if flags
                            & (crate::condition::bit(crate::condition::STASIS)
                                | crate::condition::bit(crate::condition::STASIS_IMMUNE))
                            == 0
                        {
                            self.apply_condition(target, crate::condition::STASIS, duration)?;
                        } else if flags & crate::condition::bit(crate::condition::STASIS_IMMUNE)
                            != 0
                        {
                            let mut out = Writer::new();
                            out.i32(target).utf("Immune").u32(0xff00ff00);
                            for p in self.players.values().filter(|p| p.known.contains(&target)) {
                                send(p, wire::NOTIFICATION, out.0.clone());
                            }
                            tracing::debug!(player = id, target, "stasis target immune");
                        }
                    }
                }
                Ability::Teleport { .. } => {
                    let p = self.players.get_mut(&id).unwrap();
                    p.audit_fact(id,&self.name,self.now,"teleport",||serde_json::json!({"source":"ability","target":id,"from":[p.pos.x,p.pos.y],"destination":[pos.x,pos.y],"epoch":p.audit_motion.epoch+1}));
                    p.pos = pos;
                    p.movement_credit = 0.78;
                    p.last_motion = None;
                    let mut out = Writer::new();
                    out.i32(id).f32(pos.x).f32(pos.y);
                    for (peer, p) in &mut self.players {
                        if p.known.contains(&id) {
                            reconciliation::goto(p, *peer == id, out.0.clone());
                        }
                    }
                    self.ability_effect(2, id, pos, origin, 0xffffffff);
                }
                Ability::Decoy { duration, angle } => {
                    let reservation = reserved
                        .remove(&activation)
                        .expect("preflighted decoy activation");
                    let object = self
                        .insert_entity_data(reservation.entity, reservation.target, origin, vec![])
                        .expect("preflighted decoy birth");
                    self.ability_state.objects.insert(
                        object,
                        Deployed {
                            owner: id,
                            until: self.now + duration,
                            pulse: self.now,
                            kind: Deployment::Decoy {
                                angle: heading.unwrap() + angle,
                                speed: self.players[&id].speed(&self.content, self.now)? * 1000.,
                                moving_until: self.now + duration / 2,
                            },
                        },
                    );
                }
                Ability::Lightning {
                    damage,
                    targets,
                    condition,
                    color,
                } => self.ability_lightning(id, pos, damage, targets, condition, color)?,
                Ability::Daze { radius, damage } => {
                    self.ability_effect(
                        8,
                        id,
                        pos,
                        Pos {
                            x: pos.x + radius,
                            y: pos.y,
                        },
                        0xffffffff,
                    );
                    for target in self.ability_enemies(pos, radius) {
                        self.area_hit(
                            Some(id),
                            target,
                            damage,
                            false,
                            &[(crate::condition::DAZED, 3000)],
                        )?;
                    }
                }
                Ability::SpiritBomb => {
                    // This preserved item predates the modern six-blast prism: one 300-damage spirit bomb.
                    let reservation = reserved
                        .remove(&activation)
                        .expect("preflighted spirit bomb activation");
                    let object = self
                        .insert_entity_data(reservation.entity, reservation.target, origin, vec![])
                        .expect("preflighted spirit bomb birth");
                    self.ability_state.objects.insert(
                        object,
                        Deployed {
                            owner: id,
                            until: self.now + 3000,
                            pulse: self.now,
                            kind: Deployment::Bomb,
                        },
                    );
                }
            }
        }
        Ok(())
    }
    fn validate_trap_landing(
        &self,
        owner: i32,
        reservation: &CastDeployment,
        pos: Pos,
    ) -> Result<()> {
        let game = self
            .content
            .game
            .as_ref()
            .context("trap landing GameData absent")?;
        ensure!(
            Arc::ptr_eq(game, &reservation.game),
            "trap landing catalog changed"
        );
        ensure!(
            self.players
                .get(&owner)
                .is_some_and(|p| p.character.id == reservation.character)
                && self.ability_owner(owner),
            "trap landing owner/cast reservation changed"
        );
        ensure!(
            self.now < reservation.expires,
            "trap landing reservation expired: owner={owner} character={} item={:#x} activation={} target={:#x} deadline={} now={}",
            reservation.character,
            reservation.item,
            reservation.activation,
            reservation.target,
            reservation.expires,
            self.now
        );
        ensure!(
            !self.entities.contains_key(&reservation.entity)
                && !self.ability_state.objects.contains_key(&reservation.entity),
            "trap landing reservation identity reused"
        );
        let item = game
            .properties
            .get(&reservation.item)
            .context("trap landing canonical item absent")?;
        game.deployment_admission(
            reservation.target,
            item,
            reservation.activation,
            reservation.kind,
            "committed delayed trap activation",
        )?;
        ensure!(
            reservation.kind == DeploymentKind::Trap,
            "nontrap landing reservation"
        );
        self.xml_preflight_position(reservation.target, pos)
    }
    fn ability_shots(&mut self, id: i32, item: &Object, origin: Pos, target: Pos) -> Result<()> {
        let time = self.now as i32;
        let aim = (target.y - origin.y).atan2(target.x - origin.x);
        // Like the client, every pellet leaves the central muzzle at its own spread angle.
        let start = Pos {
            x: origin.x + 0.3 * aim.cos(),
            y: origin.y + 0.3 * aim.sin(),
        };
        let p = self.players.get_mut(&id).unwrap();
        p.ability_shot = Some((item.kind, time, true, 0));
        let first = p.next_bullet;
        for i in 0..item.shots {
            let spread = item.arc.to_radians() * (i as f32 - (item.shots - 1) as f32 / 2.);
            self.shoot(
                id,
                time,
                (first + i as u8) % 128,
                item.kind,
                start,
                aim + spread,
            )?;
        }
        Ok(())
    }
    fn ability_lightning(
        &mut self,
        owner: i32,
        pos: Pos,
        damage: i32,
        maximum: usize,
        effect: Option<(u8, u64)>,
        color: u32,
    ) -> Result<()> {
        let origin = self.players[&owner].pos;
        let aim = (pos.y - origin.y).atan2(pos.x - origin.x);
        let eligible = |e: &&Entity| {
            self.content.objects[&e.kind].enemy
                && e.hp > 0
                && e.conditions(self.now)
                    & (crate::condition::bit(crate::condition::STASIS)
                        | crate::condition::bit(crate::condition::INVINCIBLE)
                        | crate::condition::bit(crate::condition::INVULNERABLE))
                    == 0
        };
        let first = self
            .ability_enemies(origin, 14.)
            .into_iter()
            .map(|id| &self.entities[&id])
            .filter(eligible)
            .filter(|e| {
                origin.distance(e.pos) <= 14.
                    && ((e.pos.y - origin.y).atan2(e.pos.x - origin.x) - aim)
                        .sin()
                        .atan2(((e.pos.y - origin.y).atan2(e.pos.x - origin.x) - aim).cos())
                        .abs()
                        <= std::f32::consts::FRAC_PI_4
            })
            .min_by(|a, b| origin.distance(a.pos).total_cmp(&origin.distance(b.pos)))
            .map(|e| e.id);
        let mut chain = Vec::new();
        if let Some(first) = first {
            chain.push(first);
            while chain.len() < maximum {
                let from = self.entities[chain.last().unwrap()].pos;
                let next = self
                    .ability_enemies(from, 10.)
                    .into_iter()
                    .map(|id| &self.entities[&id])
                    .filter(eligible)
                    .filter(|e| !chain.contains(&e.id) && from.distance(e.pos) <= 10.)
                    .min_by(|a, b| from.distance(a.pos).total_cmp(&from.distance(b.pos)))
                    .map(|e| e.id);
                match next {
                    Some(id) => chain.push(id),
                    None => break,
                }
            }
        }
        let mut previous = owner;
        if chain.is_empty() {
            for offset in [
                0.,
                -std::f32::consts::FRAC_PI_4,
                std::f32::consts::FRAC_PI_4,
            ] {
                let angle = aim + offset;
                self.ability_effect(
                    7,
                    owner,
                    Pos {
                        x: origin.x + 14. * angle.cos(),
                        y: origin.y + 14. * angle.sin(),
                    },
                    Pos { x: 350., y: 0. },
                    color,
                );
            }
        }
        // Announce every chain segment before lethal damage can remove its previous endpoint.
        for target in &chain {
            self.ability_effect(
                11,
                previous,
                self.entities[target].pos,
                Pos { x: 350., y: 0. },
                color,
            );
            previous = *target;
        }
        let effects = effect.into_iter().collect::<Vec<_>>();
        for target in chain {
            self.area_hit(Some(owner), target, damage, false, &effects)?;
        }
        Ok(())
    }
    // Nova geometry is server-defined, not XML: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.UseItem.cs#L206-L237
    fn ability_nova(&mut self, id: i32, item: &Object, pos: Pos) -> Result<()> {
        let spec = item
            .projectiles
            .get(&0)
            .context("ability has no projectile zero")?
            .clone();
        let world = self.xml_world_id();
        let p = self.players.get_mut(&id).unwrap();
        p.character.shots += 20;
        p.character.lifetime.shots = p
            .character
            .lifetime
            .shots
            .checked_add(20)
            .context("lifetime ability shots overflow")?;
        // Native clients report their own volley hits via ENEMYHIT, as with SHOOT; server collision would miss lagged targets.
        let projectiles = if p.controller == Controller::Human {
            &mut self.client_bullets
        } else {
            &mut self.bullets
        };
        let mut messages = Vec::new();
        for i in 0..20 {
            let bullet = p.server_bullet;
            p.server_bullet = 128 + (bullet.wrapping_add(1) % 128);
            let angle = i as f32 * std::f32::consts::TAU / 20.;
            let damage = self.rng.gen_range(spec.min..=spec.max);
            // The client replaces an object's projectile with the same ID, so the older generation cannot take reports.
            projectiles.retain(|b| !(b.owner == id && b.id == bullet));
            projectiles.push(Bullet {
                damage_origin: enemy_damage::DamageOrigin {
                    context: crate::behavior::TerminalContext::PlayerKill {
                        world,
                        player: id,
                        name: p.character.name.clone(),
                    },
                    character: Some(p.character.id),
                },
                owner: id,
                source_kind: p.character.class,
                id: bullet,
                friendly: true,
                client_shot_ms: None,
                start: pos,
                pos,
                angle,
                born: self.now,
                damage,
                spec: spec.clone(),
                hit: BTreeSet::new(),
            });
            let mut out = Writer::new();
            out.u8(bullet)
                .i32(id)
                .i16(item.kind as i16)
                .f32(pos.x)
                .f32(pos.y)
                .f32(angle)
                .i16(damage as i16);
            messages.push(out.0);
        }
        for body in messages {
            for (peer, p) in &mut self.players {
                if p.known.contains(&id)
                    && (*peer == id || p.pos.distance(pos) <= 20.)
                    && (*peer != id || native_hits::expect_shoot_ack(p, vec![], &self.clock))
                {
                    send(p, 13, body.clone());
                }
            }
        }
        Ok(())
    }
    fn ability_owner(&self, id: i32) -> bool {
        self.players.get(&id).is_some_and(|p| {
            p.character.alive
                && !p.death_pending
                && !p.departing
                && !p.paused
                && p.persistence_failure.is_none()
        })
    }
    pub(super) fn decoy_positions(&self) -> impl Iterator<Item = Pos> + '_ {
        self.decoy_targets().map(|(_, pos)| pos)
    }
    pub(super) fn decoy_targets(&self) -> impl Iterator<Item = (i32, Pos)> + '_ {
        self.ability_state
            .objects
            .iter()
            .filter(|(_, o)| matches!(o.kind, Deployment::Decoy { .. }))
            .map(|(id, _)| (*id, self.entities[id].pos))
    }
    pub(super) fn clear_abilities(&mut self, owner: i32) {
        self.ability_state.thrown.retain(|t| t.owner != owner);
        self.ability_state.poisons.retain(|p| p.owner != owner);
        let ids: Vec<_> = self
            .ability_state
            .objects
            .iter()
            .filter(|(_, o)| o.owner == owner)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.remove_entity(id);
        }
    }
    /// Area damage defers a lethal hit refused by terminal backpressure instead of failing the whole effect.
    pub(super) fn area_hit(
        &mut self,
        owner: Option<i32>,
        target: i32,
        damage: i32,
        piercing: bool,
        effects: &[(u8, u64)],
    ) -> Result<i32> {
        if self
            .terminal_damage_admission(target, damage, piercing)
            .is_err()
        {
            tracing::warn!(
                ?owner,
                actor = target,
                damage,
                "terminal backpressure defers area hit"
            );
            self.ability_state.owed.push(OwedHit {
                owner,
                target,
                damage,
                piercing,
                effects: effects.to_vec(),
            });
            return Ok(0);
        }
        match owner {
            Some(owner) => self.damage_enemy(owner, target, damage, piercing, effects, None),
            None => self.damage_enemy_nonplayer(target, damage, piercing, effects),
        }
    }
    pub(super) fn ability_step(&mut self) -> Result<()> {
        let mut owed = std::mem::take(&mut self.ability_state.owed).into_iter();
        while let Some(hit) = owed.next() {
            if hit.owner.is_some_and(|owner| !self.ability_owner(owner)) {
                tracing::warn!(owner = ?hit.owner, target = hit.target, damage = hit.damage, "owed area hit dropped: owner paused, departing, dead or quarantined");
                continue;
            }
            if let Err(error) = self.area_hit(
                hit.owner,
                hit.target,
                hit.damage,
                hit.piercing,
                &hit.effects,
            ) {
                tracing::error!(owner = ?hit.owner, target = hit.target, damage = hit.damage, %error, "owed area hit dropped: damage failed; untried owed hits retained");
                self.ability_state.owed.extend(owed);
                return Err(error);
            }
        }
        let pending = self.ability_state.thrown.len();
        self.ability_state.thrown.retain(|thrown| {
            if let Some(reservation) = &thrown.deployment
                && self.now >= reservation.expires {
                    tracing::error!(owner=thrown.owner, character=reservation.character, item=reservation.item, activation=reservation.activation, target=reservation.target, expires=reservation.expires, now=self.now, "trap landing reservation expired; original cost retained and reservation released");
                    return false;
                }
            true
        });
        let expired = pending - self.ability_state.thrown.len();
        ensure!(
            expired == 0,
            "trap landing reservation expired and released: count={expired} now={}",
            self.now
        );
        for thrown in self
            .ability_state
            .thrown
            .iter()
            .filter(|t| t.at <= self.now && self.ability_owner(t.owner))
        {
            if let Some(reservation) = &thrown.deployment {
                self.validate_trap_landing(thrown.owner, reservation, thrown.position)?;
                self.xml_placeable(reservation.target, thrown.position, &[], None)?;
            }
        }
        for thrown in std::mem::take(&mut self.ability_state.thrown) {
            if !self.ability_owner(thrown.owner) {
                continue;
            }
            if self.now < thrown.at {
                self.ability_state.thrown.push(thrown);
                continue;
            }
            match thrown.effect {
                Ability::Poison {
                    radius,
                    damage,
                    duration,
                } => {
                    self.ability_effect(
                        8,
                        thrown.owner,
                        thrown.position,
                        Pos {
                            x: thrown.position.x + radius,
                            y: thrown.position.y,
                        },
                        0xffddff00,
                    );
                    // Snapshot landing targets and subtract defense once per dose: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.UseItem.cs#L164-L196
                    let targets = self
                        .ability_enemies(thrown.position, radius)
                        .into_iter()
                        .map(|id| {
                            let e = &self.entities[&id];
                            (
                                id,
                                crate::condition::damage(
                                    damage,
                                    self.content.objects[&e.kind].defense,
                                    e.conditions(self.now),
                                    false,
                                ),
                                0,
                            )
                        })
                        .collect();
                    self.ability_state.poisons.push(Poison {
                        owner: thrown.owner,
                        start: self.now,
                        duration,
                        tick: self.now,
                        targets,
                    });
                }
                Ability::Trap {
                    radius,
                    damage,
                    effect,
                    duration,
                } => {
                    let reservation = thrown
                        .deployment
                        .context("trap landing lacks originating activation reservation")?;
                    let id = self.insert_entity_data(
                        reservation.entity,
                        reservation.target,
                        thrown.position,
                        vec![],
                    )?;
                    self.ability_state.objects.insert(
                        id,
                        Deployed {
                            owner: thrown.owner,
                            until: reservation.expires,
                            pulse: self.now,
                            kind: Deployment::Trap {
                                radius,
                                damage,
                                effect,
                                duration,
                            },
                        },
                    );
                }
                _ => unreachable!("only thrown abilities enter the landing queue"),
            }
        }
        for mut poison in std::mem::take(&mut self.ability_state.poisons) {
            if !self.ability_owner(poison.owner) {
                continue;
            }
            let elapsed = (self.now - poison.start).min(poison.duration);
            if self.now - poison.tick >= 250 || elapsed == poison.duration {
                poison.tick = self.now;
                poison
                    .targets
                    .retain(|(id, _, _)| self.entities.contains_key(id));
                for (target, total, paid) in &mut poison.targets {
                    let due = (i128::from(*total) * i128::from(elapsed)
                        / i128::from(poison.duration)) as i32;
                    let amount = due - *paid;
                    *paid = due;
                    if amount > 0 {
                        self.area_hit(Some(poison.owner), *target, amount, true, &[])?;
                    }
                }
            }
            if elapsed < poison.duration && !poison.targets.is_empty() {
                self.ability_state.poisons.push(poison);
            }
        }
        for (id, mut object) in std::mem::take(&mut self.ability_state.objects) {
            if !self.entities.contains_key(&id) {
                continue;
            }
            if !self.ability_owner(object.owner) {
                self.remove_entity(id);
                continue;
            }
            let pos = self.entities[&id].pos;
            let expired = self.now >= object.until;
            match object.kind {
                Deployment::Trap {
                    radius,
                    damage,
                    effect,
                    duration,
                } => {
                    // The smaller ring triggers a full-radius blast, not one hit: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/Trap.cs#L49-L76
                    let triggered = !self.ability_enemies(pos, radius / 2.).is_empty();
                    if triggered || expired {
                        self.ability_effect(
                            8,
                            object.owner,
                            pos,
                            Pos {
                                x: pos.x + radius,
                                y: pos.y,
                            },
                            0xff9000ff,
                        );
                        for target in self.ability_enemies(pos, radius) {
                            self.area_hit(
                                Some(object.owner),
                                target,
                                damage,
                                false,
                                &[(effect, duration)],
                            )?;
                        }
                        self.remove_entity(id);
                        continue;
                    }
                    if self.now >= object.pulse {
                        self.ability_effect(
                            10,
                            id,
                            Pos {
                                x: radius / 2.,
                                y: 0.,
                            },
                            pos,
                            0xff9000ff,
                        );
                        object.pulse = self.now + 500;
                    }
                }
                Deployment::Decoy {
                    angle,
                    speed,
                    moving_until,
                } => {
                    if expired {
                        self.ability_effect(5, id, Pos { x: 1., y: 0. }, pos, 0xffff0000);
                        self.remove_entity(id);
                        continue;
                    }
                    if self.now < moving_until {
                        assert!(
                            angle.is_finite() && speed.is_finite() && speed >= 0.,
                            "invalid decoy trajectory for {id}: angle={angle}, speed={speed}"
                        );
                        let distance = speed * 0.05;
                        let delta = Pos {
                            x: angle.cos() * distance,
                            y: angle.sin() * distance,
                        };
                        let samples = (distance / 0.1).ceil().max(1.) as usize;
                        // Legal endpoints can straddle a blocked corner; wall contact stops this step.
                        let blocked = (1..=samples).any(|i| {
                            !self.walkable(Pos {
                                x: pos.x + delta.x / samples as f32 * i as f32,
                                y: pos.y + delta.y / samples as f32 * i as f32,
                            })
                        });
                        let resolved = if blocked {
                            pos
                        } else {
                            Pos {
                                x: pos.x + delta.x,
                                y: pos.y + delta.y,
                            }
                        };
                        self.position_entity(id, resolved)
                            .expect("validated decoy movement");
                    }
                }
                Deployment::Bomb => {
                    if expired {
                        self.ability_effect(5, id, Pos { x: 4., y: 0. }, pos, 0xffffffff);
                        for target in self.ability_enemies(pos, 4.) {
                            self.area_hit(Some(object.owner), target, 300, false, &[])?;
                        }
                        self.remove_entity(id);
                        continue;
                    }
                }
            }
            self.ability_state.objects.insert(id, object);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "huntress_tests.rs"]
mod huntress_tests;
#[cfg(test)]
#[path = "sorcerer_tests.rs"]
mod sorcerer_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn decoy_world(origin: Pos, angle: f32, blocked: Option<(usize, usize)>) -> (World, i32, i32) {
        let content = Arc::new(crate::world::test_content());
        let mut map = Map {
            elevation: None,
            width: 32,
            height: 32,
            cells: vec![
                crate::content::Cell {
                    ground: 0x46,
                    object: None,
                    config: String::new(),
                    terrain: 0,
                    region: 0,
                };
                32 * 32
            ],
            spawns: vec![(origin.x, origin.y)],
        };
        if let Some((x, y)) = blocked {
            map.cells[y * 32 + x].ground = 255;
        }
        let mut world = World::new(content, Arc::new(map)).unwrap();
        world.clock.set_paused(true);
        let character: Character = serde_json::from_value(serde_json::json!({
            "schema":1,"lifetime":crate::store::FameLifetime::complete(),
            "class":0x324,"base":[720,252,50,25,75,75,40,50],
            "id":1,"account":1,"name":"Decoy","level":20,"exp":0,
            "fame":0,"hp":720,"mp":252,"revision":0,"alive":true,
            "items":[-1,0xae3,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1]
        }))
        .unwrap();
        let owner = world.enter(character, None).unwrap();
        world.players.get_mut(&owner).unwrap().last_motion = Some((angle, world.now));
        world
            .use_item(
                owner,
                Slot {
                    object: owner,
                    slot: 1,
                    kind: 0xae3,
                },
                origin,
            )
            .unwrap();
        assert_eq!(world.players[&owner].character.mp, 192);
        let decoy = *world.ability_state.objects.keys().next().unwrap();
        assert_eq!(world.ability_state.objects[&decoy].owner, owner);
        (world, owner, decoy)
    }

    #[tokio::test]
    async fn trickster_unlock_requires_both_level_twenty_records_after_death() {
        let content = crate::world::test_content();
        for levels in [[19, 20], [20, 19], [20, 20]] {
            let store =
                crate::store::Store::open(std::path::Path::new(":memory:"), &content).unwrap();
            let account = store.list("trickster-unlock".into()).await.unwrap();
            let class = content.get(0x324).unwrap();
            assert!(store.create(account.id, class).await.is_err());
            for (kind, level) in [0x320, 0x31f].into_iter().zip(levels) {
                let mut ch = store
                    .create_prepared(account.id, content.get(kind).unwrap(), None)
                    .await
                    .unwrap();
                ch.gain_experience(
                    &content,
                    crate::store::level_start(level).unwrap(),
                    &mut rand::thread_rng(),
                )
                .unwrap();
                store.progress(ch.clone()).await.unwrap();
                ch.hp = 0;
                ch.alive = false;
                store
                    .death(ch, "prepared prerequisite".into())
                    .await
                    .unwrap();
            }
            let result = store.create(account.id, class).await;
            if levels == [20, 20] {
                let ch = result.unwrap();
                assert_eq!(ch.items[..4], [0xa14, 0xae3, -1, -1]);
                assert_eq!(ch.base, [150, 100, 10, 0, 12, 15, 12, 12]);
                assert_eq!(
                    store
                        .list("trickster-unlock".into())
                        .await
                        .unwrap()
                        .characters
                        .len(),
                    1
                );
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn trickster_teleport_rejects_blocked_destination_before_spending_or_deploying() {
        let origin = Pos { x: 4.5, y: 4.5 };
        let (mut world, owner, _) = decoy_world(origin, 0., Some((6, 4)));
        world.players.get_mut(&owner).unwrap().ability_ready_ms = 0;
        let before = world.players[&owner].character.mp;
        let objects = world.ability_state.objects.len();
        let slot = Slot {
            object: owner,
            slot: 1,
            kind: 0xae3,
        };
        assert!(world.use_item(owner, slot, Pos { x: 6.5, y: 4.5 }).is_err());
        assert_eq!(world.players[&owner].character.mp, before);
        assert_eq!(world.players[&owner].ability_ready_ms, 0);
        assert_eq!(world.ability_state.objects.len(), objects);
        assert_eq!(world.players[&owner].pos.distance(origin), 0.);
        world.use_item(owner, slot, Pos { x: 8.5, y: 4.5 }).unwrap();
        assert_eq!(world.players[&owner].character.mp, before - 60);
        assert_eq!(world.players[&owner].pos.x, 8.5);
    }

    #[test]
    fn ability_refusals_preserve_spend_deadline_inventory_and_effects() {
        let origin = Pos { x: 4.5, y: 4.5 };
        let (mut world, owner, _) = decoy_world(origin, 0., None);
        for (class, equipped, slot, mana, quiet, paused, ready) in [
            (0x324, 0xae3, 1, 59, false, false, 0),
            (0x324, 0xae3, 1, 192, true, false, 0),
            (0x324, 0xae3, 1, 192, false, true, 0),
            (0x324, 0xae3, 1, 192, false, false, u64::MAX),
            (0x30e, 0xae3, 1, 192, false, false, 0),
            (0x324, -1, 1, 192, false, false, 0),
            (0x324, 0xae3, 4, 192, false, false, 0),
        ] {
            let p = world.players.get_mut(&owner).unwrap();
            p.character.class = class;
            p.character.items[1] = equipped;
            p.character.items[4] = 0xae3;
            p.character.mp = mana;
            p.lab_conditions = if quiet {
                crate::condition::bit(crate::condition::QUIET)
            } else {
                0
            };
            p.paused = paused;
            p.ability_ready_ms = ready;
            let before = p.character.clone();
            let objects = world.ability_state.objects.len();
            assert!(
                world
                    .use_item(
                        owner,
                        Slot {
                            object: owner,
                            slot,
                            kind: 0xae3
                        },
                        origin
                    )
                    .is_err()
            );
            let p = &world.players[&owner];
            assert_eq!(p.character.mp, before.mp);
            assert_eq!(p.character.items, before.items);
            assert_eq!(p.character.revision, before.revision);
            assert_eq!(p.ability_ready_ms, ready);
            assert_eq!(p.pos.distance(origin), 0.);
            assert_eq!(world.ability_state.objects.len(), objects);
        }
        let slot = Slot {
            object: owner,
            slot: 1,
            kind: 0xae3,
        };
        world.use_item(owner, slot, origin).unwrap();
        assert_eq!(world.players[&owner].character.mp, 132);
        assert!(world.players[&owner].ability_ready_ms > 0);
    }

    #[test]
    fn trickster_decoy_distracts_a_nearer_follower_then_releases_it() {
        let (mut world, owner, decoy) = decoy_world(Pos { x: 10.5, y: 10.5 }, 0., None);
        world.players.get_mut(&owner).unwrap().pos = Pos { x: 20.5, y: 10.5 };
        world.safe = false;
        world.encounter = true;
        let enemy = world
            .spawn_entity(0x6b4, Pos { x: 12.5, y: 10.5 }, vec![])
            .unwrap();
        // The XML executor enters the actor on its first tick and first moves on the second.
        world.step();
        world.step();
        let distracted = world.entities[&enemy].pos.x;
        assert!(distracted < 12.5);
        world.remove_entity(decoy);
        world.step();
        assert!(world.entities[&enemy].pos.x > distracted);
    }

    #[test]
    fn trickster_spirit_bomb_reconstruction_damages_once_after_three_seconds() {
        let origin = Pos { x: 10.5, y: 10.5 };
        let (mut world, owner, decoy) = decoy_world(origin, 0., None);
        world.remove_entity(decoy);
        let p = world.players.get_mut(&owner).unwrap();
        p.character.items[1] = 0xc2a;
        p.character.mp = 252;
        p.ability_ready_ms = 0;
        let target = world
            .spawn_entity(0x678, Pos { x: 13.5, y: 10.5 }, vec![])
            .unwrap();
        // The XML Oasis Giant wanders (actors.xml:1930); hold it inside the blast like the legacy stationary target.
        world
            .apply_condition(target, crate::condition::PARALYZED, 10_000)
            .unwrap();
        let hp = world.entities[&target].hp;
        world
            .use_item(
                owner,
                Slot {
                    object: owner,
                    slot: 1,
                    kind: 0xc2a,
                },
                Pos { x: 20.5, y: 10.5 },
            )
            .unwrap();
        assert_eq!(world.players[&owner].character.mp, 162);
        assert_eq!(world.decoy_positions().count(), 0);
        for _ in 0..59 {
            world.step();
        }
        assert_eq!(world.entities[&target].hp, hp);
        assert_eq!(world.ability_state.objects.len(), 1);
        world.step();
        let after = world.entities[&target].hp;
        assert_eq!(
            hp - after,
            (300 - world.content.objects[&0x678].defense).max(45)
        );
        assert!(world.ability_state.objects.is_empty());
        world.step();
        assert_eq!(world.entities[&target].hp, after);
    }

    #[test]
    fn decoy_tick_stops_before_blocked_intermediate_tile_with_walkable_endpoint() {
        let origin = Pos { x: 4.9, y: 4.7 };
        let angle = std::f32::consts::FRAC_PI_4;
        let (mut world, owner, decoy) = decoy_world(origin, angle, Some((5, 4)));
        let distance = world.players[&owner]
            .speed(&world.content, world.now)
            .unwrap()
            * 50.;
        let goal = Pos {
            x: origin.x + angle.cos() * distance,
            y: origin.y + angle.sin() * distance,
        };
        assert!(world.walkable(origin) && world.walkable(goal));
        assert!(!world.walkable(Pos { x: 5.03, y: 4.83 }));
        world.step();
        let stopped = world.entities[&decoy].pos;
        assert!(world.walkable(stopped));
        assert!(stopped.x < 5. && stopped.y < 5.);
        for _ in 0..28 {
            world.step();
        }
        assert!(world.entities[&decoy].pos.distance(stopped) < 1e-6);
        assert_eq!(world.ability_state.objects[&decoy].owner, owner);
    }
}
