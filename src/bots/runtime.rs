use super::*;
use crate::{
    server::{
        self, App, Owner,
        lifecycle::{self, CloseReason},
    },
    store::Character,
    world::{Output, TransferReservation},
};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

// On 2 vCPUs, equal-priority bot AI made Realm ticks start late; world threads must win the CPU.
pub(crate) fn thinking_runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .thread_name("bot-ai")
        .on_thread_start(|| {
            #[cfg(target_os = "linux")]
            {
                let tid = unsafe { libc::gettid() } as libc::id_t;
                let current = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid) };
                let lowered =
                    unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, (current + 10).min(19)) };
                assert_eq!(
                    lowered,
                    0,
                    "lower bot thinking priority: {}",
                    std::io::Error::last_os_error()
                );
            }
        })
        .enable_all()
        .build()?)
}

// The inclusive interval also awaits policy/Store; these elapsed (not CPU) subspans leave clone/log/bookkeeping outside.
fn record_decision_phase_elapsed<T>(
    window: &mut crate::performance::Window,
    phase: &'static str,
    elapsed: Duration,
    outcome: Result<T>,
) -> Result<T> {
    window.record(phase, elapsed);
    outcome
}

// A live native window may hold movement, never the controller's survival evaluation.
pub(super) async fn decide_before_social(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
) -> Result<Option<Decision>> {
    let deciding = std::time::Instant::now();
    let before = brain.mind.clone();
    social::recover_market(app, brain).await?;
    let prior_mind = brain.mind.clone();
    let measure = crate::performance::Measure::start();
    let sync_deciding = std::time::Instant::now();
    let decision = brain.decide(view, &app.content);
    let decision = {
        let mut timings = brain.performance.lock().expect("bot timings poisoned");
        timings.completed("decision_sync_work", measure.finish());
        record_decision_phase_elapsed(
            &mut timings,
            "decide_sync_elapsed",
            sync_deciding.elapsed(),
            decision,
        )?
    };
    app.cctv.decided(
        view,
        &decision,
        brain.reason(brain.activity, &decision, view, &app.content),
        &brain.intent,
        brain,
        &app.content,
    );
    let surviving = brain.activity == Activity::Survive;
    stop_typing(app, brain).await?;
    if surviving
        && (brain.mind.social.gift_active()
            || brain.mind.market.trade.is_some()
            || brain.mind.market.incoming.is_some()
            || brain
                .mind
                .market
                .bargain
                .as_ref()
                .is_some_and(|b| b.resolution.is_none()))
    {
        brain.mind.market.revoke_trade = true;
    }
    let revoking = std::time::Instant::now();
    let revoked = social::revoke_market(app, brain).await;
    let revoked = record_decision_phase_elapsed(
        &mut brain.performance.lock().expect("bot timings poisoned"),
        "market_revoke_await_elapsed",
        revoking.elapsed(),
        revoked,
    )?;
    let mut held = if !revoked {
        brain.mind = prior_mind;
        true
    } else if surviving {
        let pending = social::interrupt_gift(app, brain, view).await?;
        if !pending && brain.mind.market.incoming.is_some() {
            brain.mind.market.end_incoming(view);
        }
        pending
    } else if brain.hands_full() {
        false
    } else {
        social::life(app, brain, view).await?
            || !brain.mind.social.gift_active() && social::market(app, brain, view).await?
    };
    if !held {
        let current = app.world.player_view(view.session.player).await?;
        ensure!(
            (
                current.session.world,
                current.session.player,
                current.session.character
            ) == brain.session,
            "controller changed while coordinating social actions"
        );
        // A committed trade may have published after the decision's inventory snapshot.
        held = current.lifecycle.busy
            || current.character.inventory_revision != view.character.inventory_revision;
    }
    if held {
        // Waiting for a trade answer is not a blocked route; soaks logged seven false stalls a minute per trader.
        brain.destination = None;
    }
    if brain.mind != before {
        let saving = std::time::Instant::now();
        let revision = app.store.save_bot_mind(brain.mind.clone()).await;
        brain.mind.revision = record_decision_phase_elapsed(
            &mut brain.performance.lock().expect("bot timings poisoned"),
            "mind_store_await_elapsed",
            saving.elapsed(),
            revision,
        )?;
    }
    let mut timings = brain.performance.lock().expect("bot timings poisoned");
    timings.record("decision", deciding.elapsed());
    if let Some(report) = timings.report() {
        tracing::info!(name=brain.mind.market.name.as_str(),world=%view.map.name,world_id=view.session.world,player=view.session.player,
            known_tiles=view.tiles.len(),cover_tiles=brain.cover.len(),visited_tiles=brain.visits.len(),
            blocked_routes=brain.blocked.len(),tracks=brain.tracks.len(),
            navigation_rebuilds=brain.navigation_rebuilds,navigation_reuses=brain.navigation_reuses,
            navigation=%serde_json::json!(brain.navigation.as_ref().map(|g|g.metrics())),timings=%report,"bot performance");
    }
    Ok((!held).then_some(decision))
}

pub(super) fn held_movement(grid: &Grid, from: Pos, goal: Pos, distance: f32) -> Option<Pos> {
    let length = from.distance(goal).min(distance);
    // Short key holds fit corners where no full reaction-length octant fits.
    (0..4)
        .flat_map(|scale| {
            (0..8).map(move |index| {
                let heading = index as f32 * std::f32::consts::FRAC_PI_4;
                let length = length / (1 << scale) as f32;
                Pos {
                    x: from.x + heading.cos() * length,
                    y: from.y + heading.sin() * length,
                }
            })
        })
        .filter(|point| {
            from.distance(*point) > 0.
                && point.distance(goal) < from.distance(goal)
                && grid.segment(from, *point)
        })
        .min_by(|a, b| a.distance(goal).total_cmp(&b.distance(goal)))
}

pub(super) fn execute_inputs(
    w: &mut crate::world::World,
    session: (i32, i32, i32),
    movement: Option<Pos>,
    aim: Option<Pos>,
    item: Option<Action>,
    reaction: u64,
) -> Result<Option<crate::world::InventoryPlan>> {
    w.bot_inputs(session, movement, aim, reaction)?;
    let p = &w.players[&session.0];
    // XP saves run almost continuously in combat; inventory writes retry next decision instead of failing the route.
    let item = item.filter(|action| {
        p.inputs.as_ref().is_none_or(|i| i.composition.phase == 0)
            && (matches!(action, Action::Use { slot: 1, .. }) || !p.save_in_flight())
    });
    if let Some(Action::Use { slot: 1, x, y }) = item {
        use crate::content::Ability;
        let p = &w.players[&session.0];
        let ability = w.content.get(p.character.items[1] as u16)?;
        let trap = ability
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Trap { .. }));
        let blink = ability
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Teleport { .. }));
        let aimed = ability.abilities.iter().any(|a| {
            !matches!(
                a,
                Ability::Heal { .. }
                    | Ability::Condition { .. }
                    | Ability::Clear { .. }
                    | Ability::Cleanse { .. }
                    | Ability::SpiritBomb
            )
        });
        let point = if aimed {
            let p = w
                .players
                .get_mut(&session.0)
                .expect("virtual ability player missing");
            ensure!(
                x.is_finite() && y.is_finite() && p.pos.distance(Pos { x, y }).is_finite(),
                "nonfinite virtual ability point"
            );
            p.inputs
                .as_mut()
                .expect("virtual inputs admitted")
                .aim(p.pos, Pos { x, y })
        } else {
            Pos { x, y }
        };
        // The tracked cursor can still be over blocked ground even when the selected target isn't.
        // Landing within half a tile of a wall can wedge a player there for good.
        if trap && !w.walkable(point) || blink && !w.player_position_valid(None, point) {
            tracing::debug!(
                player = session.0,
                ?point,
                "autonomous ability waiting for an open cursor"
            );
            return Ok(None);
        }
        let action = Action::Use {
            slot: 1,
            x: point.x,
            y: point.y,
        };
        return match w.autonomous_action(session.0, action) {
            Err(error) if error.downcast_ref::<CloseReason>() == Some(&CloseReason::Controller) => {
                tracing::warn!(player = session.0, %error, ?point, "autonomous ability rejected; movement retained");
                Ok(None)
            }
            result => result,
        };
    }
    item.map(|action| w.autonomous_action(session.0, action))
        .transpose()
        .map(Option::flatten)
}

