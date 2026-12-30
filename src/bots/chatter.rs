//! Short exchanges between bots, each started by something that just happened to one of them. Their lines are authored,
//! except that a death and news from outside the Nexus are
//! talked about in each bot's own words.
use super::*;
use composer::Source;
use serde::{Deserialize, de::IntoDeserializer};
use std::sync::LazyLock;

/// A line this long after what it answers no longer reads as an answer.
const STALE_MS: u64 = 20_000;
const HOUR_MS: u64 = 60 * 60_000;
/// Silence after an exchange before anyone in earshot starts another.
const GAP_MS: std::ops::Range<u64> = 60_000..180_000;
/// Small talk waits longer still, so it cannot crowd out things that really happened.
const IDLE_GAP_MS: u64 = 120_000;
const RANGE: f32 = 12.;
/// One Realm sees about 15 deaths an hour, so not every one is talked about.
const MOURNING_MS: u64 = 120_000;
/// What happened out there is no news after this long.
const NEWS_MS: u64 = 15 * 60_000;
/// Nobody asks for the same thing again sooner, and nobody answers a wish later.
const WISH_AGAIN_MS: u64 = 10 * 60_000;
const WISH_MS: u64 = 60_000;
/// Nobody starts answering from the edge of range; one step away would lose the exchange.
const ANSWER_RANGE: f32 = 8.;
/// Nexus chat carries 15 tiles, so nobody hears two speakers this far apart.
const NEXUS_EARSHOT: f32 = 30.;

/// One entry of data/bot-chatter.json. The first turn's `when` decides whether the scene fits the event.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scene {
    id: String,
    on: Trigger,
    turns: Vec<Turn>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    by: Role,
    /// Everything listed must be true of this turn's speaker and the event.
    #[serde(default)]
    when: When,
    /// How often the exchange gets this far; otherwise it ends unanswered.
    #[serde(default = "always")]
    chance: f32,
    /// Alternative wordings; one is said, never the same one twice an hour in a world.
    /// Without any, the speaker finds its own words.
    #[serde(default)]
    say: Vec<Line>,
}
fn always() -> f32 {
    1.
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Role {
    /// The bot the event happened to.
    Opener,
    /// Any other bot in chat range that feels like answering.
    Other,
    Third,
}
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct When {
    /// Any of these places.
    place: Vec<Place>,
    /// All of these, judged for the speaker's own class.
    item: Vec<ItemIs>,
    /// Inclusive bounds on number slots.
    range: BTreeMap<Blank, [i32; 2]>,
    /// Accepted words for word slots.
    is: BTreeMap<Blank, Vec<String>>,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Place {
    /// Anywhere in a Realm, Godlands included.
    Realm,
    Godlands,
    Dungeon,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ItemIs {
    StatPotion,
    Untiered,
    Usable,
    Useless,
}
/// What happened to the opener. Comments name the slots each one adds.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Trigger {
    LevelUp,
    /// `item`, `tier`: gear or a stat potion taken from a bag.
    Loot,
    /// Another player's, seen from beside it or of someone this bot knows well.
    Death,
    /// `hp`: the lowest seen before recovering.
    CloseCall,
    /// `boss`: seen nearly dead, then gone.
    BossDown,
    FullPack,
    /// `drank`, `drank_left`: a stat potion used; 0 left means that stat is maxed.
    Drank,
    /// What happened to it since it last stood in the Nexus.
    News,
    /// It stands in the Nexus wanting an item it cannot pay for.
    Wish,
    /// `dungeon`: an open portal in sight.
    Portal,
    /// `item`, `tier`: worn by the `other` bot and well above the opener's own.
    GearSeen,
    /// `minutes`: small talk after that long in one world.
    Quiet,
}
impl Trigger {
    fn slots(self) -> &'static [Blank] {
        use Blank::*;
        match self {
            Self::Loot | Self::GearSeen => &[Item, Tier],
            Self::CloseCall => &[Hp],
            Self::BossDown => &[Boss],
            Self::Drank => &[Drank, DrankLeft],
            Self::Portal => &[Dungeon],
            Self::Quiet => &[Minutes],
            Self::LevelUp | Self::FullPack | Self::Death | Self::News | Self::Wish => &[],
        }
    }
    /// Whether the speakers find their own words.
    fn own_words(self) -> bool {
        matches!(self, Self::Death | Self::News | Self::Wish)
    }
    fn idle(self) -> bool {
        matches!(self, Self::GearSeen | Self::Quiet)
    }
}
/// A fact a line may state. A wording whose fact is missing is not used.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Blank {
    /// The opener.
    Name,
    Class,
    Level,
    /// Health potions carried.
    Pots,
    /// Level 20 only: stats maxed, and the stat closest to maxed with the potions it still takes.
    Maxed,
    Need,
    NeedCount,
    /// The same facts about whoever says the line.
    MyClass,
    MyLevel,
    MyPots,
    MyMaxed,
    MyNeed,
    MyNeedCount,
    /// The second bot, once it has spoken.
    Other,
    Item,
    Tier,
    Hp,
    Boss,
    Drank,
    DrankLeft,
    Dungeon,
    Minutes,
}
impl Blank {
    /// The opener's lasting facts and their `my_` twins.
    const STANDING: [(Self, Self); 6] = [
        (Self::Class, Self::MyClass),
        (Self::Level, Self::MyLevel),
        (Self::Pots, Self::MyPots),
        (Self::Maxed, Self::MyMaxed),
        (Self::Need, Self::MyNeed),
        (Self::NeedCount, Self::MyNeedCount),
    ];
    fn word(self) -> bool {
        use Blank::*;
        matches!(
            self,
            Name | Class | Need | MyClass | MyNeed | Other | Item | Boss | Drank | Dungeon
        )
    }
}
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Number(i32),
    Word(String),
}
impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => n.fmt(f),
            Self::Word(w) => w.fmt(f),
        }
    }
}
type Values = BTreeMap<Blank, Value>;

#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
struct Line(Vec<Piece>);
#[derive(Debug)]
enum Piece {
    Text(String),
    Blank(Blank),
}
impl TryFrom<String> for Line {
    type Error = anyhow::Error;
    fn try_from(line: String) -> Result<Self> {
        ensure!(
            !line.trim().is_empty() && line.len() <= 60 && !line.starts_with('/'),
            "{line:?} must be 1 to 60 characters and no command"
        );
        ensure!(
            !line.chars().any(|c| c.is_uppercase() || !c.is_ascii()),
            "{line:?} must be plain lowercase"
        );
        let mut pieces = Vec::new();
        for (i, part) in line.split('{').enumerate() {
            let text = if i == 0 {
                part
            } else {
                let (slot, text) = part
                    .split_once('}')
                    .with_context(|| format!("{line:?} leaves a slot open"))?;
                let name: serde::de::value::StrDeserializer<serde::de::value::Error> =
                    slot.into_deserializer();
                pieces.push(Piece::Blank(Blank::deserialize(name).map_err(|error| {
                    anyhow::anyhow!("{line:?} has a bad slot: {error}")
                })?));
                text
            };
            pieces.push(Piece::Text(text.into()));
        }
        Ok(Self(pieces))
    }
}
impl Line {
    fn slots(&self) -> impl Iterator<Item = Blank> + '_ {
        self.0.iter().filter_map(|piece| match piece {
            Piece::Blank(slot) => Some(*slot),
            Piece::Text(_) => None,
        })
    }
    fn say(&self, values: &Values) -> Option<String> {
        self.0
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) => Some(text.clone()),
                Piece::Blank(slot) => values.get(slot).map(Value::to_string),
            })
            .collect()
    }
}

