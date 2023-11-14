use super::*;
use rand::SeedableRng;
use std::collections::BTreeSet;

fn spoken() -> impl Iterator<Item = Meaning> {
    GRAMMAR
        .0
        .iter()
        .filter(|(_, lines)| !lines.is_empty())
        .map(|(m, _)| *m)
}

#[test]
fn every_line_any_bot_can_say_is_understood_by_the_others() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    for p in persona::PERSONAS.iter() {
        let mut voice = Voice::default();
        for meaning in spoken() {
            for i in 0..12 {
                let to = (i % 2 == 0).then_some("Moss");
                let item = (meaning == OfferItem).then_some("Ring of Minor Defense");
                let text = voice.say(meaning, p.identity, to, item, &mut rng);
                let heard = to.map_or(Some(text.clone()), |name| addressed(&text, name));
                assert_eq!(
                    heard.as_deref().and_then(understand),
                    Some(meaning),
                    "{}: {text}",
                    p.name
                );
            }
        }
    }
}

#[test]
fn bots_type_differently_and_never_repeat_themselves_at_once() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    let mut styles = BTreeSet::new();
    for p in persona::PERSONAS.iter() {
        let mut voice = Voice::default();
        let mut own = BTreeSet::new();
        let mut last = String::new();
        for _ in 0..30 {
            voice.say(AskHealth, p.identity, None, None, &mut rng);
            let line = voice.last[&AskHealth].to_owned();
            assert_ne!(line, last, "{}", p.name);
            own.insert(line.clone());
            last = line;
        }
        assert!((2..=4).contains(&own.len()), "{} {own:?}", p.name);
        styles.insert(own);
    }
    assert!(styles.len() > 30, "{} ways to ask", styles.len());
}

#[test]
fn people_are_understood_however_they_put_it() {
    for (text, meaning) in [
        ("hp", AskHealth),
        ("HP POT PLZ", AskHealth),
        ("spare hp??", AskHealth),
        ("any1 got hp", AskHealth),
        ("anyone have a health potion?", AskHealth),
        ("hppp plzzz", AskHealth),
        ("heal pls", AskHeal),
        ("need heal!", AskHeal),
        ("u need hp?", OfferHealth),
        ("ty", Thanks),
        ("thx :D", Thanks),
        ("nty", Decline),
        ("no thx", Decline),
        ("no", Refuse),
        ("yes pls", Accept),
        ("k", Accept),
        ("wat r you selling?", AskOffer),
        ("how much for the robe", AskOffer),
    ] {
        assert_eq!(understand(text), Some(meaning), "{text}");
    }
    for text in [
        "",
        "pls",
        "dont need hp",
        "selling hp",
        "trading 5 vit for exa hp",
        "hp maxed",
        "lol no way",
        "where are you going?",
        "no heal",
    ] {
        let meaning = understand(text);
        assert_eq!(meaning, None, "{text}");
    }
}

#[test]
fn a_name_may_come_first_last_or_after_yo() {
    for text in [
        "moss got hp?",
        "got hp MOSS?",
        "yo moss, got hp",
        "@Moss hp",
    ] {
        let rest = addressed(text, "Moss").unwrap_or_else(|| panic!("{text}"));
        assert_eq!(understand(&rest), Some(AskHealth), "{text}");
    }
    assert_eq!(addressed("did moss got hp", "Moss"), None);
    assert_eq!(addressed("mossy got hp", "Moss"), None);
}

/// Prints samples for reading: `cargo test -- --ignored --nocapture print_what_bots_say`.
#[test]
#[ignore]
fn print_what_bots_say() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    for p in persona::PERSONAS.iter().step_by(19) {
        println!("\n{}", p.name);
        let mut voice = Voice::default();
        for meaning in spoken() {
            let item = (meaning == OfferItem).then_some("Ring of Minor Defense");
            let lines: Vec<_> = (0..4)
                .map(|i| {
                    let to = (i == 3 && !matches!(meaning, Call(_))).then_some("Moss");
                    voice.say(meaning, p.identity, to, item, &mut rng)
                })
                .collect();
            println!("  {meaning:?}: {}", lines.join(" | "));
        }
    }
}

#[test]
fn another_plan_is_told_from_talk_about_a_place() {
    for (text, activity) in [
        ("nah lets do abyss", Some(Activity::Dungeon(0x71b))),
        ("sprite world?", Some(Activity::Dungeon(0x70c))),
        ("how bout gods instead", Some(Activity::Gods)),
        ("i died in abyss", None),
        ("i hate snakes", None),
        ("why snake pit", None),
        ("lets go", None),
    ] {
        assert_eq!(suggestion(text), activity, "{text}");
    }
}

#[test]
fn one_player_is_asked_along_to_a_dungeon_in_many_words() {
    for (text, asks) in [
        ("come sprite with me", true),
        ("sprite?", true),
        ("sprite", true),
        ("wanna do sprite", true),
        ("wanna do sprite with me?", true),
        ("can u come sprite", true),
        ("help me do sprite", true),
        ("follow me to sprite world", true),
        ("is sprite open?", false),
        ("sprite open?", false),
        ("no sprite", false),
        ("dont do sprite", false),
        ("i died in sprite", false),
        ("whats in sprite", false),
        ("sprite is so easy lol", false),
    ] {
        assert_eq!(asked_dungeon(text), asks.then_some(0x70c), "{text}");
    }
}
