use super::*;

#[cfg(test)]
thread_local! {
    pub(super) static COLLISION_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

enum GeometryUse {
    Placement,
    Birth,
    Movement { id: i32, from: Pos },
}

fn grants_ground(
    definition: &crate::content::game::Definition,
    states: impl IntoIterator<Item = u32>,
    ground: u8,
) -> bool {
    states
        .into_iter()
        .flat_map(|id| definition.states[id as usize].behaviors.iter())
        .filter(|b| b.kind == K::StayInTerrain)
        .filter_map(|b| match value(b, F::Terrain) {
            Some(Value::Grounds(gs)) => Some(gs),
            _ => None,
        })
        .any(|grounds| grounds.contains(&ground))
}
impl World {
    pub(crate) fn xml_placeable(
        &self,
        kind: u16,
        pos: Pos,
        ignored: &[i32],
        ground: Option<u8>,
    ) -> Result<bool> {
        self.xml_geometry(kind, pos, GeometryUse::Placement, ignored, ground)
    }
    pub(super) fn xml_birth_placeable(&self, kind: u16, pos: Pos, ignored: &[i32]) -> Result<bool> {
        self.xml_geometry(kind, pos, GeometryUse::Birth, ignored, None)
    }
    pub(super) fn xml_npc_walkable(&self, scope: Scope, pos: Pos) -> Result<bool> {
        self.xml_motion_walkable(self.xml_scope(scope)?, pos)
    }
    pub(super) fn xml_motion_walkable(&self, actor: &Entity, pos: Pos) -> Result<bool> {
        self.xml_geometry(
            actor.kind,
            pos,
            GeometryUse::Movement {
                id: actor.id,
                from: actor.pos,
            },
            &[actor.id],
            None,
        )
    }
    pub(super) fn xml_teleport_endpoint(&self, scope: Scope, pos: Pos) -> Result<bool> {
        ensure!(
            pos.x.is_finite() && pos.y.is_finite(),
            "nonfinite Shadow teleport endpoint"
        );
        if !self.xml_npc_walkable(scope, pos)? {
            return Ok(false);
        }
        let actor = self.xml_scope(scope)?;
        let mut programs = Vec::new();
        if self.xml.unstarted.contains(&actor.id) {
            let d = self.xml_declared_admission(actor.kind, "Shadow initial environment")?;
            programs.push((d, super::interest::initial_states(d)));
        }
        for (activation, states) in self.xml_activations(actor.id) {
            let d = self
                .xml_program(*activation)
                .context("Shadow active environment program absent")?;
            programs.push((d.as_ref(), states.iter().copied().collect()));
        }
        for (d, states) in programs {
            for b in states
                .into_iter()
                .flat_map(|s| &d.states[s as usize].behaviors)
            {
                if b.kind == K::StayAbove {
                    if !super::admission::stay_above_applies(self.xml.domain, b)? {
                        continue;
                    }
                    let altitude = self
                        .map
                        .elevation_at(pos.x, pos.y)
                        .context("Shadow endpoint missing active source elevation")?;
                    if f64::from(altitude) < n(b, F::MinAltitude) {
                        return Ok(false);
                    }
                } else if b.kind == K::StayInTerrain
                    && !self.xml_terrain_matches(b, pos, actor.kind)?
                {
                    return Ok(false);
                } else if b.kind == K::Walk {
                    let Some(Value::Grounds(grounds)) = value(b, F::GroundTypes) else {
                        bail!("Shadow active Walk ground types absent")
                    };
                    if !grounds.contains(
                        &self
                            .map
                            .cell(pos.x, pos.y)
                            .context("Shadow endpoint outside map")?
                            .ground,
                    ) {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
    fn xml_geometry(
        &self,
        kind: u16,
        pos: Pos,
        usage: GeometryUse,
        ignored: &[i32],
        ground: Option<u8>,
    ) -> Result<bool> {
        if !pos.x.is_finite() || !pos.y.is_finite() {
            return Ok(false);
        }
        let Some(cell) = self.map.cell(pos.x, pos.y) else {
            return Ok(false);
        };
        // Corpse loot shares its tile with scenery and other containers without occupying it.
        if matches!(usage, GeometryUse::Placement) && LOOT_BAGS.contains(&kind) {
            return Ok(true);
        }
        let ground = ground.unwrap_or(cell.ground);
        let ground_speed = self
            .content
            .grounds
            .get(&ground)
            .with_context(|| format!("native geometry references absent ground {ground}"))?;
        if self.content.void_grounds.contains(&ground) {
            return Ok(false);
        }
        let object = self.content.get(kind)?;
        let definition = self.xml_game().definitions.get(&kind);
        let is_npc = definition.is_some_and(|d| d.disposition == Disposition::Active);
        if *ground_speed <= 0. && !object.flying {
            let initial_grant = || {
                definition.is_some_and(|d| {
                    grants_ground(
                        d,
                        std::iter::successors(Some(d.root), |id| {
                            d.states[*id as usize].children.first().copied()
                        }),
                        ground,
                    )
                })
            };
            let allowed = match usage {
                // Authored placement can deliberately put stationary guns or encounter anchors on NoWalk.
                GeometryUse::Placement => true,
                GeometryUse::Birth => {
                    !object.enemy
                        || object.static_object
                        // Actors can spawn into their declared terrain before entering the movement state.
                        || definition.is_some_and(|d| grants_ground(d, d.states.iter().map(|s| s.id), ground))
                }
                GeometryUse::Movement { id, .. } => {
                    (self.xml.unstarted.contains(&id) && initial_grant())
                        || self.xml_activations(id).any(|(activation, states)| {
                            self.xml_program(*activation)
                                .is_some_and(|d| grants_ground(d, states.iter().copied(), ground))
                        })
                }
            };
            if !allowed {
                return Ok(false);
            }
        }
        // Short steps must be able to leave a solid cell the actor already occupies.
        let existing_overlap = matches!(usage, GeometryUse::Movement { from, .. }
            if from.x.floor() == pos.x.floor() && from.y.floor() == pos.y.floor());
        let clear_of = |e: &Entity| {
            #[cfg(test)]
            COLLISION_VISITS.set(COLLISION_VISITS.get() + 1);
            if ignored.contains(&e.id) {
                return true;
            }
            let o = &self.content.objects[&e.kind];
            // A corpse in terminal custody is leaving; its reservation must not deadlock neighbours' publications.
            (!e.reserved || self.xml.terminal_leases.contains_key(&e.id))
                && (existing_overlap
                    || !if is_npc {
                        o.enemy_occupy_square || o.full_occupy
                    } else {
                        o.blocks
                    })
        };
        // Crowded tiles can hold thousands of nonblocking enemies; only solids and reservations affect motion.
        Ok(if matches!(usage, GeometryUse::Movement { .. }) {
            let cell = pos.y as usize * self.map.width as usize + pos.x as usize;
            self.cells
                .obstructions(cell)
                .map(|id| &self.entities[&id])
                .all(clear_of)
        } else {
            self.entities_at(pos).all(clear_of)
        })
    }
}
