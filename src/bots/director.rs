use super::*;
use crate::server::{App, lifecycle};
use rand::seq::SliceRandom;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

// Dec 7 2026: 22 humans + 50 bots filled max_players=72 and humans were refused "development world full".
// Dec 18 2026: yielding bots took 4.5 min median (9.5 min p90) to leave via Nexus; 4 slots let 32 logins in 4 h hit "world full".
const HUMAN_HEADROOM: usize = 8;

pub(super) struct Departure {
    pub profile: Profile,
    pub account: i32,
    pub retire: bool,
}

fn targets(population: usize) -> [usize; 4] {
    // Attendance is tuned, not a census; period views are predominantly blue stars:
    // https://www.youtube.com/watch?v=G08RmJiBdl8&t=30s
    let weights = [1, 4, 4, 1];
    let mut targets = weights.map(|weight| population * weight / 10);
    for _ in targets.iter().sum::<usize>()..population {
        let group = [3, 0, 2, 1]
            .into_iter()
            .max_by_key(|&i| population as i64 * weights[i] as i64 - targets[i] as i64 * 10)
            .expect("population bands exist");
        targets[group] += 1;
    }
    targets
}

fn rank_band(identity: &str, stars: i32, classes: usize) -> usize {
    if identity.starts_with("guest:v1:") {
        0
    } else if stars < classes as i32 {
        1
    } else if stars < 2 * classes as i32 {
        2
    } else {
        3
    }
}

async fn fill(
    app: &App,
    done: &mpsc::Sender<Departure>,
    online: &mut BTreeMap<&'static str, i32>,
    veterans: &mut BTreeSet<&'static str>,
    resting: &BTreeMap<&'static str, Instant>,
) -> Result<()> {
    if online.len() >= app.bot_population {
        return Ok(());
    }
    let targets = targets(app.bot_population - app.bot_veterans);
    let classes = app.content.classes.len();
    let mut counts = [0usize; 4];
    for (&identity, &account) in online.iter().filter(|(i, _)| !veterans.contains(*i)) {
        counts[rank_band(identity, app.store.account_stars(account).await?, classes)] += 1;
    }
    let mut profiles: Vec<_> = persona::PERSONAS
        .iter()
        .chain(persona::GUESTS.iter())
        .copied()
        .collect();
    profiles.shuffle(&mut rand::thread_rng());
    let mut candidates = Vec::new();
    for profile in profiles {
        if online.contains_key(profile.identity)
            || resting
                .get(profile.identity)
                .is_some_and(|until| *until > app.world.clock.now())
        {
            continue;
        }
        let stars = if let Some(account) = app.store.shore_account(profile.identity.into()).await? {
            // Live: an earlier session can still hold the account while it closes; admitting it again crashed the worker.
            if app
                .owners
                .lock()
                .expect("ownership registry poisoned")
                .contains_key(&account)
            {
                tracing::warn!(
                    account,
                    name = profile.name,
                    "persona account still held by an earlier session; remaining offline"
                );
                continue;
            }
            app.store.account_stars(account).await?
        } else {
            profile.stars
        };
        candidates.push((profile, rank_band(profile.identity, stars, classes)));
    }
    let mut below_twenty = BTreeSet::new();
    let mut veterans_exhausted = false;
    while online.len() < app.bot_population {
        // Owner, Nov 2026: extra slots beyond the rank mix go to level 20s, so the Realm has enough of them.
        let veteran = !veterans_exhausted && veterans.len() < app.bot_veterans;
        let Some(index) = candidates
            .iter()
            .enumerate()
            .filter(|(_, (p, band))| {
                if veteran {
                    !p.is_guest() && !below_twenty.contains(p.identity)
                } else {
                    counts[*band] < targets[*band]
                }
            })
            .max_by_key(|(_, (_, band))| {
                if veteran {
                    0
                } else {
                    targets[*band] - counts[*band]
                }
            })
            .map(|(index, _)| index)
        else {
            if veteran {
                // Too few free level 20s must not starve the rank bands (Dec 5 2026: 8/50 online).
                tracing::warn!(
                    veterans = veterans.len(),
                    target = app.bot_veterans,
                    "no free level 20 persona for a veteran slot; filling rank bands"
                );
                veterans_exhausted = true;
                continue;
            }
            break;
        };
        let (profile, candidate_band) = candidates.swap_remove(index);
        let character = match runtime::persona_character(app, profile).await {
            Ok(character) => character,
            Err(error)
                if error
                    .downcast_ref::<crate::store::Rejected>()
                    .is_some_and(|r| r.0 == "persona name is already in use") =>
            {
                tracing::info!(
                    name = profile.name,
                    "persona name belongs to another account; not impersonating it"
                );
                continue;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("provision persona {}", profile.name));
            }
        };
        let account = character.account;
        let name = character.name.clone();
        let band = rank_band(
            profile.identity,
            app.store.account_stars(account).await?,
            classes,
        );
        if veteran && character.level != 20 {
            tracing::info!(
                account,
                name = character.name,
                level = character.level,
                "persona is not level 20; remaining offline from a veteran slot"
            );
            below_twenty.insert(profile.identity);
            candidates.push((profile, candidate_band));
            continue;
        }
        if !veteran && counts[band] >= targets[band] {
            tracing::info!(
                account,
                name = character.name,
                band,
                ?counts,
                ?targets,
                "persona rank changed before admission; remaining offline"
            );
            continue;
        }
        // Bots only use admission capacity beyond a few slots kept free for human logins.
        let claimed = app
            .owners
            .lock()
            .expect("ownership registry poisoned")
            .len();
        if claimed + HUMAN_HEADROOM >= app.max_players {
            tracing::warn!(
                online = online.len(),
                target = app.bot_population,
                claimed,
                capacity = app.max_players,
                headroom = HUMAN_HEADROOM,
                "population below target: keeping slots free for human logins"
            );
            break;
        }
        let Some(owner) = app.try_claim(account)? else {
            tracing::warn!(
                online = online.len(),
                target = app.bot_population,
                "population below target: player admission capacity occupied"
            );
            break;
        };
        // Logins begin in Nexus; the bot must choose and enter a published Realm portal.
        if let Err(error) = runtime::launch(
            app,
            profile,
            character,
            (-2, None),
            None,
            owner,
            Some(done.clone()),
        )
        .await
        {
            if error
                .downcast_ref::<crate::store::Rejected>()
                .is_some_and(|r| r.0 == "persona name is already in use")
            {
                tracing::info!(
                    name = profile.name,
                    "persona name claimed during admission; remaining offline"
                );
                continue;
            }
            return Err(error);
        }
        online.insert(profile.identity, account);
        if veteran {
            veterans.insert(profile.identity);
        } else {
            counts[band] += 1;
        }
        tracing::info!(
            account,
            name,
            profile = profile.identity,
            band,
            veteran,
            ?counts,
            ?targets,
            online = online.len(),
            target = app.bot_population,
            "inhabitant logged in"
        );
    }
    if counts != targets {
        tracing::warn!(
            ?counts,
            ?targets,
            "population rank targets unfilled; no substitution across bands"
        );
    }
    Ok(())
}

