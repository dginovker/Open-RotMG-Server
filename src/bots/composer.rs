use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Dialogue,
    /// A private answer.
    Whisper,
    Market,
    Gift,
    Call,
    Chatter,
}

/// The body stands still for the end of a line only: "i died typing in godlands" (r/RotMG, Nov 2012).
const STILL_MS: u64 = 1000;
/// How long a finished answer waits for shots to stop, by the player's `Attention`: twice that in seconds under fire.
const DODGING: u64 = 2000;
/// How long someone gets to answer a question or a price: to notice it, and to type a dozen words at an ordinary speed.
const ANSWER_MS: u64 = 20_000;
/// Ticks after which an unsent line is given up.
const GIVE_UP: u64 = 800;

pub(super) struct Draft {
    source: Source,
    text: String,
    paste: bool,
    /// A private message; nobody nearby sees it being typed.
    private: bool,
    /// When typing began, on the clock of `Attention`.
    since: u64,
    opened: u64,
    /// The chat box while it is open: what it holds and the first tick to press Enter.
    held: Option<(String, u64)>,
    revision: i32,
}
impl Draft {
    /// When the last key is pressed, on the same clock.
    fn done(&self, speed: f32) -> u64 {
        if self.paste {
            return 0;
        }
        self.since + typing_ms(&self.text, speed)
    }
    fn typed(&self, now: u64, speed: f32) -> String {
        if now >= self.done(speed) {
            return self.text.clone();
        }
        let count = now.saturating_sub(self.since) as f32 * speed / 1000.;
        self.text.chars().take(count as usize).collect()
    }
}

/// How much time a player could give to the chat: none while it saves itself, half in a fight or a trade.
#[derive(Default)]
pub(super) struct Attention {
    pub spent: u64,
    tick: Option<u64>,
    now: u64,
}

/// Characters a second. The slowest tenth of 168,000 people typed below 26 words a minute, the fastest above 78, the
/// average 52: https://doi.org/10.1145/3173574.3174220. Two dice, so that most are ordinary.
pub(super) fn typing_speed(identity: &str) -> f32 {
    let seed = persona::seed(&format!("typing:{identity}"));
    let dice = (seed % 1000 + (seed >> 20) % 1000) as f32 / 1998.;
    (26. + 52. * dice) * 5. / 60.
}

/// Whoever types this slowly, one in five, keeps it short: a long line would take them over ten seconds.
pub(super) fn slow(identity: &str) -> bool {
    typing_speed(identity) < 3.5
}

fn typing_ms(text: &str, speed: f32) -> u64 {
    (text.chars().count() as f32 * 1000. / speed) as u64
}

impl Brain {
    /// The patience limit is for time lost, not for the answer itself. In combat the same words take twice as long.
    pub(super) fn expired(&self, request: &dialogue::Request, reply: &dialogue::Reply) -> bool {
        let typing = self.draft.as_ref().is_some_and(|d| {
            matches!(d.source, Source::Dialogue | Source::Whisper) && d.text == reply.reply
        });
        let ms = if typing {
            2 * typing_ms(&reply.reply, typing_speed(self.profile.identity))
        } else {
            0
        };
        request.created.elapsed() > dialogue::PATIENCE + std::time::Duration::from_millis(ms)
    }
    fn attend(&mut self, v: &PlayerView) {
        let ticks = v.tick - self.attention.tick.replace(v.tick).unwrap_or(v.tick);
        let trading = self.mind.market.trade.is_some();
        self.attention.now = v.elapsed_ms;
        self.attention.spent += ticks
            * if self.activity == Activity::Survive {
                0
            } else if self.pressed || trading || matches!(self.goal, Goal::Fight(_)) {
                25
            } else {
                50
            };
    }
    /// When this player will have noticed and read a line that just appeared, and starts to type.
    pub(super) fn reads(&mut self, line: &str) -> u64 {
        // People read about 238 words a minute: https://doi.org/10.1016/j.jml.2019.104047
        self.attention.spent + self.rng.gen_range(800..2400) + 50 * line.chars().count() as u64
    }
    pub(super) async fn compose(
        &mut self,
        app: &crate::server::App,
        v: &PlayerView,
        source: Source,
        text: &str,
    ) -> Result<bool> {
        let since = match self.draft {
            None => self.reads(""),
            Some(_) => 0,
        };
        self.compose_since(app, v, source, text, since).await
    }

