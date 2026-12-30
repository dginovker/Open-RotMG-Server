use super::*;
use crate::server::{App, lifecycle};
use crate::store::Character;
use rand::seq::SliceRandom;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

// Dec 7 2026: 22 humans + 50 bots filled max_players=72 and humans were refused "development world full".
// Dec 18 2026: yielding bots took 4.5 min median (9.5 min p90) to leave via Nexus; 4 slots let 32 logins in 4 h hit "world full".
pub(crate) const HUMAN_HEADROOM: usize = 8;

/// Owner, Dec 2026: the Godlands train always has an 8/8 and a 6/8 in it; every online level 20 was 0/8.
const CHAMPIONS: [usize; 2] = [8, 6];

struct Veteran {
    account: i32,
    character: i32,
    maxed: usize,
}
type Veterans = BTreeMap<&'static str, Veteran>;

/// The strength the train still lacks, strongest first.
fn vacancy(veterans: &Veterans) -> Option<usize> {
    CHAMPIONS
        .into_iter()
        .enumerate()
        .find(|(rank, maxed)| veterans.values().filter(|v| v.maxed >= *maxed).count() <= *rank)
        .map(|(_, maxed)| maxed)
}

/// An offline persona living as a character this strong, else one given such a character.
async fn champion(
    app: &App,
    wanted: usize,
    candidates: &[(Profile, usize)],
) -> Result<Option<(Profile, Character)>> {
    let mut able = Vec::new();
    for &(profile, _) in candidates.iter().filter(|(p, _)| {
        persona::maxed(p.stars) >= wanted
            && p.role != persona::Role::Trader
            && persona::rides_train(p)
    }) {
        let Some(character) = known_character(app, profile).await? else {
            continue;
        };
        if maxed(app, &character) >= wanted {
            return Ok(Some((profile, character)));
        }
        able.push((profile, character.account));
    }
    // The weakest who qualify, so that a 6/8 seat does not use up the 8/8 personas.
    able.sort_by_key(|(p, _)| persona::maxed(p.stars));
    for (profile, account) in able {
        let strong = persona::champion(&profile, &app.content, &mut rand::thread_rng())?;
        if let Some(id) = app.store.persona_alt(account, strong, true).await? {
            return Ok(Some((profile, app.store.load(account, id).await?)));
        }
    }
    Ok(None)
}

fn maxed(app: &App, character: &Character) -> usize {
    if character.level == 20 {
        app.content.classes[&character.class].maxed_stats(&character.base)
    } else {
        0
    }
}

/// The persona's character, or nothing if a human now owns its name.
async fn known_character(app: &App, profile: Profile) -> Result<Option<Character>> {
    match runtime::persona_character(app, profile).await {
        Ok(character) => Ok(Some(character)),
        Err(error)
            if error
                .downcast_ref::<crate::store::Rejected>()
                .is_some_and(|r| r.0 == "persona name is already in use") =>
        {
            tracing::info!(
                name = profile.name,
                "persona name belongs to another account; not impersonating it"
            );
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("provision persona {}", profile.name)),
    }
}

