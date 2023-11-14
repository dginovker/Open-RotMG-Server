//! What players say to each other in short, both ways: `understand` reads every line `Voice::say` can write.
use crate::bots::{calls::Activity, persona};
use rand::{Rng, seq::SliceRandom};
use std::{
    collections::{BTreeMap, HashMap},
    sync::LazyLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::bots) enum Meaning {
    AskHeal,
    AskHealth,
    OfferHealth,
    /// The answer to a request: come and trade for it.
    Give,
    Accept,
    /// Will not give what was asked for.
    Refuse,
    /// Does not want what was offered.
    Decline,
    Thanks,
    ThanksHeal,
    Greet,
    FullRealm,
    OfferItem,
    Call(Activity),
    // Only people say these, to a bot they are talking with.
    FollowMe,
    LetsGo,
    WaitHere,
    Release,
    WhoAreYou,
    AreYouBot,
    AnyoneReal,
    AskOffer,
    Coming,
}
use Meaning::*;

/// Meaning, what bots say for it, and what else people say for it. `{item}` stands for any words.
const LINES: &[(Meaning, &[&str], &[&str])] = &[
    (
        AskHeal,
        &[
            "heal",
            "heal plz",
            "heal pls",
            "need heal",
            "heal me",
            "heals?",
        ],
        &[
            "i need heal",
            "can u heal",
            "can u heal me",
            "can i have heal",
            "any1 heal",
            "can any1 heal",
            "heal here",
            "heal priest",
            "priest heal",
            "need priest",
        ],
    ),
    (
        AskHealth,
        &[
            "hp?",
            "spare hp?",
            "got hp?",
            "any1 got hp?",
            "hp plz",
            "need hp",
            "hp pot?",
            "got a spare hp?",
            "hp pot plz",
            "any1 got a hp pot?",
        ],
        &[
            "i need hp",
            "i want hp",
            "u got hp",
            "do u have hp",
            "i got no hp",
            "any1 hp",
            "can u hp",
            "can any1 hp",
            "can i have hp",
            "give hp",
            "give me hp",
            "gimme hp",
            "yes hp",
        ],
    ),
    (
        OfferHealth,
        &[],
        &[
            "take hp",
            "want hp",
            "u want hp",
            "u need hp",
            "any1 want hp",
            "any1 need hp",
            "free hp",
            "i got hp",
            "got hp for u",
            "i got hp for u",
            "here hp",
        ],
    ),
    (
        Give,
        &[
            "here",
            "here u go",
            "take it",
            "got u",
            "trade me",
            "k trade",
        ],
        &["trade", "i got u", "yes here", "yes take it", "come here"],
    ),
    (
        Accept,
        &["ya", "k", "sure", "ya plz", "yes plz", "ok"],
        &["yes ty", "yes i do", "i do", "want it", "yes i want it"],
    ),
    (
        Refuse,
        &["nah", "no", "nope", "sry no", "nah sry"],
        &["sry", "cant", "cant sry", "dont got", "i dont got"],
    ),
    (
        Decline,
        &["nty", "no thx", "no ty", "im good", "nah im good"],
        &["i got enough", "dont need", "dont need it"],
    ),
    (
        Thanks,
        &["ty", "thx", "tyty", "thanks", "tyvm", "thank u"],
        &["ty so much", "ty for hp"],
    ),
    (
        ThanksHeal,
        &[
            "ty priest",
            "thx priest",
            "ty for heal",
            "ty 4 heal",
            "nice heal",
        ],
        &[],
    ),
    (Greet, &["yo", "sup", "hey", "hi", "oh hey"], &["hello"]),
    (
        FullRealm,
        &["realm full", "full", "all full", "realm is full"],
        &["realm is full waiting here"],
    ),
    (
        OfferItem,
        &[
            "want {item}?",
            "u want {item}?",
            "free {item}",
            "u need {item}?",
        ],
        &[],
    ),
    (Call(Activity::Help), &[], &["tp", "tp me", "tp to me"]),
    (
        Call(Activity::Gods),
        &[
            "train here",
            "train",
            "gods train",
            "tp train",
            "train tp",
            "train at gods",
        ],
        &["gods", "gods here", "tp gods", "tp to train"],
    ),
    (
        Call(Activity::Demon),
        &[],
        &["tp demon", "demon here", "demon"],
    ),
    (
        Call(Activity::Sphinx),
        &[],
        &["tp sphinx", "sphinx here", "sphinx"],
    ),
];

