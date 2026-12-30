use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Default, Debug, Serialize)]
pub(crate) struct Composition {
    pub phase: u8,
    pub text: String,
    #[serde(skip)]
    pub revision: Option<i32>,
}

#[derive(Debug)]
pub(crate) struct CompositionChanged {
    expected: i32,
    current: i32,
}
impl std::fmt::Display for CompositionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "bot composition inventory changed: expected {}, current {}",
            self.expected, self.current
        )
    }
}
impl std::error::Error for CompositionChanged {}

#[derive(Clone, Default, Debug, Serialize)]
pub(crate) struct Inputs {
    pub composition: Composition,
    pub keys: [i8; 2],
    pub cursor: Option<Pos>,
    pub fire: bool,
    #[serde(skip)]
    pub(crate) preferred_quest: Option<i32>,
    #[serde(skip)]
    pub(crate) unreachable_targets: BTreeMap<i32, u64>,
    #[serde(skip)]
    waypoint: Option<Pos>,
    #[serde(skip)]
    anchor: Option<Pos>,
    pub blocked: Option<Pos>,
    #[serde(skip)]
    desired: Option<Pos>,
    #[serde(skip)]
    tracking_speed: f32,
}
impl Inputs {
    fn translate(&mut self, position: Pos) {
        if let Some(anchor) = self.anchor {
            for point in [&mut self.cursor, &mut self.desired].into_iter().flatten() {
                point.x += position.x - anchor.x;
                point.y += position.y - anchor.y;
            }
        }
        self.anchor = Some(position);
        self.cursor.get_or_insert(position);
    }
    pub(crate) fn release(&mut self) {
        self.keys = [0, 0];
        self.waypoint = None;
        self.desired = None;
        self.fire = false;
    }
    fn bounded(position: Pos, point: Pos) -> Pos {
        let distance = position.distance(point);
        let scale = (5. / distance).min(1.);
        Pos {
            x: position.x + (point.x - position.x) * scale,
            y: position.y + (point.y - position.y) * scale,
        }
    }
    fn observe(&mut self, position: Pos, movement: Option<Pos>, aim: Option<Pos>, reaction: u64) {
        self.translate(position);
        self.blocked = None;
        self.keys = movement.map_or([0, 0], |p| {
            let heading = (p.y - position.y).atan2(p.x - position.x);
            let octant = (heading / std::f32::consts::FRAC_PI_4).round();
            let heading = octant * std::f32::consts::FRAC_PI_4;
            [heading.cos().round() as i8, heading.sin().round() as i8]
        });
        self.waypoint = movement;
        self.desired = aim.map(|point| Self::bounded(position, point));
        self.fire = aim.is_some();
        // Observation cadence already supplies response latency; tracking adds convergence, not another queued reaction.
        self.tracking_speed = 120. / reaction as f32;
        if aim.is_some() && self.cursor.is_none() {
            self.cursor = Some(position);
        }
    }
    pub(crate) fn aim(&mut self, position: Pos, desired: Pos) -> Pos {
        self.translate(position);
        self.desired = Some(Self::bounded(position, desired));
        *self.cursor.get_or_insert(position)
    }
    fn track(&mut self) {
        if let (Some(cursor), Some(desired)) = (&mut self.cursor, self.desired) {
            let distance = cursor.distance(desired);
            if distance > 0. {
                let fraction = (self.tracking_speed * 0.05 / distance).min(1.);
                cursor.x += (desired.x - cursor.x) * fraction;
                cursor.y += (desired.y - cursor.y) * fraction;
            }
        }
    }
    fn movement(&mut self, position: Pos, step: f32) -> Option<Pos> {
        let waypoint = self.waypoint?;
        let [x, y] = self.keys.map(f32::from);
        let length = x.hypot(y);
        if length == 0.
            || position.distance(waypoint) == 0.
            || (waypoint.x - position.x) * x + (waypoint.y - position.y) * y <= 0.
        {
            self.keys = [0, 0];
            self.waypoint = None;
            return None;
        }
        let step = step.min(position.distance(waypoint));
        Some(Pos {
            x: position.x + x / length * step,
            y: position.y + y / length * step,
        })
    }
}
impl Directory {
    pub(crate) fn soak_door(&mut self, id: i32, kind: u16) -> Result<i32> {
        let at = self.location(id)?;
        let world = self.worlds.get_mut(&at).expect("caller's world");
        let pos = world.clear_portal_position(world.players[&id].pos)?;
        let door = world.insert_portal_entity(kind, pos, "soak caller")?;
        world.xml_prepare_portal_actor(door)?;
        world.xml_activate_portal(door)?;
        Ok(door)
    }
    pub(crate) fn submit_bot_chat(&mut self, id: i32, text: String, now: Instant) -> Result<()> {
        let world = self.location(id)?;
        let p = &self.worlds[&world].players[&id];
        ensure!(
            p.controller == Controller::Autonomous && p.active() && p.live_actions_unlocked(),
            "bot chat source is not ready"
        );
        ensure!(
            !text.trim_start().starts_with('/')
                && p.inputs
                    .as_ref()
                    .is_some_and(|input| matches!(input.composition.phase, 1 | 2)
                        && input.composition.text == text),
            "bot Enter does not match its public composition"
        );
        let revision = p
            .inputs
            .as_ref()
            .expect("admitted chat inputs")
            .composition
            .revision
            .context("bot composition has no admitted inventory revision")?;
        ensure!(
            revision == p.character.revision,
            CompositionChanged {
                expected: revision,
                current: p.character.revision
            }
        );
        self.chat(id, text, now)?;
        self.worlds
            .get_mut(&world)
            .expect("chat world admitted")
            .players
            .get_mut(&id)
            .expect("chat player admitted")
            .inputs
            .as_mut()
            .expect("chat inputs admitted")
            .composition = Composition::default();
        Ok(())
    }
}

