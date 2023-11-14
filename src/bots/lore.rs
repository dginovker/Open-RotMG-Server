//! What the game's own data says about the things a chat names, so the model need not guess.
use super::*;
use crate::content::{ConsumableEffect, item_values::DEFENSE};
use pursuits::market::{Market, goods_text, named, short_name, slot_word};
use social::phrases;

const SPEED: i32 = 0xa21;
const ATTACK: i32 = 0xa1f;
const LINES: usize = 4;
const FACTS: usize = 2;
const STATS: [(&str, &str); 8] = [
    ("life", "u get more hp"),
    ("mana", "u get more mp"),
    ("attack", "u hit harder"),
    ("defense", "u take less dmg"),
    ("speed", "u walk faster"),
    ("dexterity", "u shoot faster"),
    ("vitality", "hp comes back faster"),
    ("wisdom", "mp comes back faster"),
];
/// Boost drinks have no price, so the price list has no short names for them.
const DRINKS: [(&str, &str); 8] = [
    ("tdef", "Tincture of Defense"),
    ("tdex", "Tincture of Dexterity"),
    ("tlife", "Tincture of Life"),
    ("tmana", "Tincture of Mana"),
    ("edef", "Effusion of Defense"),
    ("edex", "Effusion of Dexterity"),
    ("elife", "Effusion of Life"),
    ("emana", "Effusion of Mana"),
];
/// Names of items that are ordinary words too: they count only when someone asks about them.
const WORDS: &str = "acclaim ancient ass at attack bone cosmic covert crown defense divine doom drake elder ep foul \
    general guidance jug l life mana master milk moon oreo plane prot pyramid rage renewing roc \
    shadow sky speed sphinx storms valentine";
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    What,
    Price,
    Source,
    Users,
    Use,
    Own,
}
const ASKS: &[(&str, Ask)] = &[
    ("what is", Ask::What),
    ("what s", Ask::What),
    ("whats", Ask::What),
    ("wat is", Ask::What),
    ("wats", Ask::What),
    ("what are", Ask::What),
    ("what r", Ask::What),
    ("what does", Ask::What),
    ("how good is", Ask::What),
    ("how good are", Ask::What),
    ("how much is", Ask::Price),
    ("how much are", Ask::Price),
    ("where do i get", Ask::Source),
    ("where do u get", Ask::Source),
    ("where can i get", Ask::Source),
    ("where to get", Ask::Source),
    ("who uses", Ask::Users),
    ("who can use", Ask::Users),
    ("can i use", Ask::Use),
    ("can i wear", Ask::Use),
    ("u got", Ask::Own),
    ("u have", Ask::Own),
    ("got any", Ask::Own),
];
/// Words that make a question about something other than an item.
const ELSEWHERE: &str = "up that this it ur your u you ya my me i we he she they his her their these those going wrong \
    new next good best happening on here there name level lvl";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Item(i32),
    Dungeon(u16, &'static str),
}

fn plain(text: &str) -> String {
    crate::content::item_values::plain_name(text)
}

fn topic(name: &str, c: &Content) -> Option<Topic> {
    let single = name.strip_suffix('s').unwrap_or(name);
    [name, single].into_iter().find_map(|name| {
        let drink = DRINKS.iter().find(|(short, _)| *short == name);
        let name = drink.map_or(name, |(_, full)| full);
        named(name, c)
            .map(Topic::Item)
            .or_else(|| phrases::dungeon(name).map(|(portal, name)| Topic::Dungeon(portal, name)))
    })
}

/// What a question like "what is dhide" is about.
fn asked(text: &str) -> Option<(Ask, String)> {
    let text = format!(" {} ", plain(text));
    let (mut ask, rest) = ASKS
        .iter()
        .find_map(|(words, ask)| Some((*ask, text.split_once(&format!(" {words} "))?.1)))?;
    let mut words: Vec<_> = rest.split_whitespace().collect();
    if matches!(words.first(), Some(&("a" | "an" | "the" | "any" | "some"))) {
        words.remove(0);
    }
    if let Some(end) = words.iter().position(|w| {
        matches!(
            *w,
            "do" | "for" | "worth" | "mean" | "again" | "lol" | "pls" | "plz"
        )
    }) {
        if ask == Ask::What && words[end] == "worth" {
            ask = Ask::Price;
        }
        words.truncate(end);
    }
    if words.len() > 1 {
        words.pop_if(|w| matches!(*w, "pot" | "pots" | "potion" | "potions"));
    }
    let about_items = !words
        .iter()
        .any(|word| ELSEWHERE.split(' ').any(|w| w == *word));
    ((1..=5).contains(&words.len()) && about_items).then(|| (ask, words.join(" ")))
}