    /// Types a line begun at `since`; true once the moment to press Enter has come. Ask only at moments to stand still.
    pub(super) async fn compose_since(
        &mut self,
        app: &crate::server::App,
        v: &PlayerView,
        source: Source,
        text: &str,
        since: u64,
    ) -> Result<bool> {
        ensure!(
            !text.is_empty()
                && text.encode_utf16().count() <= 128
                && !text.trim_start().starts_with('/')
                && !text.chars().any(char::is_control),
            "invalid public composition"
        );
        let speed = typing_speed(self.profile.identity);
        let tells = |m: &pursuits::market::Message| m.channel != pursuits::market::Channel::Local;
        let draft = self.draft.get_or_insert_with(|| Draft {
            source,
            text: text.into(),
            paste: source == Source::Market && self.clipboard == text,
            private: source == Source::Whisper
                || source == Source::Market
                    && self.mind.market.outgoing.as_ref().is_some_and(tells),
            since,
            opened: v.tick,
            held: None,
            revision: v.character.inventory_revision,
        });
        if draft.source != source || draft.text != text {
            return Ok(false);
        }
        let (now, done) = (self.attention.spent, draft.done(speed));
        if draft.private {
            return Ok(now >= done);
        }
        if let Some((typed, enter)) = &draft.held {
            return Ok(*typed == draft.text && v.tick >= *enter);
        }
        if now + STILL_MS >= done && self.may_stand() {
            let draft = self.draft.as_mut().expect("composed above");
            draft.held = Some((String::new(), v.tick + 2));
            draft.revision = v.character.inventory_revision;
            self.advance_composition(app, v).await?;
        }
        Ok(false)
    }

    /// What a line leaves open runs from when it appeared, not from when it was thought of: a slow typist's price had
    /// used up most of its time before anyone read it.
    fn appeared(&mut self, draft: &Draft) {
        let now = self.attention.now;
        let to = match draft.source {
            Source::Dialogue => self.conversation.as_ref().map(|t| t.partner()),
            Source::Market => self.mind.market.telling(),
            Source::Gift => {
                self.mind.social.appeared(now + ANSWER_MS);
                None
            }
            _ => None,
        };
        if let Some((account, name)) = to {
            self.mind.market.price_read(account, now);
            if draft.text.contains('?') {
                self.asked = Some((name, now));
            }
        }
    }

    /// Nobody asks a person something, names a price or is still writing to them, and walks off before they can answer.
    pub(super) fn awaits_answer(&self, v: &PlayerView) -> bool {
        let here = |name: &str| v.player_markers.iter().any(|m| m.name == name);
        let asked = self.asked.as_ref();
        !self.profile.seated
            && !self.mind.market.engaged()
            && !self.mind.social.gift_active()
            && (self.composing(Source::Dialogue).is_some()
                || self.mind.market.awaits_answer(v)
                || asked.is_some_and(|(who, at)| v.elapsed_ms < at + ANSWER_MS && here(who)))
    }

    /// Drops a half typed line that no person waits for, when a person is to be answered.
    pub(super) async fn make_way(&mut self, app: &crate::server::App) -> Result<()> {
        let trade = self.mind.market.telling().is_none();
        let idle = |d: &Draft| d.source == Source::Chatter || d.source == Source::Market && trade;
        if self.draft.as_ref().is_some_and(idle) {
            self.close_composition(app, false).await?;
        }
        Ok(())
    }

    /// Forgets an answer that is not wanted any more.
    pub(super) async fn drop_answer(&mut self, app: &crate::server::App) -> Result<()> {
        if self
            .draft
            .as_ref()
            .is_some_and(|d| matches!(d.source, Source::Dialogue | Source::Whisper))
        {
            self.close_composition(app, false).await?;
        }
        Ok(())
    }