/// What only people say.
const PEOPLE: &[(Meaning, &[&str])] = &[
    (
        FollowMe,
        &[
            "follow me",
            "ok follow me",
            "follow",
            "come",
            "ok come",
            "come with me",
        ],
    ),
    (LetsGo, &["lets go", "ok lets go", "come on", "cmon"]),
    (
        WaitHere,
        &[
            "wait",
            "wait here",
            "wait here a sec",
            "wait a sec",
            "wait up",
            "wait for me",
            "hold on",
            "hold on a sec",
            "sec",
            "gimme a sec",
            "stay",
            "stay here",
            "dont move",
        ],
    ),
    (
        Release,
        &[
            "nvm",
            "ok nvm",
            "nvm go",
            "go",
            "ok go",
            "go do ur thing",
            "nvm go do ur thing",
            "u can go",
            "nvm u can go",
            "stop following me",
            "stop following",
            "dont follow me",
            "leave me alone",
            "bye",
            "ok bye",
            "cya",
            "gtg",
            "ok gtg",
            "i gtg",
            "gtg bye",
            "ok gtg bye",
            "gtg cya",
            "bye gtg",
            "gotta go",
            "ok gotta go",
            "i gotta go",
        ],
    ),
    (
        Coming,
        &[
            "omw",
            "im omw",
            "ok omw",
            "otw",
            "on my way",
            "coming",
            "im coming",
            "ok coming",
            "wait im coming",
            "wait omw",
            "sec im coming",
            "tping",
        ],
    ),
    (
        WhoAreYou,
        &[
            "do i know u",
            "who r u",
            "who are u",
            "how do u know me",
            "do u know me",
            "u know me",
            "have we met",
            "remember me",
            "do u remember me",
        ],
    ),
    (
        AreYouBot,
        &[
            "bot",
            "r u a bot",
            "are u a bot",
            "u a bot",
            "ur a bot",
            "u r a bot",
            "is this a bot",
            "r u real",
            "are u real",
            "r u human",
            "are u human",
        ],
    ),
    (
        AnyoneReal,
        &[
            "is any1 here a real person",
            "is any1 here real",
            "is any1 real here",
            "is any1 real",
            "any1 real here",
            "any1 here real",
            "any real people here",
            "any real players here",
            "are there any real people here",
            "are there any real players here",
            "is any1 here human",
            "any humans here",
            "is every1 here a bot",
            "is every1 a bot",
            "r u all bots",
            "are u all bots",
        ],
    ),
    (
        AskOffer,
        &[
            "what r u selling",
            "what are u selling",
            "what u selling",
            "wat r u selling",
            "whats ur price",
            "how much",
            "how much is it",
            "how much is that",
            "how much do u want",
            "how much for {item}",
            "what do u want for {item}",
            "i want that {item}",
            "can i buy {item}",
        ],
    ),
];

const DUNGEONS: &[(u16, &[&str])] = &[
    (0x717, &["pc", "pirate cave"]),
    (0x718, &["snake", "snakes", "snake pit"]),
    (0x71b, &["abyss"]),
    (0x71a, &["udl", "undead lair"]),
    (0x70c, &["sprite", "sprites", "sprite world"]),
    (0x730, &["ot", "trench", "ocean trench"]),
    (crate::dungeon::tomb::PORTAL, &["tomb"]),
    (0x890, &["lab", "mad lab"]),
];
const DUNGEON_CALLS: [&str; 5] = ["{} here", "{}", "{} tp", "tp {}", "{} open"];

/// The portal and full name of a dungeon, by any name for it.
pub(in crate::bots) fn dungeon(name: &str) -> Option<(u16, &'static str)> {
    let (portal, names) = DUNGEONS.iter().find(|(_, names)| names.contains(&name))?;
    Some((*portal, *names.last()?))
}

pub(in crate::bots) fn dungeon_name(portal: u16) -> Option<&'static str> {
    let (_, names) = DUNGEONS.iter().find(|(known, _)| *known == portal)?;
    names.last().copied()
}

