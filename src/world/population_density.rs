use super::*;
use rand::distributions::{Distribution, WeightedIndex};

const GODLANDS_AREA_SIZE: f32 = 80.;

fn godlands_area(pos: Pos) -> (i32, i32) {
    (
        (pos.x / GODLANDS_AREA_SIZE) as i32,
        (pos.y / GODLANDS_AREA_SIZE) as i32,
    )
}

#[derive(Default)]
pub(super) struct Region {
    pub(super) target: usize,
    sites: Vec<Pos>,
    kinds: Vec<u16>,
}

impl World {
    pub(super) fn realm_rules(&self) -> Result<&crate::content::game::RealmRules> {
        self.xml_game().realm_rules()
    }
    pub(super) fn population_habitat(&self, kind: u16) -> Result<u8> {
        self.xml_game()
            .definitions
            .get(&kind)
            .and_then(|d| d.population.terrain)
            .with_context(|| format!("Realm population {kind:#x} lacks linked Terrain"))
    }
    pub(super) fn population_placement(
        &self,
        kind: u16,
    ) -> Result<(Option<Arc<crate::content::game::CampRule>>, usize)> {
        let definition = self.xml_declared_admission(kind, "ordinary placement")?;
        let camp = self.realm_rules()?.camps.get(&kind).cloned();
        if let Some(camp) = &camp {
            for role in &camp.roles {
                self.xml_raw_admission(role.kind)?;
            }
        }
        let authored = camp.as_ref().map_or(1, |c| c.size());
        // Reserve space for immediate live minions, not empty population slots or per-kind caps.
        let footprint = authored + self.xml_ordinary_footprint(definition);
        Ok((camp, footprint))
    }
    pub(super) fn configure_population(&mut self) -> Result<()> {
        ensure!(
            self.population.is_empty(),
            "cannot reconfigure a live population"
        );
        let density = self.realm_rules()?.density.clone();
        let roots: Vec<_> = self
            .xml_game()
            .definitions
            .values()
            .filter_map(|d| {
                let r = &d.population;
                let terrain = r.terrain?;
                (self.content.objects[&d.kind].enemy
                    && r.weight.is_some_and(|w| w > 0.)
                    && r.per_world_max.is_none())
                .then_some((d.kind, terrain))
            })
            .collect();
        for &(kind, _) in &roots {
            self.xml_raw_admission(kind)?;
        }
        self.population_regions = std::array::from_fn(|_| Region::default());
        let mut area = [0usize; 13];
        for (i, cell) in self.map.cells.iter().enumerate() {
            let terrain = cell.terrain as usize;
            ensure!(terrain < area.len(), "unsupported Realm terrain {terrain}");
            if terrain == 0 {
                continue;
            }
            area[terrain] += 1;
            let pos = Pos {
                x: (i % self.map.width as usize) as f32 + 0.5,
                y: (i / self.map.width as usize) as f32 + 0.5,
            };
            if cell.object.is_none() && self.walkable(pos) && self.outside_setpieces(pos) {
                self.population_regions[terrain].sites.push(pos);
            }
        }
        for (kind, terrain) in roots {
            self.xml_declared_admission(kind, "density population")?;
            self.population_regions[terrain as usize].kinds.push(kind);
        }
        for (terrain, area) in area.into_iter().enumerate().skip(1) {
            let region = &mut self.population_regions[terrain];
            // Only the farmed Godlands need full density; the selected ratio retains the other habitats.
            let divisor = density.divisors[terrain - 1] as usize;
            region.target = if terrain == 1 {
                area / divisor
            } else {
                area * density.numerator as usize / (divisor * density.denominator as usize)
            };
            ensure!(
                region.target == 0 || !region.sites.is_empty() && !region.kinds.is_empty(),
                "terrain {terrain} lacks population sites or species"
            );
            tracing::info!(
                terrain,
                area,
                target = region.target,
                sites = region.sites.len(),
                species = region.kinds.len(),
                "Realm population reconstruction configured"
            );
        }
        Ok(())
    }
    pub(super) fn populate_realm_population(&mut self) -> Result<()> {
        self.configure_population()?;
        for terrain in 1..=12 {
            self.fill_population(terrain, 0)?;
        }
        Ok(())
    }
    pub(super) fn mark_population(&mut self, id: i32, slot: usize) -> Result<()> {
        ensure!(
            self.population[slot].entity == Some(id),
            "population registration lost slot ownership"
        );
        let terrain = self.population_terrain(&self.population[slot]);
        ensure!((1..=12).contains(&terrain), "invalid population origin");
        let entity = self
            .entities
            .get_mut(&id)
            .context("population entity missing")?;
        ensure!(
            entity.population_slot.is_none(),
            "population entity registered twice"
        );
        ensure!(
            entity.quest.is_none(),
            "ordinary population cannot own a scripted quest"
        );
        ensure!(
            self.non_population_ids.remove(&id),
            "population actor missing from allocation index"
        );
        entity.population_slot = Some(slot);
        self.population_counts[terrain as usize] += 1;
        Ok(())
    }
    // Source minions and death releases may outlive the parent that admitted them.
    pub(super) fn population_origin(&self, entity: &Entity) -> Option<u8> {
        entity
            .population_slot
            .map(|slot| self.population_terrain(&self.population[slot]))
            .or_else(|| self.population_children.get(&entity.id).copied())
    }
    pub(super) fn mark_population_child(&mut self, id: i32, terrain: Option<u8>) {
        if let Some(terrain) = terrain
            && self.content.objects[&self.entities[&id].kind].enemy
        {
            assert!(self.entities[&id].population_slot.is_none());
            assert!(self.population_children.insert(id, terrain).is_none());
        }
    }
    pub(super) fn place_population_solo(&mut self, kind: u16, pos: Pos) -> Result<i32> {
        let entity = self.spawn_entity(kind, pos, vec![])?;
        let slot = self.population.len();
        self.population.push(Spawn {
            kind,
            pos,
            entity: Some(entity),
            camp: None,
        });
        self.mark_population(entity, slot)?;
        Ok(entity)
    }
    pub(super) fn sample_population_group(&mut self, kind: u16) -> usize {
        match self.xml_game().definitions[&kind].population.group {
            None => 1,
            Some(group) => {
                let u: f64 = self.rng.gen_range(f64::EPSILON..1.);
                let angle: f64 = self.rng.gen_range(0.0..std::f64::consts::TAU);
                let n = group.mean as f64
                    + group.deviation as f64 * (-2. * u.ln()).sqrt() * angle.sin();
                (n as usize).clamp(group.min, group.max)
            }
        }
    }
    fn spawn_population_group(&mut self, terrain: u8, kind: u16) -> Result<usize> {
        self.xml_raw_admission(kind)?;
        let (family, footprint) = self.population_placement(kind)?;
        let roots = self.sample_population_group(kind);
        let center = *self.population_regions[terrain as usize]
            .sites
            .choose(&mut self.rng)
            .context("population has no candidate site")?;
        let mut groups = Vec::with_capacity(roots);
        let mut occupied = Vec::new();
        for root in 0..roots {
            let mut layout = None;
            for _ in 0..if root == 0 { 1 } else { 32 } {
                let pos = if root == 0 {
                    center
                } else {
                    Pos {
                        x: center.x + self.rng.gen_range(-5.0..5.0),
                        y: center.y + self.rng.gen_range(-5.0..5.0),
                    }
                };
                if !self.family_ground(pos, terrain)
                    || occupied.iter().any(|q: &Pos| q.distance(pos) < 0.75)
                {
                    continue;
                }
                let positions = self.family_layout(pos, terrain, footprint, &occupied);
                if let Some(positions) = positions
                    && positions.iter().all(|pos| self.outside_player_view(*pos))
                {
                    layout = Some(positions);
                    break;
                }
            }
            let Some(positions) = layout else {
                return Ok(0);
            };
            occupied.extend(positions.iter().copied());
            groups.push(positions);
        }
        for positions in groups {
            match &family {
                Some(family) => self.place_camp(family.clone(), terrain, positions)?,
                None => {
                    let pos = positions[0];
                    self.place_population_solo(kind, pos)?;
                }
            }
        }
        Ok(roots)
    }
    fn fill_population(&mut self, terrain: u8, moved: usize) -> Result<()> {
        let target = self.population_regions[terrain as usize].target;
        let kinds = self.population_regions[terrain as usize].kinds.clone();
        let counted = self.oryx_counted(terrain);
        let needed = target.saturating_sub(counted.len()).max(moved);
        let (mut roots, mut refused, mut stalled, mut groups) = (0, 0, 0, 0);
        let game = self
            .content
            .game
            .as_ref()
            .context("population requires linked GameData")?
            .clone();
        let weights: Vec<f32> = kinds
            .iter()
            .map(|kind| {
                game.definitions[kind]
                    .population
                    .weight
                    .expect("validated spawn weight") as f32
            })
            .collect();
        let total = (counted.len() + needed) as f32 / weights.iter().sum::<f32>();
        let mut deficits: Vec<f32> = kinds
            .iter()
            .zip(&weights)
            .map(|(kind, weight)| {
                let current = counted
                    .iter()
                    .filter(|id| self.entities.get(id).is_some_and(|e| e.kind == *kind))
                    .count();
                total * weight - current as f32
            })
            .collect();
        while roots < needed && stalled < 128 {
            // SpawnProb's original selector is lost; relative XML weights are an explicit reconstruction choice.
            // Live: weighted refills replaced only killed gods, so unkilled Rock Bots grew 1%→13% in an hour; refill each kind's deficit instead.
            let index = WeightedIndex::new(deficits.iter().map(|d| d.max(0.)))
                .with_context(|| {
                    format!("terrain {terrain} has no population deficit for {roots}/{needed} roots: {deficits:?}")
                })?
                .sample(&mut self.rng);
            let kind = kinds[index];
            match self.spawn_population_group(terrain, kind)? {
                0 => {
                    refused += 1;
                    stalled += 1;
                }
                placed => {
                    roots += placed;
                    deficits[index] -= placed as f32;
                    groups += 1;
                    stalled = 0;
                }
            }
        }
        tracing::info!(
            terrain,
            target,
            needed,
            roots,
            bodies = self.population_count(terrain),
            groups,
            refused,
            "Realm ordinary population allocated"
        );
        ensure!(
            roots >= needed,
            "terrain {terrain} cannot fill population: {roots}/{needed} roots after {stalled} consecutive refusals"
        );
        Ok(())
    }
    fn compact_population(&mut self) -> Result<()> {
        let mut old: Vec<_> = std::mem::take(&mut self.population)
            .into_iter()
            .map(Some)
            .collect();
        let mut slots = vec![usize::MAX; old.len()];
        let mut camps = vec![usize::MAX; self.camps.len()];
        for (index, mut camp) in std::mem::take(&mut self.camps).into_iter().enumerate() {
            let range = camp.start..camp.start + camp.family.size();
            if !range
                .clone()
                .any(|i| old[i].as_ref().expect("camp slot missing").entity.is_some())
            {
                continue;
            }
            let new_camp = self.camps.len();
            camps[index] = new_camp;
            camp.start = self.population.len();
            for i in range {
                let mut slot = old[i].take().context("population camp ranges overlap")?;
                let new_slot = self.population.len();
                slot.camp = Some(new_camp);
                slots[i] = new_slot;
                if let Some(id) = slot.entity {
                    let entity = self
                        .entities
                        .get_mut(&id)
                        .context("live population member missing")?;
                    entity.camp = Some(new_camp);
                    entity.population_slot = Some(new_slot);
                }
                self.population.push(slot);
            }
            self.camps.push(camp);
        }
        for (i, slot) in old.into_iter().enumerate() {
            if let Some(slot) = slot
                && slot.camp.is_none()
                && let Some(id) = slot.entity
            {
                slots[i] = self.population.len();
                self.entities
                    .get_mut(&id)
                    .context("live solo missing")?
                    .population_slot = Some(slots[i]);
                self.population.push(slot);
            }
        }
        Ok(())
    }
    pub(super) fn repopulate(&mut self) -> Result<()> {
        if self.population.is_empty() && self.population_regions.iter().all(|r| r.target == 0) {
            return Ok(());
        }
        if self.now >= self.population_next {
            self.population_next = self.now + 60000;
            self.compact_population()?;
            let recalled = self.recall_godlands_strays();
            let (offspring, retired_offspring) = self.trim_godlands_offspring();
            // Each terrain only fills or culls its own slots, so one pass serves all twelve checks.
            let counts = self.oryx_counts();
            let mut areas = BTreeMap::new();
            if !self.godland_tiles.is_empty() {
                // Live: a day-old Realm counted its full 374 Godlands roots, yet farmers crossing 35 of 45 areas met 14 gods in 25 minutes.
                let on = |pos: Pos| self.godland_tiles.contains(&(pos.x as i16, pos.y as i16));
                let counted = self.oryx_counted(1);
                let gods: Vec<_> = self
                    .content
                    .objects
                    .iter()
                    .filter(|(_, o)| o.god && o.terrain == 1)
                    .flat_map(|(&kind, _)| self.entities.of_kind(kind))
                    .map(|e| e.pos)
                    .collect();
                for &pos in gods.iter().filter(|pos| on(**pos)) {
                    *areas.entry(godlands_area(pos)).or_insert(0) += 1;
                }
                // Kithio counts minions toward their host's terrain; ours don't, so log children whose parent is gone (player-killed hosts, breeding offspring).
                let mut unparented_children = BTreeMap::<&str, usize>::new();
                for (&id, _) in self.population_children.iter().filter(|(_, t)| **t == 1) {
                    if let Some(e) = self.entities.get(&id)
                        && (*e.parent).is_none_or(|p| !self.entities.contains_key(&p))
                    {
                        *unparented_children
                            .entry(&self.content.objects[&e.kind].name)
                            .or_insert(0) += 1;
                    }
                }
                let mut kinds = BTreeMap::<&str, usize>::new();
                for e in counted.iter().filter_map(|id| self.entities.get(id)) {
                    *kinds
                        .entry(&self.content.objects[&e.kind].name)
                        .or_insert(0) += 1;
                }
                tracing::info!(
                    target = self.population_regions[1].target,
                    counted = counted.len(),
                    counted_on_godlands = counted
                        .iter()
                        .filter(|id| self.entities.get(id).is_some_and(|e| on(e.pos)))
                        .count(),
                    gods = gods.len(),
                    gods_on_godlands = areas.values().sum::<usize>(),
                    gods_in_player_view = gods
                        .iter()
                        .filter(|pos| !self.outside_player_view(**pos))
                        .count(),
                    recalled,
                    offspring,
                    retired_offspring,
                    ?areas,
                    ?kinds,
                    ?unparented_children,
                    player_areas = ?self
                        .players
                        .values()
                        .map(|p| godlands_area(p.pos))
                        .collect::<BTreeSet<_>>(),
                    "Godlands population census"
                );
            }
            for terrain in 1..=12 {
                let target = self.population_regions[terrain as usize].target;
                // Kithio culls above 150% and refills below 75%: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/Oryx.cs#L298-L357
                let counted = counts[terrain as usize];
                // Owner chose 125% for the Godlands (Dec 7 2026): 125–150% density drove tick misses on the 2-vCPU host.
                let overgrown = if terrain == 1 {
                    counted * 4 > target * 5
                } else {
                    counted * 2 > target * 3
                };
                if overgrown {
                    self.cull_population(terrain, &areas, None);
                    continue;
                }
                let mut moved = 0;
                if terrain == 1 && !areas.is_empty() {
                    // Kithio has no redistribution; local breeding + offscreen births pile the quota beside lingering groups (live Dec 8: 285 of 400 gods in one area).
                    let sites = &self.population_regions[1].sites;
                    let site_areas: BTreeSet<_> = sites.iter().map(|&p| godlands_area(p)).collect();
                    ensure!(
                        !site_areas.is_empty(),
                        "Godlands gods stand in {} areas without Godlands sites",
                        areas.len()
                    );
                    let share = areas.values().sum::<usize>().div_ceil(site_areas.len());
                    let crowded: BTreeSet<_> = areas
                        .iter()
                        .filter(|&(_, &n)| n > 4 * share)
                        .map(|(&area, _)| area)
                        .collect();
                    let excess = crowded.iter().map(|a| areas[a] - 4 * share).sum();
                    if excess > 0 {
                        moved = self.cull_population(1, &areas, Some((&crowded, excess)));
                        tracing::info!(crowded_areas = ?crowded, moved, share, "Godlands redistributed");
                    }
                }
                // Owner chose to top up heavily farmed Godlands on every check instead of Kithio's 75%.
                if moved > 0 || counted * 4 < target * 3 || terrain == 1 && counted < target {
                    self.fill_population(terrain, moved)?;
                }
            }
        }
        self.reproduce_active()?;
        self.repopulate_families()
    }
    // Recovered mountains.xml admits gods by SpawnProb, not their MakeMinions dependents.
    // In other habitats, eager camp members still count after their leader wakes or dies.
    fn oryx_counts_slot(&self, terrain: u8, i: usize, slot: &Spawn) -> bool {
        slot.camp.is_none_or(|camp| {
            let start = self.camps[camp].start;
            i == start
                || terrain != 1
                    && self.population[start]
                        .entity
                        .and_then(|id| self.entities.get(&id))
                        .is_none_or(|leader| leader.activated.is_some())
        })
    }
    pub(super) fn oryx_counted(&self, terrain: u8) -> Vec<i32> {
        let mut counted: Vec<_> = self
            .population
            .iter()
            .enumerate()
            .filter(|(i, slot)| {
                self.population_terrain(slot) == terrain && self.oryx_counts_slot(terrain, *i, slot)
            })
            .filter_map(|(_, slot)| slot.entity)
            .collect();
        if terrain != 1 {
            counted.extend(
                self.population_children
                    .iter()
                    .filter_map(|(&id, &origin)| (origin == terrain).then_some(id)),
            );
        }
        counted
    }
    pub(super) fn oryx_counts(&self) -> [usize; 13] {
        let mut counts = [0; 13];
        for &terrain in self
            .population_children
            .values()
            .filter(|&&terrain| terrain != 1)
        {
            counts[terrain as usize] += 1;
        }
        for (i, slot) in self.population.iter().enumerate() {
            if slot.entity.is_some() {
                let terrain = self.population_terrain(slot);
                if self.oryx_counts_slot(terrain, i, slot) {
                    counts[terrain as usize] += 1;
                }
            }
        }
        counts
    }
    /// Live: gods lured off the Godlands still filled its quota; two hours into a Realm a third of them stood elsewhere.
    /// A stray leaves once nobody can see it, and the same check restocks the Godlands itself.
    pub(super) fn recall_godlands_strays(&mut self) -> usize {
        let strays: Vec<_> = self
            .oryx_counted(1)
            .into_iter()
            .chain(
                self.population_children
                    .iter()
                    .filter_map(|(&id, &terrain)| (terrain == 1).then_some(id)),
            )
            .filter(|id| {
                let e = &self.entities[id];
                !e.reserved
                    && self
                        .map
                        .cell(e.pos.x, e.pos.y)
                        .is_none_or(|c| c.terrain != 1)
                    && self.outside_player_view(e.pos)
            })
            .collect();
        for id in &strays {
            self.remove_entity(*id);
        }
        strays.len()
    }
    fn trim_godlands_offspring(&mut self) -> (usize, usize) {
        let target = self.population_regions[1].target;
        let offspring = self
            .population_children
            .values()
            .filter(|&&terrain| terrain == 1)
            .count();
        // Use Oryx's 50% cull headroom as a separate reserve, without removing live broods or visible survivors.
        let excess = offspring.saturating_sub(target / 2);
        if target == 0 || excess == 0 {
            return (offspring, 0);
        }
        let retired: Vec<_> = self
            .population_children
            .iter()
            .filter_map(|(&id, &terrain)| {
                if terrain != 1 {
                    return None;
                }
                let e = &self.entities[&id];
                (!e.reserved
                    && e.parent
                        .is_none_or(|parent| !self.entities.contains_key(&parent))
                    && self.outside_player_view(e.pos)
                    && !self.xml_terminal_custody(id))
                .then_some(id)
            })
            .take(excess)
            .collect();
        for &id in &retired {
            self.remove_entity(id);
        }
        (offspring - retired.len(), retired.len())
    }
    /// `crowded` restricts the cull to offscreen gods in those areas and retires the given count instead of the overgrowth.
    pub(super) fn cull_population(
        &mut self,
        terrain: u8,
        areas: &BTreeMap<(i32, i32), usize>,
        crowded: Option<(&BTreeSet<(i32, i32)>, usize)>,
    ) -> usize {
        let mut counted = self.oryx_counted(terrain);
        // Allocation order erases old, untouched groups first.
        counted.shuffle(&mut self.rng);
        if terrain == 1 && !areas.is_empty() {
            // Kithio leaves cull order unspecified (Oryx.cs:298–357), so rank offscreen, crowded and far gods first.
            let mut ranks: Vec<_> = counted
                .into_iter()
                .map(|id| {
                    let pos = self.entities[&id].pos;
                    let nearest = self
                        .players
                        .values()
                        .map(|p| p.pos.distance(pos))
                        .fold(f32::INFINITY, f32::min);
                    let offscreen = nearest >= PLAYER_VIEW_RADIUS;
                    let crowd = offscreen.then(|| areas.get(&godlands_area(pos))).flatten();
                    (id, offscreen, crowd, nearest)
                })
                .collect();
            ranks.sort_by(|a, b| {
                b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then_with(|| {
                    if a.1 && b.1 {
                        b.3.total_cmp(&a.3)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
            });
            counted = ranks.into_iter().map(|(id, _, _, _)| id).collect();
        }
        let excess = crowded.map_or_else(
            || counted.len() - self.population_regions[terrain as usize].target,
            |(_, excess)| excess,
        );
        // Only bodies without a player within 10 tiles leave, so active areas keep their regrowth.
        // Breeding causes the overgrowth; culling species that cannot breed back would let them die out.
        let rules = &self
            .realm_rules()
            .expect("configured population")
            .reproduction;
        let culled: Vec<_> = counted
            .into_iter()
            .filter(|id| {
                let e = &self.entities[id];
                !e.reserved
                    && rules.contains_key(&e.kind)
                    && self.players.values().all(|p| p.pos.distance(e.pos) >= 10.)
                    && crowded.is_none_or(|(areas, _)| {
                        areas.contains(&godlands_area(e.pos)) && self.outside_player_view(e.pos)
                    })
            })
            .take(excess)
            .collect();
        let mut detached = Vec::with_capacity(culled.len());
        let mut detach = |world: &mut Self, id| {
            world.detach_entity(id);
            detached.push(id);
        };
        for &id in &culled {
            let Some(e) = self.entities.get(&id) else {
                continue;
            };
            // A never-active leader takes its uncounted, not-yet-summoned family with it.
            if let Some(camp) = e.camp
                && e.activated.is_none()
                && self.camps[camp].start
                    == e.population_slot.expect("population body lacks its slot")
            {
                let family: Vec<_> = self.camp_members(camp).map(|e| e.id).collect();
                for member in family {
                    detach(self, member);
                }
            } else {
                // Kithio Spawn gives minions their host's terrain, so the same sweep culls them (Spawn.cs:46,60; Oryx.cs:323-338).
                // Uncounted Godlands minions therefore leave with their god instead of idling as orphans.
                let minions: Vec<_> = self
                    .child_entities(id)
                    .filter(|c| {
                        terrain == 1
                            && !c.reserved
                            && !self.xml_terminal_custody(c.id)
                            && self.players.values().all(|p| p.pos.distance(c.pos) >= 10.)
                    })
                    .map(|c| c.id)
                    .collect();
                for minion in minions {
                    detach(self, minion);
                }
                detach(self, id);
            }
        }
        self.xml_forget(&mut detached);
        tracing::info!(
            terrain,
            culled = culled.len(),
            detached = detached.len(),
            counted = self.oryx_counted(terrain).len(),
            bodies = self.population_count(terrain),
            "Realm ordinary population culled"
        );
        culled.len()
    }
}

#[cfg(test)]
#[test]
fn gods_lured_off_the_godlands_leave_once_nobody_sees_them() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    for cell in &mut Arc::make_mut(&mut world.map).cells {
        cell.terrain = 1;
    }
    let pos = world.players[&player].pos;
    let far = |offset: f32| Pos {
        x: if pos.x < 16. { 30.5 } else { 1.5 },
        y: if pos.y < 16. {
            30.5 - offset
        } else {
            1.5 + offset
        },
    };
    let (lured, home, watched) = (
        far(0.),
        far(4.),
        Pos {
            x: pos.x + 3.,
            y: pos.y,
        },
    );
    assert!(lured.distance(pos) >= PLAYER_VIEW_RADIUS && home.distance(pos) >= PLAYER_VIEW_RADIUS);
    let lured_id = world.place_population_solo(0x6d8, lured)?;
    for spot in [home, watched] {
        world.place_population_solo(0x6d8, spot)?;
    }
    for spot in [lured, watched] {
        let i = spot.y as usize * world.map.width as usize + spot.x as usize;
        Arc::make_mut(&mut world.map).cells[i].terrain = 2;
    }
    world.set_entity_reserved(lured_id, true).unwrap();
    assert_eq!(
        world.recall_godlands_strays(),
        0,
        "recall must leave terminal custody intact"
    );
    world.set_entity_reserved(lured_id, false).unwrap();
    assert_eq!(world.recall_godlands_strays(), 1);
    let left: Vec<_> = world
        .oryx_counted(1)
        .iter()
        .map(|id| world.entities[id].pos)
        .collect();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|p| p.distance(lured) > 1.));
    Ok(())
}

