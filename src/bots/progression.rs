use super::*;

pub(super) fn potion_index(content: &Content, kind: i32) -> Result<Option<usize>> {
    let item = content.get(kind as u16)?;
    if !matches!(
        item.kind,
        0xa1f | 0xa20 | 0xa21 | 0xa34 | 0xa35 | 0xa4c | 0xae9 | 0xaea
    ) {
        return Ok(None);
    }
    let (stat, _) = item.stat_increase.context("stat potion has no increase")?;
    Ok(Some(
        crate::content::STATS
            .iter()
            .position(|(id, _)| *id == stat)
            .context("stat potion has no supported stat")?,
    ))
}

pub(super) fn spare(content: &Content, kind: i32) -> Result<bool> {
    if potion_index(content, kind)?.is_some() {
        return Ok(true);
    }
    let item = content.get(kind as u16)?;
    Ok(!item.unsupported_equipment
        && item.slot_type != 10
        && item.tier.is_some_and(|tier| tier >= 3))
}

pub(super) fn mana(v: &PlayerView, content: &Content) -> Result<Option<Action>> {
    if v.character.conditions & crate::condition::bit(crate::condition::QUIET) != 0 {
        return Ok(None);
    }
    for (slot, kind) in v
        .character
        .items
        .iter()
        .enumerate()
        .skip(4)
        .filter(|(_, k)| **k >= 0)
    {
        let item = content.get(*kind as u16)?;
        if item.activate == "Magic"
            && v.character.stats[1] - v.character.mp
                >= (item.heal.min(v.character.stats[1]) as f32 * 0.75) as i32
        {
            return Ok(Some(Action::Use {
                slot,
                x: v.position.x,
                y: v.position.y,
            }));
        }
    }
    Ok(None)
}

pub(super) fn consume(
    v: &PlayerView,
    content: &Content,
    market: &pursuits::market::Market,
    future: Option<u16>,
) -> Result<Option<Action>> {
    for (slot, kind) in v
        .character
        .items
        .iter()
        .enumerate()
        .skip(4)
        .filter(|(_, k)| **k >= 0)
    {
        if let Some(index) = potion_index(content, *kind)?
            && v.character.base_stats[index] < content.classes[&v.character.class].caps[index]
            && market.can_use(v, content, future, *kind)?
        {
            return Ok(Some(Action::Use {
                slot,
                x: v.position.x,
                y: v.position.y,
            }));
        }
    }
    Ok(None)
}

/// The backpack slot this would go into and what is gained, dropping something worth less when the bag is full.
fn place(
    v: &PlayerView,
    content: &Content,
    kind: i32,
    future: Option<u16>,
    market: Option<&pursuits::market::Market>,
) -> Result<Option<(i32, usize)>> {
    let score = |kind, held| -> Result<i32> {
        let value = priority(v, content, kind, held, future)?;
        // Market stock doesn't gain value just by moving from the backpack to a bag.
        Ok(
            if kind >= 0 && value < 80 && market.is_some_and(|m| m.gathers(content, kind)) {
                80
            } else {
                value
            },
        )
    };
    let value = score(kind, false)?;
    // Owner, 2012: a poor player takes nearly anything; a rich one only what it needs or the best bags.
    if value == 0
        || value < 60 && market.is_some_and(|m| m.beneath(v, content, kind))
        || junk(v, content, kind, future)?
    {
        return Ok(None);
    }
    // A needed potion scores above any held one, but nobody leaves a Life for a Dexterity.
    let price = |kind| content.item_values.quote_range(kind).map_or(0, |r| r.min);
    let potion = potion_index(content, kind)?.is_some();
    let mut best = None;
    for to in 4..v.character.items.len() {
        if potion && price(v.character.items[to]) > price(kind) {
            continue;
        }
        if v.character.items[to] >= 0
            && let Some(market) = market
            && !market.can_use(v, content, future, v.character.items[to])?
        {
            continue;
        }
        let gain = value - score(v.character.items[to], true)?;
        if gain > 0 && best.is_none_or(|(most, _)| gain > most) {
            best = Some((gain, to));
        }
    }
    Ok(best)
}
/// Whether a dungeon's reward could be taken along: there is room, or something worth less to leave for it.
pub(super) fn has_room(
    v: &PlayerView,
    content: &Content,
    portal: u16,
    future: Option<u16>,
    market: &pursuits::market::Market,
) -> Result<bool> {
    Ok(v.character.items[4..].contains(&-1)
        || match calls::reward(portal) {
            Some(potion) => place(v, content, potion, future, Some(market))?.is_some(),
            None => false,
        })
}