/// One spelling for each word, then every other spelling of it.
const WORDS: &[(&str, &[&str])] = &[
    ("hp", &["health", "hpot", "hpots", "hppot", "hppots"]),
    ("heal", &["heals", "healing"]),
    ("any1", &["anyone", "anybody", "ne1", "some1", "someone"]),
    ("got", &["have", "has", "hav"]),
    ("u", &["you"]),
    ("need", &["needs"]),
    ("want", &["wants"]),
    (
        "yes",
        &[
            "ya", "yea", "yeah", "yep", "yup", "ye", "sure", "k", "kk", "ok", "okay",
        ],
    ),
    ("no", &["nah", "nope", "naw"]),
    ("no ty", &["nty", "noty"]),
    (
        "ty",
        &[
            "thx", "thanks", "thank", "thnx", "thanx", "tnx", "tyty", "tyvm", "tysm",
        ],
    ),
    ("sry", &["sorry"]),
    ("for", &["4"]),
    ("to", &["2"]),
    ("dont", &["don't"]),
    ("cant", &["can't"]),
    ("im", &["i'm"]),
    ("tp", &["teleport", "tele"]),
    ("gods", &["god", "godlands"]),
    ("sphinx", &["sphynx", "sphynix"]),
];
const FILLER: &[&str] = &[
    "a", "an", "the", "any", "some", "1", "one", "spare", "extra", "pot", "pots", "potion",
    "potions", "plz", "pls", "please", "plox",
];
const TYPOS: &[(&str, &str)] = &[
    ("heal", "hael"),
    ("need", "nede"),
    ("want", "wnat"),
    ("spare", "sapre"),
    ("here", "hre"),
    ("trade", "tarde"),
    ("sure", "suer"),
    ("train", "trian"),
    ("snake", "snkae"),
    ("abyss", "abbys"),
    ("realm", "relam"),
];

static SPELLINGS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    let mut words: HashMap<_, _> = WORDS
        .iter()
        .flat_map(|(word, others)| others.iter().map(|o| (*o, *word)))
        .chain(FILLER.iter().map(|w| (*w, "")))
        .collect();
    for (word, typo) in TYPOS {
        words.insert(typo, words.get(word).copied().unwrap_or(word));
    }
    words
});

type Said = BTreeMap<Meaning, Vec<String>>;
static GRAMMAR: LazyLock<(Said, HashMap<String, Meaning>)> = LazyLock::new(|| {
    let mut said = Said::new();
    let mut heard = HashMap::new();
    let owned = |lines: &[&str]| lines.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let calls = DUNGEONS.iter().map(|(portal, names)| {
        let lines = DUNGEON_CALLS
            .iter()
            .flat_map(|call| names.iter().map(|name| call.replace("{}", name)));
        (Call(Activity::Dungeon(*portal)), lines.collect(), vec![])
    });
    for (meaning, ours, others) in LINES
        .iter()
        .map(|(m, ours, others)| (*m, owned(ours), owned(others)))
        .chain(PEOPLE.iter().map(|(m, lines)| (*m, vec![], owned(lines))))
        .chain(calls)
    {
        for line in ours.iter().chain(&others) {
            let prior = heard.insert(plain(line), meaning);
            assert!(
                prior.is_none_or(|m| m == meaning),
                "{line:?} means both {prior:?} and {meaning:?}"
            );
        }
        said.insert(meaning, ours);
    }
    (said, heard)
});

fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| c.is_ascii_punctuation() && !matches!(c, '{' | '}'))
}

fn plain(text: &str) -> String {
    let mut words = Vec::new();
    let text = text.to_lowercase();
    let smiley = |w: &str| w.starts_with([':', ';']);
    for word in text.split([' ', ',']).filter(|w| !smiley(w)) {
        // "hppp" and "plzzz"; no word here has three of one letter.
        let letters: Vec<char> = bare(word).chars().collect();
        let word: String = letters
            .chunk_by(|a, b| a == b)
            .flat_map(|run| &run[..if run.len() > 2 { 1 } else { run.len() }])
            .collect();
        words.push(SPELLINGS.get(word.as_str()).map_or(word, |w| w.to_string()));
    }
    words.retain(|w| !w.is_empty());
    words.dedup();
    words.join(" ")
}