impl Turn {
    fn slots(&self) -> impl Iterator<Item = Blank> + '_ {
        let conditions = self.when.range.keys().chain(self.when.is.keys()).copied();
        self.say.iter().flat_map(Line::slots).chain(conditions)
    }
    fn fits(&self, values: &Values, item: Option<i32>, v: &PlayerView, c: &Content) -> bool {
        let w = &self.when;
        (w.place.is_empty() || w.place.iter().any(|p| p.holds(v)))
            && w.item
                .iter()
                .all(|is| item.is_some_and(|kind| is.holds(kind, v, c)))
            && w.range.iter().all(|(slot, [low, high])| {
                matches!(values.get(slot), Some(Value::Number(n)) if (low..=high).contains(&n))
            })
            && w.is.iter().all(|(slot, words)| {
                matches!(values.get(slot), Some(Value::Word(word)) if words.contains(word))
            })
    }
}
impl Place {
    fn holds(self, v: &PlayerView) -> bool {
        let template = v.map.template.as_deref();
        match self {
            Self::Realm => template == Some("realm"),
            Self::Godlands => template == Some("realm") && bands::in_godlands(v, v.position),
            Self::Dungeon => Brain::in_dungeon(v),
        }
    }
}
impl ItemIs {
    fn holds(self, kind: i32, v: &PlayerView, c: &Content) -> bool {
        let item = &c.objects[&(kind as u16)];
        let fits = c.objects[&v.character.class].slots[..4].contains(&item.slot_type);
        match self {
            Self::StatPotion => item.consumable,
            Self::Untiered => !item.consumable && item.tier.is_none(),
            Self::Usable => fits,
            Self::Useless => !item.consumable && !fits,
        }
    }
}

pub(super) static SCENES: LazyLock<Vec<Scene>> = LazyLock::new(|| {
    parse(include_str!("../../data/bot-chatter.json"))
        .unwrap_or_else(|error| panic!("data/bot-chatter.json: {error:#}"))
});

fn parse(json: &str) -> Result<Vec<Scene>> {
    let scenes: Vec<Scene> = serde_json::from_str(json)?;
    let mut ids = BTreeSet::new();
    for scene in &scenes {
        ensure!(ids.insert(&scene.id), "scene {:?} appears twice", scene.id);
        scene
            .validate()
            .with_context(|| format!("scene {:?}", scene.id))?;
    }
    Ok(scenes)
}
impl Scene {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=5).contains(&self.turns.len()) && self.turns[0].by == Role::Opener,
            "needs 1 to 5 turns, the first by the opener"
        );
        let own = self.on.slots();
        let mut spoken = BTreeSet::from([Role::Opener]);
        if self.on == Trigger::GearSeen {
            spoken.insert(Role::Other);
        }
        for turn in &self.turns {
            ensure!(
                !turn.say.is_empty() || self.on.own_words(),
                "a turn has nothing to say"
            );
            ensure!(
                turn.chance > 0. && turn.chance <= 1.,
                "chance {} is outside 0 to 1",
                turn.chance
            );
            ensure!(
                turn.when.item.is_empty() || own.contains(&Blank::Item),
                "{:?} has no item to test",
                self.on
            );
            for slot in turn.slots() {
                let standing = slot == Blank::Name
                    || Blank::STANDING
                        .iter()
                        .any(|(a, b)| slot == *a || slot == *b);
                let known = if slot == Blank::Other {
                    spoken.contains(&Role::Other)
                } else {
                    standing || own.contains(&slot)
                };
                ensure!(known, "{slot:?} is not known on {:?} by then", self.on);
            }
            for (slot, [low, high]) in &turn.when.range {
                ensure!(
                    !slot.word() && low <= high,
                    "range on {slot:?} needs a number slot and [low, high]"
                );
            }
            for (slot, words) in &turn.when.is {
                ensure!(
                    slot.word() && !words.is_empty(),
                    "is on {slot:?} needs a word slot and accepted words"
                );
            }
            ensure!(
                turn.by != Role::Third || spoken.contains(&Role::Other),
                "the third bot speaks before the other"
            );
            spoken.insert(turn.by);
        }
        Ok(())
    }
}

/// What must still be true of the event whenever someone speaks about it.
#[derive(Clone, Debug)]
enum Proof {
    Standing,
    Holds(i32),
    FullPack,
    Visible(i32),
    Gone(u16),
    Worn(i32, i32),
    Beside(i32),
    Death(String),
}
#[derive(Clone, Debug)]
struct Fact {
    on: Trigger,
    values: Values,
    item: Option<i32>,
    proof: Proof,
    /// How much it is worth talking about, 0 to 1.
    stir: f32,
    /// News as the model is told it.
    told: String,
}
/// What speakers find their own words for.
#[derive(Clone, Debug)]
pub(super) enum Topic {
    Death(Death),
    News {
        teller: i32,
        told: String,
    },
    /// The item, by its full name.
    Wish(String),
}
/// Someone's death as one player knows it: from the notice everybody reads, and from what it saw itself.
#[derive(Clone, Debug)]
pub(super) struct Death {
    pub victim: String,
    pub level: i32,
    pub killer: String,
    /// Class and gear, when it stood close by.
    pub seen: Option<(u16, Vec<i32>)>,
    /// Kinds of moments the two shared before.
    bond: usize,
}
impl Death {
    fn stir(&self, c: &Content) -> f32 {
        let good = |kind: &i32| {
            let Some(item) = u16::try_from(*kind).ok().and_then(|k| c.objects.get(&k)) else {
                return false;
            };
            item.tier
                .is_none_or(|t| t >= if item.slot_type == 9 { 4 } else { 9 })
        };
        let geared = (self.seen.as_ref())
            .is_some_and(|(_, gear)| gear.iter().filter(|k| good(k)).count() >= 2);
        let level = match self.level {
            ..10 => 0.15,
            10..20 => 0.3,
            _ => 0.5,
        };
        if self.seen.is_none() && self.bond == 0 {
            // Some 50 bots read the notice, so this gets a word from one of them a quarter of the time.
            return 0.01;
        }
        let known = [0., 0.15, 0.25, 0.35][self.bond];
        level + known + if geared { 0.2 } else { 0. }
    }
}
impl Fact {
    fn new<const N: usize>(on: Trigger, proof: Proof, values: [(Blank, Value); N]) -> Self {
        Self {
            on,
            values: values.into(),
            item: None,
            proof,
            stir: 0.5,
            told: String::new(),
        }
    }
    fn news(proof: Proof, stir: f32, told: String) -> Self {
        let mut fact = Self::new(Trigger::News, proof, []);
        (fact.stir, fact.told) = (stir, told);
        fact
    }
    /// The same event as something to tell back in the Nexus, if anyone would bother.
    fn retold(&self, v: &PlayerView, c: &Content) -> Option<Self> {
        match self.on {
            Trigger::CloseCall => Some(Self::news(
                Proof::Standing,
                0.5,
                format!(
                    "You nearly died out there: {} of {} hp left.",
                    number(&self.values, Blank::Hp),
                    v.character.stats[0]
                ),
            )),
            Trigger::Loot => {
                let kind = self.item?;
                let item = &c.objects[&(kind as u16)];
                let stir = match item.tier {
                    _ if item.consumable => 0.4,
                    None => 0.9,
                    Some(tier) if tier >= if item.slot_type == 9 { 5 } else { 10 } => 0.7,
                    Some(_) => return None,
                };
                let told = format!("You found a {} and still carry it.", item.name);
                Some(Self::news(Proof::Holds(kind), stir, told))
            }
            Trigger::Drank => {
                let left = number(&self.values, Blank::DrankLeft);
                let stat = &self.values[&Blank::Drank];
                let told = match left {
                    0 => format!(
                        "You just drank your last potion of {stat}: that stat is maxed now."
                    ),
                    1..=4 => format!(
                        "You just drank a potion of {stat}. {left} more and that stat is maxed."
                    ),
                    _ => return None,
                };
                Some(Self::news(Proof::Standing, 0.5, told))
            }
            _ => None,
        }
    }
    fn about(on: Trigger, proof: Proof, kind: i32, c: &Content) -> Result<Self> {
        let mut fact = Self::new(on, proof, [(Blank::Item, item_word(kind, c)?)]);
        let item = &c.objects[&(kind as u16)];
        if let Some(tier) = item.tier.filter(|_| !item.consumable) {
            fact.values.insert(Blank::Tier, Value::Number(tier.into()));
        }
        fact.item = Some(kind);
        Ok(fact)
    }
}