async fn maintain(
    app: &App,
    done: &mpsc::Sender<Departure>,
    departed: &mut mpsc::Receiver<Departure>,
    online: &mut BTreeMap<&'static str, i32>,
    veterans: &mut BTreeSet<&'static str>,
    resting: &mut BTreeMap<&'static str, Instant>,
) -> Result<()> {
    let stopping = lifecycle::drain::stopping(app);
    if !lifecycle::drain::open(app) || app.world.clock.paused() {
        return Ok(());
    }
    // Provisioning and retirement write durable state; preparation must wait for this turn too.
    let result = async {
        lifecycle::drain::entry(app)?
            .scope(async {
                loop {
                    let exit = match departed.try_recv() {
                        Ok(exit) => exit,
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            anyhow::bail!("population departure channel closed")
                        }
                    };
                    if exit.retire {
                        app.store
                            .retire_persona(exit.profile.identity.into(), exit.account)
                            .await?;
                    }
                    online.remove(exit.profile.identity);
                    veterans.remove(exit.profile.identity);
                    resting.insert(
                        exit.profile.identity,
                        app.world.clock.now() + Duration::from_secs(20 * 60),
                    );
                    tracing::info!(
                        profile = exit.profile.identity,
                        account = exit.account,
                        retired = exit.retire,
                        online = online.len(),
                        "inhabitant session ended"
                    );
                }
                yield_capacity(app, online);
                fill(app, done, online, veterans, resting).await
            })
            .await
    }
    .await;
    if let Err(error) = result {
        if error.downcast_ref::<lifecycle::CloseReason>()
            == Some(&lifecycle::CloseReason::Controller)
            && stopping.has_changed()?
        {
            tracing::info!("population work interrupted by lifecycle preparation");
            return Ok(());
        }
        return Err(error);
    }
    if online.len() < app.bot_population {
        tracing::warn!(
            online = online.len(),
            target = app.bot_population,
            "population below target; admission or eligible personas unavailable"
        );
    }
    Ok(())
}

