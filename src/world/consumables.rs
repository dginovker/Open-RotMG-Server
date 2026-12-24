use super::*;
use crate::content::{ConsumableEffect, Object};

#[cfg(test)]
mod tincture_tests;

#[derive(Clone)]
pub(super) struct Boost {
    source: (i32, i32),
    activation: usize,
    index: usize,
    amount: i32,
    until: Option<u64>,
}
impl Boost {
    pub(super) fn audit(&self) -> serde_json::Value {
        serde_json::json!([
            self.source.0,
            self.source.1,
            self.activation,
            self.index,
            self.amount,
            self.until
        ])
    }
}
impl Player {
    pub(super) fn effective(&self, content: &Content, now: u64) -> Result<[i32; 8]> {
        let mut values = self.character.effective(content)?;
        let mut boosts: Vec<_> = self
            .boosts
            .iter()
            .filter(|boost| boost.until.is_some_and(|until| until > now))
            .collect();
        // Period evidence requires halving; strongest-first ordering remains reconstructed: https://web.archive.org/web/20120529033324id_/http://forums.wildshadow.com/wiki/realm-mad-god/tinctures-and-effusions
        boosts.sort_unstable_by_key(|boost| std::cmp::Reverse(boost.amount));
        let mut ranks = [0u32; 8];
        for boost in boosts {
            let amount = if boost.source == (0, 0) {
                boost.amount
            } else {
                let rank = &mut ranks[boost.index];
                let amount = boost.amount >> (*rank).min(31);
                *rank += 1;
                amount
            };
            values[boost.index] = values[boost.index]
                .checked_add(amount)
                .context("temporary stat overflow")?;
        }
        Ok(values)
    }
}
impl World {
    pub(crate) fn validate_prepared_base_stats(&self, id: i32, values: [i32; 8]) -> Result<()> {
        let p = self.players.get(&id).context("player missing")?;
        ensure!(
            p.boosts
                .iter()
                .filter(|b| b.source == (0, 0) && b.until.is_some_and(|until| until > self.now))
                .all(|b| values[b.index]
                    .checked_add(b.amount.min(0))
                    .is_some_and(|value| value >= 0)),
            controller("base stats conflict with active prepared modifier")
        );
        Ok(())
    }

    pub(crate) fn prepare_stat_modifier(
        &mut self,
        id: i32,
        index: usize,
        amount: i32,
        duration_ms: u64,
    ) -> Result<()> {
        ensure!(
            (2..=7).contains(&index),
            controller("prepared modifier requires a panel stat index 2–7")
        );
        ensure!(
            amount != 0 && (-100..=100).contains(&amount),
            controller("prepared modifier amount must be nonzero and within -100–100")
        );
        ensure!(
            (1..=60_000).contains(&duration_ms),
            controller("prepared modifier duration must be 1–60000ms")
        );
        let until = self
            .now
            .checked_add(duration_ms)
            .context("prepared modifier deadline overflow")?;
        let p = self.players.get(&id).context("player missing")?;
        let value = p.effective(&self.content, self.now)?[index]
            .checked_add(amount)
            .context("prepared modifier overflow")?;
        ensure!(
            (0..=32767).contains(&value),
            controller("prepared modifier effective stat out of range")
        );
        // Positive consumables and equipment may disappear before this prepared modifier expires.
        ensure!(
            p.character.base[index]
                .checked_add(amount.min(0))
                .is_some_and(|v| v >= 0),
            controller("prepared modifier exceeds base stat")
        );
        let active = |b: &&Boost| b.until.is_none_or(|until| until > self.now);
        ensure!(
            p.boosts.iter().filter(active).count() < 128,
            controller("temporary stat effect budget exhausted")
        );
        ensure!(
            !p.boosts.iter().filter(active).any(|b| b.source == (0, 0)),
            controller("prepared modifier already active")
        );
        let p = self.players.get_mut(&id).unwrap();
        p.boosts
            .retain(|b| b.until.is_none_or(|until| until > self.now));
        p.boosts.push(Boost {
            source: (0, 0),
            activation: 0,
            index,
            amount,
            until: Some(until),
        });
        self.updates(id, true)
    }

