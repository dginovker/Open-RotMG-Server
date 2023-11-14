//! One bot takes up a person's offer; the others hear it again only if that one drops out.
use super::*;
use crate::bots::{
    adventures::{Deal, Society},
    refusals::Answer,
};

/// The program's line for a trade that falls through, worded like every other one.
pub(in crate::bots) const SORRY: &str = "sry cant";
const BUSY: &str = "sry already trading";
pub(super) const STANDBY_MS: u64 = 60_000;
/// By then every bot in earshot has had its first turn.
const WEIGHING_MS: u64 = 5000;
/// Someone whose trade window closed gets it back when they repeat the offer after this long.
const REOPENS_MS: u64 = 15_000;
/// Longer than an errand lasts, with its trade window.
const SERVING_MS: u64 = 240_000;

/// A person's ad this player may answer once its turn comes.
#[derive(Clone, Debug)]
pub(super) struct Called {
    /// One line for each thing they would take, "t10 or t11 robe", and what it means unless that depends on the talk.
    offers: Vec<(Packet, Option<Advertisement>)>,
    peer: i32,
    account: i32,
    name: String,
    text: String,
    /// Written to this player alone, so it answers whatever it decides.
    private: bool,
    due: u64,
    /// Counted from the last time they said it.
    until: u64,
    /// Nobody had the very thing by its first turn, so something close to it may do.
    settles: bool,
}
impl Called {
    /// Whoever carries the goods goes first, then the nearest. A private offer has no rivals.
    pub(super) fn new(
        v: &PlayerView,
        offers: Vec<(Packet, Option<Advertisement>)>,
        (peer, account, name): (i32, i32, String),
        text: String,
        (near, ready, private): (f32, bool, bool),
    ) -> Self {
        let turn = (near * 100.) as u64 + if ready { 0 } else { 2500 };
        Self {
            text: Self::terms(&offers).unwrap_or_else(|| text.trim().to_ascii_lowercase()),
            offers,
            peer,
            account,
            name,
            private,
            due: v.elapsed_ms + 600 + if private { 0 } else { turn },
            until: v.elapsed_ms + STANDBY_MS,
            settles: private,
        }
    }
    /// The same offer in other words, or put right by the translator, is still one offer.
    fn terms(offers: &[(Packet, Option<Advertisement>)]) -> Option<String> {
        let ads = offers
            .iter()
            .map(|(_, ad)| Some(format!("{:?}", ad.as_ref()?)));
        Some(ads.collect::<Option<Vec<_>>>()?.join(" or "))
    }
    pub(super) fn repeats(&mut self, again: &Self) -> bool {
        let same = (self.account, &self.text) == (again.account, &again.text);
        if same {
            self.until = again.until;
        }
        same
    }
}

/// "k", "sure deal" or "ok 2 spd" to a price of 2 Speed.
pub(super) fn agrees(text: &str, price: &Goods, c: &Content) -> bool {
    let text = text.trim().to_ascii_lowercase();
    let text = text.trim_end_matches(['!', '.']);
    let bare = ["ok ", "k ", "sure ", "ya ", "yes ", "fine ", "deal "]
        .iter()
        .find_map(|yes| text.strip_prefix(yes))
        .unwrap_or(text);
    let bare = bare.strip_suffix(" then").unwrap_or(bare);
    crate::bots::social::phrases::agrees(text) || parse_goods(bare, c).as_ref() == Some(price)
}

/// The goods in "how much for dsphere?", or "" for a "price?" about the last ad. "how much is dhide" asks what it is
/// worth, not for a deal.
pub(in crate::bots) fn price_question(text: &str, c: &Content) -> Option<String> {
    let text = crate::content::item_values::plain_name(text);
    let goods = ["how much", "hm for", "price", "wat for", "what for", "for"]
        .iter()
        .find_map(|ask| text.strip_prefix(ask))?;
    let goods = goods.strip_prefix(" for").unwrap_or(goods).trim();
    if text == "for" || ["", "what", "is it", "u want", "do u want"].contains(&goods) {
        return Some(String::new());
    }
    let goods = ["the ", "ur ", "a "]
        .iter()
        .find_map(|word| goods.strip_prefix(word))
        .unwrap_or(goods);
    parse_goods(goods, c).filter(|_| !text.starts_with("for"))?;
    Some(goods.into())
}

