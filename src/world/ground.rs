use super::*;

impl World {
    /// The only way to change ground once players may be here: clients, bots and the map stay in step
    /// at the cost of the painted tiles, not of the whole Realm.
    pub(super) fn paint_ground(&mut self, cells: impl IntoIterator<Item = (usize, u8)>) {
        let started = crate::performance::Measure::start();
        let width = self.map.width as usize;
        let map = Arc::make_mut(&mut self.map);
        let mut tiles = vec![];
        for (index, ground) in cells {
            if std::mem::replace(&mut map.cells[index].ground, ground) != ground {
                tiles.push(((index % width) as i16, (index / width) as i16, ground));
            }
        }
        if tiles.is_empty() {
            return;
        }
        let geometry = self.navigation_geometry.get_mut().map(|geometry| {
            Arc::make_mut(geometry).paint(&tiles);
            geometry.clone()
        });
        let mut informed = 0;
        for player in self.players.values_mut() {
            let view = player.view_tiles.get_mut();
            let viewed = view.tiles.initialized();
            // A bot's view knows the same tiles, and its bitmap spares a tree walk per painted tile.
            let known: Vec<_> = (tiles.iter())
                .filter(|(x, y, _)| {
                    if viewed {
                        view.tiles.contains(&(*x, *y))
                    } else {
                        player.tiles.contains(&(*x, *y))
                    }
                })
                .copied()
                .collect();
            if viewed {
                Arc::make_mut(&mut view.tiles).repaint(
                    geometry.as_ref().expect("player view without geometry"),
                    &known,
                );
            }
            informed += usize::from(!known.is_empty());
            player.tile_updates.extend(known);
        }
        let elapsed = started.finish();
        self.performance
            .get_mut()
            .completed("ground_paint", elapsed);
        if self.realm_layout.is_some() && geometry.is_some() {
            let span = |axis: fn(&(i16, i16, u8)) -> i16| {
                let all = tiles.iter().map(axis);
                all.clone().min().zip(all.max())
            };
            tracing::info!(target: crate::lag_log::OUTCOME, world = %self.name, tiles = tiles.len(), x = ?span(|t| t.0), y = ?span(|t| t.1),
                players = self.players.len(), informed, elapsed_us = elapsed.wall.as_micros() as u64, "Realm ground painted");
        }
    }
    pub fn ground_damage(&mut self, id: i32, time: i32, pos: Pos) -> Result<()> {
        ensure!(
            time >= 0 && pos.x.is_finite() && pos.y.is_finite(),
            protocol("invalid ground damage report")
        );
        let p = self
            .players
            .get(&id)
            .context("ground damage player missing")?;
        // Old-position reports already drew RNG; onGoto's ACK bounds their discard: https://github.com/moistosaurus/realm-cli/blob/a13c855dc5e09ee301fd0a66fcd303cfb5dff74e/src/kabam/rotmg/messaging/impl/GameServerConnection.as#L1333-L1341
        let correcting = p.controller == Controller::Human && p.active() && p.correcting()?;
        ensure!(
            correcting || p.pos.distance(pos) <= 3.,
            protocol("ground damage position is outside the native movement window")
        );
        let c = self
            .map
            .cell(pos.x, pos.y)
            .ok_or_else(|| protocol("ground damage outside map"))?;
        let i = pos.y as usize * self.map.width as usize + pos.x as usize;
        let ground = c.ground;
        let hazard = self
            .content
            .hazards
            .get(&ground)
            .ok_or_else(|| protocol("ground report has no current or prior hazard"))?
            .clone();
        let protected = self
            .cells
            .ids(i)
            .iter()
            .any(|id| self.content.objects[&self.entities[id].kind].protects_ground);
        let p = self.players.get_mut(&id).unwrap();
        // Selected 123.5.1 Player.update requires lastDamage + 500 < currentTime per square.
        let ignored = correcting
            || self.safe
            || protected
            || !p.character.alive
            || p.paused
            || p.departing
            || p.death_pending
            || p.ground_hits
                .get(&i)
                .is_some_and(|previous| time.saturating_sub(*previous) <= 500);
        if ignored && p.controller != Controller::Human {
            return Ok(());
        }
        let damage = p.roll_between(hazard.min, hazard.max);
        if correcting {
            tracing::warn!(
                player = id,
                client_time_ms = time,
                report_x = pos.x,
                report_y = pos.y,
                player_x = p.pos.x,
                player_y = p.pos.y,
                "discarded ground damage awaiting GOTO acknowledgement"
            );
        }
        let raw_damage = damage;
        let flags = p.conditions(self.now);
        let hp_before = p.character.hp;
        let previous = p.ground_hits.get(&i).copied();
        let damage = if ignored {
            0
        } else {
            crate::condition::damage(raw_damage, 0, flags, true)
        };
        if !ignored {
            p.ground_hits
                .retain(|_, previous| time.saturating_sub(*previous) < 1000);
            p.ground_hits.insert(i, time);
            p.take_damage(self.now, damage, 0);
            if p.character.hp == 0 {
                p.mark_dying(id, self.now, hazard.name);
            }
        }
        p.audit_fact(id, &self.name, self.now, "ground", || serde_json::json!({"client_ms":time,"last_move_ms":p.last_move,
            "position":[pos.x,pos.y],"player_position":[p.pos.x,p.pos.y],"ground":ground,"previous_ms":previous,
            "ignored":ignored,"correcting":correcting,"protected":protected,"safe":self.safe,"paused":p.paused,
            "conditions":flags,"raw_damage":raw_damage,"damage":damage,"hp_before":hp_before,"hp_after":p.character.hp}));
        if ignored {
            return Ok(());
        }
        tracing::debug!(
            player = id,
            ground,
            cell = i,
            client_time_ms = time,
            world_time_ms = self.now,
            report_x = pos.x,
            report_y = pos.y,
            player_x = p.pos.x,
            player_y = p.pos.y,
            damage,
            hp = p.character.hp,
            "ground damage committed"
        );
        Ok(())
    }