fn yielders(
    claimed: usize,
    capacity: usize,
    online: &BTreeMap<&'static str, i32>,
    yielding: &BTreeSet<i32>,
) -> Vec<i32> {
    // Yielding bots still hold their claim until they leave from Nexus; ask only for the remainder.
    let deficit = (claimed + HUMAN_HEADROOM)
        .saturating_sub(capacity)
        .saturating_sub(yielding.len());
    online
        .values()
        .copied()
        .filter(|account| !yielding.contains(account))
        .take(deficit)
        .collect()
}

// Dec 17 2026: bots refilled after a restart before humans returned; 78 human logins were refused "world full".
fn yield_capacity(app: &App, online: &BTreeMap<&'static str, i32>) {
    let claimed = app
        .owners
        .lock()
        .expect("ownership registry poisoned")
        .len();
    let mut society = app.society.lock().expect("adventure registry poisoned");
    let accounts = yielders(claimed, app.max_players, online, &society.yielding);
    if accounts.is_empty() {
        return;
    }
    tracing::info!(
        claimed,
        capacity = app.max_players,
        headroom = HUMAN_HEADROOM,
        yielding = accounts.len(),
        "bots yielding capacity to human logins"
    );
    for account in accounts {
        tracing::info!(
            account,
            "inhabitant session ending early to free a human login slot"
        );
        society.yielding.insert(account);
    }
}

pub(super) fn session_due(app: &App, until: Option<Instant>, account: i32) -> bool {
    until.is_some_and(|deadline| {
        app.world.clock.now() >= deadline
            || app
                .society
                .lock()
                .expect("adventure registry poisoned")
                .yielding
                .contains(&account)
    })
}

pub(super) async fn start(app: &App) -> Result<()> {
    let (done, mut departed) = mpsc::channel(app.bot_population.max(1));
    let mut online = BTreeMap::new();
    let mut veterans = BTreeSet::new();
    let mut resting = BTreeMap::new();
    maintain(
        app,
        &done,
        &mut departed,
        &mut online,
        &mut veterans,
        &mut resting,
    )
    .await?;
    let app = app.clone();
    let mut shutdown = app.shutdown.subscribe();
    let supervisor = app.world.supervisor.clone();
    supervisor.spawn_finite_on(
        &tokio::runtime::Handle::current(),
        "bot-population",
        async move {
            let mut poll = tokio::time::interval(Duration::from_secs(30));
            loop {
                tokio::select! {
                    _ = shutdown.changed() => return Ok(()),
                    _ = poll.tick() => {},
                }
                if *shutdown.borrow() {
                    return Ok(());
                }
                maintain(
                    &app,
                    &done,
                    &mut departed,
                    &mut online,
                    &mut veterans,
                    &mut resting,
                )
                .await?;
            }
        },
    );
    Ok(())
}

pub(super) fn may_finish(app: &App, brain: &mut Brain, v: &PlayerView) -> bool {
    let mut society = app.society.lock().expect("adventure registry poisoned");
    brain.group = society.group(v.session.account, v.elapsed_ms);
    brain.offered = society.outgoing(v.session.account, v.elapsed_ms);
    // Live: a train fell apart when a member logged off mid-fight; finish the fight first, though not forever.
    let since = *brain.finishing_since.get_or_insert(v.time_ms);
    let fighting =
        matches!(brain.goal, Goal::Fight(_) | Goal::Hunt(_)) && brain.crowd.near(v, v.position) > 0;
    can_finish(brain, v) && (!fighting || v.time_ms.saturating_sub(since) >= 180_000)
}

fn can_finish(brain: &Brain, v: &PlayerView) -> bool {
    !v.lifecycle.busy
        && !brain.mind.social.gift_active()
        && brain.mind.market.incoming.is_none()
        && brain.mind.market.trade.is_none()
        && brain
            .mind
            .market
            .bargain
            .as_ref()
            .is_none_or(|b| b.resolution.is_some())
        && brain.agreement.is_none()
        && (brain.companion.is_none() || brain.invitation_until <= v.time_ms)
        && brain
            .offered
            .as_ref()
            .is_none_or(|offer| offer.until <= v.elapsed_ms)
        && brain.group.as_ref().is_none_or(|g| g.finished)
}