    pub(super) fn expire_consumable_boosts(&mut self) {
        for (id, p) in &mut self.players {
            let expired = if p.controller == Controller::Human {
                p.boosts
                    .iter()
                    .filter(|b| b.until.is_some_and(|until| until <= self.now))
                    .map(Boost::audit)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            p.boosts
                .retain(|boost| boost.until.is_none_or(|until| until > self.now));
            if !expired.is_empty() {
                p.audit_fact(
                    *id,
                    &self.name,
                    self.now,
                    "boost_expired",
                    || serde_json::json!({"boosts":expired}),
                );
            }
            let values = p
                .effective(&self.content, self.now)
                .expect("validated temporary stats");
            let before = p.character.hp;
            p.character.hp = p.character.hp.min(values[0]);
            p.audit_hp(*id, &self.name, self.now, "stat_cap", before);
            p.character.mp = p.character.mp.min(values[1]);
        }
    }
    fn consumable_targets(&self, id: i32, range: Option<f32>) -> Vec<i32> {
        let position = self.players[&id].pos;
        self.players
            .iter()
            .filter(|(other, p)| {
                cooperative::ready(p)
                    && !p.paused
                    && match range {
                        Some(range) => p.pos.distance(position) < range,
                        None => **other == id,
                    }
            })
            .map(|(id, _)| *id)
            .collect()
    }
    pub(super) fn begin_consumable(
        &mut self,
        id: i32,
        slot: Slot,
        item: &Object,
    ) -> Result<InventoryPlan> {
        ensure!(
            item.consumable,
            controller("item is not a supported consumable")
        );
        ensure!(
            !item.consumable_effects.is_empty()
                && item.consumable_effects.len() == item.activations,
            "item is not a supported consumable"
        );
        for effect in &item.consumable_effects {
            if let ConsumableEffect::Unsupported(name) = effect {
                bail!("item activation not implemented: {name}");
            }
        }
        let next = if let Some(name) = &item.successor {
            let next = self
                .content
                .objects
                .values()
                .find(|next| &next.name == name)
                .context("consumable successor is missing")?;
            ensure!(
                next.consumable
                    && next.slot_type == item.slot_type
                    && item
                        .doses
                        .is_some_and(|doses| doses > 1 && next.doses == Some(doses - 1)),
                "invalid consumable dose succession"
            );
            i32::from(next.kind)
        } else {
            -1
        };
        let source = (
            self.players[&id].character.id,
            self.players[&id].character.revision,
        );
        let mut reservations = Vec::new();
        let mut counts = BTreeMap::<i32, usize>::new();
        for (activation, effect) in item.consumable_effects.iter().enumerate() {
            if let ConsumableEffect::Boost {
                index,
                amount,
                range,
                ..
            } = effect
            {
                for target in self.consumable_targets(id, *range) {
                    *counts.entry(target).or_default() += 1;
                    reservations.push((
                        target,
                        Boost {
                            source,
                            activation,
                            index: *index,
                            amount: *amount,
                            until: None,
                        },
                    ));
                }
            }
        }
        for (target, count) in counts {
            let p = self.players.get_mut(&target).unwrap();
            p.boosts
                .retain(|b| b.until.is_none_or(|until| until > self.now));
            ensure!(
                p.boosts.len() + count <= 128,
                controller("temporary stat effect budget exhausted")
            );
        }
        for (target, boost) in reservations {
            self.players.get_mut(&target).unwrap().boosts.push(boost);
        }
        let mut plan = self.consumable_plan(id, slot, next)?;
        plan.effects = item.consumable_effects.clone();
        plan.potion = (slot.object == id && item.is_potion()).then_some(slot);
        Ok(plan)
    }
    pub(super) fn discard_consumable(&mut self, source: (i32, i32)) {
        for p in self.players.values_mut() {
            p.boosts.retain(|b| b.until.is_some() || b.source != source);
        }
    }
    pub(super) fn consumable_feedback(
        &self,
        target: i32,
        notification: Option<Vec<u8>>,
        range: Option<f32>,
    ) {
        let (kind, radius) = match range {
            Some(range) => (5, range),
            None => (1, 0.),
        };
        let visual = cooperative::effect(kind, target, Pos { x: radius, y: 0. });
        let origin = self.players[&target].pos;
        for p in self
            .players
            .values()
            .filter(|p| cooperative::ready(p) && p.sees_effect(target, origin))
        {
            if let Some(body) = &notification {
                send(p, wire::NOTIFICATION, body.clone());
            }
            send(p, wire::SHOW_EFFECT, visual.clone());
        }
    }
    pub(super) fn consumable_restored(&self, target: i32, amount: i32, color: u32) {
        if amount > 0 {
            let mut out = Writer::new();
            out.i32(target).utf(&format!("+{amount}")).u32(color);
            self.consumable_feedback(target, Some(out.0), None);
        }
    }
    pub(super) fn finish_consumable(
        &mut self,
        player: i32,
        source: (i32, i32),
        effects: Vec<ConsumableEffect>,
    ) -> Result<()> {
        for (activation, effect) in effects.iter().enumerate() {
            if let ConsumableEffect::Boost {
                duration, range, ..
            } = effect
            {
                for (id, p) in &mut self.players {
                    if p.active() && p.character.hp > 0 {
                        let mut applied = Vec::new();
                        for boost in p.boosts.iter_mut().filter(|b| {
                            b.source == source && b.activation == activation && b.until.is_none()
                        }) {
                            boost.until = Some(
                                self.now
                                    .checked_add(*duration)
                                    .context("boost deadline overflow")?,
                            );
                            if p.controller == Controller::Human {
                                applied.push(boost.audit());
                            }
                        }
                        if !applied.is_empty() {
                            p.audit_fact(
                                *id,
                                &self.name,
                                self.now,
                                "boost_applied",
                                || serde_json::json!({"boosts":applied}),
                            );
                        }
                    }
                }
                if self.players[&player].active() && self.players[&player].character.hp > 0 {
                    self.consumable_feedback(player, None, *range);
                }
                continue;
            }
            if !self.players[&player].active() || self.players[&player].character.hp <= 0 {
                continue;
            }
            match *effect {
                ConsumableEffect::Heal {
                    amount,
                    range: Some(range),
                } => self.consumable_heal_nova(player, amount, range)?,
                ConsumableEffect::Heal {
                    amount,
                    range: None,
                } => {
                    let p = self.players.get_mut(&player).unwrap();
                    if p.conditions(self.now) & crate::condition::bit(crate::condition::SICK) == 0 {
                        let before = p.character.hp;
                        p.character.hp =
                            (p.character.hp + amount).min(p.effective(&self.content, self.now)?[0]);
                        let restored = p.character.hp - before;
                        p.audit_hp(player, &self.name, self.now, "consumable", before);
                        self.consumable_restored(player, restored, 0xff00ff00);
                    }
                }
                ConsumableEffect::Mana { amount, range } => {
                    for target in self.consumable_targets(player, range) {
                        let p = self.players.get_mut(&target).unwrap();
                        if p.conditions(self.now) & crate::condition::bit(crate::condition::QUIET)
                            == 0
                        {
                            let before = p.character.mp;
                            p.character.mp = (p.character.mp + amount)
                                .min(p.effective(&self.content, self.now)?[1]);
                            let restored = p.character.mp - before;
                            // #600: FSoD's light blue is a reconstruction, not recovered 123.5.1 RGB.
                            self.consumable_restored(target, restored, 0xff6084e0);
                        }
                    }
                    if let Some(range) = range {
                        self.consumable_feedback(player, None, Some(range));
                    }
                }
                ConsumableEffect::Condition { effect, duration } => {
                    self.apply_condition(player, effect, duration)?;
                    self.consumable_feedback(player, None, Some(1.));
                }
                ConsumableEffect::Clear { effect, check } => {
                    let p = self.players.get_mut(&player).unwrap();
                    if check.is_none_or(|c| p.conditions(self.now) & crate::condition::bit(c) != 0)
                    {
                        p.statuses.remove(&effect);
                        p.lab_conditions &= !crate::condition::bit(effect);
                    }
                }
                ConsumableEffect::Cleanse => {
                    let p = self.players.get_mut(&player).unwrap();
                    p.statuses
                        .retain(|effect, _| !matches!(effect, 2..=11 | 14 | 16 | 27 | 28));
                    p.lab_conditions &= !(crate::condition::bit(crate::condition::HEXED) | STUNNED);
                    self.consumable_feedback(player, None, Some(1.));
                }
                ConsumableEffect::Boost { .. } => unreachable!(),
                ConsumableEffect::Unsupported(ref name) => {
                    bail!("unvalidated committed consumable effect: {name}")
                }
            }
        }
        self.discard_consumable(source);
        if !effects.is_empty() {
            tracing::info!(
                player = player,
                revision = source.1,
                effects = effects.len(),
                "consumable effects published after inventory commit"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::condition::{QUIET, bit};

    #[test]
    fn magic_potions_commit_once_from_inventory_or_accessible_ground() {
        for (kind, amount) in [(0xadd, 50), (0xa23, 100), (0xaec, 200)] {
            for ground in [false, true] {
                for (mp, quiet) in [(10, false), (95, false), (100, false), (0, true)] {
                    let (mut w, id) = super::super::movement_tests::fixture(0x18, false);
                    let p = w.players.get_mut(&id).unwrap();
                    p.character.mp = mp;
                    p.lab_conditions = if quiet { bit(QUIET) } else { 0 };
                    p.character.items[4] = kind;
                    let pos = p.pos;
                    let slot = if ground {
                        let bag = w.loot_bag(pos, Some(1), vec![kind]).unwrap();
                        Slot {
                            object: bag,
                            slot: 0,
                            kind,
                        }
                    } else {
                        Slot {
                            object: id,
                            slot: 4,
                            kind,
                        }
                    };
                    let before = w.players[&id].character.clone();
                    let plan = w.use_item(id, slot, pos).unwrap().unwrap();
                    assert_eq!(w.players[&id].character.mp, mp);
                    assert_eq!(w.players[&id].character.items, before.items);
                    assert!(w.use_item(id, slot, pos).is_err());
                    w.finish_inventory(plan, Ok(before.revision + 1)).unwrap();
                    let after = &w.players[&id].character;
                    assert_eq!(after.mp, if quiet { 0 } else { (mp + amount).min(100) });
                    assert_eq!(after.revision, before.revision + 1);
                    assert_eq!(after.items[4], if ground { kind } else { -1 });
                    assert_eq!(after.lifetime.inventory_potion_used, !ground);
                    assert!(w.use_item(id, slot, pos).is_err());
                }
            }
        }
    }

    #[test]
    fn inaccessible_magic_potion_cannot_reserve_or_restore() {
        for (owner, distance, kind) in [(Some(2), 0., 0xaec), (None, 2., 0xa23)] {
            let (mut w, id) = super::super::movement_tests::fixture(0x18, false);
            let p = w.players.get_mut(&id).unwrap();
            p.character.mp = 10;
            let pos = p.pos;
            let bag = w
                .loot_bag(
                    Pos {
                        x: pos.x + distance,
                        y: pos.y,
                    },
                    owner,
                    vec![kind],
                )
                .unwrap();
            assert!(
                w.use_item(
                    id,
                    Slot {
                        object: bag,
                        slot: 0,
                        kind
                    },
                    pos
                )
                .is_err()
            );
            assert_eq!(w.players[&id].character.mp, 10);
            assert_eq!(w.players[&id].character.revision, 0);
            assert_eq!(w.entities[&bag].items[0], kind);
            assert!(!w.entities[&bag].reserved && !w.players[&id].pending);
        }
    }
}