/// A question about a thing, not about what someone owns.
pub(super) fn asks(text: &str) -> bool {
    asked(text).is_some_and(|(ask, _)| ask != Ask::Own)
}

/// Everything a line names, as it was written, longest names first.
fn topics(text: &str, c: &Content) -> Vec<(String, Topic)> {
    let question = asked(text);
    let text = plain(text);
    let words: Vec<_> = text.split_whitespace().collect();
    let (mut found, mut at) = (vec![], 0);
    while at < words.len() {
        let longest = 5.min(words.len() - at);
        let hit = (1..=longest).rev().find_map(|n| {
            let name = words[at..at + n].join(" ");
            let meant = !WORDS.split(' ').any(|word| word == name)
                || question.as_ref().is_some_and(|(_, q)| *q == name);
            let topic = topic(&name, c).filter(|_| meant)?;
            Some((n, name, topic))
        });
        at += hit.as_ref().map_or(1, |(n, ..)| *n);
        found.extend(hit.map(|(_, name, topic)| (name, topic)));
    }
    found
}

/// The gear with a price that a line names, by its trade name.
pub(super) fn priced_gear(text: &str, c: &Content) -> Option<String> {
    topics(text, c).into_iter().find_map(|(_, topic)| {
        let Topic::Item(kind) = topic else {
            return None;
        };
        let gear = c.objects[&(kind as u16)].stat_increase.is_none();
        (gear && c.item_values.quote_range(kind).is_ok())
            .then(|| short_name(kind, c).ok())
            .flatten()
    })
}

/// "1", "3 to 4" or "1.5", from twelfths.
fn amount(min: u64, max: u64) -> String {
    let number = |twelfths: u64| {
        let text = format!("{:.1}", twelfths as f64 / 12.);
        text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
    };
    if min == max {
        number(min)
    } else {
        format!("{} to {}", number(min), number(max))
    }
}

/// "about 1 spd", or "3 to 4 for 1 def" for what is worth less than one.
fn price(kind: i32, c: &Content) -> Result<Option<String>> {
    let value = c.item_values.get(kind);
    let value = value.and_then(|v| v.range.zip(v.relation.as_ref()));
    let Some((range, relation)) = value.filter(|_| !c.objects[&(kind as u16)].soulbound) else {
        return Ok(None);
    };
    let potion = c.objects[&(relation.denomination as u16)]
        .stat_increase
        .is_some();
    let (unit, price) = if potion {
        (relation.denomination, relation.quantity)
    } else {
        (DEFENSE, range)
    };
    let unit = short_name(unit, c)?;
    Ok(Some(if price.max < 12 {
        let count = amount(144 / price.max, 144 / price.min);
        format!("{count} for 1 {unit}")
    } else {
        format!("about {} {unit}", amount(price.min, price.max))
    }))
}

fn worth(kind: i32, c: &Content) -> Result<String> {
    Ok(if c.objects[&(kind as u16)].soulbound {
        "soulbound, can't be traded".into()
    } else if let Some(price) = price(kind, c)? {
        format!("price: {price}")
    } else if kind == DEFENSE {
        "other prices are counted in it".into()
    } else {
        "you don't know its price".into()
    })
}

/// The classes that can put this on, all of them for a ring.
fn users(o: &crate::content::Object, c: &Content) -> Vec<String> {
    let classes = c.classes.keys().map(|class| &c.objects[class]);
    classes
        .filter(|class| class.slots[..4].contains(&o.slot_type))
        .map(|class| class.name.to_lowercase())
        .collect()
}

fn boost(o: &crate::content::Object) -> Option<(usize, i32, u64)> {
    o.consumable_effects.iter().find_map(|e| match e {
        ConsumableEffect::Boost {
            index,
            amount,
            duration,
            ..
        } => Some((*index, *amount, duration / 1000)),
        _ => None,
    })
}