    pub(super) fn ground_step(&mut self) {
        let actors: Vec<_> = self
            .players
            .iter()
            .filter(|(_, p)| {
                p.controller != Controller::Human
                    && p.character.alive
                    && !p.paused
                    && !p.departing
                    && !p.death_pending
            })
            .filter(|(_, p)| {
                self.map
                    .cell(p.pos.x, p.pos.y)
                    .is_some_and(|c| self.content.hazards.contains_key(&c.ground))
            })
            .map(|(id, p)| (*id, p.pos))
            .collect();
        for (id, pos) in actors {
            if let Err(error) = self.ground_damage(id, self.now as i32, pos) {
                tracing::error!(player=id,%error,"actor ground damage refused");
            }
        }
    }
    /// Compiled UsesBreath (dungeons.xml:1079) read per second like RestoresBreath's dt*speed (behavior.cc:2665-2683).
    pub(super) fn breath_step(&mut self) {
        let Some(rate) = self.uses_breath else { return };
        let drained = |ms: u64| (rate * ms as f64 / 1000.).floor() as i32;
        let drain = drained(self.now) - drained(self.now.saturating_sub(50));
        // No recovered suffocation value: 10 HP per 150 ms is base ocean.rs:754-790 / realm-src HandleOceanTrenchGround.
        let suffocate = self.now.is_multiple_of(150);
        for (id, p) in self.players.iter_mut().filter(|(_, p)| {
            p.character.alive && !p.paused && !p.departing && !p.death_pending && !p.death_started
        }) {
            if p.oxygen > 0 {
                p.oxygen = (p.oxygen - drain).clamp(0, 100);
            } else if suffocate {
                let hp_before = p.character.hp;
                p.take_damage(self.now, 10, 0);
                p.audit_hp(*id, &self.name, self.now, "suffocation", hp_before);
                if p.character.hp == 0 {
                    p.mark_dying(*id, self.now, "suffocation".into());
                }
                tracing::debug!(
                    player = id,
                    hp = p.character.hp,
                    "suffocation damage committed"
                );
            }
        }
    }
}