/// What someone answers to this player's ad in ordinary words, "ill take it", "k ill buy ur dhide" or "i got 2 spd",
/// as the offer it is. A price of their own stays theirs, to be haggled over.
pub(super) fn takes(
    text: &str,
    [give, want]: &[Goods; 2],
    buys: bool,
    c: &Content,
) -> Option<Advertisement> {
    let text = crate::content::item_values::plain_name(text);
    let after = |words: &[&str], text: &str| {
        let hit = words
            .iter()
            .find(|w| text == **w || text.starts_with(&format!("{w} ")))?;
        Some(text[hit.len()..].trim_start().to_owned())
    };
    let text = after(&["ok", "k", "ya", "yes", "sure"], &text).unwrap_or(text);
    let named = after(&["ur", "the"], &text).unwrap_or(text.clone());
    if ["deal", "sold"].contains(&text.as_str()) || parse_goods(&named, c).as_ref() == Some(give) {
        return Some(Advertisement::Quote([want.clone(), give.clone()]));
    }
    // "ill take it" is no answer to someone who only said what they are buying.
    let theirs = after(&["i got", "i have", "ill give", "ill pay"], &text);
    let goods = theirs.or_else(|| {
        let taken = [
            "ill take",
            "ill buy",
            "i take",
            "i buy",
            "i want",
            "can i buy",
            "can i get",
        ];
        after(&taken, &text).filter(|_| !buys)
    })?;
    let goods = after(&["u"], &goods).unwrap_or(goods);
    let (goods, price) = goods.split_once(" for ").unwrap_or((&goods, ""));
    let goods = after(&["ur", "the", "that", "one", "it", "a"], goods).unwrap_or(goods.into());
    let same = |text: &str| match text {
        "" | "it" | "that" | "one" => None,
        text => Some(parse_goods(text, c)),
    };
    // "ill take it for 2" means two of what was asked.
    let price = match price.parse() {
        Ok(quantity @ 1..=8) => Some(Some(Goods {
            quantity,
            ..want.clone()
        })),
        _ => same(price),
    };
    let (goods, price) = (same(&goods), price);
    // "ill give u 1 spd for dhide" names the price first.
    let (goods, price) = if goods
        .as_ref()
        .is_some_and(|g| g.as_ref().is_some_and(|g| g.kind == want.kind))
    {
        (price, goods)
    } else {
        (goods, price)
    };
    let price = price.unwrap_or_else(|| Some(want.clone()))?;
    let goods = goods.unwrap_or_else(|| Some(give.clone()))?;
    (goods.kind == give.kind && price.kind == want.kind)
        .then_some(Advertisement::Quote([price, goods]))
}

/// The price in "wtb ? for 1 spd", an offer whose goods nobody could tell.
pub(super) fn open_price(text: &str, c: &Content) -> Option<Goods> {
    let text = text.trim().to_ascii_lowercase();
    let price = ["wtb ? for ", "wts ? for "]
        .iter()
        .find_map(|open| text.strip_prefix(open))?;
    parse_goods(price, c)
}

