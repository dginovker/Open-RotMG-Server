use super::*;
use std::time::Duration;

pub(super) struct VisibleProjectile {
    bullet: Bullet,
    expires: u64,
    consumed: bool,
}

// Five seconds of Arachna's webs need ~1,900 units; include each queue entry as well as its snapshots.
pub(crate) const MAX_PENDING_SHOOT_UNITS: usize = 4096;
pub(super) const REPORT_GRACE_MS: u64 = 5000;

// Suspended native clients cannot acknowledge volleys while the shared game clock is paused.
pub(super) fn expect_shoot_ack(
    p: &mut Player,
    bullets: Vec<Bullet>,
    clock: &crate::clock::Clock,
) -> bool {
    if p.controller != Controller::Human {
        return true;
    }
    let pending: usize = p.shoot_acks.iter().map(|(_, shots)| 1 + shots.len()).sum();
    if pending + 1 + bullets.len() > MAX_PENDING_SHOOT_UNITS {
        let oldest = p.shoot_acks.front().and_then(|(_, shots)| shots.first());
        tracing::error!(
            character = p.character.id,
            pending_volleys = p.shoot_acks.len(),
            pending_units = pending,
            incoming_projectiles = bullets.len(),
            limit_units = MAX_PENDING_SHOOT_UNITS,
            oldest_pause_excluding_ms = p
                .shoot_acks
                .front()
                .map(|(sent, _)| clock.now().duration_since(*sent).as_millis()),
            owner = oldest.map(|b| b.owner),
            source_kind = oldest.map(|b| b.source_kind),
            born_ms = oldest.map(|b| b.born),
            last_native_move = p.last_move,
            "SHOOT acknowledgement snapshot budget exceeded"
        );
        if let Some(output) = &p.tx {
            lose(&output.lost, "shoot_ack_budget");
        }
        return false;
    }
    p.shoot_acks.push_back((clock.now(), bullets));
    true
}

impl World {
    pub(super) fn send_enemy_shot(&mut self, owner: i32, body: Vec<u8>) {
        assert!(
            body.len() == 20 || body.len() == 25,
            "invalid internal enemy volley"
        );
        let count = if body.len() == 25 { body[20] } else { 1 };
        let bullets: Vec<_> = (0..count)
            .map(|offset| {
                // A volley was just appended, so the search from the end is short even with thousands in flight.
                self.bullets
                    .iter()
                    .rev()
                    .find(|b| {
                        !b.friendly
                            && b.born == self.now
                            && b.owner == owner
                            && b.id == body[0].wrapping_add(offset)
                    })
                    .expect("announced hostile projectile missing")
                    .clone()
            })
            .collect();
        let mut recipients = Vec::new();
        let reach = bullets.iter().map(|b| b.spec.reach()).fold(0., f32::max);
        let start = bullets[0].start;
        for (id, p) in self.players.iter_mut().filter(|(_, p)| {
            p.known.contains(&owner)
                // behavior.cc BroadcastIfVisible also sent to far quest viewers; this reach-conservative bound drops only volleys that never enter their view.
                && p.pos.distance(start) < PLAYER_VIEW_RADIUS + reach
                && self
                    .entities
                    .get(&owner)
                    .is_some_and(|e| e.accessible(p.character.account))
        }) {
            if expect_shoot_ack(p, bullets.clone(), &self.clock) {
                send(p, 19, body.clone());
                if p.controller == Controller::Human {
                    recipients.push([p.character.account, p.character.id, *id]);
                }
            }
        }
        if !recipients.is_empty() {
            crate::audit::combat(
                serde_json::json!({"event":"volley_attempt","world":self.name,"world_ms":self.now,"identity":null,
                "values":{"owner":owner,"recipients":recipients,"shots":bullets.iter().map(|b|serde_json::json!([b.id,b.born,b.start.x,b.start.y,b.angle,b.damage])).collect::<Vec<_>>(),
                "source_kind":bullets.first().map(|b|b.source_kind),"spec":bullets.first().map(|b|&b.spec)}}),
            );
        }
    }

