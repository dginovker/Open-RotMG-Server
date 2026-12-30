use super::*;
use crate::content::Object;
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct TeleportReceipt {
    pub player: i32,
    pub character: i32,
    pub world: i32,
    pub target: i32,
    pub position: Pos,
    pub tick: u64,
}

pub(super) fn ready(p: &Player) -> bool {
    p.active()
        && p.character.hp > 0
        && p.live_actions_unlocked()
        && p.tx
            .as_ref()
            .is_none_or(|tx| !tx.lost.borrow().is_some() && !tx.packets.is_closed())
}

pub(super) fn effect(kind: u8, target: i32, position: Pos) -> Vec<u8> {
    let mut out = Writer::new();
    out.u8(kind)
        .i32(target)
        .f32(position.x)
        .f32(position.y)
        .f32(0.)
        .f32(0.)
        .u32(0xffffffff);
    out.0
}

impl Directory {
    pub fn teleport(&mut self, id: i32, target: i32, received: Instant) -> Result<TeleportReceipt> {
        let scope = self.location(id)?;
        let world = self.resolve(Target::Player(id))?;
        let position = world.teleport_destination(id, target)?;
        let account = world.players[&id].character.account;
        // The selected client's teleportTo uses 10000ms: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Rotmg123.5.1/src/com/company/assembleegameclient/objects/Player.as
        if let Some(last) = self.teleports.get(&(account, scope)) {
            ensure!(
                received
                    .checked_duration_since(*last)
                    .context("teleport receive clock regressed")?
                    >= Duration::from_secs(10),
                controller("Too soon to teleport again; wait ten seconds.")
            );
        }
        self.teleports
            .retain(|_, last| received.saturating_duration_since(*last) < Duration::from_secs(10));
        ensure!(
            self.teleports.len() < 4096,
            controller("Teleport rate registry is full.")
        );
        let world = self.resolve(Target::Player(id))?;
        let movement_received = received
            .checked_duration_since(world.attack_epoch)
            .context("teleport predates world epoch")?
            .as_millis() as u64;
        let p = world.players.get_mut(&id).unwrap();
        p.audit_fact(id,&world.name,world.now,"teleport",||serde_json::json!({"source":"player","target":target,"from":[p.pos.x,p.pos.y],"destination":[position.x,position.y],"epoch":p.audit_motion.epoch+1}));
        p.pos = position;
        p.newbie_until = world.now + 3000;
        p.movement_credit = 0.78;
        // Server-driven motors budget against simulation time, not native packet arrival time.
        p.last_move_at = if p.controller == Controller::Human {
            movement_received
        } else {
            world.now
        };
        let receipt = TeleportReceipt {
            player: id,
            character: p.character.id,
            world: scope,
            target,
            position,
            tick: world.tick,
        };
        world.updates(id, false)?;
        let mut out = Writer::new();
        out.i32(id).f32(position.x).f32(position.y);
        for (receiver, p) in world
            .players
            .iter_mut()
            .filter(|(_, p)| ready(p) && p.known.contains(&id))
        {
            reconciliation::goto(p, *receiver == id, out.0.clone());
            if p.sees_effect(id, position) {
                send(p, wire::SHOW_EFFECT, effect(2, id, position));
            }
        }
        tracing::info!(player=id, account, target, x=position.x, y=position.y, world=%world.name, "player teleported");
        world
            .players
            .get_mut(&id)
            .unwrap()
            .character
            .lifetime
            .teleported = true;
        self.teleports.insert((account, scope), received);
        Ok(receipt)
    }
}

impl World {
    pub(super) fn allow_teleport(&self) -> bool {
        self.xml_world_template()
            .and_then(|w| w.services.allow_teleport.as_ref())
            .is_some_and(|service| service.value)
    }