/// `text` without `name`, when it is called out first, last or after a "yo".
pub(in crate::bots) fn addressed(text: &str, name: &str) -> Option<String> {
    let mut words: Vec<_> = text.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    let at = words
        .iter()
        .position(|w| bare(w).eq_ignore_ascii_case(name))?;
    let hailed = at == 1 && understand(words[0]) == Some(Greet);
    if at != 0 && at + 1 != words.len() && !hailed {
        return None;
    }
    words.remove(at);
    if hailed && words.len() > 1 {
        words.remove(0);
    }
    Some(words.join(" "))
}

/// What a line without a name in it means, if it is one of ours.
pub(in crate::bots) fn understand(text: &str) -> Option<Meaning> {
    let line = plain(text);
    let heard = &GRAMMAR.1;
    let meaning = heard.get(&line).copied().or_else(|| {
        heard
            .iter()
            .filter_map(|(known, m)| Some((known.strip_suffix("{item}")?, *m)))
            .find(|(start, _)| line.len() > start.len() && line.starts_with(start))
            .map(|(_, m)| m)
    })?;
    // "snake?" asks for a dungeon instead of calling one.
    (!matches!(meaning, Call(_)) || !text.trim_end().ends_with('?')).then_some(meaning)
}

/// The dungeon a person calls or gathers company for in words of their own: "any1 wanna do sprite", "come abyss fast".
pub(in crate::bots) fn called_dungeon(text: &str) -> Option<u16> {
    let (portal, rest) = around_dungeon(text)?;
    let known = |words: &str| {
        let mut rest = rest.split_whitespace();
        rest.all(|word| words.split(' ').any(|w| w == word))
    };
    let asks = |words: &str| {
        rest.split_whitespace()
            .any(|w| words.split(' ').any(|k| k == w))
    };
    // "sprite?" and "is sprite open?" ask for one instead.
    let gathers = !text.contains('?') || asks("any1 want wanna wants who join come lets");
    (known(COMPANY) && gathers).then_some(portal)
}
/// The dungeon someone asks the player they are talking to along to: "come sprite with me", "sprite?", "can u help me do sprite".
pub(in crate::bots) fn asked_dungeon(text: &str) -> Option<u16> {
    let (portal, rest) = around_dungeon(text)?;
    let mut words = rest.split_whitespace();
    // "is sprite open?" is about the door.
    let about = [
        "is", "im", "open", "opened", "up", "theres", "popped", "dropped",
    ];
    let asks = words.clone().all(|w| {
        format!("{COMPANY} {ASKING}")
            .split_whitespace()
            .any(|known| known == w)
    }) && !(text.contains('?') && words.any(|w| about.contains(&w)));
    (called_dungeon(text).is_some() || asks).then_some(portal)
}
const ASKING: &str =
    "u can could would will help we our together then first lol man bro dude time follow";
/// The dungeon a line names, and the rest of the line.
fn around_dungeon(text: &str) -> Option<(u16, String)> {
    let line = format!(" {} ", plain(text));
    let (portal, name) = DUNGEONS
        .iter()
        .flat_map(|(portal, names)| names.iter().map(move |name| (*portal, *name)))
        .filter(|(_, name)| line.contains(&format!(" {name} ")))
        .max_by_key(|(_, name)| name.len())?;
    Some((portal, line.replacen(&format!(" {name} "), " ", 1)))
}
/// Everything someone says around a dungeon's name when others may come along.
const COMPANY: &str = "here tp open opened up now rn come lets go do doing any1 every1 all guys want wanna who to join \
    me us at in im is theres popped dropped on ppl people hurry fast quick quickly yes yo hey run pit world near with go";