pub(super) fn pickup(
    v: &PlayerView,
    content: &Content,
    bag: &crate::world::view::VisibleObject,
    future: Option<u16>,
    market: Option<&pursuits::market::Market>,
) -> Result<Option<Action>> {
    let mut best = None;
    for (slot, kind) in bag.contents.iter().enumerate().filter(|(_, k)| **k >= 0) {
        if let Some((gain, to)) = place(v, content, *kind, future, market)?
            && best.as_ref().is_none_or(|(most, _)| gain > *most)
        {
            let from = Slot {
                object: bag.id,
                slot,
                kind: *kind,
            };
            let to = own(v, to);
            best = Some((gain, Action::Swap { from, to }));
        }
    }
    Ok(best.map(|(_, action)| action))
}

pub(super) fn ready(v: &PlayerView, content: &Content, portal: u16) -> bool {
    match portal {
        0x717 => v.character.level >= 2,
        0x718 => {
            v.character.level >= 14
                && v.character.stats[0] >= 350
                && v.character.stats[3] >= 4
                && content.objects[&(v.character.items[0] as u16)]
                    .tier
                    .is_some_and(|tier| tier >= 4)
        }
        0x70c | 0x71a | 0x71b | 0x730 | crate::dungeon::tomb::PORTAL | 0x890 | 0xd7b | 0x700 => {
            events::ready(v, content)
        }
        _ => false,
    }
}

/// The level from which a player goes into a dungeon in company.
pub(super) fn company_level(portal: u16) -> i32 {
    match portal {
        0x717 | 0x719 | 0x733 | 0x742 => 2,
        0x890 | 0x730 | crate::dungeon::tomb::PORTAL => 20,
        _ => 14,
    }
}
/// Why this player can't go into a dungeon even in company, whatever its health and mana right now.
pub(super) fn unfit(v: &PlayerView, content: &Content, portal: u16) -> Option<String> {
    let own = &v.character;
    let needed = company_level(portal);
    if own.level < needed {
        return Some(format!("im only lvl {}", own.level));
    }
    let Some(weapon) = u16::try_from(own.items[0])
        .ok()
        .map(|k| &content.objects[&k])
    else {
        return Some("i got no weapon".into());
    };
    let (hp, defense, tier) = match portal {
        _ if needed == 2 => return None,
        _ if needed == 20 => (500, 10, 7),
        // Alone at level 16, tier 2 cleared 16 of 16 Sprite Worlds, as tier 4 did, and no Undead Lair (Dec 29 2026).
        0x70c => (350, 4, 2),
        _ => (350, 4, 4),
    };
    if weapon.tier.is_none_or(|t| t < tier) {
        let word = pursuits::market::slot_word(weapon.slot_type).unwrap_or("weapon");
        return Some(match weapon.tier {
            Some(t) => format!("my {word} is t{t}"),
            None => format!("my {word} is bad"),
        });
    }
    let low = |what| Some(format!("my {what} is 2 low"));
    match own.stats {
        [max, ..] if max < hp => low("hp"),
        [_, _, _, own, ..] if own < defense => low("def"),
        _ => None,
    }
}

/// Whether this player survives following someone into any dungeon, right now.
pub(super) fn dungeon_ready(v: &PlayerView, content: &Content, portal: u16) -> bool {
    unfit(v, content, portal).is_none()
        && (company_level(portal) != 20 || events::ready(v, content))
}