impl Market {
    /// "wts dhide for any pot" with the first potion that is a fair price, best one this player carries or owns.
    pub(super) fn any_pot(&self, text: &str, v: &PlayerView, c: &Content) -> Option<Advertisement> {
        let offer = text.trim().to_ascii_lowercase();
        let offer = offer.strip_suffix("any pot")?;
        let mut pots: Vec<_> = c
            .item_values
            .kinds()
            .filter(|k| stat_potion(c, *k))
            .collect();
        pots.sort_by_key(|k| {
            let carried = v.character.items[4..].contains(k);
            std::cmp::Reverse((carried, self.count(v, *k) > 0))
        });
        pots.into_iter().find_map(|pot| {
            let priced = format!("{offer}{}", short_name(pot, c).ok()?);
            let ad = parse_advertisement(&priced, |s| parse_goods(s, c))?;
            matches!(&ad, Advertisement::Quote([pays, asks]) if agreeable(&[asks.clone(), pays.clone()], c))
                .then_some(ad)
        })
    }
    /// What this player advertised in the last minute, and when.
    pub(in crate::bots) fn advertised(&self, v: &PlayerView) -> Option<&([Goods; 2], u64)> {
        let ad = self.last_queued_ad.as_ref();
        ad.filter(|(_, at)| v.elapsed_ms < at + STANDBY_MS)
    }
    /// This player told someone its price, so a "k" from them now is a deal.
    pub(in crate::bots) fn priced(&mut self, account: i32, v: &PlayerView) {
        if let Some(quote) = &self.quote {
            self.bid.0 = Some((account, quote.clone(), v.elapsed_ms + STANDBY_MS));
        }
    }
    /// The person it is writing to right now.
    pub(in crate::bots) fn telling(&self) -> Option<(i32, String)> {
        let reply = self.reply.as_ref()?;
        let current = self.outgoing.as_ref() == Some(&reply.message);
        let (player, account, name) = &reply.peer;
        (current && self.people.contains(player)).then(|| (*account, name.clone()))
    }
    /// Whether it is writing to a person right now.
    pub(in crate::bots) fn answering(&self) -> bool {
        self.telling().is_some() || self.outgoing.as_ref().is_some_and(|m| m.text == SORRY)
    }
    /// Nothing takes the place of a line a person is waiting for, except the next line to them.
    pub(super) fn may_write(&self, name: &str) -> bool {
        let to = self.outgoing.as_ref().map(|m| &m.channel);
        !self.answering() || to == Some(&Channel::Tell(name.into()))
    }
    /// The price told to `account` can be read now, so a "k" and the wait for it count from here.
    pub(in crate::bots) fn price_read(&mut self, account: i32, now: u64) {
        if let Some((_, _, until)) = self.bid.0.as_mut().filter(|bid| bid.0 == account) {
            *until = now + STANDBY_MS;
        }
    }
    /// Nobody names a price and walks off before the other can answer.
    pub(in crate::bots) fn awaits_answer(&self, v: &PlayerView) -> bool {
        const PATIENCE_MS: u64 = 20_000;
        let bid = self.bid.0.as_ref();
        // Its turn may come late: the first word is for whoever has the very thing.
        let holding = self.called.0.as_ref();
        let holding =
            holding.is_some_and(|c| v.elapsed_ms + STANDBY_MS < c.until + 2 * WEIGHING_MS);
        self.seat.is_none()
            && v.map.template.as_deref() == Some("nexus")
            && (holding
                || self.telling().is_some()
                || bid.is_some_and(|(account, _, until)| {
                    v.elapsed_ms + STANDBY_MS < *until + PATIENCE_MS
                        && v.player_markers.iter().any(|m| m.account == *account)
                }))
    }
    /// Whether `pays` is worth having for `asked`: potions always are for gear.
    pub(super) fn welcome(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        pays: &Goods,
        asked: &Goods,
    ) -> Result<bool> {
        Ok(money(c, pays.kind) && !money(c, asked.kind)
            || self.wanted(v, c, future, pays.kind)? >= pays.quantity)
    }
    /// The fair price for what someone offers too little for, or asks too much for, if this player would deal at it.
    pub(super) fn asking(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        [paid, asked]: &[Goods; 2],
    ) -> Result<Option<[Goods; 2]>> {
        let give = Goods {
            kind: asked.kind,
            quantity: (self.spare(v, c, future, asked.kind)?).min(asked.quantity),
        };
        let want = Goods {
            kind: paid.kind,
            quantity: if money(c, paid.kind) {
                8
            } else {
                paid.quantity
            },
        };
        let Some(offer) = bounded_quote(&give, &want, c) else {
            return Ok(None);
        };
        Ok(self
            .welcome(v, c, future, &offer[1], &offer[0])?
            .then_some(offer))
    }
    /// Gear one tier from what someone asks for, which this player does not have: "no t10, got t9 robe for 1 spd".
    fn close_to<'a>(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        ads: impl Iterator<Item = &'a Advertisement>,
    ) -> Result<Option<(String, [Goods; 2])>> {
        if self.locked() || self.promised().is_some() {
            return Ok(None);
        }
        for ad in ads {
            let Advertisement::Quote([pays, asked]) = ad else {
                continue;
            };
            let wanted = c.get(u16::try_from(asked.kind)?)?;
            let Some((tier, word)) = wanted.tier.zip(slot_word(wanted.slot_type)) else {
                continue;
            };
            if self.count(v, asked.kind) > 0 {
                continue;
            }
            for kind in self.owned(v).filter(|k| *k >= 0).collect::<BTreeSet<_>>() {
                let item = c.get(u16::try_from(kind)?)?;
                let Some(own) = item.tier.filter(|t| t.abs_diff(tier) == 1) else {
                    continue;
                };
                if item.slot_type != wanted.slot_type {
                    continue;
                }
                let one = Goods { kind, quantity: 1 };
                // Not for more than they said they would pay.
                if let Some(offer) = self.asking(v, c, future, &[pays.clone(), one])?
                    && offer[1].quantity <= pays.quantity
                {
                    let price = goods_text(&offer[1], c)?;
                    let line = format!("no t{tier}, got t{own} {word} for {price}");
                    return Ok(Some((line, offer)));
                }
            }
        }
        Ok(None)
    }
    /// Why this player leaves an offer alone, when that is a choice: nothing while it is busy with another deal.
    fn excuse_offer(
        &self,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
        ad: &Advertisement,
    ) -> Result<Option<(u32, Vec<String>)>> {
        if self.locked() || self.promised().is_some() || self.incoming.is_some() {
            return Ok(None);
        }
        let say = |rank, lines: &[&str], kind| -> Result<Option<(u32, Vec<String>)>> {
            let name = short_name(kind, c)?.to_lowercase();
            let lines = lines.iter().map(|l| l.replace("{}", &name));
            Ok(Some((rank, lines.collect())))
        };
        if let Advertisement::Quote([pays, _]) | Advertisement::Selling(pays) = ad
            && !money(c, pays.kind)
            && self.wanted(v, c, future, pays.kind)? < pays.quantity
        {
            return say(2, &["dont need {}", "nty dont need {}"], pays.kind);
        }
        let (Advertisement::Quote([_, asked]) | Advertisement::Buying(asked)) = ad else {
            return Ok(None);
        };
        if self.count(v, asked.kind) == 0 {
            say(3, &["dont got {}", "no {} sry", "i got no {}"], asked.kind)
        } else if self.spare(v, c, future, asked.kind)? == 0 {
            say(0, &["keeping my {}", "not selling my {}"], asked.kind)
        } else if let Advertisement::Quote([pays, _]) = ad
            && !self.welcome(v, c, future, pays, asked)?
        {
            say(1, &["dont need {}", "nty dont need {}"], pays.kind)
        } else if let Advertisement::Quote([pays, _]) = ad
            && !agreeable(&[asked.clone(), pays.clone()], c)
        {
            if money(c, pays.kind) {
                say(1, &["nah 2 low", "2 low sry"], asked.kind)
            } else {
                say(1, &["nah 2 much", "2 much sry"], asked.kind)
            }
        } else {
            Ok(None)
        }
    }
    /// The person this player is fetching goods for or about to trade with.
    pub(super) fn promised(&self) -> Option<i32> {
        let errand = self.errand.as_ref().filter(|e| e.person.is_some());
        let window = self.incoming.as_ref();
        let window = window.filter(|g| g.outbound && self.people.contains(&g.player));
        errand.map(|e| e.account).or(window.map(|g| g.account))
    }
    fn promised_name(&self) -> Option<&str> {
        let errand = self.errand.as_ref().and_then(|e| e.person.as_deref());
        errand.or(self.incoming.as_ref().map(|g| g.name.as_str()))
    }
    /// Whether bots nearby may still take up what the person called `name` just offered.
    pub(in crate::bots) fn weighs_offer(&self, name: &str, now: u64) -> bool {
        let offer = self.offered.0.as_ref();
        offer.is_some_and(|(person, at)| person == name && now < at + WEIGHING_MS)
    }
    pub(super) fn excuse(&mut self, account: i32, name: String) {
        self.released = Some(account);
        if self.may_write(&name) {
            self.queue(SORRY.into(), Channel::Tell(name));
        }
    }
    pub(in crate::bots) fn excuse_window(&mut self) {
        let window = self.incoming.as_ref();
        if let Some(g) = window.filter(|g| self.people.contains(&g.player)) {
            let (account, name) = (g.account, g.name.clone());
            self.excuse(account, name);
        }
    }
    fn stand_down(&mut self, v: &PlayerView) {
        self.end_errand(v, "offer_replaced");
        self.incoming.take_if(|g| !g.requested);
    }
    pub(in crate::bots) fn take_turn(
        &mut self,
        society: &mut Society,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<()> {
        let (me, now) = (v.session.account, v.elapsed_ms);
        if let Some(person) = self.released.take() {
            society.drop_deal(person, me);
        }
        // Someone who strikes a newer deal with another bot trades there.
        if self.promised().is_some()
            && let Some(name) = self.promised_name()
            && let Some(deal) = society.deal_with(name, now)
            && deal.bot != me
            && deal.terms.is_some()
        {
            self.stand_down(v);
        }
        if self.promised().is_none() {
            society.end_terms(me);
        }
        // One person after the other.
        let answering = self.answering();
        let Some(mut call) = (self.called.0).take_if(|call| now >= call.due && !answering) else {
            return Ok(());
        };
        let taken = society.dealer(call.account, &call.text, now);
        let said = taken.and_then(|deal| deal.said.clone());
        let taken = taken.map(|deal| deal.bot);
        // Nobody else steps in for what a busy bot had on offer, but whoever asks again after its no may get it elsewhere.
        let refused = said.as_ref().filter(|(line, _)| line.ends_with(BUSY));
        let again = refused.map(|(_, at)| call.until - STANDBY_MS > *at);
        if taken.is_some_and(|bot| bot != me) && again != Some(true) {
            if again.is_some() {
                return Ok(());
            }
            call.due = now + 2000;
            self.called.0 = Some(call).filter(|call| call.due < call.until);
            return Ok(());
        }
        let mut next = self.clone();
        if next.promised() == Some(call.account) && taken != Some(me) {
            next.stand_down(v);
        }
        let told = Channel::Tell(call.name.clone());
        let base = next;
        let mut best: Option<(bool, Self)> = None;
        for (packet, _) in &call.offers {
            let mut next = base.clone();
            next.hear(packet, v, &v.objects, c, future, true)?;
            let promised = next.promised() == Some(call.account);
            let answers = next.outgoing.as_ref().is_some_and(|m| m.channel == told);
            if (promised || answers) && best.as_ref().is_none_or(|(sold, _)| promised && !sold) {
                best = Some((promised, next));
            }
        }
        if best.is_none()
            && self.locked()
            && self.advertised(v).is_some()
            && call.offers.iter().all(|(_, ad)| ad.is_none())
        {
            let mut next = self.clone();
            let no = ReplyKind::No(BUSY.into());
            next.respond(v, (call.peer, call.account, call.name.clone()), no, c)?;
            best = Some((false, next));
        }
        if best.is_none() {
            let ads = call.offers.iter().filter_map(|(_, ad)| ad.as_ref());
            if let Some((line, offer)) = self.close_to(v, c, future, ads)? {
                if !call.settles {
                    call.settles = true;
                    call.due = now + WEIGHING_MS;
                    self.called.0 = Some(call);
                    return Ok(());
                }
                let mut next = base;
                next.bid.0 = Some((call.account, offer, now + STANDBY_MS));
                let peer = (call.peer, call.account, call.name.clone());
                next.respond(v, peer, ReplyKind::No(line), c)?;
                best = Some((false, next));
            }
        }
        let Some((promised, next)) = best else {
            let mut noes = vec![];
            for ad in call.offers.iter().filter_map(|(_, ad)| ad.as_ref()) {
                noes.extend(self.excuse_offer(v, c, future, ad)?);
            }
            // Someone who has it but not a use for the price explains it better than someone without it.
            let Some(no) = noes.into_iter().min_by_key(|(rank, _)| *rank) else {
                return Ok(());
            };
            if call.private {
                let line = no.1[persona::seed(&self.name) as usize % no.1.len()].clone();
                self.respond(
                    v,
                    (call.peer, call.account, call.name),
                    ReplyKind::No(line),
                    c,
                )?;
            } else {
                let answer = Answer::No {
                    rank: no.0,
                    lines: no.1,
                };
                society
                    .refusals
                    .weigh(call.account, &call.text, (me, answer), now);
            }
            return Ok(());
        };
        if call.private {
            *self = next;
            return Ok(());
        }
        let line = next.outgoing.as_ref().filter(|m| m.channel == told);
        let line = line.map(|m| m.text.clone());
        // Live, Dec 30 2026: someone repeating an offer every 10 to 16 seconds got the same price every time.
        if let Some((said, at)) = &said {
            let lost = promised && self.promised().is_none();
            let heard = call.until - STANDBY_MS;
            let known = heard < at + if lost { REOPENS_MS } else { STANDBY_MS };
            if known && line.as_ref().is_none_or(|line| line == said) {
                // They are still at it, so the price stands and the bot stays.
                tracing::info!(
                    account = me,
                    peer = call.account,
                    said,
                    "repeated offer not answered again"
                );
                self.bid = next.bid;
                society.keep_deal(call.account, &call.text, now + STANDBY_MS);
                return Ok(());
            }
        }
        society
            .refusals
            .weigh(call.account, &call.text, (me, Answer::Coming), now);
        tracing::info!(account = me, peer = call.account, promised, reply = ?next.outgoing, "bot took up a person's offer");
        let lasts = if promised { SERVING_MS } else { STANDBY_MS };
        let errand = next.errand.as_ref().map(|e| &e.quote);
        let window = next.incoming.as_ref().and_then(|g| g.quote.as_ref());
        let terms = errand.or(window).filter(|_| promised);
        let terms = match terms {
            Some([give, pay]) => Some([goods_text(give, c)?, goods_text(pay, c)?]),
            None => None,
        };
        let deal = Deal {
            bot: me,
            dealer: self.name.clone(),
            person: call.name,
            text: call.text,
            terms,
            until: now + lasts,
            made: Instant::now(),
            said: line.map(|line| (line, now)),
        };
        society.deal(call.account, deal);
        *self = next;
        Ok(())
    }
}