async fn public_call(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
    decision: &Decision,
) -> Result<()> {
    let id = view.session.player;
    let item_goal = brain.mind.intentions.as_ref().and_then(|i| i.item_goal());
    let idle = brain.activity == Activity::Event
        && !brain.committed(view)
        && decision.goal == Goal::Wait
        && decision.item.is_none()
        && decision.journey.is_none()
        && decision.movement.is_none();
    if brain.aftermath.as_ref().is_some_and(|_| !idle)
        || if let Some(speech) = &brain.aftermath {
            !speech.valid(
                &brain.mind.events,
                view,
                &app.content,
                brain.profile,
                item_goal,
            )?
        } else {
            false
        }
    {
        tracing::info!(
            player = id,
            "bot aftermath composition canceled: context changed"
        );
        brain.close_composition(app, false).await?;
    }
    if brain.remark.is_some() {
        brain.make_way(app).await?;
    }
    // Reopening the composer for a queued remark would suppress the retreat or escape just chosen.
    if brain.draft.is_none() && !brain.hands_full() {
        let speech = if idle {
            brain
                .mind
                .events
                .speech(view, &app.content, brain.profile, item_goal, decision.chat)?
        } else {
            None
        };
        let text = if let Some(speech) = speech {
            if !speech.valid(
                &brain.mind.events,
                view,
                &app.content,
                brain.profile,
                item_goal,
            )? {
                return Ok(());
            }
            let text = speech.text.clone();
            brain.aftermath = Some(speech);
            Some(text)
        } else {
            decision
                .chat
                .filter(|text| !events::loot_report(text))
                .and_then(|text| brain.word_call(view, text))
                .or_else(|| {
                    let (line, until) = brain.remark.take()?;
                    (view.time_ms < until).then_some(line)
                })
                .or_else(|| brain.holiday.line.take())
        };
        if let Some(text) = text {
            let _ = brain
                .compose(app, view, composer::Source::Call, &text)
                .await?;
            brain.call_goal = matches!(decision.goal, Goal::Portal(_) | Goal::Follow(_))
                .then(|| decision.goal.clone());
        }
    }
    if brain.composing(composer::Source::Call).is_some()
        && brain
            .call_goal
            .as_ref()
            .is_some_and(|goal| *goal != decision.goal)
    {
        tracing::info!(
            player = id,
            "bot public call canceled: current intent changed"
        );
        brain.close_composition(app, false).await?;
    }
    if let Some(text) = brain.composing(composer::Source::Call).map(str::to_owned)
        && brain
            .compose(app, view, composer::Source::Call, &text)
            .await?
    {
        let received = app.world.clock.now();
        let session = brain.session;
        let companion = brain.companion;
        let call_goal = brain.call_goal.clone();
        let until = brain.invitation_until;
        let text_log = text.clone();
        let aftermath = brain.aftermath.clone();
        let events = brain.mind.events.clone();
        let profile = brain.profile;
        let content = app.content.clone();
        let sent = app
            .world
            .directory(move |d| {
                let current = d.player_view(id)?;
                ensure!(
                    (current.session.world, id, current.session.character) == session,
                    "public call session changed"
                );
                if let Some(speech) = aftermath {
                    ensure!(
                        speech.valid(&events, &current, &content, profile, item_goal)?,
                        "aftermath speech context changed before Enter"
                    );
                }
                if text == "omw" {
                    ensure!(
                        current.time_ms < until
                            && companion.is_some_and(|peer| current
                                .objects
                                .iter()
                                .any(|p| p.id == peer && p.hp > 0)),
                        "acknowledgement contact expired"
                    );
                }
                if let Some(Goal::Portal(portal)) = call_goal {
                    ensure!(
                        current.objects.iter().any(|p| p.id == portal && p.usable),
                        "public call target left view"
                    );
                }
                if let Some(Goal::Follow(peer)) = call_goal {
                    ensure!(
                        current.objects.iter().any(|p| p.id == peer && p.hp > 0),
                        "public call companion left view"
                    );
                }
                if text == events::HEXED {
                    ensure!(
                        current.map.template.as_deref() == Some("mad-lab")
                            && current.character.conditions
                                & crate::condition::bit(crate::condition::HEXED)
                                != 0,
                        "public call status ended"
                    );
                }
                if text == events::BLUE_WATER {
                    ensure!(
                        current.map.template.as_deref() == Some("mad-lab"),
                        "public call context changed"
                    );
                }
                if let Some(kind) = calls::announced_portal(&text) {
                    ensure!(
                        current.map.template.as_deref() == Some("realm")
                            && current.objects.iter().any(|p| p.kind == kind
                                && p.usable
                                && call_goal == Some(Goal::Portal(p.id))),
                        "public call portal left view"
                    );
                }
                d.submit_bot_chat(id, text, received)
            })
            .await;
        if sent.is_ok()
            && let Some(Goal::Portal(portal)) = brain.call_goal
            && brain.portal == Some((portal, u64::MAX))
        {
            let wait = if brain.holding_door() {
                calls::HOLD_MS
            } else {
                brain.rng.gen_range(4000..=8000)
            };
            let until = view
                .time_ms
                .checked_add(wait)
                .context("dungeon call wait deadline overflow")?;
            brain.portal = Some((portal, until));
            tracing::info!(
                player = id,
                portal,
                wait_ms = wait,
                "autonomous dungeon call waiting for company"
            );
        }
        brain.close_composition(app, sent.is_ok()).await?;
        match sent {
            Ok(()) => tracing::info!(
                player = id,
                text = text_log,
                "autonomous public call delivered"
            ),
            Err(error) => {
                tracing::warn!(player=id,text=text_log,%error,"autonomous public call rejected")
            }
        }
    }
    Ok(())
}

type ReadyReply = (dialogue::Request, dialogue::Reply, String);

/// Saving the character cancels optional remarks, not the outstanding answer.
async fn stop_typing(app: &App, brain: &mut Brain) -> Result<()> {
    if brain.in_danger()
        && brain.composing(composer::Source::Dialogue).is_none()
        && brain.composing(composer::Source::Whisper).is_none()
    {
        brain.close_composition(app, false).await?;
    } else if brain.typing() && !brain.may_stand() {
        brain.let_go(app).await?;
    }
    Ok(())
}

/// Whoever types stands still, and whoever owes an answer stays. Only the teleport to someone's call or to company goes
/// ahead: it is decided once, and they read the answer anywhere in the Realm.
pub(super) fn hold_still(brain: &Brain, decision: &mut Decision, answering: bool) {
    let typing = brain.typing();
    let answering = answering || brain.draft.is_some();
    if typing {
        decision.movement = None;
        decision.aim = None;
        decision.item = None;
    }
    let expected =
        brain.just_set_off() || brain.guest().is_some() && matches!(decision.goal, Goal::Follow(_));
    let called = expected && matches!(decision.journey, Some(Journey::Regroup(_)));
    if !called && (typing || answering && brain.activity != Activity::Survive) {
        decision.journey = None;
    }
}

/// Says once per reply and reason why it is not typed yet: an expired reply left no trace of what had held it.
fn note_held(brain: &mut Brain, waiting: &Option<ReadyReply>, reason: &'static str) {
    let Some((request, _, id)) = waiting else {
        return;
    };
    if (brain.held.as_ref()).is_none_or(|(created, _)| *created != request.created) {
        brain.held = Some((request.created, vec![]));
    }
    let (_, reasons) = brain.held.as_mut().expect("held reply just noted");
    if !reasons.contains(&reason) {
        reasons.push(reason);
        tracing::info!(target: crate::lag_log::OUTCOME, request=%id, player=brain.session.1, speaker=request.speaker, reason, "bot reply held");
    }
}

/// Drops an answer that cannot be given any more, so another bot can give one.
fn drop_reply(app: &App, brain: &Brain, reply: &mut Option<ReadyReply>, reason: &'static str) {
    if let Some((request, _, id)) = reply.take() {
        dialogue::skipped(&request, Some(&id), reason);
        let mut society = app.society.lock().expect("adventure registry poisoned");
        brain.give_up(&request, &mut society);
    }
}

/// What was said since makes the waiting answer pointless.
fn outdate_reply(
    app: &App,
    brain: &Brain,
    waiting: &mut Option<ReadyReply>,
    request: &dialogue::Request,
) -> bool {
    // The same person is still talking with this bot, so nobody is given up.
    if let Some((old, _, id)) = waiting.take_if(|(old, _, _)| old.speaker == request.speaker) {
        dialogue::skipped(&old, Some(&id), "newer_line");
        return true;
    }
    let outdated = waiting.is_some() && request.answer.is_some();
    if outdated {
        drop_reply(app, brain, waiting, "someone_else_spoke");
    }
    outdated
}

/// Acts on a line meant for this player at once when its meaning is plain, and otherwise keeps it for the provider.
async fn take_up(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
    mut request: dialogue::Request,
    heard: &mut Option<dialogue::Request>,
    pending: &mut Option<dialogue::Pending>,
    ready_reply: &mut Option<ReadyReply>,
) -> Result<()> {
    // A rate-limited correction must still invalidate the older promise.
    if !dialogue::supersede(pending, &request) && request.answer.is_some() {
        dialogue::cancel(pending);
    }
    if outdate_reply(app, brain, ready_reply, &request) {
        brain.drop_answer(app).await?;
    }
    // The body goes first: whoever says "follow me" is already walking off.
    if let Some(mut reply) = request.answer.take() {
        heard.take_if(|old| old.speaker == request.speaker);
        if !request.whisper {
            let mut society = app.society.lock().expect("adventure registry poisoned");
            if let Err(error) = dialogue::act(&mut society, brain, &mut request, &mut reply, view) {
                dialogue::skipped(&request, None, &error.to_string());
                brain.give_up(&request, &mut society);
                return Ok(());
            }
        }
        *ready_reply = Some((request, reply, "plain".into()));
    } else if app.dialogue.is_some() {
        let speaker = request.speaker;
        if let Some(old) = heard.replace(request).filter(|old| old.speaker != speaker) {
            dialogue::skipped(&old, None, "someone_else_spoke");
        }
    } else {
        dialogue::skipped(&request, None, "disabled");
    }
    Ok(())
}

/// Danger comes before typing, but in a Realm it is over in seconds and the person still waits for the answer.
async fn hold_reply(
    app: &App,
    brain: &mut Brain,
    waiting: &mut Option<ReadyReply>,
) -> Result<bool> {
    let given_up = |(request, reply, _): &ReadyReply| {
        request.plan.is_some() && brain.hands_full()
            || (brain.in_danger() || brain.pressed && brain.hurt()) && brain.expired(request, reply)
    };
    if waiting.as_ref().is_some_and(given_up) {
        drop_reply(app, brain, waiting, "danger");
        brain.drop_answer(app).await?;
    }
    Ok(brain.hands_full())
}