pub(super) fn vulnerable(enemy: &crate::world::view::VisibleObject) -> bool {
    enemy.condition_mask.is_none_or(|mask| {
        mask & (crate::condition::bit(crate::condition::INVINCIBLE)
            | crate::condition::bit(crate::condition::INVULNERABLE)
            | crate::condition::bit(crate::condition::STASIS))
            == 0
    })
}

pub(super) fn can_fight(
    v: &PlayerView,
    content: &Content,
    enemy: &crate::world::view::VisibleObject,
) -> bool {
    let definition = &content.objects[&enemy.kind];
    let damage = definition
        .projectiles
        .values()
        .map(|p| p.max)
        .fold(0, i32::max);
    let shared_ready = events::shared(v.map.template.as_deref()) && events::equipped(v, content);
    damage - v.character.stats[3]
        <= (v.character.stats[0] as f32 * if shared_ready { 0.65 } else { 0.4 }) as i32
        // Realm events are crowd fights nobody solos; refusing them left bots shooting only minions.
        && (enemy.max_hp <= v.character.stats[0] * 50
            || shared_ready
            || definition.encounter
            // Whoever enters a dungeon came for its bosses, and nothing there leaves before it dies.
            || !events::shared(v.map.template.as_deref())
                && (Brain::dungeon_quest(v, enemy.id) || tomb::here(v)))
        && (!events::shared(v.map.template.as_deref())
            || !matches!(
                enemy.kind,
                crate::dungeon::lab::HEXXER
                    | crate::dungeon::lab::DEHEXXER
                    | crate::dungeon::lab::BUBBLE
            ))
}

/// Too strong to be near. Boss props such as Limon's elements only look unbeatable: nothing can hurt them.
pub(super) fn outmatches(
    v: &PlayerView,
    content: &Content,
    enemy: &crate::world::view::VisibleObject,
) -> bool {
    content.objects[&enemy.kind].defense < 1000 && !can_fight(v, content, enemy)
}