fn item_word(kind: i32, c: &Content) -> Result<Value> {
    let goods = pursuits::market::Goods { kind, quantity: 1 };
    let text = pursuits::market::goods_text(&goods, c)?;
    Ok(Value::Word(text[2..].to_lowercase()))
}
/// "Arachna the Spider Queen" was only ever "arachna".
fn short(name: &str) -> String {
    let name = name.to_lowercase();
    let name = name.strip_prefix("actual ").unwrap_or(&name);
    match name.split_once(" the ") {
        Some((first, _)) if !first.ends_with(" of") => first.to_owned(),
        _ => name.to_owned(),
    }
}
pub(super) fn boss(c: &Content, kind: u16) -> bool {
    c.objects[&kind].quest && c.objects[&kind].god
}
/// Potions still needed; Life and Mana raise their stat by five.
fn potions_left(v: &PlayerView, c: &Content, stat: usize) -> i32 {
    let left = c.classes[&v.character.class].caps[stat] - v.character.base_stats[stat];
    if stat < 2 { (left + 4) / 5 } else { left }
}
const POTIONS: [&str; 8] = ["life", "mana", "att", "def", "spd", "dex", "vit", "wis"];

fn standing(v: &PlayerView, c: &Content) -> Values {
    let ch = &v.character;
    let class = Value::Word(c.objects[&ch.class].name.to_lowercase());
    let pots = ch.items.iter().filter(|k| **k == 0xa22).count() as i32;
    let mut values = Values::from([
        (Blank::Class, class),
        (Blank::Level, Value::Number(ch.level)),
        (Blank::Pots, Value::Number(pots)),
    ]);
    if ch.level == 20 {
        let left: Vec<_> = (0..8)
            .map(|stat| (potions_left(v, c, stat), stat))
            .collect();
        let maxed = left.iter().filter(|(left, _)| *left <= 0).count() as i32;
        values.insert(Blank::Maxed, Value::Number(maxed));
        if let Some((count, stat)) = left.into_iter().filter(|(left, _)| *left > 0).min() {
            values.insert(Blank::Need, Value::Word(POTIONS[stat].into()));
            values.insert(Blank::NeedCount, Value::Number(count));
        }
    }
    values
}

/// Whether a bot can type now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Free {
    No,
    /// Enemies are near, but nothing is about to hit it.
    Lull,
    Yes,
}
fn steady(v: &PlayerView) -> bool {
    v.lifecycle.alive
        && !v.lifecycle.death_pending
        && !v.lifecycle.busy
        && v.lifecycle.ended().is_none()
        && v.character.hp * 2 >= v.character.stats[0]
}
/// Out of danger long enough to stop and type.
fn calm(v: &PlayerView, c: &Content) -> bool {
    let near = |p: Pos| p.distance(v.position) < 5.;
    steady(v)
        && !v
            .objects
            .iter()
            .any(|o| o.hp > 0 && c.objects[&o.kind].enemy && near(o.position))
        && !v
            .projectiles
            .iter()
            .any(|p| hostile(v, p.owner) && near(p.position))
        && !v.throws.iter().any(|t| near(t.position))
}

/// Many bots hardly ever say anything; a few talk most of the time.
fn talkativeness(identity: &str) -> f32 {
    let share = (persona::seed(identity) >> 20) % 1000;
    (share as f32 / 999.).powi(2).max(0.02)
}
fn dice(seed: u64, salt: &str) -> rand::rngs::StdRng {
    rand::rngs::StdRng::seed_from_u64(persona::seed(&format!("{seed}:{salt}")))
}

