//! Short authored exchanges between bots, each started by something that just happened to one of them.
use super::*;
use composer::Source;
use serde::{Deserialize, de::IntoDeserializer};
use std::sync::LazyLock;

/// A line this long after what it answers no longer reads as an answer.
const STALE_MS: u64 = 12_000;
const HOUR_MS: u64 = 60 * 60_000;
/// Silence after an exchange before anyone in earshot starts another.
const GAP_MS: std::ops::Range<u64> = 60_000..180_000;
/// Small talk waits longer still, so it cannot crowd out things that really happened.
const IDLE_GAP_MS: u64 = 120_000;
const RANGE: f32 = 12.;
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
    Nexus,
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
    /// `victim`, `victim_level`, `killer`: another player's fresh grave in sight.
    Death,
    /// `hp`: the lowest seen before recovering.
    CloseCall,
    /// `boss`: seen nearly dead, then gone.
    BossDown,
    FullPack,
    /// `drank`, `drank_left`: a stat potion used; 0 left means that stat is maxed.
    Drank,
    /// `old_level`, `old_class`: the character that died before this one.
    Reborn,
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
            Self::Death => &[Victim, VictimLevel, Killer],
            Self::CloseCall => &[Hp],
            Self::BossDown => &[Boss],
            Self::Drank => &[Drank, DrankLeft],
            Self::Reborn => &[OldLevel, OldClass],
            Self::Portal => &[Dungeon],
            Self::Quiet => &[Minutes],
            Self::LevelUp | Self::FullPack => &[],
        }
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
    Victim,
    VictimLevel,
    Killer,
    Hp,
    Boss,
    Drank,
    DrankLeft,
    OldLevel,
    OldClass,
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
            Name | Class
                | Need
                | MyClass
                | MyNeed
                | Other
                | Item
                | Victim
                | Killer
                | Boss
                | Drank
                | OldClass
                | Dungeon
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
            Self::Nexus => template == Some("nexus"),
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
            ensure!(!turn.say.is_empty(), "a turn has nothing to say");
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
}
#[derive(Clone, Debug)]
struct Fact {
    on: Trigger,
    values: Values,
    item: Option<i32>,
    proof: Proof,
}
impl Fact {
    fn new<const N: usize>(on: Trigger, proof: Proof, values: [(Blank, Value); N]) -> Self {
        Self {
            on,
            values: values.into(),
            item: None,
            proof,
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

/// Out of danger long enough to stop and type.
fn calm(v: &PlayerView, c: &Content) -> bool {
    let near = |p: Pos| p.distance(v.position) < 5.;
    v.lifecycle.alive
        && !v.lifecycle.death_pending
        && !v.lifecycle.busy
        && v.lifecycle.ended().is_none()
        && v.character.hp * 2 >= v.character.stats[0]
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
    notice: Option<(String, i32, String, u64)>,
    /// What happened and when, kept until the bot is calm enough to talk.
    recent: Vec<(u64, Fact)>,
    small_talk: u64,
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
            notice: None,
            recent: Vec::new(),
            small_talk: v.elapsed_ms + 60_000 + v.session.account as u64 % 60 * 1000,
        }
    }
    fn full(items: &[i32]) -> bool {
        items.iter().skip(4).all(|k| *k >= 0)
    }
    /// Compares this look with a fresh one and notes what happened in between.
    fn advance(&mut self, v: &PlayerView, c: &Content, died: bool) -> Result<()> {
        let mut now = Self::new(v, c);
        let mut facts = Vec::new();
        let world = self.session.0 == now.session.0;
        if world {
            now.since = self.since;
            now.small_talk = self.small_talk;
            now.portals.extend(&self.portals);
        }
        if self.session.2 != now.session.2 {
            if died {
                let old = [
                    (Blank::OldLevel, self.standing[&Blank::Level].clone()),
                    (Blank::OldClass, self.standing[&Blank::Class].clone()),
                ];
                now.recent
                    .push((now.at, Fact::new(Trigger::Reborn, Proof::Standing, old)));
            }
            *self = now;
            return Ok(());
        }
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
            && now.at.saturating_sub(at) < 5000
        {
            // The notice reaches the whole world; only a grave in sight makes it this bot's business.
            let grave = v.objects.iter().find(|o| {
                o.name == victim
                    && c.objects[&o.kind].name.starts_with("Gravestone")
                    && o.position.distance(v.position) <= 15.
            });
            if let Some(grave) = grave {
                facts.push(Fact::new(
                    Trigger::Death,
                    Proof::Visible(grave.id),
                    [
                        (Blank::Victim, Value::Word(victim.to_lowercase())),
                        (Blank::VictimLevel, Value::Number(level)),
                        (Blank::Killer, Value::Word(short(&killer))),
                    ],
                ));
            } else {
                now.notice = Some((victim, level, killer, at));
            }
        }
        if now.at >= now.small_talk {
            now.small_talk = now.at + 60_000;
            let minutes = ((now.at - now.since) / 60_000) as i32;
            facts.push(Fact::new(
                Trigger::Quiet,
                Proof::Standing,
                [(Blank::Minutes, Value::Number(minutes))],
            ));
            facts.extend(gear_seen(v, c)?);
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
    counts: BTreeMap<&'static str, u64>,
}
impl Default for Stage {
    fn default() -> Self {
        Self {
            scenes: &SCENES,
            watches: BTreeMap::new(),
            playing: Vec::new(),
            quiet: Vec::new(),
            said: VecDeque::new(),
            counts: BTreeMap::new(),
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
            watch.notice = Some((victim.into(), level.parse()?, killer.into(), v.elapsed_ms));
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
    /// The line this bot should be typing now, if any.
    fn next(
        &mut self,
        v: &PlayerView,
        c: &Content,
        me: &Speaker,
        calm: bool,
    ) -> Result<Option<String>> {
        let (account, now) = (v.session.account, v.elapsed_ms);
        match self.watches.get_mut(&account) {
            Some(watch) => watch.advance(v, c, me.died)?,
            None => {
                self.watches.insert(account, Watch::new(v, c));
            }
        }
        self.said.retain(|(_, at, _)| now < at + HOUR_MS);
        self.quiet.retain(|(_, _, until)| now < until + IDLE_GAP_MS);
        self.end_where("unanswered", now, |p| {
            now >= p.expires && p.speaker().is_none()
        });
        self.end_where("stale", now, |p| now >= p.expires);
        if !calm {
            // Its line can wait for a safe moment until it is stale: ending here left 5 of 6 openers in Realms unanswered.
            return Ok(None);
        }
        if let Some(i) = self.speaking(account) {
            if let Err(reason) = self.check(&self.playing[i], v) {
                self.end(i, reason, now);
                return Ok(None);
            }
            if self.playing[i].line.is_none() {
                self.playing[i].line = self.words(&self.playing[i], v, c);
                if self.playing[i].line.is_none() {
                    self.end(i, "nothing_fitting_to_say", now);
                    return Ok(None);
                }
            }
            let p = &self.playing[i];
            return Ok(p.line.clone().filter(|_| now >= p.opens));
        }
        let open_turn = self.playing.iter().position(|p| {
            p.speaker().is_none()
                && !p.cast.values().any(|a| *a == account)
                && dice(p.seed, &format!("{account}:{}", p.turn)).gen_range(0.0..1.0)
                    < me.talkativeness
                && v.objects.iter().any(|o| {
                    o.account == Some(p.last.0) && o.position.distance(v.position) <= ANSWER_RANGE
                })
                && self.check(p, v).is_ok()
                && self.words(p, v, c).is_some()
        });
        let watch = self.watches.get_mut(&account).expect("just watched");
        let recent = std::mem::take(&mut watch.recent);
        if let Some(i) = open_turn {
            let p = &mut self.playing[i];
            p.cast.insert(p.turn().by, account);
            if p.turn().by == Role::Other {
                p.fact.values.insert(Blank::Other, me.name.clone());
            }
        } else if !recent.is_empty() {
            self.open(v, c, me, recent);
        }
        Ok(None)
    }
    fn open(&mut self, v: &PlayerView, c: &Content, me: &Speaker, recent: Vec<(u64, Fact)>) {
        let (account, now) = (v.session.account, v.elapsed_ms);
        let seed = persona::seed(&format!("{account}:{now}"));
        let mut rng = dice(seed, "open");
        let company = v
            .objects
            .iter()
            .any(|o| o.account.is_some() && o.hp > 0 && o.position.distance(v.position) <= RANGE);
        let (world, position) = (v.session.world, v.position);
        let silent = if !company {
            Some("silent: alone")
        } else if self.playing.iter().any(|p| p.hears(world, position)) {
            Some("silent: others talking")
        } else if rng.gen_range(0.0..1.0) >= me.talkativeness {
            Some("silent: shy")
        } else {
            None
        };
        if let Some(reason) = silent {
            *self.counts.entry(reason).or_default() += 1;
            return;
        }
        let mut fitting = Vec::new();
        for (at, mut fact) in recent {
            let gap = if fact.on.idle() { IDLE_GAP_MS } else { 0 };
            if self.quiet.iter().any(|(room, from, until)| {
                earshot((*room, *from), (world, position)) && now < until + gap
            }) {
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
                };
                if self.check(&p, v).is_ok() && self.words(&p, v, c).is_some() {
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
        if v.session.world != p.session.0
            || p.last.0 != account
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
            Proof::Holds(kind) => opener.items.contains(&kind),
            Proof::FullPack => Watch::full(&opener.items),
            Proof::Visible(id) => v.objects.iter().any(|o| o.id == id),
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
        let reason = if calm(v, c) {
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
        p.last = (account, v.position);
        p.line = None;
        p.turn += 1;
        let mut rng = dice(p.seed, &format!("turn:{}", p.turn));
        match p.scene.turns.get(p.turn) {
            None => self.end(i, "finished", now),
            Some(turn) if rng.gen_range(0.0..1.0) >= turn.chance => self.end(i, "left_there", now),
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

struct Speaker {
    name: Value,
    talkativeness: f32,
    /// Its previous character's death was recorded moments ago.
    died: bool,
}

/// Follows what happens to this bot and says its part of an exchange through the ordinary composer.
pub(super) async fn perform(
    app: &crate::server::App,
    brain: &mut Brain,
    v: &PlayerView,
    decision: &Decision,
    free: bool,
) -> Result<()> {
    let me = Speaker {
        name: Value::Word(brain.mind.market.name.to_lowercase()),
        talkativeness: talkativeness(brain.profile.identity),
        died: brain
            .plan
            .events
            .iter()
            .any(|e| e.kind == plan::Kind::Death && plan::now().saturating_sub(e.at) < 60_000),
    };
    let calm = free
        && brain.activity != Activity::Survive
        && decision.journey.is_none()
        && calm(v, &app.content);
    let line = app
        .society
        .lock()
        .expect("adventure registry poisoned")
        .chatter
        .next(v, &app.content, &me, calm)?;
    if brain
        .composing(Source::Chatter)
        .is_some_and(|draft| line.as_deref() != Some(draft))
    {
        brain.close_composition(app, false).await?;
    }
    let Some(text) = line else {
        return Ok(());
    };
    if !brain.compose(app, v, Source::Chatter, &text).await? {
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