pub(super) fn stash(v: &PlayerView, content: &Content, future: Option<u16>) -> Result<bool> {
    for kind in v.character.items.iter().skip(4).filter(|k| **k >= 0) {
        if spare(content, *kind)? && !junk(v, content, *kind, future)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Gear nobody would pay a whole potion for and neither this nor the next character uses.
/// Live: 59 of 70 banking trips came back full; unsellable gear filled the Vault.
pub(super) fn junk(
    v: &PlayerView,
    content: &Content,
    kind: i32,
    future: Option<u16>,
) -> Result<bool> {
    Ok(potion_index(content, kind)?.is_none()
        && spare(content, kind)?
        && content.item_values.quote_range(kind).is_err()
        && priority(v, content, kind, true, future)? < 60)
}

/// Owner, 2012: unwanted gear was left in Nexus bags for whoever wanted it.
pub(super) fn discard(
    v: &PlayerView,
    content: &Content,
    future: Option<u16>,
) -> Result<Option<Action>> {
    for (slot, kind) in v.character.items.iter().enumerate().skip(4) {
        if *kind >= 0 && junk(v, content, *kind, future)? {
            return Ok(Some(Action::Drop { slot: own(v, slot) }));
        }
    }
    Ok(None)
}

pub(super) fn bank(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    future: Option<u16>,
    exclude: Option<i32>,
) -> Result<Option<Decision>> {
    let mut chests = v.objects.iter().filter(|o| o.kind == 0x504);
    let Some(mut chest) = chests.clone().next() else {
        return Ok(None);
    };
    let mut transfer = None;
    let mut reason = "private_stock_satisfied_or_unavailable";
    // Withdraw only for a current use; saved future/exchange goods must not cycle through the backpack.
    for (slot, kind) in chest.contents.iter().enumerate().filter(|(_, k)| **k >= 0) {
        let value = priority(v, content, *kind, false, future)?;
        if value < 100 {
            continue;
        }
        for to in 4..v.character.items.len() {
            if value > priority(v, content, v.character.items[to], true, future)? {
                transfer = Some(Action::Swap {
                    from: Slot {
                        object: chest.id,
                        slot,
                        kind: *kind,
                    },
                    to: own(v, to),
                });
                reason = "withdraw_for_current_use";
                break;
            }
        }
        if transfer.is_some() {
            break;
        }
    }
    let empty = (4..v.character.items.len()).find(|i| v.character.items[*i] < 0);
    for (slot, kind) in chest.contents.iter().enumerate() {
        if transfer.is_none()
            && let Some(to) = empty
            && *kind >= 0
            && junk(v, content, *kind, future)?
        {
            transfer = Some(Action::Swap {
                from: Slot {
                    object: chest.id,
                    slot,
                    kind: *kind,
                },
                to: own(v, to),
            });
            reason = "withdraw_junk_for_nexus";
        }
    }
    if transfer.is_none() {
        chest = chests.find(|o| o.contents.contains(&-1)).unwrap_or(chest);
        for (from, kind) in v
            .character
            .items
            .iter()
            .enumerate()
            .skip(4)
            .filter(|(_, k)| **k >= 0)
        {
            let value = priority(v, content, *kind, true, future)?;
            if value >= 100
                || exclude == Some(*kind)
                || !spare(content, *kind)?
                || junk(v, content, *kind, future)?
            {
                continue;
            }
            let to = chest.contents.iter().position(|k| *k == -1);
            if let Some(to) = to {
                transfer = Some(Action::Swap {
                    from: own(v, from),
                    to: Slot {
                        object: chest.id,
                        slot: to,
                        kind: -1,
                    },
                });
                reason = "store_future_or_exchange_spare";
                break;
            }
        }
    }
    if let Some(action) = transfer {
        let near = v.position.distance(chest.position) < 1.4;
        tracing::info!(
            account = v.session.account,
            character = v.session.character,
            revision = v.character.inventory_revision,
            ?action,
            reason,
            "autonomous private stock choice"
        );
        return Ok(Some(Decision {
            goal: Goal::Bank(chest.id),
            movement: if near {
                None
            } else {
                Some(
                    grid.towards(v.position, chest.position)
                        .context("observed Vault chest has no known route")?,
                )
            },
            item: near.then_some(action),
            aim: None,
            journey: None,
            chat: None,
        }));
    }
    tracing::info!(
        account = v.session.account,
        revision = v.character.inventory_revision,
        reason,
        "autonomous private organization finished; continuing outing with retained holdings"
    );
    Ok(Some(Decision {
        goal: Goal::Wait,
        movement: None,
        aim: None,
        item: None,
        journey: Some(Journey::Nexus),
        chat: None,
    }))
}

pub(super) fn priority(
    v: &PlayerView,
    content: &Content,
    kind: i32,
    held: bool,
    future: Option<u16>,
) -> Result<i32> {
    if kind < 0 {
        return Ok(-1);
    }
    let item = content.get(kind as u16)?;
    if matches!(item.activate.as_str(), "Heal" | "Magic") {
        let count = v
            .character
            .items
            .iter()
            .skip(4)
            .filter(|k| **k == kind)
            .count();
        let needed = item.activate == "Heal" || v.character.items[1] >= 0;
        return Ok(
            if needed && ((held && item.activate == "Heal") || count < 2 + usize::from(held)) {
                120
            } else {
                0
            },
        );
    }
    if let Some(index) = potion_index(content, kind)? {
        return Ok(
            if v.character.base_stats[index] < content.classes[&v.character.class].caps[index] {
                110
            } else {
                30
            },
        );
    }
    if item.unsupported_equipment || (!held && v.character.items.contains(&kind)) {
        return Ok(0);
    }
    // Just under the Vault-withdrawal threshold (100), so a stored keepsake stays stored.
    if holiday::prize(content, kind) {
        // One effusion or firecracker in reserve; four would crowd out the potions a bot lives on.
        let stocked = !held
            && item.consumable
            && v.character
                .items
                .iter()
                .any(|k| holiday::prize(content, *k) && content.objects[&(*k as u16)].consumable);
        return Ok(if stocked { 0 } else { 99 });
    }
    if let Some(slot) = content
        .get(v.character.class)?
        .slots
        .iter()
        .take(4)
        .position(|s| *s == item.slot_type)
        && quality(v, content, kind)? > quality(v, content, v.character.items[slot])?
    {
        return Ok(140);
    }
    if let Some(class) = future
        && item.tier.is_some_and(|t| t >= 3)
        && content
            .get(class)?
            .slots
            .iter()
            .take(4)
            .any(|s| *s == item.slot_type)
    {
        return Ok(60 + i32::from(item.tier.unwrap()));
    }
    Ok(match item.tier {
        Some(tier) if spare(content, kind)? && (held || tier >= 6) => {
            i32::from(tier) + if tier >= 6 { 30 } else { 0 }
        }
        _ => 0,
    })
}

pub(super) fn quality(v: &PlayerView, content: &Content, kind: i32) -> Result<f32> {
    if kind < 0 {
        return Ok(-1.);
    }
    let item = content.get(kind as u16)?;
    let damage = item
        .projectiles
        .get(&0)
        .map_or(0., |p| (p.min + p.max) as f32 * 0.5 * item.rate);
    let bonuses: f32 = item
        .bonuses
        .iter()
        .map(|(stat, n)| {
            *n as f32
                * match stat {
                    0 => {
                        if v.character.hp * 2 < v.character.stats[0] {
                            3.
                        } else {
                            1.
                        }
                    }
                    3 => {
                        if v.character.mp * 2 < v.character.stats[1] {
                            3.
                        } else {
                            0.5
                        }
                    }
                    21 => 5.,
                    _ => 1.,
                }
        })
        .sum();
    Ok(damage + bonuses + item.heal as f32 * 0.1)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn clear_cover(
    v: &PlayerView,
    content: &Content,
    grid: &Grid,
    destination: Pos,
    range: f32,
    passes_cover: bool,
    previous: &Goal,
    abandoned: &BTreeMap<i32, u64>,
    only: Option<TilePoint>,
) -> Option<Decision> {
    if v.character.conditions & crate::content::STUNNED != 0 {
        return None;
    }
    let (wall, movement, _) = v
        .objects
        .iter()
        .filter(|o| {
            o.blocks
                && o.hp > 0
                && content.objects[&o.kind].destructible
                && vulnerable(o)
                && !abandoned.contains_key(&o.id)
                && only.is_none_or(|p| tile(o.position) == p)
        })
        .filter_map(|wall| {
            let kept = *previous == Goal::Break(wall.id);
            let clear = sight(v, grid, wall.position, passes_cover, Some(wall.id));
            let movement = if clear && v.position.distance(wall.position) < range {
                None
            } else if clear || kept {
                let (x, y) = tile(wall.position);
                let mut spots = [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)].map(center);
                // Rank firing positions, not first steps that can lead around to the far side of the wall.
                spots.sort_by(|a, b| a.distance(v.position).total_cmp(&b.distance(v.position)));
                Some(spots.into_iter().find_map(|p| grid.next(v.position, p))?)
            } else {
                return None;
            };
            Some((wall, movement, kept))
        })
        .min_by(|(a, a_step, a_kept), (b, b_step, b_kept)| {
            // A wall that can be shot now beats a kept one that needs a walk; otherwise stay on the kept wall.
            (a_step.is_some(), !a_kept)
                .cmp(&(b_step.is_some(), !b_kept))
                .then_with(|| {
                    a.position
                        .distance(destination)
                        .total_cmp(&b.position.distance(destination))
                })
        })?;
    Some(Decision {
        goal: Goal::Break(wall.id),
        movement,
        aim: movement.is_none().then_some(wall.position),
        item: None,
        journey: None,
        chat: None,
    })
}