/// The last look one bot had, kept across worlds and deaths so the next look shows what changed.
struct Watch {
    session: (i32, i32, i32),
    at: u64,
    since: u64,
    position: Pos,
    items: Vec<i32>,
    stats: [i32; 8],
    standing: Values,
    lowest: Option<i32>,
    /// What bags in reach held.
    bags: Vec<i32>,
    dying: Vec<(i32, u16)>,
    portals: BTreeSet<i32>,
    /// Who was close by lately, with class and gear.
    near: BTreeMap<String, (u64, u16, Vec<i32>)>,
    notice: Option<(String, i32, String, u64)>,
    death: Option<Death>,
    clears: [u64; crate::dungeon::DUNGEONS.len()],
    /// The best thing to tell in the Nexus, and when it happened.
    news: Option<(u64, Fact)>,
    /// What happened and when, kept until the bot is calm enough to talk.
    recent: Vec<(u64, Fact)>,
    small_talk: u64,
    /// When it last noticed whom it knows in the Nexus.
    met: BTreeMap<i32, u64>,
    /// When it may next say what it wants.
    wishes: u64,
}
impl Watch {
    fn new(v: &PlayerView, c: &Content) -> Self {
        let near = |o: &&VisibleObject, range| o.position.distance(v.position) <= range;
        let objects = || v.objects.iter();
        Self {
            session: (v.session.world, v.session.player, v.session.character),
            at: v.elapsed_ms,
            since: v.elapsed_ms,
            position: v.position,
            items: v.character.items.clone(),
            stats: v.character.base_stats,
            standing: standing(v, c),
            lowest: None,
            bags: objects()
                .filter(|o| near(o, 2.) && c.objects[&o.kind].class == "Container")
                .flat_map(|o| o.contents.iter().copied().filter(|k| *k >= 0))
                .collect(),
            dying: objects()
                .filter(|o| near(o, RANGE) && boss(c, o.kind) && o.hp > 0)
                .filter(|o| o.hp * 5 <= o.max_hp)
                .map(|o| (o.id, o.kind))
                .collect(),
            portals: objects()
                .filter(|o| o.usable && calls::announcement(o.kind).is_some())
                .map(|o| o.id)
                .collect(),
            near: objects()
                .filter(|o| o.hp > 0 && o.account.is_some() && near(o, 15.))
                .map(|o| (o.name.clone(), (v.elapsed_ms, o.kind, o.equipped.clone())))
                .collect(),
            notice: None,
            death: None,
            clears: v.character.clears,
            news: None,
            recent: Vec::new(),
            small_talk: v.elapsed_ms + 60_000 + v.session.account as u64 % 60 * 1000,
            met: BTreeMap::new(),
            wishes: 0,
        }
    }
    fn full(items: &[i32]) -> bool {
        items.iter().skip(4).all(|k| *k >= 0)
    }
    /// Compares this look with a fresh one and notes what happened in between.
    fn advance(&mut self, v: &PlayerView, c: &Content, me: &Speaker) -> Result<()> {
        let mut now = Self::new(v, c);
        let mut facts = Vec::new();
        let mut lost = None;
        let world = self.session.0 == now.session.0;
        now.met = std::mem::take(&mut self.met);
        now.met.retain(|_, at| now.at < *at + HOUR_MS);
        now.wishes = self.wishes;
        if world {
            now.since = self.since;
            now.small_talk = self.small_talk;
            now.portals.extend(&self.portals);
            now.death = self.death.take();
            for (name, seen) in std::mem::take(&mut self.near) {
                if now.at < seen.0 + 5000 {
                    now.near.entry(name).or_insert(seen);
                }
            }
        }
        if self.session.2 != now.session.2 {
            if me.died {
                let word = |slot| &self.standing[&slot];
                let told = format!(
                    "Your level {} {} just died for good, with all it carried. You start over with a new level {} {}.",
                    word(Blank::Level),
                    word(Blank::Class),
                    v.character.level,
                    c.objects[&v.character.class].name
                );
                now.news = Some((now.at, Fact::news(Proof::Standing, 0.9, told)));
            }
            *self = now;
            return Ok(());
        }
        let nexus = v.map.template.as_deref() == Some("nexus");
        if v.character.level > number(&self.standing, Blank::Level) {
            facts.push(Fact::new(Trigger::LevelUp, Proof::Standing, []));
        }
        for (stat, name) in POTIONS.into_iter().enumerate() {
            let kind = self.items.iter().find(|k| {
                **k >= 0
                    && progression::potion_index(c, **k).is_ok_and(|s| s == Some(stat))
                    && count(&self.items, **k) > count(&now.items, **k)
            });
            if kind.is_some() && now.stats[stat] > self.stats[stat] && v.character.level == 20 {
                facts.push(Fact::new(
                    Trigger::Drank,
                    Proof::Standing,
                    [
                        (Blank::Drank, Value::Word(name.into())),
                        (
                            Blank::DrankLeft,
                            Value::Number(potions_left(v, c, stat).max(0)),
                        ),
                    ],
                ));
            }
        }
        now.lowest = match self.lowest {
            Some(hp) if v.character.hp * 5 >= v.character.stats[0] * 3 => {
                facts.push(Fact::new(
                    Trigger::CloseCall,
                    Proof::Standing,
                    [(Blank::Hp, Value::Number(hp))],
                ));
                None
            }
            Some(hp) => Some(hp.min(v.character.hp)),
            None => (v.character.hp * 6 <= v.character.stats[0]).then_some(v.character.hp),
        };
        if world && now.at.saturating_sub(self.at) < 2000 {
            // Bags in the Nexus and Vault are not drops; event and holiday loot is already announced.
            let template = v.map.template.as_deref();
            if !events::shared(template) && !matches!(template, Some("nexus" | "vault")) {
                for kind in &self.bags {
                    let item = &c.objects[&(*kind as u16)];
                    if count(&now.items, *kind) > count(&self.items, *kind)
                        && !holiday::prize(c, *kind)
                        && (progression::potion_index(c, *kind)?.is_some()
                            || !item.consumable && item.slot_type != 10)
                    {
                        facts.push(Fact::about(Trigger::Loot, Proof::Holds(*kind), *kind, c)?);
                    }
                }
            }
            // In the Nexus a pack fills by banking and trading, which is no news.
            if Self::full(&now.items)
                && !Self::full(&self.items)
                && !matches!(template, Some("nexus" | "vault"))
            {
                facts.push(Fact::new(Trigger::FullPack, Proof::FullPack, []));
            }
            for (id, kind) in &self.dying {
                if self.position.distance(v.position) < 3.
                    && !v.objects.iter().any(|o| o.id == *id || boss(c, o.kind))
                {
                    let name = Value::Word(short(&c.objects[kind].name));
                    facts.push(Fact::new(
                        Trigger::BossDown,
                        Proof::Gone(*kind),
                        [(Blank::Boss, name)],
                    ));
                }
            }
            for portal in v.objects.iter().filter(|o| o.usable) {
                if !self.portals.contains(&portal.id)
                    && let Some(call) = calls::announcement(portal.kind)
                {
                    let word = call.split(' ').next().expect("dungeon word");
                    facts.push(Fact::new(
                        Trigger::Portal,
                        Proof::Visible(portal.id),
                        [(Blank::Dungeon, Value::Word(word.into()))],
                    ));
                }
            }
        }
        if let Some((victim, level, killer, at)) = self.notice.take()
            && world
            && now.at < at + STALE_MS
        {
            self.recent.retain(|(_, f)| f.on != Trigger::Death);
            let seen = now
                .near
                .remove(&victim)
                .map(|(_, class, gear)| (class, gear));
            let death = Death {
                bond: (me.bond)(&victim),
                seen,
                victim,
                level,
                killer,
            };
            // The whole world reads the notice; strangers far away only care when a level 20 dies.
            if death.seen.is_some() || death.bond > 0 || level == 20 {
                let mut fact = Fact::new(Trigger::Death, Proof::Death(death.victim.clone()), []);
                fact.stir = death.stir(c);
                self.recent.push((at, fact));
                if (me.company)(&death.victim) {
                    let told = format!(
                        "{} died while you two were out together, killed by {}.",
                        death.victim, death.killer
                    );
                    lost = Some(Fact::news(Proof::Standing, 0.9, told));
                }
                now.death = Some(death);
            } else {
                now.death = None;
            }
        }
        if now.at >= now.small_talk {
            now.small_talk = now.at + 60_000;
            let minutes = ((now.at - now.since) / 60_000) as i32;
            if !nexus {
                facts.push(Fact::new(
                    Trigger::Quiet,
                    Proof::Standing,
                    [(Blank::Minutes, Value::Number(minutes))],
                ));
            }
            facts.extend(gear_seen(v, c)?);
        }
        let news = self.news.take().filter(|(at, _)| now.at < at + NEWS_MS);
        let mut retold: Vec<_> = facts.iter().filter_map(|f| f.retold(v, c)).collect();
        let cleared = (0..now.clears.len()).find(|i| now.clears[*i] > self.clears[*i]);
        retold.extend(cleared.map(|i| {
            let told = format!("You just finished a {}.", crate::dungeon::DUNGEONS[i].2);
            Fact::news(Proof::Standing, 0.6, told)
        }));
        retold.extend(lost);
        if let Some(told) = me.regret.clone() {
            retold.push(Fact::news(Proof::Standing, 0.9, told));
        }
        if nexus {
            for p in v
                .objects
                .iter()
                .filter(|o| o.hp > 0 && o.position.distance(v.position) < ANSWER_RANGE)
            {
                let Some(account) = p.account.filter(|a| now.met.insert(*a, now.at).is_none())
                else {
                    continue;
                };
                retold.extend((me.memory)(account).map(|memory| {
                    let told = format!(
                        "{0} is standing here, whom you met before. You remember, with \"u\" for {0}: {memory}.",
                        p.name
                    );
                    Fact::news(Proof::Beside(account), 0.6, told)
                }));
            }
        }
        now.news = (news.into_iter())
            .chain(retold.into_iter().map(|fact| (now.at, fact)))
            .max_by(|(_, a), (_, b)| a.stir.total_cmp(&b.stir));
        if nexus {
            facts.retain(|f| f.on != Trigger::CloseCall);
            // Nobody tells it at the door.
            let settled = now.since + 5000 + v.session.account as u64 % 20 * 1000;
            facts.extend((now.news.take_if(|_| now.at >= settled)).map(|(_, fact)| fact));
            if now.at >= settled.max(now.wishes)
                && let Some(item) = &me.wish
            {
                now.wishes = now.at + 60_000;
                let mut wish = Fact::new(Trigger::Wish, Proof::Standing, []);
                (wish.stir, wish.told) = (0.9, item.clone());
                facts.push(wish);
            }
        }
        now.recent = std::mem::take(&mut self.recent);
        now.recent
            .extend(facts.into_iter().map(|fact| (now.at, fact)));
        now.recent.retain(|(at, _)| now.at < at + STALE_MS);
        *self = now;
        Ok(())
    }
}
fn count(items: &[i32], kind: i32) -> usize {
    items.iter().filter(|k| **k == kind).count()
}
fn number(values: &Values, slot: Blank) -> i32 {
    match values.get(&slot) {
        Some(Value::Number(n)) => *n,
        other => panic!("{slot:?} is a number, not {other:?}"),
    }
}
/// The best thing a neighbor wears that clearly beats the bot's own.
fn gear_seen(v: &PlayerView, c: &Content) -> Result<Option<Fact>> {
    let tier = |kind: i32| {
        // Untiered gear outranks every tier.
        (kind >= 0).then(|| c.objects[&(kind as u16)].tier.map_or(99, i32::from))
    };
    v.objects
        .iter()
        .filter(|o| o.hp > 0 && o.position.distance(v.position) <= 8.)
        .filter_map(|o| Some((o.account?, o)))
        .flat_map(|(account, o)| o.equipped.iter().enumerate().map(move |e| (account, e)))
        .filter_map(|(account, (slot, kind))| {
            let better = tier(*kind)? - tier(v.character.items[slot]).unwrap_or(0);
            (better >= 2).then_some((better, account, *kind))
        })
        .max()
        .map(|(_, account, kind)| {
            Fact::about(Trigger::GearSeen, Proof::Worn(account, kind), kind, c)
        })
        .transpose()
}