#[cfg(test)]
#[test]
fn slime_death_births_count_against_ordinary_replenishment() -> Result<()> {
    let (mut world, _) = movement_tests::fixture(0x18, false);
    let kind = 0x20e;
    let terrain = world.population_habitat(kind)?;
    let pos = Pos { x: 30.5, y: 30.5 };
    Arc::make_mut(&mut world.map).cells[30 * 32 + 30].terrain = terrain;
    let region = &mut world.population_regions[terrain as usize];
    region.target = 1;
    region.kinds = vec![kind];
    region.sites = vec![pos];
    let root = world.place_population_solo(kind, pos)?;
    world.defeat_entity(root)?;
    xml::tests::drain_events(&mut world)?;
    assert!(!world.entities.contains_key(&root));
    let children = world.oryx_counted(terrain);
    assert_eq!(children.len(), 4, "source split survives the original root");
    assert!(children.iter().all(|id| world.entities[id].kind == 0x20f));
    for _ in 0..10 {
        world.fill_population(terrain, 0)?;
        assert_eq!(world.oryx_counted(terrain), children);
        assert_eq!(world.oryx_counts()[terrain as usize], children.len());
    }
    for id in children {
        world.remove_entity(id);
    }
    assert_eq!(world.oryx_counts()[terrain as usize], 0);
    Ok(())
}