impl World {
    pub(crate) fn compose_bot_inputs(
        &mut self,
        session: (i32, i32, i32),
        composition: Composition,
    ) -> Result<bool> {
        let p = self
            .players
            .get(&session.0)
            .context("composition player missing")?;
        ensure!(
            (p.character.account, p.character.id) == (session.1, session.2),
            "composition owner replaced"
        );
        let revision = composition
            .revision
            .context("composition has no admitted inventory revision")?;
        if !p.active() || !p.live_actions_unlocked() || revision != p.character.revision {
            return Ok(false);
        }
        self.bot_inputs(session, None, None, 1)?;
        self.players
            .get_mut(&session.0)
            .expect("composition player admitted")
            .inputs
            .as_mut()
            .expect("composition virtual input")
            .composition = composition;
        Ok(true)
    }
    pub(crate) fn bot_inputs(
        &mut self,
        session: (i32, i32, i32),
        movement: Option<Pos>,
        aim: Option<Pos>,
        reaction: u64,
    ) -> Result<()> {
        let (id, account, character) = session;
        ensure!(reaction > 0, "invalid virtual input reaction");
        let p = self
            .players
            .get_mut(&id)
            .context("virtual input player missing")?;
        ensure!(
            p.character.account == account
                && p.character.id == character
                && p.controller == Controller::Autonomous,
            "virtual input identity changed"
        );
        ensure!(
            p.active() && p.live_actions_unlocked(),
            controller("virtual input player is not ready")
        );
        ensure!(
            movement
                .into_iter()
                .chain(aim)
                .all(|point| point.x.is_finite()
                    && point.y.is_finite()
                    && p.pos.distance(point).is_finite()),
            "nonfinite virtual input point"
        );
        p.bot_goal = None;
        p.bot_aim = None;
        let inputs = p.inputs.get_or_insert_with(Inputs::default);
        let composing = inputs.composition.phase != 0;
        inputs.observe(
            p.pos,
            movement.filter(|_| !composing),
            aim.filter(|_| !composing),
            reaction,
        );
        Ok(())
    }
    pub(super) fn step_bot_inputs(&mut self, id: i32) {
        let p = self
            .players
            .get_mut(&id)
            .expect("virtual input player missing");
        if p.inputs.is_none()
            && p.controller == Controller::Autonomous
            && p.active()
            && p.live_actions_unlocked()
        {
            p.inputs = Some(Inputs::default());
        }
        let unlocked = p.live_actions_unlocked();
        let Some(input) = &mut p.inputs else {
            return;
        };
        if p.paused {
            return;
        }
        if p.controller != Controller::Autonomous
            || !p.character.alive
            || p.death_pending
            || p.departing
            || p.persistence_failure.is_some()
        {
            *input = Inputs::default();
            p.bot_aim = None;
            return;
        }
        input.translate(p.pos);
        if !unlocked {
            input.release();
            input.composition = Composition::default();
            p.bot_aim = None;
            return;
        }
        input.track();
        let ground = self
            .map
            .cell(p.pos.x, p.pos.y)
            .expect("player inside map")
            .ground;
        let step = p
            .speed(&self.content, self.now)
            .expect("valid player equipment")
            * self.content.grounds[&ground]
            * 50.;
        let p = self.players.get_mut(&id).unwrap();
        let from = p.pos;
        let destination = p.inputs.as_mut().unwrap().movement(from, step);
        if let Some(destination) = destination
            && let Err(error) = match self.slide(from, destination) {
                stuck if stuck.distance(from) <= 0.001 && destination.distance(from) > 0.001 => {
                    Err(anyhow::anyhow!("no free axis toward held keys"))
                }
                resolved => self.move_to(id, resolved, self.now as i32),
            }
        {
            let input = self.players.get_mut(&id).unwrap().inputs.as_mut().unwrap();
            input.keys = [0, 0];
            input.waypoint = None;
            input.blocked = Some(destination);
            tracing::debug!(player=id,%error,"virtual held movement blocked");
        }
        let p = self.players.get_mut(&id).unwrap();
        p.inputs.as_mut().unwrap().translate(p.pos);
        let input = p.inputs.as_ref().unwrap();
        p.bot_aim = input
            .cursor
            .filter(|_| input.fire && p.conditions(self.now) & crate::content::STUNNED == 0)
            .map(|point| (point.y - p.pos.y).atan2(point.x - p.pos.x));
    }
    // The 2012 client's Player._u0: 0.4-tile substeps, each resolved against the starting position.
    fn slide(&self, from: Pos, to: Pos) -> Pos {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let substep = 0.4 / dx.abs().max(dy.abs());
        let (mut point, mut remaining) = (from, 1f32);
        while remaining > 0. {
            let fraction = substep.min(remaining);
            let next = Pos {
                x: point.x + dx * fraction,
                y: point.y + dy * fraction,
            };
            point = self.clamp_step(from, next);
            remaining -= fraction;
        }
        point
    }
    // The 2012 client's Player._A_y: clamp to the half-cell edge, then slide along the axis that overshot more.
    fn clamp_step(&self, from: Pos, to: Pos) -> Pos {
        let crosses =
            |a: f32, b: f32| (a % 0.5 == 0. && a != b) || (a * 2.).floor() != (b * 2.).floor();
        let (cross_x, cross_y) = (crosses(from.x, to.x), crosses(from.y, to.y));
        if !cross_x && !cross_y || self.player_position_valid(Some(from), to) {
            return to;
        }
        let edge = |a: f32, b: f32| {
            let edge = (a.max(b) * 2.).floor() / 2.;
            edge - if edge.floor() > a.floor() { 0.01 } else { 0. }
        };
        let (edge_x, edge_y) = (edge(from.x, to.x), edge(from.y, to.y));
        let keep_x = Pos { x: to.x, y: edge_y };
        let keep_y = Pos { x: edge_x, y: to.y };
        if !cross_x {
            return keep_x;
        }
        if !cross_y {
            return keep_y;
        }
        let slides = if (to.x - edge_x).abs() > (to.y - edge_y).abs() {
            [keep_x, keep_y]
        } else {
            [keep_y, keep_x]
        };
        slides
            .into_iter()
            .find(|&slide| self.player_position_valid(Some(from), slide))
            .unwrap_or(Pos {
                x: edge_x,
                y: edge_y,
            })
    }
}