struct Performance {
    scene: &'static Scene,
    fact: Fact,
    session: (i32, i32, i32),
    cast: BTreeMap<Role, i32>,
    turn: usize,
    last: (i32, Pos),
    seed: u64,
    opens: u64,
    expires: u64,
    line: Option<String>,
    /// When a line in the speaker's own words began to be typed, on the clock of its `Attention`.
    since: Option<u64>,
    /// What was said so far, by whom.
    lines: Vec<(i32, String)>,
}
/// What a bot's part in an exchange asks of it now.
#[derive(Debug, PartialEq)]
enum Cue {
    Nothing,
    /// Its line has to wait for a safe moment.
    Later(String),
    Say(String, Option<u64>),
    /// Find words for its topic, given what was said about it and how long it takes to read that.
    Think(Vec<(i32, String)>, u64),
}
impl Performance {
    fn turn(&self) -> &'static Turn {
        &self.scene.turns[self.turn]
    }
    fn speaker(&self) -> Option<i32> {
        self.cast.get(&self.turn().by).copied()
    }
    fn hears(&self, world: i32, position: Pos) -> bool {
        earshot((self.session.0, self.last.1), (world, position))
    }
    /// The event's facts plus those about whoever speaks next.
    fn values(&self, v: &PlayerView, c: &Content) -> Values {
        let mut values = self.fact.values.clone();
        let own = standing(v, c);
        for (slot, mine) in Blank::STANDING {
            values.extend(own.get(&slot).map(|value| (mine, value.clone())));
        }
        values
    }
}