    /// The chat box is open, so the keys type instead of moving this player.
    pub(super) fn typing(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.held.is_some())
    }

    pub(super) fn hurt(&self) -> bool {
        self.last_tick.is_some_and(|tick| tick < self.recover_until)
    }
    /// Nobody can steer while the chat box is open, so a dodge or a potion comes before typing. Where shots never stop
    /// that ate the whole answer, so a finished one goes out anyway once `DODGING` is over, unless this player is hurt.
    pub(super) fn may_stand(&self) -> bool {
        let speed = typing_speed(self.profile.identity);
        let late = |d: &Draft| {
            d.source == Source::Dialogue && self.attention.spent >= d.done(speed) + DODGING
        };
        !self.in_danger()
            && (!self.pressed || !self.hurt() && self.draft.as_ref().is_some_and(late))
    }

    /// Lets go of the chat box to move; the line goes on once there is time.
    pub(super) async fn let_go(&mut self, app: &crate::server::App) -> Result<()> {
        if self.draft.as_mut().is_some_and(|d| d.held.take().is_some()) {
            self.clear_composition(app).await?;
        }
        Ok(())
    }

    async fn clear_composition(&self, app: &crate::server::App) -> Result<()> {
        let id = self.session.1;
        app.world
            .for_player(id)
            .call(move |w| {
                if let Some(inputs) = w.players.get_mut(&id).and_then(|p| p.inputs.as_mut()) {
                    inputs.composition = Default::default();
                }
                Ok(())
            })
            .await
    }

    pub(super) fn composing(&self, source: Source) -> Option<&str> {
        self.draft
            .as_ref()
            .filter(|d| d.source == source)
            .map(|d| d.text.as_str())
    }

    pub(super) async fn close_composition(
        &mut self,
        app: &crate::server::App,
        sent: bool,
    ) -> Result<()> {
        let Some(draft) = self.draft.take() else {
            return Ok(());
        };
        if draft.source == Source::Call {
            if !sent && self.portal.is_some_and(|(_, until)| until == u64::MAX) {
                self.portal = None;
            }
            self.call_goal = None;
            self.aftermath = None;
        }
        if sent {
            self.appeared(&draft);
        }
        if draft.source == Source::Market {
            if !sent {
                // The next line may already be an answer to a person.
                let line = self.market_words.as_ref().map(|(message, _)| message);
                self.mind
                    .market
                    .outgoing
                    .take_if(|next| Some(&*next) == line);
            } else if !draft.private {
                self.clipboard.clone_from(&draft.text);
            }
            self.market_words = None;
        }
        if !sent && draft.source == Source::Gift {
            self.mind.social.cancel_composition();
        }
        self.clear_composition(app).await?;
        let ticks = self.attention.tick.unwrap_or(draft.opened) - draft.opened;
        tracing::info!(player=self.session.1, source=?draft.source, sent, chars=draft.text.chars().count(),
            typing_ms=ticks * 50, "bot chat composer closed");
        Ok(())
    }

    pub(super) async fn advance_composition(
        &mut self,
        app: &crate::server::App,
        v: &PlayerView,
    ) -> Result<()> {
        self.attend(v);
        let Some(draft) = &mut self.draft else {
            return Ok(());
        };
        ensure!(
            (v.session.world, v.session.player, v.session.character) == self.session,
            "composition session replaced"
        );
        if !v.lifecycle.alive
            || v.lifecycle.death_pending
            || v.lifecycle.departing
            || v.lifecycle.quarantined
            || !matches!(draft.source, Source::Dialogue | Source::Whisper)
                && v.tick.saturating_sub(draft.opened) > GIVE_UP
            || draft.held.is_some()
                && (v.lifecycle.busy || v.character.inventory_revision != draft.revision)
            || (draft.source == Source::Gift
                && self.mind.social.outgoing.as_deref() != Some(&draft.text))
            || (draft.source == Source::Market
                && self
                    .market_words
                    .as_ref()
                    .is_none_or(|(message, _)| self.mind.market.outgoing.as_ref() != Some(message)))
        {
            tracing::info!(player=v.session.player, source=?draft.source, tick=v.tick,
                opened=draft.opened, busy=v.lifecycle.busy, alive=v.lifecycle.alive,
                revision=v.character.inventory_revision, original_revision=draft.revision,
                "bot composition invalidated before submit");
            self.close_composition(app, false).await?;
            return Ok(());
        }
        if draft.held.is_none() {
            return Ok(());
        }
        let typed = draft.typed(self.attention.spent, typing_speed(self.profile.identity));
        let (text, enter) = draft.held.as_mut().expect("open chat box");
        if *text != draft.text {
            *text = typed;
            *enter = v.tick + 2;
        }
        let phase = if draft.paste { 2 } else { 1 };
        let text = text.clone();
        let revision = Some(draft.revision);
        let session = (v.session.player, v.session.account, v.session.character);
        let retained = app
            .world
            .for_player(session.0)
            .call(move |w| {
                w.compose_bot_inputs(
                    session,
                    crate::world::bot_inputs::Composition {
                        phase,
                        text,
                        revision,
                    },
                )
            })
            .await?;
        if !retained {
            tracing::info!(
                player = session.0,
                "bot composition canceled at changed source boundary"
            );
            self.close_composition(app, false).await?;
        }
        Ok(())
    }
}