/// True while bots nearby still weigh the offer this answers. Once one took it up, any other comment could mock it.
async fn hold_comment(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
    waiting: &mut Option<ReadyReply>,
) -> Result<bool> {
    let Some((request, ..)) = waiting.as_ref().filter(|(request, reply, id)| {
        id != "plain" && request.plan.is_none() && !reply.wordless()
    }) else {
        return Ok(false);
    };
    let (open, taken) = {
        let society = app.society.lock().expect("adventure registry poisoned");
        (
            brain.offer_open(&request.name, &society, view.elapsed_ms),
            brain.offer_taken(request, &society, view.elapsed_ms),
        )
    };
    if taken {
        drop_reply(app, brain, waiting, "offer_taken");
        brain.drop_answer(app).await?;
    }
    if open {
        note_held(brain, waiting, "offer_open");
    }
    Ok(open)
}

/// Types and sends the answer that is waiting, at a safe moment.
async fn answer(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
    waiting: &mut Option<ReadyReply>,
) -> Result<()> {
    let Some((request, reply, _)) = waiting else {
        return Ok(());
    };
    if brain.in_danger() {
        note_held(brain, waiting, "danger");
        return Ok(());
    }
    if brain.expired(request, reply) {
        drop_reply(app, brain, waiting, "response_expired");
        return brain.drop_answer(app).await;
    }
    brain.make_way(app).await?;
    if brain.still_talking_to(&request.name) && dialogue::out_of_earshot(request, reply, view) {
        request.whisper = true;
        brain.drop_answer(app).await?;
        note_held(brain, waiting, "out_of_earshot");
    }
    let id = view.session.player;
    if let Some((request, reply, request_id)) = waiting.take_if(|(request, _, _)| request.whisper)
        && !reply.wordless()
    {
        if !brain
            .compose_since(
                app,
                view,
                composer::Source::Whisper,
                &reply.reply,
                request.heard,
            )
            .await?
        {
            *waiting = Some((request, reply, request_id));
            return Ok(());
        }
        let sent = brain
            .whisper(app, view, &request.name, Some(request.speaker), reply.reply)
            .await;
        brain.close_composition(app, sent.is_ok()).await?;
        match sent {
            Ok(()) => {
                let how = "bot answered a private message";
                dialogue::ended(&request, Some(&request_id), None, how);
            }
            Err(error) => {
                dialogue::skipped(&request, Some(&request_id), &error.to_string());
            }
        }
    }
    if let Some((mut request, mut reply, request_id)) =
        waiting.take_if(|(request, reply, _)| !request.whisper && reply.wordless())
    {
        let mut society = app.society.lock().expect("adventure registry poisoned");
        match dialogue::act(&mut society, brain, &mut request, &mut reply, view) {
            Ok(_) => dialogue::ended(&request, Some(&request_id), None, dialogue::WORDLESS),
            Err(error) => {
                dialogue::skipped(&request, Some(&request_id), &error.to_string());
                brain.give_up(&request, &mut society);
            }
        }
    }
    if let Some((request, reply, request_id)) = waiting.take_if(|(request, _, _)| !request.whisper)
    {
        let validation = brain.validate_dialogue(&request, &reply, view);
        // A bot that ran from danger is often out of earshot until the two find each other again.
        let apart = !brain.typing()
            && request.plan.is_none()
            && request.created.elapsed() <= dialogue::PATIENCE
            && (validation.as_ref()).is_err_and(|e| e.to_string() == dialogue::LEFT);
        if apart
            || validation.is_ok()
                && !brain
                    .compose_since(
                        app,
                        view,
                        composer::Source::Dialogue,
                        &reply.reply,
                        request.heard,
                    )
                    .await?
        {
            let reason = match &brain.draft {
                _ if apart => Some("person_gone"),
                _ if !brain.may_stand() => Some("dodging_or_healing"),
                None => Some("composer_refused"),
                Some(_) if brain.composing(composer::Source::Dialogue).is_none() => {
                    Some("other_draft_open")
                }
                Some(_) => None,
            };
            *waiting = Some((request, reply, request_id));
            if let Some(reason) = reason {
                note_held(brain, waiting, reason);
            }
        } else {
            let result = match validation {
                Ok(()) => dialogue::publish(app, brain, &request, &reply, view).await,
                Err(error) => Err(error),
            };
            if brain.composing(composer::Source::Dialogue).is_some() {
                brain
                    .close_composition(app, matches!(result, Ok(true)))
                    .await?;
            }
            if result.is_err() {
                brain.give_up(
                    &request,
                    &mut app.society.lock().expect("adventure registry poisoned"),
                );
            }
            match result {
                Ok(true) => {
                    dialogue::ended(&request, Some(&request_id), None, "bot answered aloud");
                    tracing::info!(request=%request_id,player=id,speaker=request.speaker,intent=?reply.intent,text=reply.reply,"bot dialogue intention applied")
                }
                Ok(false) => {}
                Err(error) if error.is::<dialogue::Obsolete>() => {
                    dialogue::skipped(&request, Some(&request_id), &error.to_string())
                }
                Err(error) => {
                    tracing::error!(request=%request_id,player=id,%error,"bot dialogue intention rejected");
                    dialogue::failed(app, &request, &request_id, "rejected").await;
                }
            }
        }
    }
    Ok(())
}

/// Follows the person this bot is out with, and tells them when it waits or gives up.
async fn accompany_guest(app: &App, brain: &mut Brain, view: &PlayerView) -> Result<()> {
    let Some(word) = brain.escort(view) else {
        return Ok(());
    };
    let group = brain.group.as_ref().expect("words for an outing's guest");
    let guest = group.guest.expect("words for a guest");
    let name = group.members.iter().find(|m| m.account == guest);
    let name = name
        .context("guest is no member of the outing")?
        .name
        .clone();
    if let Some(reason) = word.over {
        brain.end_outing(view, reason);
        let mut society = app.society.lock().expect("adventure registry poisoned");
        society.leave(guest);
        brain.group = society.group(view.session.account, view.elapsed_ms);
        brain.crowd.bands.guest = None;
        brain.calls.guest = None;
        brain.portal = None;
    }
    // A death gets its own words, from whoever saw it.
    if word.lines.is_empty() {
        return Ok(());
    }
    let near = |o: &crate::world::view::VisibleObject| {
        o.account == Some(guest) && o.position.distance(view.position) <= 12.
    };
    if view.objects.iter().any(near) {
        brain.remark(view, word.lines);
        return Ok(());
    }
    let line = brain.one_of(word.lines);
    if let Err(error) = brain.whisper(app, view, &name, None, line).await {
        tracing::info!(account = view.session.account, guest, %error, "outing partner could not be told");
    }
    Ok(())
}

/// Nobody in the old world can be answered from the next one.
async fn leave_talks(
    app: &App,
    brain: &mut Brain,
    heard: &mut Option<dialogue::Request>,
    pending: &mut Option<dialogue::Pending>,
    reply: &mut Option<ReadyReply>,
    reason: &'static str,
) {
    if let Some(request) = heard.take() {
        dialogue::skipped(&request, None, reason);
    }
    dialogue::cancel(pending);
    drop_reply(app, brain, reply, reason);
    app.society
        .lock()
        .expect("adventure registry poisoned")
        .release(brain.mind.account);
    dialogue::end_agreement(app, brain, reason).await;
}

async fn stop_inputs(app: &App, id: i32) -> Result<()> {
    app.world
        .for_player(id)
        .call(move |w| {
            let p = w
                .players
                .get_mut(&id)
                .context("stopping virtual inputs player missing")?;
            if let Some(input) = &mut p.inputs {
                input.release();
            }
            p.bot_goal = None;
            p.bot_aim = None;
            Ok(())
        })
        .await
}