#[cfg(test)]
#[test]
fn godlands_refills_roots_without_retiring_visible_sprite_children() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    for cell in &mut Arc::make_mut(&mut world.map).cells {
        cell.terrain = 1;
    }
    let near = world.players[&player].pos;
    let far = Pos { x: 30.5, y: 30.5 };
    world.population_regions[1] = Region {
        target: 2,
        sites: vec![far, Pos { x: 28.5, y: 30.5 }],
        kinds: vec![0x6d8],
    };
    let sprite = world.place_population_solo(0x652, near)?;
    world.now = 50;
    world.xml_step()?;
    let children: Vec<_> = world.child_entities(sprite).map(|e| e.id).collect();
    assert_eq!(children.len(), 5);

    world.now = world.population_next;
    world.repopulate()?;
    assert_eq!(
        world.oryx_counts()[1],
        2,
        "a live brood must not suppress refill"
    );
    assert_eq!(world.child_entities(sprite).count(), 5);
    assert!(
        world
            .oryx_counted(1)
            .iter()
            .filter(|&&id| id != sprite)
            .all(|id| { world.outside_player_view(world.entities[id].pos) })
    );

    world.defeat_entity(sprite)?;
    xml::tests::drain_events(&mut world)?;
    assert!(!world.entities.contains_key(&sprite));
    for &child in &children[1..] {
        world.position_entity(child, far)?;
    }
    world.now = world.population_next;
    world.repopulate()?;
    assert_eq!(
        world.oryx_counts()[1],
        2,
        "surviving offspring must not suppress refill"
    );
    assert_eq!(
        world
            .population_children
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        children[..1]
    );
    assert!(!world.outside_player_view(world.entities[&children[0]].pos));
    Ok(())
}