/// Where a stat potion comes from.
fn sources(kind: i32) -> Vec<&'static str> {
    let gods = matches!(kind, DEFENSE | SPEED | ATTACK).then_some("gods");
    gods.into_iter().chain(calls::sources(kind)).collect()
}

/// Ways to answer a plain question about one thing. The model got 1 in 4 of these wrong with the facts before it.
pub(super) fn answers(
    text: &str,
    class: Option<u16>,
    v: &PlayerView,
    c: &Content,
    market: &Market,
) -> Result<Vec<String>> {
    let Some((ask, topic)) = asked(text).and_then(|(ask, name)| Some((ask, topic(&name, c)?)))
    else {
        return Ok(vec![]);
    };
    let kind = match (ask, topic) {
        (_, Topic::Item(kind)) => kind,
        (Ask::What, Topic::Dungeon(portal, name)) => {
            let Some(potion) = calls::reward(portal) else {
                return Ok(vec![]);
            };
            let potion = short_name(potion, c)?;
            return Ok(vec![
                format!("{name}, good for {potion}"),
                format!("dungeon with {potion} pots"),
            ]);
        }
        _ => return Ok(vec![]),
    };
    let o = c.get(u16::try_from(kind)?)?;
    let gear = slot_word(o.slot_type).map(|word| {
        let tier = o.tier.map_or("untiered".into(), |t| format!("t{t}"));
        (format!("{tier} {word}"), users(o, c))
    });
    let short = short_name(kind, c)?;
    let selling = market.offer().filter(|[give, _]| give.kind == kind);
    if let (Ask::Price | Ask::Own, Some([_, want])) = (ask, selling) {
        return Ok(vec![format!(
            "{} for mine",
            goods_text(want, c)?.to_lowercase()
        )]);
    }
    let lines = match (ask, gear) {
        (Ask::Own, _) => match market.count(v, kind) {
            0 => vec!["nah".into(), "nope none".into(), format!("no {short}")],
            n => vec![format!("ya got {n}"), format!("got {n}"), format!("ya {n}")],
        },
        (Ask::Price, _) if o.soulbound => {
            vec!["cant trade it, soulbound".into(), "its soulbound".into()]
        }
        (Ask::Price, _) => match price(kind, c)? {
            Some(price) => vec![
                format!("usually {price}"),
                format!("{price} i think"),
                price,
            ],
            None => vec![],
        },
        (Ask::What, Some((gear, users))) => vec![
            format!("{}, {gear}", o.name),
            format!("{gear}, its {}", o.name),
            format!("{} {gear}", users[..users.len().min(2)].join(" n ")),
        ],
        (Ask::Users, Some((_, users))) => vec![users.join(" "), users.join(" n ")],
        (Ask::Use, Some((_, users))) => match class {
            None => vec![],
            Some(class) if users.contains(&c.objects[&class].name.to_lowercase()) => {
                vec!["ye u can".into(), "ya".into()]
            }
            Some(_) => {
                let users = users[..users.len().min(2)].join(" n ");
                vec![format!("nah its for {users}"), format!("no, {users} only")]
            }
        },
        (Ask::What, None) => {
            if let Some((index, amount, seconds)) = boost(o) {
                let (stat, effect) = STATS[index];
                vec![
                    format!("+{amount} {stat} for {seconds} sec"),
                    format!("{effect} for {seconds} sec"),
                ]
            } else if let Some(effect) = effect(o) {
                vec![format!("{short} pot, {effect}"), format!("a pot, {effect}")]
            } else {
                vec![]
            }
        }
        (Ask::Source, None) if o.stat_increase.is_some() => {
            let from = sources(kind).join(" or ");
            vec![from.clone(), format!("try {from}")]
        }
        _ => vec![],
    };
    Ok(lines.into_iter().map(|line| line.to_lowercase()).collect())
}

/// What a stat potion does for whoever drinks it.
fn effect(o: &crate::content::Object) -> Option<&'static str> {
    let (id, _) = o.stat_increase?;
    let index = crate::content::STATS.iter().position(|(s, _)| *s == id)?;
    Some(STATS[index].1)
}