#[derive(Default)]
struct Traders {
    /// By identity: the account and the kinds it could offer when it logged in.
    seated: BTreeMap<&'static str, (i32, BTreeSet<i32>)>,
    /// When a full scan last found nobody for the remaining seats.
    exhausted: Option<Instant>,
}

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
    veterans: &mut Veterans,
    traders: &Traders,
    resting: &BTreeMap<&'static str, Instant>,
) -> Result<()> {
    if online.len() >= app.bot_population {
        return Ok(());
    }
    // Permadeath restarts a veteran at level 1; its seat goes to another level 20.
    let mut fallen = Vec::new();
    for (&identity, v) in veterans.iter() {
        if !app
            .store
            .source_character_alive(v.account, v.character)
            .await?
        {
            fallen.push(identity);
        }
    }
    veterans.retain(|identity, _| !fallen.contains(identity));
    let targets = targets(app.bot_population - app.bot_veterans);
    let classes = app.content.classes.len();
    let mut counts = [0usize; 4];
    for (&identity, &account) in online.iter().filter(|(i, _)| !veterans.contains_key(*i)) {
        counts[rank_band(identity, app.store.account_stars(account).await?, classes)] += 1;
    }
    let mut profiles: Vec<_> = persona::PERSONAS
        .iter()
        .chain(persona::GUESTS.iter())
        .copied()
        .filter(|p| p.role != persona::Role::Merchant)
        .collect();
    profiles.shuffle(&mut rand::thread_rng());
    let mut candidates = Vec::new();
    for profile in profiles {
        if online.contains_key(profile.identity)
            || traders.seated.contains_key(profile.identity)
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
    let mut champions_exhausted = false;
    while online.len() < app.bot_population {
        // Owner, Nov 2026: extra slots beyond the rank mix go to level 20s, so the Realm has enough of them.
        let veteran = !veterans_exhausted && veterans.len() < app.bot_veterans;
        let mut strong = None;
        if veteran
            && !champions_exhausted
            && let Some(wanted) = vacancy(veterans)
        {
            strong = champion(app, wanted, &candidates).await?;
            if strong.is_none() {
                champions_exhausted = true;
                tracing::warn!(
                    wanted,
                    "no free persona for a champion seat; filling with any level 20"
                );
            }
        }
        let Some(index) = candidates
            .iter()
            .enumerate()
            .filter(|(_, (p, band))| {
                if let Some((champion, _)) = &strong {
                    p.identity == champion.identity
                } else if veteran {
                    !p.is_guest() && !below_twenty.contains(p.identity) && persona::rides_train(p)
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
        let character = match strong {
            Some((_, character)) => character,
            None => match known_character(app, profile).await? {
                Some(character) => character,
                None => continue,
            },
        };
        let account = character.account;
        let name = character.name.clone();
        let seat = Veteran {
            account,
            character: character.id,
            maxed: maxed(app, &character),
        };
        let maxed = seat.maxed;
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
        match login(app, done, profile, character, 0).await? {
            Login::Entered => {}
            Login::NameTaken => continue,
            Login::Full => break,
        }
        online.insert(profile.identity, account);
        if veteran {
            veterans.insert(profile.identity, seat);
        } else {
            counts[band] += 1;
        }
        tracing::info!(
            account,
            name,
            profile = profile.identity,
            band,
            veteran,
            maxed,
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

enum Login {
    Entered,
    NameTaken,
    Full,
}

async fn login(
    app: &App,
    done: &mpsc::Sender<Departure>,
    profile: Profile,
    character: Character,
    reserved: usize,
) -> Result<Login> {
    // Bots only use admission capacity beyond a few slots kept free for human logins.
    let claimed = app
        .owners
        .lock()
        .expect("ownership registry poisoned")
        .len();
    if claimed + HUMAN_HEADROOM + reserved >= app.max_players {
        tracing::warn!(
            claimed,
            capacity = app.max_players,
            headroom = HUMAN_HEADROOM,
            reserved,
            trader = profile.seated,
            "population below target: keeping slots free for human logins"
        );
        return Ok(Login::Full);
    }
    let Some(owner) = app.try_claim(character.account)? else {
        tracing::warn!(
            claimed,
            trader = profile.seated,
            "population below target: player admission capacity occupied"
        );
        return Ok(Login::Full);
    };
    // Logins begin in Nexus; the bot must choose and enter a published Realm portal.
    let entered = runtime::launch(
        app,
        profile,
        character,
        (-2, None),
        None,
        owner,
        Some(done.clone()),
    )
    .await;
    match entered {
        Ok(()) => Ok(Login::Entered),
        Err(error)
            if error
                .downcast_ref::<crate::store::Rejected>()
                .is_some_and(|r| r.0 == "persona name is already in use") =>
        {
            tracing::info!(
                name = profile.name,
                "persona name claimed during admission; remaining offline"
            );
            Ok(Login::NameTaken)
        }
        Err(error) if error.is::<lifecycle::CloseReason>() => Err(error),
        // One refused login stopped the whole server on Dec 25 2026; this round ends and the next one retries.
        Err(error) => {
            tracing::error!(name = profile.name, error = %format_args!("{error:#}"), "inhabitant login failed");
            Ok(Login::Full)
        }
    }
}

/// An offline merchant's character, provisioned on first use, and the units of each kind it could offer.
async fn tradeable(app: &App, profile: Profile) -> Result<Option<(Character, BTreeMap<i32, u8>)>> {
    if let Some(account) = app.store.shore_account(profile.identity.into()).await?
        && app
            .owners
            .lock()
            .expect("ownership registry poisoned")
            .contains_key(&account)
    {
        return Ok(None);
    }
    let Some(character) = known_character(app, profile).await? else {
        return Ok(None);
    };
    let vaults = app.store.vaults(character.account).await?;
    let stock = vaults.into_iter().flat_map(|chest| chest.items).collect();
    let view = PlayerView::offline(&character, &app.content, app.world.clock.now())?;
    let offers = pursuits::market::Market::offers(&view, &app.content, stock)?;
    Ok((!offers.is_empty()).then_some((character, offers)))
}

/// Traders sit on top of the adventuring population and come from personas that never adventure.
async fn seat_traders(
    app: &App,
    done: &mpsc::Sender<Departure>,
    online: &BTreeMap<&'static str, i32>,
    traders: &mut Traders,
    resting: &BTreeMap<&'static str, Instant>,
) -> Result<()> {
    let now = app.world.clock.now();
    // Slots still owed to adventurers stay free.
    let missing = app.bot_population.saturating_sub(online.len());
    let claimed = app
        .owners
        .lock()
        .expect("ownership registry poisoned")
        .len();
    if traders.seated.len() >= app.bot_traders
        || claimed + HUMAN_HEADROOM + missing >= app.max_players
        || traders.exhausted.is_some_and(|at| {
            now < at + Duration::from_secs(5 * 60)
                && !resting.values().any(|until| (at..=now).contains(until))
        })
    {
        return Ok(());
    }
    let started = Instant::now();
    let mut profiles = persona::PERSONAS.clone();
    profiles.retain(|p| {
        p.role == persona::Role::Merchant
            && !traders.seated.contains_key(p.identity)
            && resting.get(p.identity).is_none_or(|until| *until <= now)
    });
    profiles.shuffle(&mut rand::thread_rng());
    let mut stocked = Vec::new();
    for &profile in &profiles {
        if let Some((character, offers)) = tradeable(app, profile).await? {
            stocked.push((profile, character, offers));
        }
    }
    tracing::info!(
        open = app.bot_traders - traders.seated.len(),
        offline = profiles.len(),
        stocked = stocked.len(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "trader candidates checked"
    );
    traders.exhausted = None;
    while traders.seated.len() < app.bot_traders {
        let seated: BTreeSet<i32> = traders
            .seated
            .values()
            .flat_map(|(_, kinds)| kinds)
            .copied()
            .collect();
        // Kinds nobody seated has count double, so the stands differ; one lone item only fills an empty seat.
        let Some(index) = (0..stocked.len()).max_by_key(|index| {
            let offers = &stocked[*index].2;
            let units: usize = offers.values().map(|units| usize::from(*units)).sum();
            let fresh = offers.keys().filter(|kind| !seated.contains(kind)).count();
            (units >= 2, 2 * fresh + units.min(8))
        }) else {
            tracing::warn!(
                traders = traders.seated.len(),
                target = app.bot_traders,
                "trader seats unfilled: no other offline merchant owns goods it can trade"
            );
            traders.exhausted = Some(now);
            break;
        };
        let (profile, character, offers) = stocked.swap_remove(index);
        let (account, name, level) = (character.account, character.name.clone(), character.level);
        let seat = Profile {
            seated: true,
            ..profile
        };
        match login(app, done, seat, character, missing).await? {
            Login::Entered => {}
            Login::NameTaken => continue,
            Login::Full => break,
        }
        let sells = offers
            .iter()
            .map(|(kind, units)| {
                let name = &app.content.get(u16::try_from(*kind)?)?.name;
                Ok(format!("{units} {name}"))
            })
            .collect::<Result<Vec<_>>>()?;
        tracing::info!(
            account,
            name,
            level,
            profile = profile.identity,
            ?sells,
            traders = traders.seated.len() + 1,
            target = app.bot_traders,
            "trader took a Nexus seat"
        );
        let kinds = offers.into_keys().collect();
        traders.seated.insert(profile.identity, (account, kinds));
    }
    Ok(())
}

async fn maintain(
    app: &App,
    done: &mpsc::Sender<Departure>,
    departed: &mut mpsc::Receiver<Departure>,
    online: &mut BTreeMap<&'static str, i32>,
    veterans: &mut Veterans,
    traders: &mut Traders,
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
                    if traders.seated.remove(exit.profile.identity).is_some() {
                        traders.exhausted = None;
                    }
                    resting.insert(
                        exit.profile.identity,
                        app.world.clock.now() + Duration::from_secs(20 * 60),
                    );
                    tracing::info!(
                        profile = exit.profile.identity,
                        account = exit.account,
                        retired = exit.retire,
                        online = online.len(),
                        traders = traders.seated.len(),
                        "inhabitant session ended"
                    );
                }
                yield_capacity(app, online, traders);
                fill(app, done, online, veterans, traders, resting).await?;
                seat_traders(app, done, online, traders, resting).await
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
    missing: usize,
    online: &BTreeMap<&'static str, i32>,
    traders: &Traders,
    seats: usize,
    yielding: &BTreeSet<i32>,
) -> Vec<i32> {
    // Yielding bots still hold their claim until they leave from Nexus; ask only for the remainder.
    let deficit = |wanted: usize| {
        (claimed + HUMAN_HEADROOM + wanted)
            .saturating_sub(capacity)
            .saturating_sub(yielding.len())
    };
    let staying = |account: &i32| !yielding.contains(account);
    // Traders leave before any adventurer, and also for adventurers who found no slot to log back in.
    let mut asked: Vec<i32> = traders
        .seated
        .values()
        .map(|(account, _)| *account)
        .filter(staying)
        .collect();
    // Seats cut in the config file empty here too, also when no slot is short.
    let surplus = asked.len().saturating_sub(seats);
    asked.truncate(deficit(missing).max(surplus));
    let rest = deficit(0).saturating_sub(asked.len());
    asked.extend(online.values().copied().filter(staying).take(rest));
    asked
}

// Dec 17 2026: bots refilled after a restart before humans returned; 78 human logins were refused "world full".
fn yield_capacity(app: &App, online: &BTreeMap<&'static str, i32>, traders: &Traders) {
    let claimed = app
        .owners
        .lock()
        .expect("ownership registry poisoned")
        .len();
    let mut society = app.society.lock().expect("adventure registry poisoned");
    let missing = app.bot_population.saturating_sub(online.len());
    let accounts = yielders(
        claimed,
        app.max_players,
        missing,
        online,
        traders,
        app.bot_traders,
        &society.yielding,
    );
    if accounts.is_empty() {
        return;
    }
    tracing::info!(
        claimed,
        capacity = app.max_players,
        headroom = HUMAN_HEADROOM,
        missing,
        traders = traders.seated.len(),
        seats = app.bot_traders,
        yielding = accounts.len(),
        "bots yielding capacity to human logins or cut trader seats"
    );
    for account in accounts {
        tracing::info!(account, "inhabitant session ending early to free a slot");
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

fn reread_trader_seats(app: &mut App) {
    let Some(file) = &app.config_file else {
        return;
    };
    let old = app.bot_traders;
    match crate::config::Config::reread_trader_seats(file, app.max_players, app.bot_population) {
        Ok(new) if new == old => {}
        Ok(new) => {
            tracing::info!(old, new, file = %file.display(), "trader seats changed");
            app.bot_traders = new;
        }
        Err(error) => {
            tracing::error!(kept = old, file = %file.display(), error = %format_args!("{error:#}"), "trader seats not reread: invalid config file");
        }
    }
}

pub(super) async fn start(app: &App) -> Result<()> {
    tracing::info!(
        population = app.bot_population,
        veterans = app.bot_veterans,
        traders = app.bot_traders,
        capacity = app.max_players,
        "bot population configured"
    );
    // Trader seats can grow while running, so there is room for every inhabitant to depart at once.
    let (done, mut departed) = mpsc::channel(persona::PERSONAS.len() + persona::GUESTS.len());
    let mut online = BTreeMap::new();
    let mut veterans = Veterans::new();
    let mut traders = Traders::default();
    let mut resting = BTreeMap::new();
    maintain(
        app,
        &done,
        &mut departed,
        &mut online,
        &mut veterans,
        &mut traders,
        &mut resting,
    )
    .await?;
    let mut app = app.clone();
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
                reread_trader_seats(&mut app);
                maintain(
                    &app,
                    &done,
                    &mut departed,
                    &mut online,
                    &mut veterans,
                    &mut traders,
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
        && !brain.mind.market.engaged()
        && !brain.awaits_answer(v)
        && brain.agreement.is_none()
        && (brain.companion.is_none() || brain.invitation_until <= v.time_ms)
        && brain
            .offered
            .as_ref()
            .is_none_or(|offer| offer.until <= v.elapsed_ms)
        && (brain.group.as_ref().is_none_or(|g| g.finished) || brain.farming_together())
}