async fn enter(
    app: &App,
    profile: Profile,
    character: Character,
    world: i32,
    position: Option<Pos>,
) -> Result<(i32, mpsc::Receiver<Packet>, mpsc::Sender<Packet>, Brain)> {
    enter_admitted(app, profile, character, world, position, None, None).await
}
async fn enter_admitted(
    app: &App,
    profile: Profile,
    character: Character,
    world: i32,
    position: Option<Pos>,
    arrival: Option<crate::world::TransferArrival>,
    admission: Option<Vec<u8>>,
) -> Result<(i32, mpsc::Receiver<Packet>, mpsc::Sender<Packet>, Brain)> {
    let world = if world == -3 && position.is_none() && admission.is_none() {
        let account = character.account;
        app.world
            .directory(move |d| {
                let choices = d.available_realms();
                ensure!(
                    !choices.is_empty(),
                    anyhow::anyhow!(CloseReason::Controller).context("no open Realm has capacity")
                );
                realms::choose(account, &choices, &mut rand::thread_rng())
            })
            .await?
    } else {
        world
    };
    let vault = if app
        .world
        .in_world(world)
        .call(|w| Ok(w.template_id() == Some("vault")))
        .await?
    {
        Some(app.store.vaults(character.account).await?)
    } else {
        None
    };
    tracing::info!(name = character.name, saved = %serde_json::to_string(&character)?,
        "autonomous saved character loaded");
    // Concurrent novas and hit receipts must fit between bounded perception updates.
    let (packets, output) = mpsc::channel(OUTPUT_CAPACITY);
    let sender = packets.clone();
    let (lost, _) = watch::channel(None);
    let presentation = app.store.presentation(character.account).await?;
    let legendary = app.store.is_legend(character.account).await?;
    let own_name = character.name.clone();
    let bind = server::lifecycle::binding(app, character.account)?;
    let id = app
        .world
        .directory(move |d| {
            let entry_key = arrival
                .as_ref()
                .map(|_| {
                    admission
                        .clone()
                        .context("autonomous arrival admission key missing")
                })
                .transpose()?;
            if let Some(arrival) = arrival {
                d.admit_transfer(arrival, character.account, character.id, world)?;
            }
            let w = d
                .worlds
                .get_mut(&world)
                .context("autonomous entry world missing")?;
            if let Some(vault) = vault {
                w.load_vaults(vault)?;
            }
            let id = w.enter_admitted(
                character,
                Some(Output { packets, lost }),
                position,
                presentation,
                legendary,
                admission,
                crate::world::Controller::Autonomous,
            )?;
            bind(id)?;
            if let Some(key) = entry_key {
                d.complete_dungeon_entry(&key, id)?;
            }
            Ok(id)
        })
        .await?;
    let view = app.world.player_view(id).await?;
    app.cctv
        .entered(&own_name, view.session.player, view.session.account);
    tracing::info!(
        player = id,
        name = own_name,
        class = view.character.class,
        level = view.character.level,
        character = view.session.character,
        account = view.session.account,
        experience = view.character.experience,
        hp = view.character.hp,
        mp = view.character.mp,
        items = ?view.character.items,
        revision = view.character.inventory_revision,
        "autonomous character entered"
    );
    let mut brain = Brain::new(profile, &view);
    if let Some(mind) = app.store.bot_mind(view.session.account).await? {
        brain.mind = mind;
    }
    brain.mind.market.name = own_name;
    brain.mind.market.trader = profile.role == persona::Role::Trader;
    brain.mind.market.seat = profile.seated.then(|| tile(view.position));
    let vaults = app.store.vaults(view.session.account).await?;
    let stored = vaults.into_iter().flat_map(|chest| chest.items).collect();
    brain.mind.market.remember_vault(stored);
    brain.mind.market.observe(&view);
    if let Some(b) = &brain.mind.market.bargain {
        let receipts = app
            .store
            .market_receipts(view.session.account, b.terms.version)
            .await?;
        brain.mind.market.recover(receipts)?;
    }
    brain.mind.future_class = Some(view.character.class);
    brain.mind.bind(&view)?;
    // Live Oct 2026: event deaths used up veterans' level 20s; each persona gets its roster's level 20 back once.
    if !brain.mind.veteran_alt && !profile.is_guest() && !profile.seated {
        brain.mind.veteran_alt = true;
        let mut rng = rand::rngs::StdRng::seed_from_u64(persona::seed(profile.identity));
        let (roster, _) = persona::life(&profile, &app.content, &mut rng)?;
        if let Some(alt) = roster.into_iter().find(|ch| ch.alive && ch.level == 20)
            && let Some(id) = app
                .store
                .persona_alt(view.session.account, alt, false)
                .await?
        {
            // The alt is the next life this persona plays.
            brain.mind.character = Some(id);
        }
    }
    brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?;
    Ok((id, output, sender, brain))
}

type Entry = (i32, mpsc::Receiver<Packet>, mpsc::Sender<Packet>, Brain);

enum Reentry {
    Collective {
        destination: i32,
        time: i32,
        key: Vec<u8>,
        character: i32,
    },
    Portal {
        destination: i32,
        time: i32,
        key: Vec<u8>,
        session: crate::world::view::Session,
        selected: Option<i32>,
    },
    Replacement {
        previous: i32,
    },
}

async fn reenter(
    app: &App,
    profile: Profile,
    account: i32,
    owner: &mut Option<Owner>,
    entry: lifecycle::drain::Entry,
    request: Reentry,
) -> Result<Entry> {
    // Drain must await already accepted work, not reject it mid-transfer: https://tokio.rs/tokio/topics/shutdown
    let mut owned = owner
        .take()
        .context("autonomous reentry lost account custody")?;
    owned.arm_cleanup(app, tokio::runtime::Handle::current());
    let (owned, result) = lifecycle::account(
        app,
        vec![account],
        "autonomous_reentry",
        move |app| async move {
            let _entry = entry;
            let result = async {
                server::lifecycle::stage(server::lifecycle::Stage::Reservation);
                let mut admission = None;
                let (character, destination, arrival) = match request {
                    Reentry::Collective {
                        destination,
                        time,
                        key,
                        character,
                    } => {
                        admission = Some(key.clone());
                        let (consumed, arrival) = app
                            .world
                            .directory(move |d| d.consume(account, destination, time, key))
                            .await?;
                        ensure!(
                            consumed == character,
                            "collective transfer character binding changed"
                        );
                        server::lifecycle::stage(server::lifecycle::Stage::Store);
                        (
                            app.store.load(account, consumed).await?,
                            destination,
                            Some(arrival),
                        )
                    }
                    Reentry::Portal {
                        destination,
                        time,
                        key,
                        session,
                        selected,
                    } => {
                        let ticket = key.clone();
                        let (consumed, arrival) = app
                            .world
                            .directory(move |d| d.consume(account, destination, time, key))
                            .await?;
                        ensure!(
                            consumed == session.character,
                            "transfer character binding changed"
                        );
                        server::lifecycle::stage(server::lifecycle::Stage::Store);
                        if let Some(selected) = selected {
                            ensure!(
                                selected == consumed,
                                "selected transfer character binding changed"
                            );
                            admission = Some(ticket);
                            (
                                continue_selected(&app.store, account, selected).await?,
                                destination,
                                Some(arrival),
                            )
                        } else if app.store.source_character_alive(account, consumed).await? {
                            let (character, destination) =
                                continue_character(&app, profile, &session, destination).await?;
                            ensure!(
                                character.id == consumed,
                                "live source character changed during autonomous continuation"
                            );
                            admission = Some(ticket);
                            (character, destination, Some(arrival))
                        } else {
                            app.world
                                .directory(move |d| {
                                    d.retire_replacement(arrival, account, consumed, destination)?;
                                    d.cancel_admission(account, ticket)
                                })
                                .await?;
                            let (character, destination) =
                                continue_character(&app, profile, &session, destination).await?;
                            ensure!(
                                character.id != consumed && destination == -2,
                                "committed death did not select explicit replacement"
                            );
                            (character, destination, None)
                        }
                    }
                    Reentry::Replacement { previous } => {
                        server::lifecycle::stage(server::lifecycle::Stage::Store);
                        let character = persona_character(&app, profile).await?;
                        ensure!(
                            character.account == account && character.id != previous,
                            "replacement did not preserve account and replace the dead character"
                        );
                        // A fresh life cannot take the Realm slot already promised to a waiter.
                        tracing::info!(
                            account,
                            dead_character = previous,
                            character = character.id,
                            destination = -2,
                            "autonomous replacement rebuilding arrival selected"
                        );
                        (character, -2, None)
                    }
                };
                server::lifecycle::stage(server::lifecycle::Stage::Publication);
                enter_admitted(
                    &app,
                    profile,
                    character,
                    destination,
                    None,
                    arrival,
                    admission,
                )
                .await
            }
            .await;
            if let Err(error) = &result {
                lifecycle::observe(&app, account, "autonomous_reentry", error);
            }
            Ok((owned, result))
        },
    )
    .await?;
    *owner = Some(owned);
    result
}

pub(super) async fn persona_character(app: &App, profile: Profile) -> Result<Character> {
    if profile.is_guest() {
        return app
            .store
            .guest_persona_character(
                profile.identity.into(),
                app.content.get(crate::content::WIZARD)?,
            )
            .await;
    }
    let mut rng = rand::rngs::StdRng::seed_from_u64(persona::seed(profile.identity));
    let (roster, vault) = persona::life(&profile, &app.content, &mut rng)?;
    app.store
        .persona_character(
            profile.identity.into(),
            roster,
            vault,
            persona::starting_stock(&profile, &app.content)?,
        )
        .await
}
async fn continue_character(
    app: &App,
    profile: Profile,
    session: &crate::world::view::Session,
    destination: i32,
) -> Result<(Character, i32)> {
    // Departure can commit a death after the transfer was requested.
    let character = if app
        .store
        .source_character_alive(session.account, session.character)
        .await?
    {
        app.store.load(session.account, session.character).await?
    } else {
        persona_character(app, profile).await?
    };
    ensure!(
        character.account == session.account,
        "departed autonomous account binding changed"
    );
    let destination = if character.id == session.character {
        destination
    } else {
        -2
    };
    Ok((character, destination))
}

async fn continue_selected(
    store: &crate::store::Store,
    account: i32,
    character: i32,
) -> Result<Character> {
    store
        .load(account, character)
        .await
        .map_err(|error| {
            if matches!(
                error.downcast_ref::<rusqlite::Error>(),
                Some(rusqlite::Error::QueryReturnedNoRows)
            ) {
                lifecycle::stage(lifecycle::Stage::Rejected);
                error.context(CloseReason::Controller)
            } else {
                error
            }
        })
        .context("selected autonomous character is missing or dead; no replacement was selected")
}