fn item(
    kind: i32,
    (name, class): (&str, Option<u16>),
    v: &PlayerView,
    c: &Content,
    market: &Market,
) -> Result<String> {
    let o = c.get(u16::try_from(kind)?)?;
    let what = if let Some(effect) = effect(o) {
        let from = sources(kind).join(" and ");
        format!("potion, {effect} for good, comes from {from}")
    } else if let Some((index, amount, seconds)) = boost(o) {
        let (stat, effect) = STATS[index];
        format!("drink, +{amount} {stat} for {seconds} seconds, {effect}")
    } else if let Some(word) = slot_word(o.slot_type) {
        let tier = o.tier.map_or("untiered".into(), |t| format!("tier {t}"));
        let users = users(o, c);
        let own = class.map_or(String::new(), |class| {
            let class = c.objects[&class].name.to_lowercase();
            let can = ["can't", "can"][usize::from(users.contains(&class))];
            format!("; {name} is a {class} and {can} use it")
        });
        format!("{tier} {word} for {}{own}", users.join(", "))
    } else {
        "single-use item".into()
    };
    let own = match (market.offer(), market.count(v, kind)) {
        (Some([give, want]), _) if give.kind == kind => {
            format!("you sell it for {}", goods_text(want, c)?)
        }
        (Some([give, want]), _) if want.kind == kind => {
            format!("you want to buy it for {}", goods_text(give, c)?)
        }
        _ if v.character.items[..4].contains(&kind) => "you are wearing one".into(),
        (_, 0) => "you have none".into(),
        (_, n) => format!("you have {n}"),
    };
    Ok(format!("{}, {what}; {}; {own}", o.name, worth(kind, c)?))
}

fn dungeon(portal: u16, name: &str, c: &Content) -> Result<String> {
    Ok(match calls::reward(portal) {
        Some(potion) => format!("{name}, a dungeon; good for {}", short_name(potion, c)?),
        None => format!("{name}, a dungeon"),
    })
}