/// Asking to come along or play together, in words of their own: "can i follow u", "wanna play together".
pub(in crate::bots) fn asks_along(text: &str) -> bool {
    let line = plain(text);
    let line = ["hey ", "yo ", "hi ", "yes "]
        .iter()
        .find_map(|hail| line.strip_prefix(hail))
        .unwrap_or(&line);
    let line = line.strip_prefix("any1 ").unwrap_or(line);
    let among = |list: &str, word: &str| list.split(' ').any(|w| w == word);
    ASKING_ALONG.split('|').any(|ask| {
        let Some(rest) = line.strip_prefix(ask).and_then(|r| r.strip_prefix(' ')) else {
            return false;
        };
        let words: Vec<_> = rest.split(' ').collect();
        // "can i go" asks for leave, "can i go with u" for company.
        let shared = ask.ends_with("me") || words.contains(&"with") || words.contains(&"together");
        (among("come follow join play team tag party group with", words[0])
            || shared && among("go run lvl level quest farm fight stay stick", words[0]))
            && words.iter().skip(1).all(|word| among(AROUND_ALONG, word))
    })
}
const ASKING_ALONG: &str = "can i|can we|could i|could we|may i|mind if i|do u mind if i|let me|lemme|lets|wanna|want to|\
    u wanna|u want to|do u wanna|do u want to|i wanna|i want to|take me|help me|can u help me|can u take me";
const AROUND_ALONG: &str = "with u me us my ur together along to too up now rn here group team party lol pls man bro dude \
    guys then level lvl";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bots) enum Gear {
    Any,
    Slot(usize),
}

/// Begging for equipment without offering anything for it: "any free armor?", "anyone have spare wizard gear".
pub(in crate::bots) fn asks_gear(text: &str) -> Option<Gear> {
    let raw = text.to_lowercase();
    let line = plain(&raw.replace("any one", "any1"));
    let pleads = ["any", "plz", "pls", "please", "for me", "?"]
        .iter()
        .any(|w| raw.contains(w));
    let begs = BEGGING
        .split('|')
        .any(|beg| (line.strip_prefix(beg)).is_some_and(|rest| rest.starts_with(' ')));
    let bare = raw.starts_with("any ") && !line.contains("selling");
    if !(begs || bare || line.starts_with("free ") && pleads || line.ends_with(" for me"))
        || line.contains(" for ") && !line.ends_with(" for me")
    {
        return None;
    }
    line.split(' ').find_map(|word| match word {
        "gear" | "stuff" | "item" | "items" | "equip" | "equips" => Some(Gear::Any),
        "weapon" | "weapons" | "staff" | "wand" | "sword" | "bow" | "dagger" => Some(Gear::Slot(0)),
        "armor" | "armour" | "robe" => Some(Gear::Slot(2)),
        "ring" => Some(Gear::Slot(3)),
        _ => None,
    })
}
/// Whether a line may be about what someone else just said: a laugh or a "what", or a word of it taken up. Live, Dec 31
/// 2026: a newcomer's cry for help was answered with "medusa", from an exchange between others.
pub(in crate::bots) fn reacts(line: &str, other: &str) -> bool {
    let (line, other) = (plain(line), plain(other));
    line.split(' ').any(|word| {
        REACTIONS.split(' ').any(|w| w == word)
            || word.len() > 3 && other.split(' ').any(|w| w == word)
    })
}
const REACTIONS: &str = "lol lmao rofl haha hahaha xd same true what wat wut why how rip gz nice wow omg really no nah yes agreed idk";

/// Meant for whoever is around and can help, not for one player: "any1 wanna play", "im new what do i do".
pub(in crate::bots) fn asks_everyone(text: &str) -> bool {
    match understand(text) {
        Some(AnyoneReal) => return true,
        // "any free armor?" reads like an offer.
        None | Some(OfferItem) => {}
        Some(_) => return false,
    }
    let line = format!(" {} ", plain(text));
    let has = |words: &str| words.split('|').any(|w| line.contains(&format!(" {w} ")));
    has("any1|every1|guys|yall")
        || !has("u|ur") && (asks_gear(text).is_some() || has(HELP) || crate::bots::lore::asks(text))
}
const HELP: &str = "how do i|how to|how can i|what do i|wat do i|what should i|where do i|where can i|where should i|\
    which portal|who knows|im new";
const BEGGING: &str = "any1 got|any1 give|can any1 give|can i got|could i got|can u give|could u give|give me|gimme|need|\
    i need|u got free|do u got free";

/// Taking the price someone named.
pub(in crate::bots) fn agrees(text: &str) -> bool {
    understand(text) == Some(Accept)
        || matches!(
            plain(text).as_str(),
            "deal" | "yes deal" | "fine" | "yes fine" | "yes i got it" | "yes trade" | "trade me"
        )
}