pub(super) struct Stage {
    scenes: &'static [Scene],
    watches: BTreeMap<i32, Watch>,
    playing: Vec<Performance>,
    /// Where exchanges ended and until when those around them stay quiet.
    quiet: Vec<(i32, Pos, u64)>,
    said: VecDeque<(i32, u64, String)>,
    /// When the last death in each world was talked about.
    mourned: BTreeMap<i32, u64>,
    counts: BTreeMap<&'static str, u64>,
    /// What someone just said it wants, and when.
    wishes: BTreeMap<i32, (String, u64)>,
}
impl Default for Stage {
    fn default() -> Self {
        Self {
            scenes: &SCENES,
            watches: BTreeMap::new(),
            playing: Vec::new(),
            quiet: Vec::new(),
            said: VecDeque::new(),
            mourned: BTreeMap::new(),
            counts: BTreeMap::new(),
            wishes: BTreeMap::new(),
        }
    }
}
impl Stage {
    pub(super) fn forget(&mut self, account: i32) {
        self.watches.remove(&account);
    }
    /// Notes a death notice for its reader and ends an exchange a person talks into.
    pub(super) fn hear(
        &mut self,
        packet: &Packet,
        v: &PlayerView,
        people: &BTreeSet<i32>,
    ) -> Result<()> {
        let mut r = Reader::new(&packet.body);
        let (name, actor) = (r.utf()?, r.i32()?);
        r.i32()?;
        r.u8()?;
        let (recipient, text) = (r.utf()?, r.utf()?);
        if name.is_empty()
            && let Some((victim, rest)) = text.split_once(" died at level ")
            && let Some((level, killer)) = rest.split_once(", killed by ")
            && let Some(watch) = self.watches.get_mut(&v.session.account)
        {
            let level = level.parse()?;
            if watch
                .notice
                .as_ref()
                .is_none_or(|(_, previous, _, _)| level >= *previous)
            {
                watch.notice = Some((victim.into(), level, killer.into(), v.elapsed_ms));
            }
        }
        if recipient.is_empty() && people.contains(&actor) {
            let person = v.objects.iter().find(|o| o.id == actor);
            self.end_where("person_spoke", v.elapsed_ms, |p| {
                person.is_some_and(|o| {
                    p.session.0 == v.session.world && o.position.distance(p.last.1) <= 15.
                })
            });
        }
        Ok(())
    }
    fn next(&mut self, v: &PlayerView, c: &Content, me: &Speaker, free: Free) -> Result<Cue> {
        let (account, now) = (v.session.account, v.elapsed_ms);
        match self.watches.get_mut(&account) {
            Some(watch) => watch.advance(v, c, me)?,
            None => {
                self.watches.insert(account, Watch::new(v, c));
            }
        }
        self.mourned.retain(|_, at| now < *at + MOURNING_MS);
        self.said.retain(|(_, at, _)| now < at + HOUR_MS);
        self.quiet.retain(|(_, _, until)| now < until + IDLE_GAP_MS);
        self.end_where("unanswered", now, |p| {
            now >= p.expires && p.speaker().is_none()
        });
        self.end_where("stale", now, |p| now >= p.expires);
        let speaking = self.speaking(account);
        // Deaths happen in fights, where a lull has to do.
        let mourning = match speaking {
            Some(i) => self.playing[i].scene.on == Trigger::Death,
            None => {
                let heard = self.watches[&account].recent.iter();
                let open =
                    |p: &Performance| p.speaker().is_none() && p.session.0 == v.session.world;
                heard.map(|(_, f)| f.on).any(|on| on == Trigger::Death)
                    || (self.playing.iter()).any(|p| p.scene.on == Trigger::Death && open(p))
            }
        };
        if free == Free::No || free == Free::Lull && !mourning {
            // Its line can wait for a safe moment until it is stale: ending here left 5 of 6 openers in Realms unanswered.
            let line = speaking.and_then(|i| self.playing[i].line.clone());
            return Ok(line.map_or(Cue::Nothing, Cue::Later));
        }
        if let Some(i) = speaking {
            if let Err(reason) = self.check(&self.playing[i], v) {
                self.end(i, reason, now);
                return Ok(Cue::Nothing);
            }
            if self.playing[i].line.is_none() {
                let p = &self.playing[i];
                if p.turn().say.is_empty() {
                    return Ok(Cue::Think(p.lines.clone(), p.opens.saturating_sub(now)));
                }
                self.playing[i].line = self.words(p, v, c);
                if self.playing[i].line.is_none() {
                    self.end(i, "nothing_fitting_to_say", now);
                    return Ok(Cue::Nothing);
                }
            }
            let p = &self.playing[i];
            let line = p
                .line
                .clone()
                .filter(|_| p.since.is_some() || now >= p.opens);
            return Ok(line.map_or(Cue::Nothing, |line| Cue::Say(line, p.since)));
        }
        let open_turn = self.playing.iter().position(|p| {
            p.speaker().is_none()
                && !p.cast.values().any(|a| *a == account)
                && dice(p.seed, &format!("{account}:{}", p.turn)).gen_range(0.0..1.0)
                    < me.talkativeness
                && (v.objects.iter().any(|o| {
                    o.account == Some(p.last.0) && o.position.distance(v.position) <= ANSWER_RANGE
                }) || p.scene.on == Trigger::Death && now >= p.opens)
                && self.check(p, v).is_ok()
                && (p.turn().say.is_empty() || self.words(p, v, c).is_some())
        });
        let watch = self.watches.get_mut(&account).expect("just watched");
        let recent = std::mem::take(&mut watch.recent);
        if let Some(i) = open_turn {
            let p = &mut self.playing[i];
            p.cast.insert(p.turn().by, account);
            if p.turn().by == Role::Other {
                p.fact.values.insert(Blank::Other, me.name.clone());
            }
        } else if mourning
            && self
                .playing
                .iter()
                .any(|p| p.hears(v.session.world, v.position))
        {
            watch.recent = recent;
        } else if !recent.is_empty() {
            self.open(v, c, me, recent);
        }
        Ok(Cue::Nothing)
    }
    fn open(&mut self, v: &PlayerView, c: &Content, me: &Speaker, mut recent: Vec<(u64, Fact)>) {
        let (account, now) = (v.session.account, v.elapsed_ms);
        let seed = persona::seed(&format!("{account}:{now}"));
        let mut rng = dice(seed, "open");
        let company = v
            .objects
            .iter()
            .any(|o| o.account.is_some() && o.hp > 0 && o.position.distance(v.position) <= RANGE);
        let (world, position) = (v.session.world, v.position);
        let death = (recent.iter().rev())
            .find(|(_, f)| f.on == Trigger::Death)
            .cloned();
        let news = (recent.iter()).find(|(_, f)| matches!(f.on, Trigger::News | Trigger::Wish));
        let willing = news.map_or(me.talkativeness, |(_, f)| {
            f.stir * (0.5 + 0.5 * me.talkativeness)
        });
        let news = news.is_some();
        let silent = if let Some((_, fact)) = &death {
            let chance = fact.stir * (0.5 + 0.5 * me.talkativeness);
            if self.mourned.contains_key(&world) {
                Some("silent: mourned another")
            } else if rng.gen_range(0.0..1.0) >= chance {
                Some("silent: death")
            } else {
                None
            }
        } else if news && !me.heard {
            Some("silent: no person to hear the news")
        } else if !company {
            Some("silent: alone")
        } else if self.playing.iter().any(|p| p.hears(world, position)) {
            Some("silent: others talking")
        } else if rng.gen_range(0.0..1.0) >= willing {
            Some("silent: shy")
        } else if news && !(me.leisure)() {
            Some("silent: no model for the news")
        } else {
            None
        };
        if let Some(reason) = silent {
            *self.counts.entry(reason).or_default() += 1;
            return;
        }
        if let Some(event) = death {
            recent = vec![event];
        }
        let mut fitting = Vec::new();
        for (at, mut fact) in recent {
            let gap = if fact.on.idle() { IDLE_GAP_MS } else { 0 };
            if fact.on != Trigger::Death
                && self.quiet.iter().any(|(room, from, until)| {
                    earshot((*room, *from), (world, position)) && now < until + gap
                })
            {
                continue;
            }
            fact.values.extend(standing(v, c));
            fact.values.insert(Blank::Name, me.name.clone());
            let mut cast = BTreeMap::from([(Role::Opener, account)]);
            if let Proof::Worn(wearer, _) = fact.proof {
                let peer = v.objects.iter().find(|o| o.account == Some(wearer));
                let Some(peer) = peer.filter(|_| self.watches.contains_key(&wearer)) else {
                    continue;
                };
                let name = Value::Word(peer.name.to_lowercase());
                fact.values.insert(Blank::Other, name);
                cast.insert(Role::Other, wearer);
            }
            if let Proof::Beside(account) = fact.proof {
                cast.insert(Role::Other, account);
            }
            for scene in self.scenes.iter().filter(|s| s.on == fact.on) {
                let p = Performance {
                    scene,
                    fact: fact.clone(),
                    session: (world, v.session.player, v.session.character),
                    cast: cast.clone(),
                    turn: 0,
                    last: (account, position),
                    seed,
                    opens: now + rng.gen_range(300..1500),
                    expires: at + STALE_MS,
                    line: None,
                    since: None,
                    lines: Vec::new(),
                };
                if self.check(&p, v).is_ok()
                    && (p.turn().say.is_empty() || self.words(&p, v, c).is_some())
                {
                    fitting.push(p);
                }
            }
        }
        let chosen = fitting.into_iter().choose(&mut rng);
        if let Some(p) = chosen.filter(|p| rng.gen_range(0.0..1.0) < p.turn().chance) {
            *self.counts.entry("started").or_default() += 1;
            tracing::info!(scene=p.scene.id, on=?p.fact.on, account, world, "bot chatter started");
            self.playing.push(p);
        } else {
            *self
                .counts
                .entry("silent: too soon or no scene")
                .or_default() += 1;
        }
    }
    fn topic(&self, account: i32) -> Option<Topic> {
        let p = &self.playing[self.speaking(account)?];
        if p.scene.on == Trigger::News {
            let (teller, told) = (p.cast[&Role::Opener], p.fact.told.clone());
            return Some(Topic::News { teller, told });
        }
        if p.scene.on == Trigger::Wish {
            return Some(Topic::Wish(p.fact.told.clone()));
        }
        self.watches[&account].death.clone().map(Topic::Death)
    }
    /// What this player just asked for, which others read when it stood near them.
    pub(super) fn wish(&self, account: i32, now: u64) -> Option<&String> {
        let (item, at) = self.wishes.get(&account)?;
        (now < at + WISH_MS).then_some(item)
    }
    pub(super) fn wished(&mut self, account: i32, item: String, now: u64) {
        self.wishes.insert(account, (item, now));
    }
    fn speaking(&self, account: i32) -> Option<usize> {
        self.playing
            .iter()
            .position(|p| p.speaker() == Some(account))
    }
    /// Whether what the scene is about is still true and its last speaker still near.
    fn check(&self, p: &Performance, v: &PlayerView) -> Result<(), &'static str> {
        let account = v.session.account;
        let opener = self
            .watches
            .get(&p.cast[&Role::Opener])
            .filter(|w| w.session == p.session && v.elapsed_ms.saturating_sub(w.at) < 5000)
            .ok_or("opener_gone")?;
        if v.elapsed_ms >= p.expires {
            return Err("stale");
        }
        // A death is talked about across the whole Realm.
        if v.session.world != p.session.0
            || p.scene.on != Trigger::Death
                && p.last.0 != account
                && !v.objects.iter().any(|o| {
                    o.account == Some(p.last.0)
                        && o.hp > 0
                        && o.position.distance(v.position) <= RANGE
                })
        {
            return Err("out_of_range");
        }
        let used = || p.scene.turns.iter().flat_map(Turn::slots);
        let same = Blank::STANDING.iter().all(|(slot, _)| {
            !used().any(|s| s == *slot) || opener.standing.get(slot) == p.fact.values.get(slot)
        });
        let holds = match p.fact.proof {
            Proof::Standing => true,
            Proof::Death(ref victim) => self.watches[&account].death.as_ref().is_some_and(|d| {
                &d.victim == victim && (d.seen.is_some() || d.bond > 0 || p.turn < 2)
            }),
            Proof::Holds(kind) => opener.items.contains(&kind),
            Proof::FullPack => Watch::full(&opener.items),
            Proof::Visible(id) => v.objects.iter().any(|o| o.id == id),
            Proof::Beside(other) => {
                account == other || v.objects.iter().any(|o| o.account == Some(other))
            }
            Proof::Gone(kind) => !v.objects.iter().any(|o| o.kind == kind),
            Proof::Worn(wearer, kind) => self
                .watches
                .get(&wearer)
                .is_some_and(|w| w.items[..4].contains(&kind)),
        };
        if same && holds {
            Ok(())
        } else {
            Err("no_longer_true")
        }
    }
    /// The words this bot found, or why it has none.
    fn found(&mut self, account: i32, words: Result<(String, u64), &'static str>, now: u64) {
        let Some(i) = self.speaking(account) else {
            return;
        };
        let world = self.playing[i].session.0;
        let old = |text: &str| {
            (self.said.iter())
                .any(|(w, _, old)| *w == world && old.eq_ignore_ascii_case(text.trim()))
        };
        match words {
            Ok((text, _)) if old(&text) => self.end(i, "said_before", now),
            Ok((text, _)) if text.chars().count() > 45 => self.end(i, "too_long", now),
            Ok((text, since)) => {
                self.playing[i].line = Some(text);
                self.playing[i].since = Some(since);
            }
            Err(reason) => self.end(i, reason, now),
        }
    }
    fn words(&self, p: &Performance, v: &PlayerView, c: &Content) -> Option<String> {
        let values = p.values(v, c);
        let turn = p.turn();
        if !turn.fits(&values, p.fact.item, v, c) {
            return None;
        }
        turn.say
            .iter()
            .filter_map(|line| line.say(&values))
            .filter(|text| {
                !self
                    .said
                    .iter()
                    .any(|(world, _, old)| *world == p.session.0 && old == text)
            })
            .choose(&mut dice(p.seed, &format!("words:{}", p.turn)))
    }
    /// Last look before Enter; a scene that no longer holds ends here.
    fn ready(&mut self, v: &PlayerView, c: &Content, text: &str) -> Result<()> {
        let i = self
            .speaking(v.session.account)
            .filter(|i| self.playing[*i].line.as_deref() == Some(text))
            .context("chatter exchange already ended")?;
        let lull = self.playing[i].scene.on == Trigger::Death && steady(v);
        let reason = if lull || calm(v, c) {
            self.check(&self.playing[i], v).err()
        } else {
            Some("busy_or_in_danger")
        };
        if let Some(reason) = reason {
            self.end(i, reason, v.elapsed_ms);
            anyhow::bail!("chatter line withdrawn: {reason}");
        }
        Ok(())
    }
    fn said(&mut self, v: &PlayerView, text: &str) {
        let (account, now) = (v.session.account, v.elapsed_ms);
        let i = self.speaking(account).expect("checked before Enter");
        let p = &mut self.playing[i];
        tracing::info!(
            scene = p.scene.id,
            turn = p.turn,
            account,
            world = p.session.0,
            text,
            "bot chatter line said"
        );
        *self.counts.entry("lines").or_default() += 1;
        self.said.push_back((p.session.0, now, text.into()));
        if p.scene.on == Trigger::Death {
            self.mourned.insert(p.session.0, now);
        }
        if p.scene.on == Trigger::Wish {
            self.watches.get_mut(&account).expect("just checked").wishes = now + WISH_AGAIN_MS;
            self.wishes.insert(account, (p.fact.told.clone(), now));
        }
        p.last = (account, v.position);
        p.lines.push((account, text.into()));
        p.line = None;
        p.since = None;
        p.turn += 1;
        let mut rng = dice(p.seed, &format!("turn:{}", p.turn));
        match p.scene.turns.get(p.turn) {
            None => self.end(i, "finished", now),
            Some(turn) if rng.gen_range(0.0..1.0) >= turn.chance * (0.5 + p.fact.stir) => {
                self.end(i, "left_there", now)
            }
            Some(_) => {
                let reading = 700 + 40 * text.len() as u64;
                p.opens = now + reading + rng.gen_range(0..1800);
                p.expires = now + STALE_MS;
            }
        }
    }
    fn end_where(&mut self, reason: &'static str, now: u64, done: impl Fn(&Performance) -> bool) {
        while let Some(i) = self.playing.iter().position(&done) {
            self.end(i, reason, now);
        }
    }
    fn end(&mut self, i: usize, reason: &'static str, now: u64) {
        let p = self.playing.swap_remove(i);
        if p.turn > 0 {
            let gap = dice(p.seed, "gap").gen_range(GAP_MS);
            self.quiet.push((p.session.0, p.last.1, now + gap));
        }
        *self.counts.entry(reason).or_default() += 1;
        tracing::info!(scene=p.scene.id, reason, lines=p.turn, world=p.session.0, totals=?self.counts, "bot chatter ended");
    }
}
/// Outside the Nexus the whole world hears public chat.
fn earshot(a: (i32, Pos), b: (i32, Pos)) -> bool {
    a.0 == b.0 && (a.0 != -2 || a.1.distance(b.1) < NEXUS_EARSHOT)
}