/// At most two facts about what the newest `lines` name, and a warning when the last one asks about nothing known.
pub(super) fn facts<'a>(
    lines: impl Iterator<Item = &'a str>,
    speaker: (&str, Option<u16>),
    v: &PlayerView,
    c: &Content,
    market: &Market,
) -> Result<String> {
    let (mut told, mut text) = (Vec::new(), String::new());
    for (age, line) in lines.take(LINES).enumerate() {
        let mut named = topics(line, c);
        if age == 0
            && let Some((Ask::What | Ask::Price, name)) = asked(line)
            && named.is_empty()
            && !conversation::VOICE.to_lowercase().contains(&name)
            && !c.objects.values().any(|o| plain(&o.name).contains(&name))
        {
            text += &format!(
                "Lookup: you know no item, place or monster called \"{name}\". If they mean one, say you don't know it.\n"
            );
        }
        // "dhide for 1 spd" is about the armor.
        let potion = |topic: &Topic| matches!(topic, Topic::Item(kind) if c.objects[&(*kind as u16)].stat_increase.is_some());
        named.retain(|(_, topic)| age == 0 || !potion(topic));
        named.sort_by_key(|(_, topic)| potion(topic));
        for (name, topic) in named {
            if told.len() < FACTS && !told.contains(&topic) {
                told.push(topic);
                let fact = match topic {
                    Topic::Item(kind) => item(kind, speaker, v, c, market)?,
                    Topic::Dungeon(portal, name) => dungeon(portal, name, c)?,
                };
                text += &format!("Lookup: {name} = {fact}.\n");
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(lines: &[&str]) -> String {
        let (c, mut v) = quest_tests::fixture();
        v.character.items[4] = 2771;
        let milo = ("Milo", Some(crate::content::WIZARD));
        facts(lines.iter().copied(), milo, &v, &c, &Market::default()).unwrap()
    }

    #[test]
    fn a_question_about_an_item_gets_its_true_name_use_and_price() {
        // Daniel, Dec 28 2026: "idk what that is lol", then "dragonhide armor lvl 20s wear".
        let dhide = told(&["what is dhide"]);
        assert!(
            dhide.starts_with("Lookup: dhide = Drake Hide Armor, tier 9 leather armor for "),
            "{dhide}"
        );
        assert!(
            dhide.contains("archer, ") && dhide.contains("Milo is a wizard and can't use it"),
            "{dhide}"
        );
        assert!(
            dhide.ends_with("; price: about 1 spd; you have 1.\n"),
            "{dhide}"
        );
        for (line, start, end) in [
            (
                "whats a dbow",
                "dbow = Doom Bow, untiered bow for ",
                "; you have none.\n",
            ),
            (
                "what does tdex do?",
                "tdex = Tincture of Dexterity, drink, +15 dexterity for 30 seconds, u shoot faster",
                "none.\n",
            ),
            (
                "Moss what is doom worth",
                "doom = Doom Bow",
                "price: about 7 def; you have none.\n",
            ),
            (
                "what is dex",
                "dex = Potion of Dexterity, potion, u shoot faster for good, comes from sprite world",
                "price: 3 for 1 def; you have none.\n",
            ),
            (
                "where do i get vit",
                "vit = Potion of Vitality, potion, hp comes back faster for good, comes from abyss; ",
                "price: about 2 def; you have none.\n",
            ),
            (
                "whats udl",
                "udl = undead lair, a dungeon",
                "good for wis.\n",
            ),
        ] {
            let fact = told(&[line]);
            assert!(fact.starts_with(&format!("Lookup: {start}")), "{fact}");
            assert!(fact.ends_with(end), "{fact}");
        }
    }

    #[test]
    fn a_plain_question_about_one_thing_is_answered_from_the_games_data() {
        let (c, mut v) = quest_tests::fixture();
        v.character.items[4] = 2771;
        let says = |text: &str| {
            let market = Market::default();
            answers(text, Some(crate::content::WIZARD), &v, &c, &market).unwrap()
        };
        for (question, answer) in [
            ("what is dhide", "drake hide armor, t9 leather armor"),
            ("can i wear dhide?", "nah its for rogue n archer"),
            ("can i use a doom bow", "nah its for archer n huntress"),
            ("can i wear a robe of the master", "ye u can"),
            ("how much is dhide", "about 1 spd"),
            ("u got dhide?", "ya got 1"),
            ("do u have any def pots", "nope none"),
            ("what is a spd pot worth", "3 to 4 for 1 def"),
            ("how much is tdex", "its soulbound"),
            ("whats a dbow", "doom bow, untiered bow"),
            ("what does tdex do", "+15 dexterity for 30 sec"),
            ("what is dex", "dex pot, u shoot faster"),
            ("whats udl", "undead lair, good for wis"),
            ("where do i get vit", "abyss"),
            ("where do i get spd pots", "gods or snake pit"),
        ] {
            let said = says(question);
            assert!(said.contains(&answer.to_owned()), "{question}: {said:?}");
            assert!(said.iter().all(|line| line.len() <= 45), "{said:?}");
        }
        for other in [
            "what is that",
            "whats up",
            "u got a gf?",
            "where do i get a gf",
        ] {
            assert_eq!(says(other), Vec::<String>::new(), "{other}");
        }
    }

    #[test]
    fn an_unknown_item_is_called_unknown_and_other_questions_are_left_alone() {
        let unknown = told(&["what is a frostfang blade"]);
        assert!(
            unknown.contains("no item, place or monster called \"frostfang blade\""),
            "{unknown}"
        );
        for line in [
            "what is that",
            "whats up",
            "whats ur name",
            "what is a godland",
            "doom is coming get a life",
            "nice hat",
        ] {
            assert_eq!(told(&[line]), "", "{line}");
        }
    }

    #[test]
    fn an_offer_brings_the_armor_from_earlier_lines_and_stays_short() {
        assert_eq!(
            told(&["good deal?", "i buy for 1 spd"]),
            "",
            "spd is only the price"
        );
        let facts = told(&["i buy for 1 spd", "lol", "what is dhide", "what is hydra"]);
        assert_eq!(facts.lines().count(), 2, "{facts}");
        assert!(
            facts.contains("spd = Potion of Speed") && facts.contains("dhide = Drake"),
            "{facts}"
        );
        assert!(facts.len() < 500, "{facts}");
        let once = told(&["dhide for 1 spd", "what is dhide"]);
        assert!(once.starts_with("Lookup: dhide = "), "{once}");
        assert_eq!(once.matches("Drake Hide").count(), 1, "{once}");
    }
}