/// Around the name of a place, these leave a suggestion to go there.
const SUGGESTING: &[&str] = &[
    "no", "yes", "but", "maybe", "or", "lets", "how", "what", "about", "bout", "can", "could",
    "we", "u", "wanna", "want", "to", "rather", "do", "go", "for", "instead", "first", "then",
    "together", "run", "lol", "im", "id", "i",
];

/// Where someone wants to go instead: "nah lets do abyss", "gods?".
pub(in crate::bots) fn suggestion(text: &str) -> Option<Activity> {
    let line = format!(" {} ", plain(text));
    let gods = (Activity::Gods, "gods");
    DUNGEONS
        .iter()
        .flat_map(|(portal, names)| names.iter().map(|n| (Activity::Dungeon(*portal), *n)))
        .chain([gods])
        .find(|(_, name)| {
            line.split_once(&format!(" {name} "))
                .is_some_and(|(before, after)| {
                    before
                        .split(' ')
                        .chain(after.split(' '))
                        .all(|w| w.is_empty() || SUGGESTING.contains(&w))
                })
        })
        .map(|(activity, _)| activity)
}

/// The usual line for a meaning bots can say.
pub(in crate::bots) fn usual(meaning: Meaning) -> Option<&'static str> {
    GRAMMAR.0.get(&meaning)?.first().map(String::as_str)
}

/// One way of typing for life, whatever the player says.
pub(in crate::bots) struct Habits {
    pub shouts: bool,
    pub slips: bool,
    pub terse: bool,
    asks_plainly: bool,
    name_last: bool,
    lowers_names: bool,
}
impl Habits {
    pub(in crate::bots) fn of(identity: &str) -> Self {
        let style = persona::seed(&format!("{identity}:typing")) >> 16;
        let is = |salt: u32, one_in: u64| (style >> salt).is_multiple_of(one_in);
        Self {
            shouts: is(0, 8),
            slips: is(8, 5),
            terse: is(16, 3),
            asks_plainly: is(24, 2),
            name_last: is(26, 2),
            lowers_names: is(28, 2),
        }
    }
}

/// Remembers what this player last said, so as not to repeat it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::bots) struct Voice {
    last: BTreeMap<Meaning, &'static str>,
}
impl Voice {
    /// Everyone keeps to four favourites and one way of typing, both drawn from `identity`.
    pub(in crate::bots) fn say(
        &mut self,
        meaning: Meaning,
        identity: &str,
        to: Option<&str>,
        item: Option<&str>,
        rng: &mut impl Rng,
    ) -> String {
        let Habits {
            shouts,
            slips,
            terse,
            asks_plainly,
            name_last,
            lowers_names,
        } = Habits::of(identity);
        let mut lines: Vec<&'static str> = GRAMMAR.0[&meaning]
            .iter()
            .map(String::as_str)
            .filter(|l| to.is_none() || !l.contains("any1"))
            .collect();
        lines.sort_by_key(|l| {
            let long = terse && l.split(' ').count() > 2;
            (long, persona::seed(&format!("{identity}{l}")))
        });
        lines.truncate(4);
        lines.retain(|l| self.last.get(&meaning) != Some(l));
        let line = *lines
            .choose(rng)
            .unwrap_or_else(|| panic!("bots have too few lines for {meaning:?}"));
        self.last.insert(meaning, line);
        let mut text = line.to_owned();
        if asks_plainly {
            text = text.replace('?', "");
        }
        if slips
            && rng.gen_ratio(1, 3)
            && let Some((word, typo)) = TYPOS
                .iter()
                .find(|(word, _)| line.split(' ').any(|w| bare(w) == *word))
        {
            text = text.replace(word, typo);
        }
        if let Some(item) = item {
            text = text.replace("{item}", &item.to_lowercase());
        }
        if let Some(name) = to {
            let name = if lowers_names {
                name.to_lowercase()
            } else {
                name.to_owned()
            };
            let asking = matches!(meaning, AskHeal | AskHealth | OfferItem);
            text = if asking && !name_last {
                format!("{name} {text}")
            } else if let Some(question) = text.strip_suffix('?') {
                format!("{question} {name}?")
            } else {
                format!("{text} {name}")
            };
        }
        if shouts { text.to_uppercase() } else { text }
    }
}

#[cfg(test)]
mod tests;