struct Speaker<'a> {
    name: Value,
    talkativeness: f32,
    /// How well it knew whoever has this name, 0 to 3.
    bond: &'a dyn Fn(&str) -> usize,
    /// Its previous character's death was recorded moments ago.
    died: bool,
    /// A person is near enough to read what it says.
    heard: bool,
    /// Whether the model has requests to spare for small talk.
    leisure: &'a dyn Fn() -> bool,
    /// Better terms than it just traded for, in words for the model.
    regret: Option<String>,
    /// Whether it is out with whoever has this name.
    company: &'a dyn Fn(&str) -> bool,
    /// What it remembers of an account.
    memory: &'a dyn Fn(i32) -> Option<String>,
    /// The item it wants and cannot pay for, while it is free to go and earn it.
    wish: Option<String>,
}

impl Brain {
    pub(super) fn person_near(&self, v: &PlayerView) -> bool {
        // Measurement only: as if a person stood everywhere.
        if v.map.template.as_deref() == Some("nexus") {
            return true;
        }
        (v.objects.iter())
            .any(|o| self.holiday.humans.contains(&o.id) && o.position.distance(v.position) < 15.)
    }
    /// The item this player saves for, when gods would pay for it and nothing else keeps it.
    fn wish(&self, v: &PlayerView, c: &Content) -> Result<Option<String>> {
        let Some(item) = self.mind.item_target() else {
            return Ok(None);
        };
        let free = v.map.template.as_deref() == Some("nexus")
            && self.outing().is_none()
            && adventures::Purpose::Godlands.unready(v, c).is_none();
        Ok(
            (free && self.mind.market.saving(v, c, self.mind.future_class)?)
                .then(|| c.objects[&(item as u16)].name.clone()),
        )
    }
    fn bond_with(&self, name: &str) -> usize {
        let group = self.group.iter().flat_map(|g| &g.members);
        if group.into_iter().any(|m| m.name == name) {
            return 3;
        }
        let social = &self.mind.social;
        let known = social
            .episodes
            .iter()
            .find(|e| e.name == name && !matches!(e.interaction, social::Interaction::SawDie));
        known.map_or(0, |e| social.bond(e.account))
    }
    /// Asks the model for this bot's own words about something; nothing while it thinks.
    async fn mourn(
        &mut self,
        app: &crate::server::App,
        v: &PlayerView,
        topic: &Topic,
        said: &[(i32, String)],
        wait: u64,
    ) -> Result<Option<Result<(String, u64), &'static str>>> {
        if let Topic::Wish(item) = topic {
            return Ok(Some(Ok((
                format!("need {item} {}", v.elapsed_ms / 1000 % 100),
                v.elapsed_ms,
            ))));
        }
        // Words begun for an exchange that ended meanwhile are about something else.
        let subject = match topic {
            Topic::Death(death) => &death.victim,
            Topic::News { told, .. } | Topic::Wish(told) => told,
        };
        self.mourning.take_if(|p| &p.request.name != subject);
        let Some(pending) = &self.mourning else {
            let service = (app.dialogue.clone()).filter(|service| match topic {
                Topic::Death(_) => service.automatic_available(),
                Topic::News { .. } | Topic::Wish(_) => service.leisure(),
            });
            let Some(service) = service else {
                return Ok(Some(Err("no_model")));
            };
            let request = self.topic_request(v, &app.content, topic, said, wait)?;
            self.mourning = Some(dialogue::Pending::start(service, request, self.profile));
            return Ok(None);
        };
        if !pending.task.is_finished() {
            return Ok(None);
        }
        let mut pending = self.mourning.take().expect("finished above");
        let reply = (&mut pending.task).await.context("mourning worker")?;
        Ok(Some(match reply {
            Ok(reply) if reply.wordless() => Err("nothing_to_say"),
            Ok(reply) => Ok((reply.reply, pending.request.heard)),
            Err(_) => Err("model_failed"),
        }))
    }
}