    fn teleport_destination(&self, id: i32, target: i32) -> Result<Pos> {
        ensure!(
            self.allow_teleport(),
            controller("Cannot teleport in this world.")
        );
        let p = self
            .players
            .get(&id)
            .context("Teleport sender is no longer in this world.")?;
        ensure!(
            p.persistence_failure.is_none(),
            "Busy, dead, departing or quarantined players cannot teleport."
        );
        ensure!(
            ready(p),
            controller("Busy, dead, departing or quarantined players cannot teleport.")
        );
        ensure!(
            !p.correcting()?,
            controller("Position correction awaits GOTO acknowledgement.")
        );
        ensure!(!p.paused, controller("Cannot teleport while paused."));
        ensure!(id != target, controller("You are already at yourself."));
        let q = self
            .players
            .get(&target)
            .ok_or_else(|| controller("Teleport target is not a live player in this world."))?;
        ensure!(
            ready(q),
            controller("Teleport target is busy, dead, departing or quarantined.")
        );
        ensure!(!q.paused, controller("Cannot teleport to a paused player."));
        ensure!(
            q.conditions(self.now) & crate::condition::bit(crate::condition::INVISIBLE) == 0,
            controller("Cannot teleport to an invisible player.")
        );
        ensure!(
            p.known.contains(&target),
            controller("Teleport target has not been observed.")
        );
        // The target already stands there; like Kithio's Player.Teleport, arrival needs no collision recheck.
        ensure!(
            q.pos.x.is_finite() && q.pos.y.is_finite() && self.map.cell(q.pos.x, q.pos.y).is_some(),
            "Teleport target is outside the map."
        );
        Ok(q.pos)
    }

    pub(super) fn consumable_heal_nova(
        &mut self,
        owner: i32,
        amount: i32,
        range: f32,
    ) -> Result<()> {
        let p = self
            .players
            .get(&owner)
            .context("committed healer disappeared")?;
        if !ready(p) {
            return Ok(());
        }
        let position = p.pos;
        let mut healed = Vec::new();
        for (id, q) in self.players.iter_mut().filter(|(_, q)| {
            ready(q)
                && q.pos.distance(position) < range
                && q.conditions(self.now) & crate::condition::bit(crate::condition::SICK) == 0
        }) {
            let cap = q.effective(&self.content, self.now)?[0];
            let before = q.character.hp;
            q.character.hp = (q.character.hp + amount).min(cap);
            q.audit_hp(*id, &self.name, self.now, "consumable_nova", before);
            healed.push((*id, q.character.hp - before));
        }
        for (target, amount) in healed {
            self.consumable_restored(target, amount, 0xff00ff00);
        }
        for q in self
            .players
            .values()
            .filter(|q| ready(q) && q.sees_effect(owner, position))
        {
            send(
                q,
                wire::SHOW_EFFECT,
                effect(5, owner, Pos { x: range, y: 0. }),
            );
        }
        tracing::info!(owner, amount, range, "committed Snake Oil healing applied");
        Ok(())
    }

    pub(super) fn heal_ability(
        &mut self,
        id: i32,
        item: &Object,
        amount: i32,
        range: f32,
        eligible: Option<&[i32]>,
    ) -> Result<()> {
        let p = self.players.get(&id).context("healer missing")?;
        let position = p.pos;
        let healing = self
            .players
            .iter()
            .filter(|(target, q)| {
                eligible.map_or_else(|| ready(q), |eligible| eligible.contains(target))
                    && q.pos.distance(position) < range
                    && q.conditions(self.now) & crate::condition::bit(crate::condition::SICK) == 0
            })
            .map(|(id, q)| {
                Ok((
                    *id,
                    (q.effective(&self.content, self.now)?[0] - q.character.hp)
                        .max(0)
                        .min(amount),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let combat = self.entities.iter().any(|(enemy_id, enemy)| {
            enemy.hp > 0
                && self.content.objects[&enemy.kind].enemy
                && healing.iter().any(|(target, amount)| {
                    *amount > 0
                        && self.players[target].known.contains(enemy_id)
                        && self.players[target].pos.distance(enemy.pos) <= 15.
                })
        });
        for (target, amount) in &healing {
            let q = self.players.get_mut(target).unwrap();
            let before = q.character.hp;
            q.character.hp += amount;
            q.audit_hp(*target, &self.name, self.now, "ability_heal", before);
            if *amount > 0 {
                let mut out = Writer::new();
                out.i32(*target).utf(&format!("+{amount}")).u32(0xff00ff00);
                for p in self
                    .players
                    .values()
                    .filter(|p| ready(p) && p.sees_effect(*target, self.players[target].pos))
                {
                    send(p, wire::NOTIFICATION, out.0.clone());
                    send(p, wire::SHOW_EFFECT, effect(1, *target, position));
                }
            }
        }
        for p in self
            .players
            .values()
            .filter(|p| ready(p) && p.sees_effect(id, position))
        {
            send(p, wire::SHOW_EFFECT, effect(5, id, Pos { x: range, y: 0. }));
        }
        tracing::info!(
            player = id,
            character = self.players[&id].character.id,
            world = %self.name,
            time_ms = self.now,
            combat,
            item = item.kind,
            mana = item.mana_cost,
            range,
            ?healing,
            "area ability healing applied"
        );
        Ok(())
    }
}