    pub fn acknowledge_shoot(&mut self, id: i32, time: i32) -> Result<()> {
        let p = self
            .players
            .get_mut(&id)
            .context("SHOOT ACK player missing")?;
        ensure!(time >= -1, protocol("invalid SHOOT acknowledgement time"));
        let (sent, bullets) = p
            .shoot_acks
            .pop_front()
            .ok_or_else(|| protocol("unsolicited SHOOT acknowledgement"))?;
        let age = self.clock.now().duration_since(sent);
        ensure!(
            age <= Duration::from_secs(5),
            protocol("SHOOT acknowledgement timed out")
        );
        let generations: Vec<_> = bullets.iter().map(|b| (b.owner, b.id, b.born)).collect();
        for bullet in bullets {
            let key = (bullet.owner, bullet.id);
            // ACK and hit reports share the client FIFO, so an ID's next generation cannot steal an older report.
            if time < 0 {
                p.visible_projectiles.remove(&key);
            } else {
                let expires = self.now + bullet.spec.lifetime as u64 + REPORT_GRACE_MS;
                p.visible_projectiles.insert(
                    key,
                    VisibleProjectile {
                        bullet,
                        expires,
                        consumed: false,
                    },
                );
            }
        }
        p.audit_fact(id, &self.name, self.now, "shoot_ack", || {
            serde_json::json!({"client_ms":time,
            "age_ms":age.as_millis(),"generations":generations})
        });
        tracing::debug!(
            player = id,
            client_time = time,
            ack_pause_excluding_ms = age.as_millis(),
            pending_volleys = p.shoot_acks.len(),
            "native volley acknowledged"
        );
        Ok(())
    }

    pub fn native_player_hit(&mut self, id: i32, owner: i32, bullet: u8) -> Result<()> {
        let p = self
            .players
            .get_mut(&id)
            .context("hit report player missing")?;
        let Some(report) = p.visible_projectiles.get_mut(&(owner, bullet)) else {
            p.audit_fact(
                id,
                &self.name,
                self.now,
                "hit_unknown",
                || serde_json::json!({"owner":owner,"bullet":bullet}),
            );
            tracing::warn!(
                player = id,
                owner,
                bullet,
                "hit report rejected: projectile was not acknowledged or expired"
            );
            return Ok(());
        };
        if report.consumed || self.now > report.expires {
            let values = serde_json::json!({"owner":owner,"bullet":bullet,"born_ms":report.bullet.born,
                "consumed":report.consumed,"expires_ms":report.expires});
            tracing::warn!(
                player = id,
                owner,
                bullet,
                consumed = report.consumed,
                "duplicate or expired hit report rejected"
            );
            p.audit_fact(id, &self.name, self.now, "hit_stale", || values);
            return Ok(());
        }
        report.consumed = true;
        let shot = report.bullet.clone();
        if self.safe || !p.character.alive || p.paused || p.departing || p.death_pending {
            p.audit_fact(id, &self.name, self.now, "hit_inactive", || serde_json::json!({"owner":owner,"bullet":bullet,"born_ms":shot.born,
                "safe":self.safe,"alive":p.character.alive,"paused":p.paused,"departing":p.departing,"death_pending":p.death_pending}));
            tracing::debug!(
                player = id,
                owner,
                bullet,
                "reported hit ignored for inactive or safe character"
            );
            return Ok(());
        }
        self.damage_player(id, &shot, false)?;
        tracing::debug!(
            player = id,
            owner,
            bullet,
            hp = self.players[&id].character.hp,
            "client-observed projectile hit committed"
        );
        Ok(())
    }

    pub(super) fn observe_overlap(&mut self, id: i32, b: &Bullet) -> Result<()> {
        let flags = self.players[&id].conditions(self.now);
        let damage =
            crate::condition::damage(b.damage, self.defense(id)?, flags, b.spec.armor_piercing);
        let now = self.now;
        let p = self.players.get_mut(&id).unwrap();
        while p.overlaps.front().is_some_and(|(at, _)| at + 3000 < now) {
            p.overlaps.pop_front();
        }
        let key = (b.owner, b.id, b.born);
        if damage == 0
            || p.overlaps
                .iter()
                .any(|(_, o)| (o.owner, o.id, o.born) == key)
        {
            return Ok(());
        }
        p.overlaps.push_back((now, b.clone()));
        p.audit_fact(id, &self.name, now, "overlap", || {
            serde_json::json!({"owner":b.owner,"bullet":b.id,"born_ms":b.born,"source_kind":b.source_kind,"damage":damage})
        });
        Ok(())
    }

    /// Commits projectile overlaps the server observed but the client did not report.
    pub fn apply_overlaps(&mut self, id: i32, hits: &[(i32, u8, u64)]) -> Result<usize> {
        let mut applied = 0;
        for &key in hits {
            let p = self
                .players
                .get_mut(&id)
                .context("overlap target missing")?;
            if self.safe || !p.character.alive || p.paused || p.departing || p.death_pending {
                break;
            }
            let Some(index) = p
                .overlaps
                .iter()
                .position(|(_, b)| (b.owner, b.id, b.born) == key)
            else {
                continue;
            };
            let (_, shot) = p.overlaps.remove(index).unwrap();
            if let Some(seen) = p
                .visible_projectiles
                .get_mut(&(key.0, key.1))
                .filter(|v| v.bullet.born == key.2)
            {
                if seen.consumed {
                    continue;
                }
                seen.consumed = true;
            }
            self.damage_player(id, &shot, true)?;
            applied += 1;
        }
        Ok(applied)
    }

