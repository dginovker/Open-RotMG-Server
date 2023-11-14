//! Moments worth remembering someone for, noticed as they happen.
use super::*;

const NEAR: f32 = 15.;
/// Time side by side in a dungeon or on an agreed outing before it counts as one.
const OUTING_MS: u64 = 60_000;
/// Boss crowds would otherwise fill the memory with one fight.
const WITNESSES: usize = 4;

#[derive(Clone)]
struct Peer {
    account: i32,
    name: String,
    person: bool,
}
/// Who was around in this world and what just happened with them; a new world starts empty.
#[derive(Default)]
pub(in crate::bots) struct Bonds {
    /// When each was last seen and how long they shared an outing.
    beside: BTreeMap<i32, (Peer, u64, u64)>,
    boss_dying: bool,
    looked: Option<(u64, Pos)>,
    moments: Vec<(Peer, Interaction)>,
}
impl Bonds {
    /// Death notices reach the whole world; only someone just seen nearby is mourned.
    pub(in crate::bots) fn mourn(&mut self, victim: &str, now: u64) {
        let seen = |(p, seen, _): &&(Peer, u64, u64)| p.name == victim && now < seen + 5000;
        if let Some((peer, ..)) = self.beside.values().find(seen) {
            self.moments.push((peer.clone(), Interaction::SawDie));
        }
    }
}
impl Brain {
    /// Remembers what this player and those around it just went through; true when anything was.
    pub(in crate::bots) fn bond(&mut self, v: &PlayerView, c: &Content) -> bool {
        let now = v.elapsed_ms;
        let bonds = &mut self.bonds;
        let near = |o: &&VisibleObject| o.hp > 0 && o.position.distance(v.position) <= NEAR;
        let mut company: Vec<_> = (v.objects.iter().filter(near))
            .filter_map(|o| {
                let person = self.holiday.humans.contains(&o.id);
                let (account, name) = (o.account?, o.name.clone());
                Some((
                    o,
                    Peer {
                        account,
                        name,
                        person,
                    },
                ))
            })
            .collect();
        company.sort_by(|(a, p), (b, q)| {
            let away = |o: &VisibleObject| o.position.distance(v.position);
            (q.person.cmp(&p.person)).then(away(a).total_cmp(&away(b)))
        });
        let (last, from) = bonds
            .looked
            .replace((now, v.position))
            .unwrap_or((now, v.position));
        let since = now - last;
        if !matches!(v.map.template.as_deref(), Some("nexus" | "vault")) {
            for (o, peer) in &company {
                let together = Self::in_dungeon(v)
                    || (self.agreement.as_ref())
                        .is_some_and(|a| a.player == o.id && a.waiting.is_none())
                    || (self.group.as_ref())
                        .is_some_and(|g| g.members.iter().any(|m| m.account == peer.account));
                let entry = bonds.beside.entry(peer.account);
                let (_, seen, outing) = entry.or_insert_with(|| (peer.clone(), now, 0));
                *seen = now;
                if together && *outing < OUTING_MS {
                    *outing += since.min(1000);
                    if *outing >= OUTING_MS {
                        (bonds.moments).push((peer.clone(), Interaction::Adventured));
                    }
                }
            }
        }
        let boss = |o: &&VisibleObject| chatter::boss(c, o.kind);
        if bonds.boss_dying
            && since < 2000
            && from.distance(v.position) < 3.
            && !v.objects.iter().any(|o| boss(&o))
        {
            let won = company.iter().take(WITNESSES);
            (bonds.moments).extend(won.map(|(_, p)| (p.clone(), Interaction::BeatBoss)));
        }
        bonds.boss_dying =
            (v.objects.iter().filter(near).filter(boss)).any(|o| o.hp * 5 <= o.max_hp);
        for talk in [&mut self.conversation, &mut self.whispers] {
            if let Some((account, name)) = talk.as_mut().and_then(|t| t.settled()) {
                let peer = Peer {
                    account,
                    name,
                    person: true,
                };
                bonds.moments.push((peer, Interaction::Talked));
            }
        }
        let moments = std::mem::take(&mut bonds.moments);
        let any = !moments.is_empty();
        for (p, interaction) in moments {
            (self.mind.social).remember(v, p.account, p.name, interaction, 0);
        }
        any
    }
}

#[cfg(test)]
mod tests;