#[cfg(test)]
#[test]
fn natural_replenishment_respects_the_view_boundary() {
    for (kind, distance, expected) in [(0x6d8, 19.99, 0), (0x6d8, 20., 1)] {
        let (mut world, player) = movement_tests::fixture(0x18, false);
        for cell in &mut Arc::make_mut(&mut world.map).cells {
            cell.terrain = 1;
        }
        let pos = world.players[&player].pos;
        world.population_regions[1].sites = vec![Pos {
            x: pos.x + distance,
            y: pos.y,
        }];
        assert_eq!(world.spawn_population_group(1, kind).unwrap(), expected);
        assert_eq!(world.population.len(), expected);
        if expected == 1 {
            let id = world.population[0].entity.unwrap();
            assert!(!world.visible_entities(player, None).any(|e| e == id));
        }
    }
}

#[cfg(test)]
#[test]
fn natural_replenishment_places_zero_offset_minions_on_the_parent_tile() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    let player_pos = world.players[&player].pos;
    let pos = Pos {
        x: player_pos.x + PLAYER_VIEW_RADIUS,
        y: player_pos.y,
    };
    let tile = pos.y as usize * world.map.width as usize + pos.x as usize;
    Arc::make_mut(&mut world.map).cells[tile].terrain = 1;
    world.population_regions[1].sites = vec![pos];
    assert_eq!(world.spawn_population_group(1, 0x652)?, 1);
    let root = world.oryx_counted(1)[0];
    assert!(!world.visible_entities(player, None).any(|e| e == root));

    world.players.get_mut(&player).unwrap().pos = pos;
    world.now = 50;
    world.xml_step()?;
    let children: Vec<_> = world.child_entities(root).collect();
    assert_eq!(children.len(), 5);
    assert!(children.iter().all(|e| {
        e.kind == 0x653 && (e.pos.x as usize, e.pos.y as usize) == (pos.x as usize, pos.y as usize)
    }));
    assert_eq!(world.oryx_counted(1), [root]);
    Ok(())
}

