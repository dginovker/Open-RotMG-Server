//! Davy Jones's Locker: a key opens every door of its colour, and the next key waits behind one of them.
use super::*;
use crate::dungeon::davy::{KEYS, LIT, TEMPLATE, UNLIT, door_color};

pub(super) const LIL_GHOST_PIRATE: u16 = 0xe31;
const COLORS: [&str; 4] = ["purple", "green", "red", "yellow"];

/// Davy's chamber stays black until his yellow door opens.
pub(super) fn locked(v: &PlayerView) -> bool {
    v.map.template.as_deref() == Some(TEMPLATE)
        && (v.objects.iter()).any(|o| v.quest == Some(o.id) && !v.tiles.contains(&tile(o.position)))
}

/// Lighting every lantern is part of killing Davy.
pub(super) fn lantern(v: &PlayerView, id: i32) -> bool {
    (v.objects.iter()).any(|o| o.kind == UNLIT && o.id == id)
}

/// Tables ring Davy's lanterns, so a lantern is shot from between it and the middle of the ring.
pub(super) fn stand(v: &PlayerView, target: i32, at: Pos, range: f32) -> dodge::Aim {
    let ring = || v.objects.iter().filter(|o| matches!(o.kind, UNLIT | LIT));
    if !lantern(v, target) {
        return dodge::Aim::Near(at, range);
    }
    let count = ring().count() as f32;
    let middle = |axis: fn(Pos) -> f32| ring().map(|o| axis(o.position)).sum::<f32>() / count;
    let (x, y) = (middle(|p| p.x), middle(|p| p.y));
    dodge::Aim::Near(
        Pos {
            x: at.x + (x - at.x) * 0.4,
            y: at.y + (y - at.y) * 0.4,
        },
        2.,
    )
}

/// The last key colour taken; each is announced to everyone inside.
fn held(v: &PlayerView) -> Option<usize> {
    COLORS.iter().rposition(|c| v.announced.contains(*c))
}

impl Brain {
    /// Remembers keys and doors through fights, and returns the doors that open for the key last taken.
    pub(super) fn openable(&mut self, v: &PlayerView) -> Vec<TilePoint> {
        self.locks.extend(
            v.objects
                .iter()
                .filter(|o| KEYS.contains(&o.kind) || door_color(o.kind).is_some())
                .map(|o| (tile(o.position), o.kind)),
        );
        let Some(held) = held(v) else {
            return vec![];
        };
        let davy = v.objects.iter().find(|o| v.quest == Some(o.id));
        self.locks
            .iter()
            .filter(|(p, kind)| {
                door_color(**kind) == Some(held)
                    // Other rooms share Davy's yellow; his own door is 18 tiles south of him.
                    && (held < 3 || davy.is_some_and(|d| center(**p).distance(d.position) < 20.))
            })
            .map(|(p, _)| *p)
            .collect()
    }
    /// The nearest key still to take, or else the nearest door the last one opens.
    pub(super) fn unlocked(&self, v: &PlayerView, grid: &Grid) -> Option<TilePoint> {
        let next = held(v).map_or(0, |h| h + 1);
        let key = |kind: u16| KEYS.get(next) == Some(&kind);
        let door = |kind: u16| next > 0 && door_color(kind) == Some(next - 1);
        let route = |wanted: &dyn Fn(u16) -> bool| {
            self.locks
                .values()
                .any(|kind| wanted(*kind))
                .then(|| {
                    self.route(v, grid, |p| {
                        self.locks.get(p).is_some_and(|kind| wanted(*kind))
                    })
                })??
                .pop()
        };
        route(&key).or_else(|| route(&door))
    }
}