    pub(super) fn expire_native_projectiles(&mut self) {
        let now = self.clock.now();
        for (id, p) in &mut self.players {
            p.visible_projectiles
                .retain(|_, report| self.now <= report.expires);
            if !p.departing
                && p.shoot_acks
                    .front()
                    .is_some_and(|(sent, _)| now.duration_since(*sent) > Duration::from_secs(5))
            {
                if let Some(output) = &p.tx {
                    lose(&output.lost, "shoot_ack_timeout");
                }
                p.mark_departing(*id);
                let (sent, bullets) = p.shoot_acks.front().expect("expired acknowledgement");
                tracing::error!(
                    player = id,
                    account = p.character.account,
                    pending = p.shoot_acks.len(),
                    oldest_pause_excluding_ms = now.duration_since(*sent).as_millis(),
                    shooter = ?bullets.first().map(|b|b.owner),
                    volley = bullets.len(),
                    source_kind = bullets.first().map(|b| b.source_kind),
                    projectile = bullets.first().map(|b| b.id),
                    born_ms = bullets.first().map(|b| b.born),
                    last_native_move = p.last_move,

                    "SHOOT acknowledgement timed out; connection closed"
                );
            }
        }
    }

    pub(super) fn damage_player(&mut self, id: i32, b: &Bullet, echo: bool) -> Result<()> {
        let p = self.players.get(&id).context("projectile target missing")?;
        let flags = p.conditions(self.now);
        // Invulnerable blocks HP loss, not projectile conditions: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.cs#L382-L409
        let affects = flags
            & (crate::condition::bit(crate::condition::INVINCIBLE)
                | crate::condition::bit(crate::condition::STASIS))
            == 0;
        let defense = self.defense(id)?;
        let damage = crate::condition::damage(b.damage, defense, flags, b.spec.armor_piercing);
        #[cfg(test)]
        {
            let hit = self.hits_by_source.entry(b.source_kind).or_default();
            hit.0 += 1;
            hit.1 += damage;
        }
        if affects {
            for (index, duration) in &b.spec.effects {
                self.apply_condition(id, *index, *duration)?;
            }
        }
        let p = self.players.get_mut(&id).unwrap();
        let hp_before = p.character.hp;
        let drained = p.take_damage(self.now, damage, 0);
        if let Some(forecast_ms) = p.volley_margin_ms.load(Ordering::Relaxed).checked_sub(1)
            && self.now - forecast_ms < 3000
        {
            tracing::info!(
                player = id,
                character = p.character.id,
                world = %self.name,
                world_ms = self.now,
                forecast_ms,
                source_kind = b.source_kind,
                damage = drained,
                hp = p.character.hp,
                "autonomous projectile hit after volley margin forecast"
            );
        }
        if p.character.hp == 0 {
            p.mark_dying(
                id,
                self.now,
                self.content.objects[&b.source_kind].name.clone(),
            );
        }
        if echo {
            let mut out = Writer::new();
            out.i32(id).u8(if affects {
                b.spec.effects.len() as u8
            } else {
                0
            });
            if affects {
                for (index, _) in &b.spec.effects {
                    out.u8(*index);
                }
            }
            out.i16(damage as i16).u8(0).u8(b.id).i32(b.owner);
            send(p, 47, out.0);
        }
        p.audit_fact(id, &self.name, self.now, "damage", || serde_json::json!({"owner":b.owner,"bullet":b.id,"born_ms":b.born,
            "source_kind":b.source_kind,"raw_damage":b.damage,"damage":damage,"defense":defense,"conditions":flags,
            "hp_before":hp_before,"hp_after":p.character.hp,"echo":echo}));
        tracing::debug!(
            player = id,
            owner = b.owner,
            bullet = b.id,
            source_kind = b.source_kind,
            damage,
            hp = p.character.hp,
            echo,
            "player damaged"
        );
        if drained > 0
            && self.content.objects[&b.source_kind].leach_health
            && self
                .entities
                .get(&b.owner)
                .is_some_and(|e| e.kind == b.source_kind && e.hp > 0)
        {
            self.heal_enemy(b.owner, b.owner, drained)?;
        }
        Ok(())
    }
}