#[cfg(test)]
#[test]
fn populated_realms_keep_all_arrivals_connected() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    // Fixed geography is distinct from variable buildings: https://web.archive.org/web/20130522030032id_/https://forums.wildshadow.com/wiki/realm-mad-god/maps-builds-106-123
    let source = crate::terrain::realms::sources(path)?
        .into_iter()
        .find(|s| s.name() == "classic-world-01-reconstruction")
        .unwrap();
    let name = source.name().to_owned();
    let directory = Directory::configured(content, 16, 785, Some(785), vec![source], 1)?;
    let world = &directory.worlds[&-3];
    let width = world.map.width as usize;
    let passable: Vec<_> = (0..world.map.cells.len())
        .map(|i| {
            world.walkable(Pos {
                x: (i % width) as f32 + 0.5,
                y: (i / width) as f32 + 0.5,
            })
        })
        .collect();
    assert_eq!(world.map.spawns.len(), 12, "{name}");
    let index = |x: f32, y: f32| y as usize * width + x as usize;
    let (x, y) = world.map.spawns[0];
    let start = index(x, y);
    let mut distance = vec![u32::MAX; passable.len()];
    distance[start] = 0;
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some(i) = queue.pop_front() {
        for next in [
            i.wrapping_sub(width),
            i + width,
            if i % width > 0 { i - 1 } else { usize::MAX },
            if i % width + 1 < width {
                i + 1
            } else {
                usize::MAX
            },
        ] {
            if next < passable.len() && passable[next] && distance[next] == u32::MAX {
                distance[next] = distance[i] + 1;
                queue.push_back(next);
            }
        }
    }
    for &(x, y) in &world.map.spawns {
        let i = index(x, y);
        assert!(
            passable[i] && distance[i] != u32::MAX,
            "{name}: arrival {x},{y}"
        );
        assert_eq!(world.map.cells[i].terrain, 11, "{name}: arrival habitat");
        println!("{name} arrival={x},{y} distance_from_south={}", distance[i]);
    }
    for (label, matches) in [("road", 0xd0), ("rock", 0x60)] {
        assert!(
            world
                .map
                .cells
                .iter()
                .enumerate()
                .any(|(i, c)| c.ground == matches && distance[i] != u32::MAX),
            "{name}: unreachable {label}"
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn reconstructed_realms_naturally_populate_reviewed_habitats() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    // Period MidForest uses Light Grass and HighPlains is snowy; boundaries remain reconstruction: https://wikiwiki.jp/rmd/%E5%9C%B0%E5%BD%A2
    let sources = crate::terrain::realms::sources(path)?;
    for source in sources.into_iter().filter(|s| {
        matches!(
            s.name(),
            "classic-world-01-reconstruction" | "classic-world-02-reconstruction"
        )
    }) {
        let name = source.name().to_owned();
        let directory =
            Directory::configured(content.clone(), 16, 756, Some(756), vec![source], 1)?;
        let world = &directory.worlds[&-3];
        let snowy = name != "classic-world-01-reconstruction";
        for terrain in 1..=12 {
            assert_eq!(
                world.population_regions[terrain].target > 0,
                terrain != 3 || snowy,
                "{name}: terrain {terrain}"
            );
        }
        for terrain in [2, 3, 7, 8] {
            let region = &world.population_regions[terrain];
            if terrain == 3 && !snowy {
                assert!(region.sites.is_empty() && world.population_count(3) == 0);
                continue;
            }
            assert!(!region.sites.is_empty(), "{name}: terrain {terrain}");
            let area = world
                .map
                .cells
                .iter()
                .filter(|c| c.terrain as usize == terrain)
                .count();
            let count = world.population_count(terrain as u8);
            assert!(world.oryx_counted(terrain as u8).len() >= region.target);
            let kinds: BTreeSet<_> = world
                .entities
                .values()
                .filter(|e| {
                    e.population_slot.is_some()
                        && content.objects[&e.kind].terrain as usize == terrain
                })
                .map(|e| e.kind)
                .collect();
            println!(
                "{name} terrain={terrain} area={area} sites={} target={} bodies={count} kinds={kinds:?}",
                region.sites.len(),
                region.target
            );
            for kind in match terrain {
                2 => &[0x646, 0x649, 0x903][..],
                3 => &[0x640, 0x900, 0x957],
                7 => &[0x61f, 0x62d, 0x62e, 0x945],
                8 => &[0x60d, 0x6c4, 0x6c7],
                _ => unreachable!(),
            } {
                assert!(kinds.contains(kind), "{name}: missing natural {kind:#x}");
            }
        }
        for entity in world
            .entities
            .values()
            .filter(|e| e.population_slot.is_some())
        {
            let slot = entity.population_slot.unwrap();
            assert_eq!(world.population[slot].entity, Some(entity.id));
            assert_eq!(
                world.map.cell(entity.pos.x, entity.pos.y).unwrap().terrain,
                world.population_terrain(&world.population[slot])
            );
            assert!(world.walkable(entity.pos) && world.outside_setpieces(entity.pos));
            assert!(entity.quest.is_none());
        }
        assert_eq!(
            world.population_counts.iter().sum::<usize>(),
            world
                .entities
                .values()
                .filter(|e| e.population_slot.is_some())
                .count()
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn culling_an_overgrown_godlands_keeps_every_species() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    let source = crate::terrain::realms::sources(path)?.remove(0);
    let mut directory = Directory::configured(content, 16, 756, Some(756), vec![source], 2)?;
    let world = &mut directory.worlds[&-3];
    let count = |w: &World, kinds: &[u16]| {
        w.entities
            .values()
            .filter(|e| kinds.contains(&e.kind))
            .count()
    };
    let (sprite_gods, unbred) = (count(world, &[0x652]), count(world, &[0x6d8, 0x905]));
    assert!(sprite_gods > 0 && unbred > 0);
    world.compact_population()?;
    // Live, the Godlands bred to 150% and one cull removed every Sprite God.
    world.population_regions[1].target = world.oryx_counted(1).len() / 2;
    world.cull_population(1, &BTreeMap::new(), None);
    assert!(count(world, &[0x652]) * 4 > sprite_gods);
    assert_eq!(count(world, &[0x6d8, 0x905]), unbred);
    Ok(())
}

#[cfg(test)]
#[test]
fn godlands_cull_at_125_percent_while_other_terrains_keep_150() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    let source = crate::terrain::realms::sources(path)?.remove(0);
    let mut directory = Directory::configured(content, 16, 756, Some(756), vec![source], 2)?;
    let world = &mut directory.worlds[&-3];
    world.compact_population()?;
    let other = (2..=12u8)
        .find(|&t| world.oryx_counted(t).len() >= 13)
        .context("no populated non-Godlands terrain")?;
    let (gods, others) = (world.oryx_counted(1).len(), world.oryx_counted(other).len());
    // 130% of target: above the Godlands 125% trigger, below Kithio's 150%.
    world.population_regions[1].target = gods * 10 / 13;
    world.population_regions[other as usize].target = others * 10 / 13;
    world.population_next = 0;
    world.repopulate()?;
    assert!(world.oryx_counted(1).len() <= world.population_regions[1].target);
    assert_eq!(world.oryx_counted(other).len(), others);
    Ok(())
}

#[cfg(test)]
#[test]
fn godlands_redistributes_offscreen_gods_from_a_crowded_area() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    let source = crate::terrain::realms::sources(path)?.remove(0);
    let mut directory = Directory::configured(content, 16, 756, Some(756), vec![source], 2)?;
    let world = &mut directory.worlds[&-3];
    world.compact_population()?;
    let sites = world.population_regions[1].sites.clone();
    let mut by_area = BTreeMap::<_, Vec<Pos>>::new();
    for &pos in &sites {
        by_area.entry(godlands_area(pos)).or_default().push(pos);
    }
    assert!(by_area.len() > 4);
    let pile = by_area.values().max_by_key(|s| s.len()).unwrap().clone();
    let center = pile[0];
    let player = movement_tests::test_player(world);
    world.players.get_mut(&player).unwrap().pos = center;
    let kind = *world.population_regions[1]
        .kinds
        .iter()
        .find(|k| world.realm_rules().unwrap().reproduction.contains_key(k))
        .unwrap();
    let (mut visible, mut piled) = (Vec::new(), 0);
    for &pos in &pile {
        let distance = pos.distance(center);
        if (12. ..19.).contains(&distance) && visible.len() < 3 {
            visible.push(world.place_population_solo(kind, pos)?);
        } else if distance >= 25. && piled < 150 {
            world.place_population_solo(kind, pos)?;
            piled += 1;
        }
    }
    assert_eq!((visible.len(), piled), (3, 150));
    let gods: Vec<_> = world
        .entities
        .values()
        .filter(|e| {
            world.content.objects[&e.kind].god
                && world
                    .godland_tiles
                    .contains(&(e.pos.x as i16, e.pos.y as i16))
        })
        .collect();
    let area = godlands_area(center);
    let before: Vec<_> = gods
        .iter()
        .filter(|e| godlands_area(e.pos) == area)
        .map(|e| e.id)
        .collect();
    let share = gods.len().div_ceil(by_area.len());
    assert!(before.len() > 4 * share, "{} <= 4 x {share}", before.len());
    let counted = world.oryx_counted(1).len();
    world.population_regions[1].target = counted;
    world.population_next = 0;
    world.repopulate()?;
    let after = world.oryx_counted(1).len();
    let game = world.xml_game();
    let group = |k: &u16| game.definitions[k].population.group.map_or(1, |g| g.max);
    let largest = world.population_regions[1].kinds.iter().map(group).max();
    // Refills place whole groups, so only the last one may pass the target.
    assert!(
        (counted..counted + largest.unwrap()).contains(&after),
        "redistribution, not a cap: {counted} -> {after}"
    );
    let moved = before
        .iter()
        .filter(|id| !world.entities.contains_key(id))
        .count();
    assert!(moved >= before.len() - 4 * share, "moved {moved}");
    assert!(visible.iter().all(|id| world.entities.contains_key(id)));
    Ok(())
}

#[cfg(test)]
mod cull_load_test;

#[cfg(test)]
#[test]
fn cull_drops_visible_retirements_through_the_normal_update() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    let (packets, mut received) = mpsc::channel(8);
    let (lost, _) = watch::channel(None);
    world.players.get_mut(&player).unwrap().tx = Some(Output { packets, lost });
    let mut god = |x| world.place_population_solo(0x651, Pos { x, y: 8.5 });
    let protected = god(10.5)?;
    let reserved = god(24.5)?;
    let culled = [god(23.5)?, god(24.)?];
    world.set_entity_reserved(reserved, true).unwrap();
    world.population_regions[1].target = 2;
    world.updates(player, true)?;
    assert!(
        culled
            .iter()
            .all(|id| world.players[&player].known.contains(id))
    );
    while received.try_recv().is_ok() {}

    world.cull_population(1, &BTreeMap::new(), None);
    assert_eq!(world.oryx_counted(1), [protected, reserved]);
    assert!(received.try_recv().is_err());
    world.updates(player, false)?;
    let packet = received.try_recv()?;
    let mut expected = Writer::new();
    expected.i16(0).i16(0).i16(2).i32(culled[0]).i32(culled[1]);
    assert_eq!((packet.id, packet.body), (wire::UPDATE, expected.0));
    assert!(
        culled
            .iter()
            .all(|id| !world.players[&player].known.contains(id))
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn culled_sprite_god_takes_its_unseen_children_without_rewards() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    for cell in &mut Arc::make_mut(&mut world.map).cells {
        cell.terrain = 1;
    }
    let near = world.players[&player].pos;
    let far = Pos {
        x: if near.x < 16. { 30.5 } else { 1.5 },
        y: if near.y < 16. { 30.5 } else { 1.5 },
    };
    let sprite = world.place_population_solo(0x652, near)?;
    world.now = 50;
    world.xml_step()?;
    let children: Vec<_> = world.child_entities(sprite).map(|e| e.id).collect();
    assert_eq!(children.len(), 5);
    assert!(world.entities[&sprite].activated.is_some());
    for &id in children[1..].iter().chain([&sprite]) {
        world.position_entity(id, far)?;
    }
    let (entities, exp) = (world.entities.len(), world.players[&player].character.exp);
    world.population_regions[1].target = 0;

    world.cull_population(1, &BTreeMap::new(), None);
    assert!(
        children[1..]
            .iter()
            .chain([&sprite])
            .all(|id| !world.entities.contains_key(id))
    );
    assert!(
        world.entities.contains_key(&children[0]),
        "Kithio keeps minions within 10 tiles of a player"
    );
    assert_eq!(world.entities.len(), entities - 5, "a cull drops no loot");
    assert_eq!(world.players[&player].character.exp, exp);
    assert!(world.pending_terminal_events().is_empty() && world.delivery_events().is_empty());
    Ok(())
}

#[cfg(test)]
#[test]
fn godlands_refills_hold_unkilled_rock_bots_at_their_authored_share() -> Result<()> {
    let path = std::path::Path::new("data");
    let content = Arc::new(crate::world::test_content());
    let source = crate::terrain::realms::sources(path)?.remove(0);
    let mut directory = Directory::configured(content, 16, 756, Some(756), vec![source], 2)?;
    let world = &mut directory.worlds[&-3];
    let region = &world.population_regions[1];
    let game = world.xml_game();
    let weight = |kind: &u16| game.definitions[kind].population.weight.unwrap();
    let share = weight(&0x905) / region.kinds.iter().map(weight).sum::<f64>();
    let quota = region.target as f64 * share;
    let kinds = region.kinds.clone();
    let rock_bots = |w: &World| {
        w.oryx_counted(1)
            .iter()
            .filter(|id| w.entities[id].kind == 0x905)
            .count()
    };
    let initial: BTreeSet<_> = world
        .oryx_counted(1)
        .iter()
        .map(|id| world.entities[id].kind)
        .collect();
    assert_eq!(initial, kinds.iter().copied().collect(), "initial fill");
    // Old pure-weight refills replaced only the killed gods, so 20 cycles would add ~16 x quota Rock Bots.
    for _ in 0..20 {
        let mut gods: Vec<_> = world.oryx_counted(1);
        gods.retain(|id| world.entities[id].kind != 0x905);
        for id in gods.iter().take(gods.len() * 4 / 5) {
            world.remove_entity(*id);
        }
        world.now = world.population_next;
        world.repopulate()?;
        assert!(world.oryx_counted(1).len() >= world.population_regions[1].target);
    }
    let rocks = rock_bots(world) as f64;
    assert!(
        rocks <= quota * 1.5 + 4.,
        "Rock Bots {rocks} vs authored quota {quota:.1}"
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn deficit_refill_skips_over_quota_kinds() -> Result<()> {
    let (mut world, player) = movement_tests::fixture(0x18, false);
    for cell in &mut Arc::make_mut(&mut world.map).cells {
        cell.terrain = 1;
    }
    let sites: Vec<_> = (0..10)
        .map(|i| Pos {
            x: 30.5 - 2. * (i % 5) as f32,
            y: 30.5 - 2. * (i / 5) as f32,
        })
        .collect();
    assert!(
        sites.iter().all(|&p| world.outside_player_view(p)),
        "{:?}",
        world.players[&player].pos
    );
    world.population_regions[1] = Region {
        target: 5,
        sites: sites.clone(),
        kinds: vec![0x6d8, 0x651],
    };
    for &pos in &sites[..4] {
        world.place_population_solo(0x6d8, pos)?;
    }
    world.fill_population(1, 0)?;
    let kinds: Vec<_> = world
        .oryx_counted(1)
        .iter()
        .map(|id| world.entities[id].kind)
        .collect();
    assert!(kinds.len() > 4, "{kinds:x?}");
    assert_eq!(
        kinds.iter().filter(|&&k| k == 0x6d8).count(),
        4,
        "{kinds:x?}"
    );
    world.fill_population(1, 3)?;
    assert!(world.oryx_counted(1).len() >= kinds.len() + 3);
    Ok(())
}
