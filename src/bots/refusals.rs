//! When nobody takes a person up on a call or an offer, one player sometimes says why not.
use super::*;
use rand::seq::SliceRandom;

/// By then everyone who heard it has made up their mind.
const WEIGHING_MS: u64 = 4500;
/// Saying the same again within this time neither restarts the wait nor gets a second answer.
const REMEMBERED_MS: u64 = 60_000;

/// What one player made of it. The lowest rank explains best.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Answer {
    Coming,
    No { rank: u32, lines: Vec<String> },
}
impl Answer {
    pub(super) fn no(rank: u32, lines: &[&str]) -> Self {
        let lines = lines.iter().map(|line| (*line).to_owned()).collect();
        Self::No { rank, lines }
    }
}
struct Heard {
    at: u64,
    answered: bool,
    coming: BTreeSet<i32>,
    best: Option<(u32, i32, Vec<String>)>,
}
/// What people called or offered lately, by account and words.
#[derive(Default)]
pub(crate) struct Refusals(BTreeMap<(i32, String), Heard>);
impl Refusals {
    pub(super) fn weigh(
        &mut self,
        person: i32,
        words: &str,
        (bot, answer): (i32, Answer),
        now: u64,
    ) {
        self.0.retain(|_, h| now < h.at + REMEMBERED_MS);
        let heard = self
            .0
            .entry((person, words.to_owned()))
            .or_insert_with(|| Heard {
                at: now,
                answered: false,
                coming: BTreeSet::new(),
                best: None,
            });
        match answer {
            Answer::Coming => {
                heard.coming.insert(bot);
            }
            Answer::No { rank, lines } => {
                heard.coming.remove(&bot);
                if heard.best.as_ref().is_none_or(|b| (rank, bot) < (b.0, b.1)) {
                    heard.best = Some((rank, bot, lines));
                }
            }
        }
    }
    pub(super) fn coming(&self, person: i32, words: &str) -> usize {
        let heard = self.0.get(&(person, words.to_owned()));
        heard.map_or(0, |h| h.coming.len())
    }
    /// `bot` can't go for now after all; true when others counted on it.
    pub(super) fn stay(&mut self, person: i32, words: &str, bot: i32) -> bool {
        let heard = self.0.get_mut(&(person, words.to_owned()));
        heard.is_some_and(|h| h.coming.remove(&bot))
    }
    /// True once: the first to set off tells the person.
    pub(super) fn set_off(&mut self, person: i32, words: &str) -> bool {
        let heard = self.0.get_mut(&(person, words.to_owned()));
        heard.is_some_and(|h| !std::mem::replace(&mut h.answered, true))
    }
    /// What `bot` says when it fell to it to explain. Mostly nobody says anything, as in 2012.
    pub(super) fn speak(&mut self, bot: i32, now: u64, rng: &mut impl Rng) -> Option<String> {
        let (key, heard) = self.0.iter_mut().find(|(_, h)| {
            !h.answered
                && h.coming.is_empty()
                && now >= h.at + WEIGHING_MS
                && h.best.as_ref().is_some_and(|b| b.1 == bot)
        })?;
        let key = key.clone();
        if !rng.gen_ratio(1, 3) {
            self.0.remove(&key);
            return None;
        }
        heard.answered = true;
        let said = heard.best.as_ref()?.2.choose(rng)?.clone();
        tracing::info!(
            target: crate::lag_log::OUTCOME,
            account = bot,
            person = key.0,
            length = said.len(),
            "bot said why nobody came"
        );
        Some(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_player_sometimes_says_why_and_nobody_does_after_a_yes() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let no = |rank, line| Answer::no(rank, &[line]);
        let (mut said, mut now) = (0, 0);
        for _ in 0..300 {
            let mut heard = Refusals::default();
            heard.weigh(5, "sprite", (11, no(4, "im only lvl 9")), now);
            heard.weigh(5, "sprite", (12, no(0, "maxed dex already")), now + 100);
            assert_eq!(
                heard.speak(12, now + 1000, &mut rng),
                None,
                "others may still come"
            );
            now += WEIGHING_MS;
            assert_eq!(
                heard.speak(11, now, &mut rng),
                None,
                "a better answer exists"
            );
            let line = heard.speak(12, now, &mut rng);
            said += usize::from(line.is_some());
            assert!(line.is_none_or(|line| line == "maxed dex already"));
            assert_eq!(heard.speak(12, now, &mut rng), None, "once");
        }
        assert!((60..140).contains(&said), "silence stays normal: {said}");

        let mut heard = Refusals::default();
        heard.weigh(5, "sprite", (11, no(0, "nah")), now);
        heard.weigh(5, "sprite", (12, Answer::Coming), now);
        assert_eq!(heard.coming(5, "sprite"), 1);
        for _ in 0..50 {
            let said = heard.speak(11, now + WEIGHING_MS, &mut rng);
            assert_eq!(said, None, "someone is on the way");
        }
        assert!(heard.set_off(5, "sprite"));
        assert!(!heard.set_off(5, "sprite"), "only the first says so");
        heard.weigh(5, "sprite", (12, no(3, "low hp")), now);
        assert_eq!(heard.coming(5, "sprite"), 0);
    }
}