pub async fn start(app: &App) -> Result<()> {
    std::sync::LazyLock::force(&chatter::SCENES);
    director::start(app).await
}
pub(super) async fn start_test_persona(
    app: &App,
    profile: Profile,
    world: i32,
    position: Pos,
) -> Result<Character> {
    ensure!(
        app.testing.is_some() && app.world.clock.paused(),
        "persona fixture requires a paused prepared test session"
    );
    ensure!(
        app.store
            .shore_account(profile.identity.into())
            .await?
            .is_none(),
        "persona fixture already exists; no reset or implicit replacement"
    );
    let character = persona_character(app, profile).await?;
    let owner = app.claim(character.account)?;
    launch(
        app,
        profile,
        character.clone(),
        (world, Some(position)),
        None,
        owner,
        None,
    )
    .await?;
    Ok(character)
}
async fn reserve_journey_transfer(
    app: &App,
    brain: &mut Brain,
    view: &PlayerView,
    portal: Option<i32>,
) -> Result<(i32, i32, Vec<u8>, TransferReservation)> {
    let id = view.session.player;
    let request = app
        .world
        .directory(move |d| {
            let (account, character, destination) = d.destination(id, portal)?;
            let (time, key, _) = d.issue(account, character, destination)?;
            d.bind_exit(id, portal, &key)?;
            let reservation = d.reserve_transfer(key.clone())?;
            Ok((destination, time, key, reservation))
        })
        .await;
    if let Err(error) = &request {
        brain.portal = None;
        let excluded_until_tick = portal
            .and_then(|target| view.objects.iter().find(|o| o.id == target))
            .map(|o| {
                let until = view.tick + 100;
                brain.blocked.insert(tile(o.position), until);
                until
            });
        tracing::warn!(player=id,?portal,%error,portal_excluded=excluded_until_tick.is_some(),?excluded_until_tick,"autonomous transfer rejected before departure; will reassess");
    }
    request
}

