use super::*;
use crate::store::TradeWitness;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReplyKind {
    Counter([Goods; 2]),
    /// Someone asked for it without naming a price, so there is nothing to refuse.
    Terms([Goods; 2]),
    /// The same between traders, worded so that the other one reads it as an exchange.
    Offer([Goods; 2]),
    Bank([Goods; 2]),
    Fetch([Goods; 2]),
    /// The offer is taken as it stands; the trade window follows.
    Deal([Goods; 2]),
    /// Too little or too much was offered; this is the price.
    Price([Goods; 2]),
    /// Why nothing comes of what someone wrote to this player alone.
    No(String),
    /// They named what they pay or want for it, but not the goods.
    Ask(Goods),
    Thanks(TradeWitness),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BoundReply {
    pub(super) message: Message,
    pub(super) kind: ReplyKind,
    session: [i32; 3],
    account: i32,
    revision: i32,
    pub(super) peer: (i32, i32, String),
    until: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::bots) struct PendingTrade {
    pub contact: Incoming,
    pub witness: TradeWitness,
}
impl Market {
    pub(super) fn needs_room(v: &PlayerView, q: &[Goods; 2]) -> bool {
        let carried = v
            .character
            .items
            .iter()
            .skip(4)
            .filter(|k| **k == q[0].kind)
            .count();
        let free = v.character.items.iter().skip(4).filter(|k| **k < 0).count();
        (carried < usize::from(q[0].quantity) && free == 0)
            || free + usize::from(q[0].quantity) < usize::from(q[1].quantity)
    }
    fn reply_text(kind: &ReplyKind, c: &Content) -> Result<String> {
        let terms = |q: &[Goods; 2]| -> Result<String> {
            Ok(format!(
                "{} for {}",
                goods_text(&q[0], c)?,
                goods_text(&q[1], c)?
            ))
        };
        Ok(match kind {
            ReplyKind::Counter(q) | ReplyKind::Price(q) => format!("nty wts {}", terms(q)?),
            ReplyKind::Terms(q) => format!("price {}", terms(q)?),
            ReplyKind::Offer(q) => format!("offer {}", terms(q)?),
            ReplyKind::No(line) => format!("no: {line}"),
            ReplyKind::Bank(_) => "full inv".into(),
            ReplyKind::Fetch(q) => format!("brb vault {}", terms(q)?),
            ReplyKind::Deal(q) => format!("deal {}", terms(q)?),
            ReplyKind::Ask(price) => format!("ask {}", goods_text(price, c)?),
            ReplyKind::Thanks(_) => "ty".into(),
        })
    }
    pub(super) fn respond(
        &mut self,
        v: &PlayerView,
        peer: (i32, i32, String),
        kind: ReplyKind,
        c: &Content,
    ) -> Result<()> {
        if !self.may_write(&peer.2) {
            tracing::info!(
                account = v.session.account,
                peer = peer.1,
                ?kind,
                "market line left out: a person is being answered"
            );
            return Ok(());
        }
        let text = Self::reply_text(&kind, c)?;
        // As in 2012 some haggle where everyone hears it and others only write. After a restart all log in and answer at
        // once, which gave one listener 40 of these lines in the first minute.
        let aloud = !self.people.contains(&peer.0)
            && style(&self.name).is_multiple_of(2)
            && v.elapsed_ms >= 60_000
            && match &kind {
                ReplyKind::Counter(_) | ReplyKind::Offer(_) => self.errand.is_none(),
                ReplyKind::Thanks(w) => {
                    let who = format!("{}:{}", v.session.account, w.transaction);
                    (persona::seed(&who) >> 32).is_multiple_of(3)
                }
                _ => false,
            }
            && !self.told.0.contains(&(peer.1, text.clone()));
        let channel = if aloud {
            Channel::Local
        } else {
            Channel::Tell(peer.2.clone())
        };
        let message = Message { text, channel };
        let reply_kind = match &kind {
            ReplyKind::Counter(_) => "counter",
            ReplyKind::Terms(_) => "terms",
            ReplyKind::Offer(_) => "offer",
            ReplyKind::Bank(_) => "bank",
            ReplyKind::Fetch(_) => "fetch",
            ReplyKind::Deal(_) => "deal",
            ReplyKind::Price(_) => "price",
            ReplyKind::No(_) => "no",
            ReplyKind::Ask(_) => "ask",
            ReplyKind::Thanks(_) => "thanks",
        };
        let quote = match &kind {
            ReplyKind::Counter(q)
            | ReplyKind::Offer(q)
            | ReplyKind::Terms(q)
            | ReplyKind::Bank(q)
            | ReplyKind::Fetch(q)
            | ReplyKind::Price(q)
            | ReplyKind::Deal(q) => Some(q),
            ReplyKind::Ask(_) | ReplyKind::No(_) | ReplyKind::Thanks(_) => None,
        };
        let transaction = match &kind {
            ReplyKind::Thanks(w) => Some(w.transaction.as_str()),
            _ => None,
        };
        tracing::info!(account=v.session.account,session=?v.session,revision=v.character.inventory_revision,?peer,reply_kind,transaction,?quote,aloud,capacity=v.character.items.iter().skip(4).filter(|k| **k<0).count(),"market state-bound reply queued");
        self.reply = Some(BoundReply {
            message: message.clone(),
            kind,
            session: [v.session.world, v.session.player, v.session.character],
            account: v.session.account,
            revision: v.character.inventory_revision,
            peer,
            until: v.elapsed_ms + 40_000,
        });
        self.outgoing = Some(message);
        Ok(())
    }
    /// A withdrawn draft is not a price anyone can take up.
    pub(in crate::bots) fn said_reply(&mut self, message: &Message, now: u64) {
        let Some(r) = self
            .reply
            .as_ref()
            .filter(|r| &r.message == message && message.channel == Channel::Local)
        else {
            return;
        };
        self.told.0.push_back((r.peer.1, message.text.clone()));
        if self.told.0.len() > 16 {
            self.told.0.pop_front();
        }
        if let ReplyKind::Counter(q) | ReplyKind::Offer(q) = &r.kind {
            self.last_queued_ad = Some((q.clone(), now));
        }
    }
    pub(super) fn response_current(
        &self,
        message: &Message,
        v: &PlayerView,
        c: &Content,
        future: Option<u16>,
    ) -> Result<Option<bool>> {
        let Some(r) = self.reply.as_ref().filter(|r| &r.message == message) else {
            return Ok(None);
        };
        ensure!(
            v.session.account > 0
                && v.session.player > 0
                && v.session.character > 0
                && v.character.inventory_revision >= 0
                && v.character.items.len() == 12
                && v.character.items.iter().all(|k| (-1..=65535).contains(k))
                && v.position.x.is_finite()
                && v.position.y.is_finite(),
            "invalid own market reply identity or geometry"
        );
        ensure!(
            r.account > 0
                && r.session[1] > 0
                && r.session[2] > 0
                && r.revision >= 0
                && r.peer.0 > 0
                && r.peer.1 > 0
                && r.peer.1 != r.account
                && !r.peer.2.is_empty()
                && r.peer.2.len() <= 16
                && r.peer.2.bytes().all(|b| b.is_ascii_alphanumeric())
                && [Channel::Local, Channel::Tell(r.peer.2.clone())].contains(&message.channel)
                && message.text == Self::reply_text(&r.kind, c)?,
            "invalid bound market reply intent"
        );
        if let ReplyKind::Counter(q)
        | ReplyKind::Offer(q)
        | ReplyKind::Terms(q)
        | ReplyKind::Bank(q)
        | ReplyKind::Fetch(q)
        | ReplyKind::Price(q)
        | ReplyKind::Deal(q) = &r.kind
        {
            ensure!(
                q[0].kind != q[1].kind
                    && q.iter()
                        .all(|g| (0..=65535).contains(&g.kind) && (1..=8).contains(&g.quantity)),
                "invalid market reply quote"
            );
            for g in q {
                c.get(u16::try_from(g.kind)?)?;
            }
        }
        let person = self.people.contains(&r.peer.0);
        let revision_current = if let ReplyKind::Thanks(witness) = &r.kind {
            witness.validate()?;
            let own = witness
                .writes
                .iter()
                .find(|w| w.account == r.account && w.id == r.session[2])
                .context("market thanks receipt belongs to another character")?;
            ensure!(
                witness.writes.iter().any(|w| w.account == r.peer.1),
                "market thanks receipt belongs to another peer"
            );
            // A settled exchange remains true after ordinary consumption of the received item.
            v.character.inventory_revision
                >= own
                    .revision
                    .checked_add(1)
                    .context("invalid market receipt revision")?
        } else {
            // What the bag must hold for a person's answer is looked up below.
            person || v.character.inventory_revision == r.revision
        };
        if r.session != [v.session.world, v.session.player, v.session.character]
            || r.account != v.session.account
            || !revision_current
            || v.elapsed_ms >= r.until
            || v.map.template.as_deref() != Some("nexus")
            || !super::super::settled(v)
        {
            return Ok(Some(false));
        }
        if message.channel == Channel::Local
            && (self.people.contains(&r.peer.0)
                || matches!(r.kind, ReplyKind::Counter(_) | ReplyKind::Offer(_))
                    && (self.locked() || self.errand.is_some()))
        {
            return Ok(Some(false));
        }
        let answered = |kind: &ReplyKind| -> Result<bool> {
            Ok(match kind {
                // Another trade may settle while this is typed; the price stands as long as the goods are there.
                ReplyKind::Counter(q) | ReplyKind::Terms(q) if person => {
                    self.spare(v, c, future, q[0].kind)? >= q[0].quantity
                }
                ReplyKind::Counter(q) | ReplyKind::Offer(q) | ReplyKind::Terms(q) => {
                    self.quote(v, c, future)?.as_ref() == Some(q)
                        && v.character
                            .items
                            .iter()
                            .skip(4)
                            .filter(|k| **k == q[0].kind)
                            .count()
                            >= usize::from(q[0].quantity)
                }
                ReplyKind::Bank(q) => {
                    self.preparing
                        && self.quote(v, c, future)?.as_ref() == Some(q)
                        && Self::needs_room(v, q)
                        && v.objects.iter().any(|p| p.kind == 0x720 && p.usable)
                }
                ReplyKind::Fetch(q) => {
                    self.errand.is_some() && self.quote(v, c, future)?.as_ref() == Some(q)
                }
                ReplyKind::Deal(_) => {
                    self.promised() == Some(r.peer.1)
                        || (self.incoming.as_ref()).is_some_and(|g| g.account == r.peer.1)
                }
                ReplyKind::Price(q) => self.spare(v, c, future, q[0].kind)? >= q[0].quantity,
                ReplyKind::Ask(_) | ReplyKind::No(_) | ReplyKind::Thanks(_) => true,
            })
        };
        // A person who wrote from across the Nexus reads the answer there.
        if person
            && v.player_markers
                .iter()
                .any(|m| m.id == r.peer.0 && m.account == r.peer.1 && m.name == r.peer.2)
        {
            return answered(&r.kind).map(Some);
        }
        let Some(peer) = v.objects.iter().find(|p| {
            p.id == r.peer.0
                && p.account == Some(r.peer.1)
                && p.name == r.peer.2
                && p.hp > 0
                && !p.equipped.is_empty()
        }) else {
            return Ok(Some(false));
        };
        ensure!(
            peer.position.x.is_finite() && peer.position.y.is_finite(),
            "invalid observed market reply geometry"
        );
        if peer.position.distance(v.position) >= 12. {
            return Ok(Some(false));
        }
        answered(&r.kind).map(Some)
    }
    /// An answer that never went out leaves the person to another bot.
    pub(in crate::bots) fn unsaid(&mut self) {
        if self.promised().is_none()
            && let Some(r) = &self.reply
            && self.people.contains(&r.peer.0)
        {
            self.released = Some(r.peer.1);
        }
    }
    pub(in crate::bots) async fn recover_trade_reply(
        &mut self,
        store: &crate::store::Store,
        v: &PlayerView,
        c: &Content,
    ) -> Result<()> {
        let Some(p) = self.pending_trade.clone() else {
            return Ok(());
        };
        ensure!(
            p.contact.session == [v.session.world, v.session.player, v.session.character]
                && p.contact.account > 0
                && p.contact.account != v.session.account
                && p.contact.player > 0
                && !p.contact.name.is_empty()
                && p.contact.name.len() <= 16
                && p.contact.name.bytes().all(|b| b.is_ascii_alphanumeric())
                && p.witness
                    .writes
                    .iter()
                    .any(|w| w.account == p.contact.account)
                && p.witness
                    .writes
                    .iter()
                    .any(|w| w.account == v.session.account && w.id == v.session.character),
            "market acceptance belongs to another session"
        );
        if !store.trade_committed(p.witness.clone()).await? {
            return Ok(());
        }
        let own = p
            .witness
            .writes
            .iter()
            .find(|w| w.account == v.session.account)
            .expect("market witness owner validated");
        // Store can commit while the controller still holds its pre-publication view.
        if !super::super::settled(v) || v.character.inventory_revision <= own.revision {
            return Ok(());
        }
        self.pending_trade = None;
        self.settled();
        tracing::info!(
            account = v.session.account,
            peer = p.contact.account,
            transaction = p.witness.transaction,
            revision = v.character.inventory_revision,
            "market confirmed exchange receipt"
        );
        self.respond(
            v,
            (p.contact.player, p.contact.account, p.contact.name),
            ReplyKind::Thanks(p.witness),
            c,
        )?;
        Ok(())
    }
}