/// Follows what happens to this bot and says its part of an exchange through the ordinary composer.
pub(super) async fn perform(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
    decision: &Decision,
    free: bool,
) -> Result<()> {
    // Whoever turns to a person, saves itself or leaves stops typing; a mere enemy only holds up the end of the line.
    let present = free && brain.activity != Activity::Survive && decision.journey.is_none();
    let free = match present {
        true if calm(v, &app.content) => Free::Yes,
        true if steady(v) && !brain.pressed => Free::Lull,
        _ => Free::No,
    };
    let regret = brain.mind.market.regret.take();
    let (cue, topic) = {
        let bond = |name: &str| brain.bond_with(name);
        let company = |name: &str| {
            brain
                .outing()
                .is_some_and(|g| g.members.iter().any(|m| m.name == name))
        };
        let memory = |account: i32| {
            let memories = brain.memories(account, false);
            (!memories.is_empty()).then(|| memories.join("; "))
        };
        let me =
            Speaker {
                regret,
                company: &company,
                memory: &memory,
                name: Value::Word(brain.mind.market.name.to_lowercase()),
                talkativeness: talkativeness(brain.profile.identity),
                bond: &bond,
                died: brain.plan.events.iter().any(|e| {
                    e.kind == plan::Kind::Death && plan::now().saturating_sub(e.at) < 60_000
                }),
                heard: brain.person_near(v),
                leisure: &|| true,
                wish: brain.wish(v, &app.content)?,
            };
        let mut society = app.society.lock().expect("adventure registry poisoned");
        let cue = society.chatter.next(v, &app.content, &me, free)?;
        let topic = society.chatter.topic(v.session.account);
        (cue, topic)
    };
    if matches!(cue, Cue::Nothing) {
        brain.mourning = None;
    }
    let draft = brain.composing(Source::Chatter);
    let kept = match &cue {
        Cue::Say(line, _) | Cue::Later(line) => present && draft == Some(line.as_str()),
        Cue::Nothing | Cue::Think(..) => false,
    };
    if draft.is_some() && !kept {
        brain.close_composition(app, false).await?;
    }
    let (text, since) = match cue {
        Cue::Nothing => return Ok(()),
        Cue::Later(_) if kept => return brain.let_go(app).await,
        Cue::Later(_) => return Ok(()),
        Cue::Think(said, wait) => {
            let topic = topic.context("words for no topic")?;
            let words = brain.mourn(app, v, &topic, &said, wait).await?;
            if let Some(words) = words {
                let mut society = app.society.lock().expect("adventure registry poisoned");
                society
                    .chatter
                    .found(v.session.account, words, v.elapsed_ms);
            }
            return Ok(());
        }
        Cue::Say(line, since) => (line, since),
    };
    let typed = match since {
        Some(since) => {
            brain
                .compose_since(app, v, Source::Chatter, &text, since)
                .await?
        }
        None => brain.compose(app, v, Source::Chatter, &text).await?,
    };
    if !typed {
        return Ok(());
    }
    let (id, session) = (v.session.player, brain.session);
    let (society, content) = (app.society.clone(), app.content.clone());
    let received = app.world.clock.now();
    let sent = app
        .world
        .directory(move |d| {
            let current = d.player_view(id)?;
            ensure!(
                (current.session.world, id, current.session.character) == session,
                "chatter session changed"
            );
            let mut society = society.lock().expect("adventure registry poisoned");
            society.chatter.ready(&current, &content, &text)?;
            d.submit_bot_chat(id, text.clone(), received)?;
            society.chatter.said(&current, &text);
            Ok(())
        })
        .await;
    brain.close_composition(app, sent.is_ok()).await?;
    if let Err(error) = sent {
        tracing::warn!(player=id, %error, "bot chatter line not said");
        let account = v.session.account;
        app.society
            .lock()
            .expect("adventure registry poisoned")
            .chatter
            .end_where("not_said", v.elapsed_ms, |p| p.speaker() == Some(account));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