pub(super) async fn start_selected(
    app: &App,
    profile: Profile,
    character: Character,
    world: i32,
    position: Pos,
    owner: server::Owner,
) -> Result<()> {
    let selected = character.id;
    launch(
        app,
        profile,
        character,
        (world, Some(position)),
        Some(selected),
        owner,
        None,
    )
    .await
}
pub(super) async fn launch(
    app: &App,
    profile: Profile,
    character: Character,
    location: (i32, Option<Pos>),
    selected: Option<i32>,
    mut owner: server::Owner,
    done: Option<mpsc::Sender<director::Departure>>,
) -> Result<()> {
    let name = character.name.clone();
    let _names = app.name_claims.lock().await;
    app.store
        .persona_name_available(character.account, character.name.clone())
        .await?;
    let (world, position) = location;
    owner.admit_controller(app)?;
    let mut drain = lifecycle::drain::stopping(app);
    let entry = lifecycle::drain::entry(app)?;
    let (mut cancel, completion) = owner.control(true)?;
    let account = character.account;
    let mut completed = (character.level, character.clears());
    owner.arm_cleanup(app, tokio::runtime::Handle::current());
    let (owner, entry, result) = lifecycle::account(
        app,
        vec![account],
        "autonomous_entry",
        move |app| async move {
            let result = async {
                let lists = app.store.account_lists(account).await?;
                lifecycle::stage(lifecycle::Stage::Publication);
                Ok((
                    enter(&app, profile, character, world, position).await?,
                    lists,
                ))
            }
            .await;
            if let Err(error) = &result {
                lifecycle::observe(&app, account, "autonomous_entry", error);
            }
            Ok((owner, entry, result))
        },
    )
    .await?;
    let ((mut id, mut output, mut sender, mut brain), lists) = result?;
    {
        let mut society = app.society.lock().expect("adventure registry poisoned");
        society.register(account, lists, &profile);
    }
    let app = app.clone();
    app.thinking.clone().spawn(async move {
        let _entry = entry;
        let mut owner = Some(owner);
        let mut shutdown = app.shutdown.subscribe();

        let mut pending: Option<dialogue::Pending> = None;
        let mut ready_reply: Option<ReadyReply> = None;
        let mut deferred_market: Option<(Packet, Arc<PlayerView>)> = None;
        let mut admission: Option<Vec<u8>> = None;
        let mut last_dialogue: Option<std::time::Instant> = None;
        let mut heard: Option<dialogue::Request> = None;
        let mut phase = adventures::Phase::Seeking;
        let until = done.as_ref().map(|_| {
            app.world.clock.now()
                + Duration::from_secs(
                    rand::thread_rng()
                        .gen_range(app.bot_session_seconds[0]..=app.bot_session_seconds[1]),
                )
        });
        let mut retired = false;
        let mut sampled = u64::MAX;
        let mut read_at = std::time::Instant::now();
        let mut result: Result<()> = async {
                loop {
                    if *cancel.borrow() || *shutdown.borrow() || drain.has_changed()? || !lifecycle::drain::open(&app) { break; }
                    // Every turn builds a full view; a standing trader decides four times a second and dodges nothing.
                    let pause = if profile.seated && !brain.typing() { 200 } else { 50 };
                    tokio::select! {
                        _=tokio::time::sleep(Duration::from_millis(pause))=>{},
                        _=shutdown.changed()=>break,
                        _=drain.changed()=>break,
                        _=cancel.changed()=>break,
                    }
                    if app.world.clock.paused() { continue; }
                    if read_at.elapsed() > Duration::from_secs(5) {
                        tracing::warn!(account, name=name.as_str(), world=brain.session.0, unread_ms=read_at.elapsed().as_millis() as u64, queued=output.len(), deferred=deferred_market.is_some(), goal=?brain.goal, "bot left its packets unread");
                        read_at = std::time::Instant::now();
                    }
                    let _entry = match lifecycle::drain::entry(&app) {
                        Ok(entry) => entry,
                        Err(error) if error.is::<lifecycle::drain::UnadmittedEntry>() => {
                            tracing::info!(player=id,name=name.as_str(),"autonomous controller stopped before admission");
                            break;
                        }
                        Err(error) => return Err(error),
                    };
                    if let Some(transfer) = server::automatic_transfer(&app, id).await? {
                        leave_talks(&app, &mut brain, &mut heard, &mut pending, &mut ready_reply, "world changed").await;
                        ensure!(transfer.player == id && transfer.output.packets.same_channel(&sender), "collective transfer does not belong to autonomous output");
                        while output.try_recv().is_ok() {}
                        deferred_market = None;
                        let Some(destination) = transfer.destination else { return Ok(()); };
                        admission = Some(transfer.key.clone());
                        let character_id = brain.session.2;
                        let carried = brain.pack();
                        (id, output, sender, brain) = reenter(&app, profile, account, &mut owner, _entry, Reentry::Collective { destination, time: transfer.key_time, key: transfer.key, character: character_id }).await?;
                        brain.unpack(carried, false, &mut app.society.lock().expect("adventure registry poisoned"));
                        admission = None;
                        tracing::info!(player=id,account,character=character_id,destination,"autonomous collective transfer completed");
                        continue;
                    }
                    #[cfg(test)]
                    let audit_due = (selected.is_some(), brain.next_decision);
                    let view=Arc::new(app.world.player_view(id).await?);
                    #[cfg(test)]
                    if audit_due.0 && view.tick>=audit_due.1 {
                        let audit_view=view.clone();
                        app.world.directory(move|d| {
                            if let Some(audit)=d.prepared_postclear_key_audit(Some(&audit_view))? { tracing::info!(audit=%audit,"prepared postclear evaluator key audit"); }
                            Ok(())
                        }).await?;
                    }
                    ensure!(view.session.account == account, "autonomous account binding changed");
                    brain.advance_composition(&app, &view).await?;
                    app.cctv.inputs(name.as_str(), &view);
                    if let Some(blocked) = view.inputs.as_ref().and_then(|input| input.blocked) {
                        let tile = tile(blocked);
                        if brain.blocked.get(&tile).is_none_or(|until| *until <= view.tick) {
                            brain.blocked.insert(tile, view.tick + 100);
                            tracing::warn!(player=id,tick=view.tick,x=blocked.x,y=blocked.y,"virtual held movement blocked; route excluded");
                        }
                    }
                    if let Some(selected) = selected { ensure!(view.session.character == selected, "selected autonomous character changed"); }
                    let leader = brain.leader();
                    if (view.map.template.as_deref() == Some("nexus") || leader.is_some()) && brain.agreement.as_ref().is_none_or(|a|a.waiting.is_none()) && brain.group_lost_since.is_some_and(|since|view.time_ms.saturating_sub(since)>=if leader.is_some() {60000} else {30000}) {
                        // With another member still here, it is the leader who got lost.
                        let gone = leader.filter(|_|!social::companions(&view,brain.group.as_ref()).is_empty()).unwrap_or(account);
                        app.society.lock().expect("adventure registry poisoned").leave(gone);
                        brain.group_lost_since=None;
                        tracing::info!(account,gone,"autonomous rendezvous timed out; continuing independently");
                    }
                    {
                        let mut society=app.society.lock().expect("adventure registry poisoned");
                        society.watch(&view);
                        brain.group=society.group(account,view.elapsed_ms);
                        brain.offered=society.outgoing(account,view.elapsed_ms);
                        society.set_leaving(account,brain.leaving(&view));
                    }
                    accompany_guest(&app, &mut brain, &view).await?;
                    if ready_reply.is_none() && let Some(word) = brain.at_their_door(&view, &app.content) {
                        tracing::info!(account, word, "bot told its partner at a dungeon");
                        let mut request = brain.words_for(brain.leader_seen(&view).context("told a partner out of sight")?, "", &word);
                        let reply = request.answer.take().context("words for a partner")?;
                        ready_reply = Some((request, reply, "plain".into()));
                    }
                    let observed_phase=brain.group.as_ref().map_or(adventures::Phase::Seeking,|g|g.phase(&view));
                    if observed_phase!=phase {tracing::info!(account,?observed_phase,"autonomous adventure phase changed");phase=observed_phase;}
                    if brain.group.as_ref().is_some_and(|g|g.met(&view,&completed)) {
                        let peers = app.society.lock().expect("adventure registry poisoned").completed(account, &view, &completed);
                        if brain.guest().is_some() { brain.remark(&view, &["gg", "nice", "gg ty"]); }
                        for peer in peers {
                            if app.society.lock().expect("adventure registry poisoned").remember(account, peer, &profile) {
                                remember_clear_peer(&app, id, account, peer).await?;
                                tracing::info!(account,peer,"autonomous shared clear remembered in account lock list");
                            }
                        }
                    }
                    completed = (view.character.level, view.character.clears);
                    if view.lifecycle.death_pending {
                        while output.try_recv().is_ok() {}
                        read_at = std::time::Instant::now();
                        continue;
                    }
                    if !view.lifecycle.alive {
                        { let me=&view; let within=|d:f32| me.player_markers.iter().filter(|m| m.id!=id && m.position.distance(me.position)<d).count();
                        let foes=me.objects.iter().filter(|o| o.hp>0 && app.content.objects[&o.kind].enemy && o.position.distance(me.position)<8.).count();
                        tracing::info!(account, name=name.as_str(), level=me.character.level, class=me.character.class, hp=me.character.hp, max_hp=me.character.stats[0], defense=me.character.stats[3],
                            potions=me.character.items.iter().skip(4).filter(|k| **k==0xa22).count(), free=me.character.items.iter().skip(4).filter(|k| **k<0).count(), weapon=me.character.items[0],
                            near=within(12.), around=within(30.), foes, x=me.position.x, y=me.position.y, map=me.map.template.as_deref().unwrap_or(""), world=me.session.world, godlands=bands::in_godlands(me, me.position), minimap=profile.knows_minimap,
                            activity=%brain.activity, goal=?brain.goal, trip=brain.group.is_some(), outing=%brain.group.as_ref().map(|g| { let at=|a:i32| me.player_markers.iter().find(|m| m.account==a).map(|m| m.position.distance(me.position).round());
                                serde_json::json!({"phase":g.phase(me),"finished":g.finished,"purpose":format!("{:?}",g.purpose),"person":g.guest.is_some(),"first":g.members[0].account==account,"others":g.members.iter().filter(|m| m.account!=account).map(|m| (m.account,at(m.account))).collect::<Vec<_>>()}).to_string() }).unwrap_or_default(), call=%brain.calls.last.as_ref().map(|c| c.to_string()).unwrap_or_default(), now=me.elapsed_ms, "soak death"); }
                        app.society.lock().expect("adventure registry poisoned").leave(account);
                        brain.end_outing(&view, "bot_died");
                        leave_talks(&app, &mut brain, &mut heard, &mut pending, &mut ready_reply, "character died").await;
                        brain.mind.end("character died; old goal and steps invalidated");
                        brain.mind.market.finish("character_died_remaining_balance_unenforced");
                        brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?;
                        lifecycle::finalize(&app, id, CloseReason::Controller)?.wait().await?;
                        if selected.is_some() { return Ok(()); }
                        if director::session_due(&app, until, account) {
                            retired = true;
                            return Ok(());
                        }
                        if *cancel.borrow() { return Ok(()); }
                        tokio::select! {
                            _=tokio::time::sleep(Duration::from_secs(3))=>{},
                            _=shutdown.changed()=>return Ok(()),
                            _=cancel.changed()=>return Ok(()),
                        }
                        let mut plan = std::mem::take(&mut brain.plan);
                        plan.abort(plan::now(), "character died");
                        plan.record(plan::now(), plan::Kind::Death, None, format!("level {} character died", view.character.level));
                        (id, output, sender, brain) = reenter(&app, profile, account, &mut owner, _entry, Reentry::Replacement { previous: view.session.character }).await?;
                        brain.plan = plan;
                        deferred_market = None;
                        continue;
                    }
                    if let Some(cause) = view.lifecycle.ended() {
                        return Err(lifecycle::controller(cause).context("controller is not live"));
                    }
                    if let Some(agreement) = &brain.agreement {
                        let reason = if view.time_ms >= brain.invitation_until {
                            Some("agreement expired")
                        } else if agreement.waiting.is_none() && !view.objects.iter().any(|p| p.name==agreement.partner && p.hp>0 && !p.equipped.is_empty()) {
                            Some("lost sight of partner")
                        } else { None };
                        if let Some(reason) = reason { dialogue::end_agreement(&app, &mut brain, reason).await; }
                    }
                    brain.crowd.bands.seeking = brain.seeking(&view);
                    if brain.crowd.bands.observe(&view, &app.content, &mut brain.mind.godlands, brain.profile.knows_minimap, brain.profile.identity) { brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?; }
                    brain.holiday.date = app.world.clock.utc_date();
                    brain.holiday.minute = app.world.clock.utc_minute();
                    brain.holiday.humans = {
                        let society = app.society.lock().expect("adventure registry poisoned");
                        view.objects.iter().filter(|o| o.account.is_some_and(|a| !society.inhabitant(a))).map(|o| o.id).collect()
                    };
                    brain.mind.market.people = {
                        // Out of sight too: people call from across the Realm and write from across the Nexus.
                        let society = app.society.lock().expect("adventure registry poisoned");
                        view.player_markers.iter().filter(|m| !society.inhabitant(m.account)).map(|m| m.id).chain(brain.holiday.humans.iter().copied()).collect()
                    };
                    brain.keep_company(&view);
                    if view.elapsed_ms/60_000 != sampled { sampled=view.elapsed_ms/60_000; { let me=&view; let within=|d:f32| me.player_markers.iter().filter(|m| m.id!=id && m.position.distance(me.position)<d).count();
                        let foes=me.objects.iter().filter(|o| o.hp>0 && app.content.objects[&o.kind].enemy && o.position.distance(me.position)<8.).count();
                        tracing::info!(account, name=name.as_str(), level=me.character.level, class=me.character.class, hp=me.character.hp, max_hp=me.character.stats[0], defense=me.character.stats[3],
                            potions=me.character.items.iter().skip(4).filter(|k| **k==0xa22).count(), free=me.character.items.iter().skip(4).filter(|k| **k<0).count(), weapon=me.character.items[0],
                            near=within(12.), around=within(30.), foes, x=me.position.x, y=me.position.y, map=me.map.template.as_deref().unwrap_or(""), world=me.session.world, godlands=bands::in_godlands(me, me.position), minimap=profile.knows_minimap,
                            activity=%brain.activity, goal=?brain.goal, trip=brain.group.is_some(), outing=%brain.group.as_ref().map(|g| { let at=|a:i32| me.player_markers.iter().find(|m| m.account==a).map(|m| m.position.distance(me.position).round());
                                serde_json::json!({"phase":g.phase(me),"finished":g.finished,"purpose":format!("{:?}",g.purpose),"person":g.guest.is_some(),"first":g.members[0].account==account,"others":g.members.iter().filter(|m| m.account!=account).map(|m| (m.account,at(m.account))).collect::<Vec<_>>()}).to_string() }).unwrap_or_default(), call=%brain.calls.last.as_ref().map(|c| c.to_string()).unwrap_or_default(), now=me.elapsed_ms, "soak sample"); }
                    }
                    brain.meet_guest(&view);
                    brain.holiday.observe(&view, &app.content, persona::seed(brain.profile.identity));
                    while let Some((packet, received_view)) = deferred_market.take().or_else(||output.try_recv().ok().map(|p|(p,view.clone()))) {
                        app.cctv.heard(name.as_str(), id, &packet)?;
                        if packet.id == wire::TEXT {
                            app.society.lock().expect("adventure registry poisoned").chatter.hear(&packet, &received_view, &brain.holiday.humans)?;
                        }
                        let settled_view = if matches!(packet.id,12|23|67) { Some(app.world.player_view(id).await?) } else { None };
                        let social_view = settled_view.as_ref().unwrap_or(&received_view);
                        let event_before = brain.mind.events.clone();
                        brain.mind.events.receive(&packet, social_view, name.as_str())?;
                        if brain.mind.events != event_before { brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?; }
                        let social_before = brain.mind.social.clone();
                        let socially_handled = social::receive_life(&app, &mut brain, &packet, social_view).await?;
                        if brain.mind.social != social_before { brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?; }
                        if socially_handled { continue; }
                        match social::receive_market(&app,&mut brain,&packet,social_view).await? {
                            social::MarketUptake::Applied => continue,
                            social::MarketUptake::PendingCommit => { deferred_market=Some((packet,received_view)); break; },
                            social::MarketUptake::Unrelated => {},
                        }
                        let addressed = if packet.id == wire::TEXT {
                            let mut society = app.society.lock().expect("adventure registry poisoned");
                            brain.dialogue_request(&packet, &view, &app.content, &mut society)?
                        } else { None };
                        let whispered = conversation::whispered(&packet, name.as_str())?;
                        let addressed = if let Some((sender, text)) = whispered
                            && let Some(online @ (_, account, ..)) = app.world.directory({ let sender = sender.clone(); move |d| Ok(d.online(&sender)) }).await?
                            && !app.society.lock().expect("adventure registry poisoned").inhabitant(account)
                        {
                            let mut society = app.society.lock().expect("adventure registry poisoned");
                            society.heard_from(account);
                            let friend = society.friend(view.session.account, account);
                            let peer = conversation::Peer::online(&view, sender, online);
                            Some(brain.whisper_request(&text, &peer, &view, &app.content, friend, &mut society)?)
                        } else { addressed };
                        if let Some(request) = addressed {
                            take_up(&app, &mut brain, &view, request, &mut heard, &mut pending, &mut ready_reply).await?;
                            continue;
                        }
                        brain.receive(packet, &view, &app.content)?;
                    }
                    if deferred_market.is_some() {
                        stop_inputs(&app, id).await?;
                        continue;
                    }
                    let turn = brain.answer_everyone(&view, &app.content, &mut app.society.lock().expect("adventure registry poisoned"))?;
                    if let Some(request) = turn {
                        take_up(&app, &mut brain, &view, request, &mut heard, &mut pending, &mut ready_reply).await?;
                    }
                    brain.own_up(&view, &app.content, &mut app.society.lock().expect("adventure registry poisoned"))?;
                    read_at = std::time::Instant::now();
                    if brain.bond(&view, &app.content) { brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?; }
                    // People split one thought over several lines; answer once they stop typing.
                    if pending.is_none() && ready_reply.is_none()
                        && last_dialogue.is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
                        && let Some(mut request) = heard.take_if(|r| r.created.elapsed() >= Duration::from_millis(700)
                            && !brain.offer_open(&r.name, &app.society.lock().expect("adventure registry poisoned"), view.elapsed_ms))
                        && let Some(service) = &app.dialogue
                    {
                        let mut society = app.society.lock().expect("adventure registry poisoned");
                        if !request.whisper && brain.offer_taken(&request, &society, view.elapsed_ms) {
                            dialogue::skipped(&request, None, "offer_taken");
                            brain.give_up(&request, &mut society);
                        } else {
                            if !request.whisper { brain.learn_deal(&mut request, &society, view.elapsed_ms)?; }
                            drop(society);
                            last_dialogue = Some(std::time::Instant::now());
                            pending = Some(dialogue::Pending::start(service.clone(), request, profile));
                        }
                    }
                    if heard.is_none() && pending.is_none() && ready_reply.is_none() && brain.mind.market.outgoing.is_none() && brain.mind.market.bargain.as_ref().is_none_or(|b|b.resolution.is_some()) {
                        let speaking=app.dialogue.clone().filter(|service|service.automatic_available());
                        let mut society=app.society.lock().expect("adventure registry poisoned");
                        if let Some(plan)=society.next(&brain,&view,&app.content,speaking.is_some())? {
                            // Bots arrange outings among themselves without words, so requests are left for people.
                            if let Some(service)=speaking.filter(|_|society.invites_person(&plan)) {
                                let adventures::Plan::Invite{peer,..}=&plan else { unreachable!("only invitations are worded") };
                                let friend=society.friend(account,peer.account);
                                drop(society);
                                let request=brain.adventure_request(plan,&view,&app.content,friend)?;
                                pending=Some(dialogue::Pending::start(service,request,profile));
                            } else {
                                let owner=adventures::Member{account,name:brain.mind.market.name.as_str().into()};
                                society.settle_silently(owner,plan,&view,&app.content);
                            }
                        }
                    }
                    if pending.as_ref().is_some_and(|p| p.task.is_finished()) {
                        let mut completed = pending.take().expect("finished dialogue missing");
                        let result = match (&mut completed.task).await {
                            Ok(result) => result,
                            Err(error) => {
                                tracing::error!(request=%completed.id,%error,"bot dialogue worker failed");
                                Err(dialogue::Failure::Error("worker_failed"))
                            }
                        };
                        if result.is_err() { brain.give_up(&completed.request, &mut app.society.lock().expect("adventure registry poisoned")); }
                        match result {
                            Ok(reply) if completed.request.payload["market_translation"] == true => {
                                completed.request.translated_offer(reply, &mut brain, &view, &app.content)?;
                                dialogue::ended(&completed.request, Some(&completed.id), None, "bot heard a private offer");
                            }
                            Ok(mut reply) => {
                                let mut request = completed.request.clone();
                                // Whoever said yes is already on the way to the portal.
                                let settled = if matches!(request.plan, Some(adventures::Plan::Answer(_))) && matches!(reply.intent, dialogue::Intent::Join | dialogue::Intent::Decline) {
                                    dialogue::act(&mut app.society.lock().expect("adventure registry poisoned"), &mut brain, &mut request, &mut reply, &view)
                                } else { Ok(true) };
                                match settled {
                                    Ok(true) => if let Some((old, _, id)) = ready_reply.replace((request, reply, completed.id.clone())) {
                                        dialogue::skipped(&old, Some(&id), "someone_else_spoke");
                                    },
                                    Ok(false) => dialogue::ended(&request, Some(&completed.id), None, dialogue::WORDLESS),
                                    Err(error) => {
                                        dialogue::skipped(&request, Some(&completed.id), &error.to_string());
                                        brain.give_up(&completed.request, &mut app.society.lock().expect("adventure registry poisoned"));
                                    }
                                }
                            }
                            Err(dialogue::Failure::LocalCapacity) => dialogue::skipped(&completed.request, Some(&completed.id), "local_capacity"),
                            Err(dialogue::Failure::AutomaticBudget) => {
                                dialogue::skipped(&completed.request, Some(&completed.id), "request_budget_exhausted");
                                if let Some(plan)=completed.request.plan.clone() {
                                    let owner=adventures::Member{account,name:brain.mind.market.name.as_str().into()};
                                    app.society.lock().expect("adventure registry poisoned").settle_silently(owner,plan,&view,&app.content);
                                }
                            }
                            Err(dialogue::Failure::Error(reason)) => dialogue::failed(&app, &completed.request, &completed.id, reason).await,
                        }
                    }
                    brain.proposing=pending.as_ref().is_some_and(|p|matches!(p.request.plan,Some(adventures::Plan::Invite{..})))
                        || ready_reply.as_ref().is_some_and(|(r,_,_)|matches!(r.plan,Some(adventures::Plan::Invite{..})));
                    let sold_out = profile.seated && brain.mind.market.sold_out(&view);
                    let ending = (sold_out || director::session_due(&app, until, account))
                        && pending.is_none() && ready_reply.is_none() && brain.draft.is_none() && heard.is_none() && director::may_finish(&app, &mut brain, &view);
                    if ending && view.map.template.as_deref() == Some("nexus") {
                        retired = true;
                        if profile.seated { tracing::info!(account, name = name.as_str(), sold_out, "trader leaving its Nexus seat"); }
                        break;
                    }
                    if view.lifecycle.busy { note_held(&mut brain, &ready_reply, "busy"); continue; }
                    if view.tick < brain.next_decision { continue; }
                    let Some(mut decision) = decide_before_social(&app, &mut brain, &view).await? else {
                        stop_inputs(&app, id).await?;
                        // An open trade window holds the body, not the tongue: replies waited 35 seconds and expired.
                        hold_reply(&app, &mut brain, &mut ready_reply).await?;
                        if !hold_comment(&app, &mut brain, &view, &mut ready_reply).await? {
                            answer(&app, &mut brain, &view, &mut ready_reply).await?;
                        }
                        continue;
                    };
                    if hold_reply(&app, &mut brain, &mut ready_reply).await? { decision.chat = None; }
                    if !hold_comment(&app, &mut brain, &view, &mut ready_reply).await? {
                        answer(&app, &mut brain, &view, &mut ready_reply).await?;
                    }
                    if ending && director::may_finish(&app, &mut brain, &view) && decision.journey.is_none() {
                        decision.journey = Some(Journey::Nexus);
                        decision.chat = None;
                        tracing::info!(account,name=name.as_str(),"session finished; returning to Nexus before logout");
                        app.cctv.decided(&view, &decision, "session finished; returning to Nexus before logout".into(), &serde_json::json!({"goal":null,"plan":"End this session","step":"Return to Nexus before logout","mode":"necessary","reason":"session deadline reached","resume":null}), &brain, &app.content);
                    }
                    if events::shared(view.map.template.as_deref()) {
                        tracing::info!(account,character=view.session.character,world=%view.map.name,tick=view.tick,time_ms=view.time_ms,
                            hp=view.character.hp,max_hp=view.character.stats[0],mp=view.character.mp,recovery=profile.recovery,
                            held_health=view.character.items.iter().skip(4).filter(|k|**k==0xa22).count(),
                            goal=?decision.goal,journey=?decision.journey,movement=?decision.movement,
                            "autonomous event action selected");
                    }
                    #[cfg(test)]
                    let postclear_choice_sha = if selected.is_some() && brain.mind.events.postclear_observed(&view) {
                        use sha2::Digest;
                        let raw = serde_json::to_string(&*view)?;
                        let hash = format!("{:x}", sha2::Sha256::digest(raw.as_bytes()));
                        tracing::info!(account,character=view.session.character,normal_view_sha256=%hash,session=%serde_json::to_string(&view.session)?,tick=view.tick,time_ms=view.time_ms,goal=?decision.goal,journey=?decision.journey,item=?decision.item,movement=?decision.movement,"prepared postclear final selected decision");
                        Some(hash)
                    } else { None };
                    public_call(&app, &mut brain, &view, &decision).await?;
                    let answering = heard.is_some() || pending.is_some() || ready_reply.is_some();
                    let free = !answering && !brain.chatting(view.elapsed_ms) && !brain.hands_full();
                    chatter::perform(&app, &mut brain, &view, &decision, free).await?;
                    hold_still(&brain, &mut decision, answering);
                    if view.map.template.as_deref() == Some("realm") && bands::in_godlands(&view, view.position) {
                        let to = match decision.goal { Goal::Fight(t) | Goal::Hunt(t) | Goal::Loot(t) => view.objects.iter().find(|o| o.id == t).map(|o| o.position), Goal::Follow(t) => view.player_markers.iter().find(|m| m.id == t).map(|m| m.position), _ => None };
                        tracing::info!(player=id,now=view.time_ms,goal=?decision.goal,away=to.map(|p| p.distance(view.position)),step=?decision.movement.map(|p| (p.x,p.y)),activity=%brain.activity,class=view.character.class,"soak act");
                    }
                    if !brain.decision_logged || decision.goal != brain.goal {
                        tracing::info!(account,character=view.session.character,world=view.session.world,player=id,name=name.as_str(),tick=view.tick,hp=view.character.hp,
                            experience=view.character.experience,x=view.position.x,y=view.position.y,
                            aim=?decision.aim,movement=?decision.movement,
                            goal=?decision.goal,"autonomous decision");
                        brain.decision_logged = true;
                    }
                    brain.goal = decision.goal;
                    brain.destination = decision.movement;
                    let diagnostic = format!("movement={:?} cursor={:?} item={:?}", decision.movement, decision.aim, decision.item);
                    let input_session = (id, account, view.session.character);
                    let input_grid = brain.hazard_movement.take().or_else(|| brain.navigation.clone()).context("virtual input navigation missing")?;
                    let held_distance = combat::held_distance(&view, profile.reaction);
                    let movement = decision.journey.is_none().then_some(decision.movement).flatten();
                    let aim = decision.journey.is_none().then_some(decision.aim).flatten();
                    let item = decision.journey.is_none().then_some(decision.item).flatten();
                    let handout = brain.guest().is_some() && matches!(&item, Some(Action::Drop { slot }) if slot.kind == escort::HEALTH);
                    let preferred_quest = view.quest.filter(|quest| {
                        brain.unreachable.get(quest).is_none_or(|until| view.time_ms >= *until)
                            && (matches!(brain.goal, Goal::Hunt(id) | Goal::Fight(id) if id == *quest)
                                || view.inputs.as_ref().is_some_and(|inputs| inputs.preferred_quest == Some(*quest)))
                    });
                    let unreachable_targets = brain.unreachable.clone();
                    match server::inventory(&app, id, move |w| {
                        let movement = movement.and_then(|goal| held_movement(&input_grid, w.players[&id].pos, goal, held_distance));
                        let plan = execute_inputs(w, input_session, movement, aim, item, profile.reaction)?;
                        let inputs = w.players.get_mut(&id).expect("controller input owner").inputs.as_mut()
                            .expect("accepted controller inputs");
                        inputs.preferred_quest = preferred_quest;
                        inputs.unreachable_targets = unreachable_targets;
                        Ok(plan)
                    }).await? {
                        Ok(true) => {
                            let after = app.world.player_view(id).await?;
                            if handout { brain.dropped_health(&after); }
                            let prior_events = brain.mind.events.clone();
                            brain.mind.events.committed(&after)?;
                            if brain.mind.events != prior_events { brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?; }
                            tracing::info!(account, character=after.session.character, world=after.session.world,
                                before_revision=view.character.inventory_revision, revision=after.character.inventory_revision,
                                items=?after.character.items, actions=diagnostic, "autonomous inventory outcome");
                        },
                        Ok(false) => { brain.mind.events.rejected(); },
                        Err(error) => {
                            brain.mind.events.rejected();
                            stop_inputs(&app, id).await?;
                            if let Some(pos) = brain.destination { brain.blocked.insert(tile(pos), view.tick + 100); }
                            tracing::warn!(player=id,%error,actions=diagnostic,"autonomous commands rejected; route excluded and will reassess");
                            continue;
                        }
                    }
                    if let Some(journey) = decision.journey {
                        match journey {
                            Journey::Regroup(target) => {
                                let received = app.world.clock.now();
                                if let Err(error) = app.world.directory(move |d| d.teleport(id, target, received)).await {
                                    tracing::warn!(player=id,target,%error,"autonomous regroup rejected");
                                }
                            }
                            Journey::Portal(_) | Journey::Nexus => {
                                let portal = match journey { Journey::Portal(portal) => Some(portal), Journey::Nexus => None, Journey::Regroup(_) => unreachable!() };
                                let portal_kind = portal.and_then(|target| view.objects.iter().find(|o| o.id == target).map(|o| o.kind));
                                let Ok((destination, time, key,reservation)) = reserve_journey_transfer(&app, &mut brain, &view, portal).await else {
                                    continue;
                                };
                                admission = Some(key.clone());
                                leave_talks(&app, &mut brain, &mut heard, &mut pending, &mut ready_reply, "world changed").await;
                                lifecycle::finalize_transfer(&app, id,reservation)?.wait_transfer().await?;
                                let previous = view.session.character;
                                brain.stop_chatting(view.elapsed_ms);
                                let carried = brain.pack();
                                let sought = brain.mind.market.sought;
                                // A Vault errand belongs to the same Nexus market visit.
                                let visit = (matches!((view.map.template.as_deref(), portal_kind), (Some("nexus"), Some(0x720)) | (Some("vault"), None))).then(|| brain.mind.market.clone());
                                (id, output, sender, brain) = reenter(&app, profile, account, &mut owner, _entry, Reentry::Portal { destination, time, key, session: crate::world::view::Session { world: view.session.world, player: view.session.player, account: view.session.account, character: view.session.character }, selected }).await?;
                                brain.unpack(carried, portal_kind == Some(0x720), &mut app.society.lock().expect("adventure registry poisoned"));
                                brain.mind.market.sought = sought;
                                if let Some(market) = visit { brain.mind.market.continue_visit(&market); }
                                let current_character = brain.session.2;
                                let destination = if current_character != previous { -2 } else { destination };
                                if current_character != previous {
                                    tracing::info!(account,character=previous,replacement=current_character,"autonomous transfer interrupted by permanent death");
                                }
                                admission = None;
                                tracing::info!(player=id,account,character=current_character,destination,?portal,portal_kind,"autonomous durable transfer completed");
                                #[cfg(test)]
                                if let Some(hash) = postclear_choice_sha {
                                    tracing::info!(normal_view_sha256=%hash,origin_world=view.session.world,origin_player=view.session.player,account,character=current_character,destination,player=id,tick=view.tick,time_ms=view.time_ms,?portal,portal_kind,"prepared postclear durable transfer ACK");
                                }
                            }
                        }
                    }
                }
                brain.mind.revision = app.store.save_bot_mind(brain.mind.clone()).await?;
                Ok(())
            }.await;
        if let Some(key) = admission
            && let Err(error) = app
                .world
                .directory(move |d| d.cancel_admission(account, key))
                .await
        {
            let message = format!("controller admission cancellation failed: {error:#}");
            result = Err(match result {
                Ok(()) => error.context(message),
                Err(prior) => prior.context(message),
            });
        }
        if *cancel.borrow()
            && let Err(error) = &result
            && let Some(owner) = &owner
        {
            owner.failed(format!("persona name relinquishment failed: {error:#}"));
        }
        // A replacement may register as soon as finalization releases this generation.
        app.society
            .lock()
            .expect("adventure registry poisoned")
            .unregister(account);
        let closing = owner.take().map(|owner| {
            close_controller(
                &app,
                owner,
                result.as_ref().err(),
                if *shutdown.borrow() {
                    CloseReason::Shutdown
                } else {
                    CloseReason::Controller
                },
            )
        });
        let mut finalized = true;
        if let Some(closing) = closing {
            let saved = match closing {
                Ok(Some(completion)) => completion.wait().await,
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = saved {
                finalized = false;
                tracing::error!(player=id,account,%error,"autonomous finalization failed");
                result = Err(error);
            }
        }
        #[cfg(test)]
        if finalized
            && let Err(error) =
                crate::server::name_claims_tests::departure_gate(&app, account).await
        {
            finalized = false;
            result = Err(error);
        }
        if finalized {
            app.cctv.departed(name.as_str(), id, account);
        }
        dialogue::cancel(&mut pending);
        dialogue::end_agreement(&app, &mut brain, "controller stopped").await;
        let retire =
            retired && profile.is_guest() && finalized && result.is_ok() && !*shutdown.borrow();
        if let Err(error) = &result {
            tracing::error!(player=id,name=name.as_str(),error=%format_args!("{error:#}"),"autonomous controller stopped");
        }
        if let Some(done) = done
            && !*shutdown.borrow()
            && done
                .send(director::Departure {
                    profile,
                    account,
                    retire,
                })
                .await
                .is_err()
        {
            tracing::error!(account, "population director stopped receiving departures");
        }
        completion.complete(result);
    });
    Ok(())
}

async fn remember_clear_peer(app: &App, id: i32, account: i32, peer: i32) -> Result<()> {
    lifecycle::account(
        app,
        vec![account],
        "autonomous_remembrance",
        move |app| async move {
            lifecycle::stage(lifecycle::Stage::Store);
            let lists = app.store.edit_account_list(account, 0, true, peer).await?;
            lifecycle::stage(lifecycle::Stage::Publication);
            app.world
                .for_player(id)
                .call(move |w| w.sync_account_lists(id, Some(lists)))
                .await
        },
    )
    .await
}

fn close_controller(
    app: &App,
    owner: Owner,
    error: Option<&anyhow::Error>,
    reason: CloseReason,
) -> Result<Option<lifecycle::Finalized>> {
    let reason = match error {
        None => reason,
        Some(error) if lifecycle::rule_rejection(error) => CloseReason::Controller,
        Some(error) => error
            .downcast_ref::<CloseReason>()
            .copied()
            .unwrap_or(CloseReason::Internal),
    };
    if reason == CloseReason::Internal
        && let Some(error) = error
    {
        owner.failed(format!(
            "unclassified autonomous controller failure: {error:#}"
        ));
    }
    owner.close(app, reason)
}

#[cfg(test)]
mod composer_tests;
#[cfg(target_os = "linux")]
#[test]
fn bot_thinking_runs_below_world_priority() {
    let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t) };
    let world = nice();
    let thinking = thinking_runtime().unwrap();
    let (bot, name) = thinking
        .block_on(
            thinking
                .spawn(async move { (nice(), std::thread::current().name().map(str::to_owned)) }),
        )
        .unwrap();
    assert_eq!(
        (bot, name.as_deref()),
        ((world + 10).min(19), Some("bot-ai"))
    );
}
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod guest_tests;
