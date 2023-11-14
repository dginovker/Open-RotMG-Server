pub(crate) mod bot_view;
mod input;
mod name_claims;

#[cfg(test)]
mod deletion_tests;
#[cfg(test)]
pub(crate) mod name_claims_tests;
#[cfg(test)]
mod password_tests;
mod pictures;
#[cfg(test)]
mod realmdex_tests;
use crate::{
    content::{Content, WIZARD},
    crypto::Keys,
    store::{InventoryWrite, Store, xml_escape},
    wire::{self, Codec, Packet, Reader, Writer},
    world::{
        Action, DepartureOutcome, Handle, InventoryCommand, InventoryPlan, PendingDeath, Pos, Slot,
        TradeAction, TradePlan, World,
    },
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{
        ConnectInfo, DefaultBodyLimit, Form, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{FutureExt, SinkExt, StreamExt};
use input::Incoming;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tracing::instrument::WithSubscriber;
pub(crate) mod lifecycle;
pub use lifecycle::Owner;
use lifecycle::{CloseReason, Stage};
impl App {
    fn server_usage(&self) -> Result<f64> {
        // Admission includes claims before avatars exist and retains them through failed saves.
        let occupied = self
            .owners
            .lock()
            .map_err(|_| anyhow::anyhow!("ownership registry poisoned"))?
            .len();
        ensure!(
            occupied <= self.max_players,
            "ownership exceeds capacity: {occupied}/{}",
            self.max_players
        );
        let usage = occupied as f64 / self.max_players as f64;
        tracing::debug!(
            occupied,
            capacity = self.max_players,
            usage,
            "advertised admission usage"
        );
        Ok(usage)
    }
    pub(crate) fn begin_admission(&self) {
        // The owners lock orders this irreversible latch against capacity preparation.
        let _owners = self.owners.lock().expect("ownership registry poisoned");
        self.admission_started.store(true, Ordering::Relaxed);
    }
}
use tokio::sync::mpsc;
mod account_actions;
mod account_export;
pub(crate) mod email;
#[cfg(test)]
pub(crate) use account_actions::tests::fixture as test_app;

pub(crate) mod browser_link;
pub(crate) mod diagnostics;
mod gold;
mod guilds;
mod hiscores;
pub mod moderation;
mod native;
pub(crate) mod testing;
mod updates;
use account_actions::{
    discord_announce, discord_close_realm, discord_give_realm_close, discord_gold, discord_kick,
    discord_recover, reset_password,
};
use hiscores::{collection, discord_link, graveyard, hiscores};
#[cfg(test)]
pub(crate) type PersonaDepartureGate = (
    i32,
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[derive(Clone)]
pub struct App {
    pub started: std::time::Instant,
    pub thinking: tokio::runtime::Handle,
    pub testing: Option<testing::Testing>,
    pub diagnostics: Arc<diagnostics::Diagnostics>,
    pub store: Store,
    pub world: Handle,
    pub keys: Arc<Keys>,
    pub content: Arc<Content>,
    pub swf: Arc<Vec<u8>>,
    pub origin: String,
    pub native: Option<crate::config::Native>,
    pub bot_view_origin: Option<String>,
    pub sfx: PathBuf,
    pub max_players: usize,
    pub behind_proxy: bool,
    pub shore_bots: bool,
    pub bot_population: usize,
    pub bot_veterans: usize,
    pub bot_traders: usize,
    /// Read again while running, for the number of trader seats only.
    pub config_file: Option<PathBuf>,
    pub bot_session_seconds: [u64; 2],
    pub dialogue: Option<Arc<crate::bots::dialogue::Service>>,
    pub society: Arc<Mutex<crate::bots::adventures::Society>>,
    pub cctv: Arc<crate::bots::cctv::Cctv>,
    pub requests: Arc<Mutex<HashMap<IpAddr, (std::time::Instant, u32)>>>,
    pub picture_reads: Arc<Mutex<HashMap<IpAddr, (std::time::Instant, u32)>>>,
    pub connections: Arc<tokio::sync::Semaphore>,
    pub control: Option<String>,
    pub discord_link_token: Option<String>,
    pub moderation: Option<Arc<moderation::Moderation>>,
    pub email: Option<Arc<email::Service>>,
    pub(crate) browser_links: Arc<browser_link::Service>,
    pub owners: Arc<Mutex<BTreeMap<i32, lifecycle::Claim>>>,
    pub(crate) admission_started: Arc<AtomicBool>,
    pub authentication: Arc<tokio::sync::RwLock<()>>,
    pub guild_actions: Arc<tokio::sync::Mutex<()>>,
    pub gold_updates: Arc<tokio::sync::Mutex<()>>,
    pub(crate) name_claims: Arc<tokio::sync::Mutex<()>>,
    pub bots: Arc<Mutex<BTreeMap<i32, Owner>>>,
    #[cfg(test)]
    pub(crate) persona_departure_gate: Arc<Mutex<Option<PersonaDepartureGate>>>,
    pub shutdown: tokio::sync::watch::Sender<bool>,
    pub(crate) admission: Arc<lifecycle::drain::Admission>,
}
fn error(e: anyhow::Error) -> Response {
    tracing::error!(error=%format_args!("{e:#}"),"request failed");
    (
        StatusCode::BAD_REQUEST,
        [("content-type", "application/xml")],
        format!("<Error>{}</Error>", xml_escape(&e.to_string())),
    )
        .into_response()
}
pub(crate) fn request_ip(a: &App, headers: &HeaderMap, peer: SocketAddr) -> Result<IpAddr> {
    if let Some(origin) = headers.get("origin") {
        ensure!(
            origin.to_str()? == a.origin,
            "unapproved request origin: {}; expected {}",
            origin.to_str()?,
            a.origin
        );
    }
    let ip = if a.behind_proxy {
        headers
            .get("x-forwarded-for")
            .context("proxy must supply X-Forwarded-For")?
            .to_str()?
            .parse::<IpAddr>()
            .context("proxy must supply one client IP")?
    } else {
        peer.ip()
    };
    Ok(ip)
}
fn admit(a: &App, headers: &HeaderMap, peer: SocketAddr) -> Result<bool> {
    let ip = request_ip(a, headers, peer)?;
    Ok(rate_allow(
        &mut a.requests.lock().expect("request registry poisoned"),
        ip,
        std::time::Instant::now(),
    ))
}
fn rate_allow(
    requests: &mut HashMap<IpAddr, (std::time::Instant, u32)>,
    ip: IpAddr,
    now: std::time::Instant,
) -> bool {
    requests.retain(|_, (start, _)| now.duration_since(*start).as_secs() < 60);
    if requests.len() >= 4096 && !requests.contains_key(&ip) {
        return false;
    }
    let (_, count) = requests.entry(ip).or_insert((now, 0));
    *count = count.saturating_add(1);
    if *count == 21 {
        tracing::warn!(%ip, "guest entry rate exceeded");
    }
    *count <= 20
}
fn limited() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [("content-type", "application/xml"), ("retry-after", "60")],
        "<Error>Too many guest entry requests; retry in one minute.</Error>",
    )
        .into_response()
}
async fn native_chars(
    state: State<App>,
    peer: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(mut query): Query<HashMap<String, String>>,
    form: Form<HashMap<String, String>>,
) -> Response {
    query.insert("native".into(), "1".into());
    chars(state, peer, headers, Query(query), form).await
}
async fn chars(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match admit(&a, &headers, peer) {
        Ok(true) => {}
        Ok(false) => return limited(),
        Err(e) => return error(e),
    }
    let result: Result<(String, Option<String>)> = async {
        let mut browser = browser_link::native(&a, &headers, &query).await?;
        let guid = form.get("guid").context("guid is required")?.clone();
        ensure!(
            form.get("secret").is_none_or(|s| s.is_empty()),
            "external platform authentication is not implemented"
        );
        let password = form.get("password").context("password required")?.clone();
        let _authentication = a.authentication.read().await;
        let registered = !password.is_empty();
        let account = a.store.characters(guid, password).await?;
        if registered && let Some(browser) = browser.as_mut() {
            browser.authenticate(a.store.browser_identity(account.id).await?);
        }
        let news = a.store.news(account.id, &a.origin).await?;
        let mut xml = account.xml(&news, a.server_usage()?);
        if query.get("native").is_some_and(|value| value == "1") {
            let native = a
                .native
                .as_ref()
                .context("native game connections are not enabled")?;
            xml = xml.replace(
                "<DNS>127.0.0.1</DNS>",
                &format!("<DNS>{}</DNS>", xml_escape(&native.host)),
            );
        }
        Ok((xml, browser.and_then(|b| b.cookie)))
    }
    .await;
    match result {
        Ok((xml, cookie)) => browser_link::with_cookie(
            &a,
            ([("content-type", "application/xml")], xml).into_response(),
            cookie,
        ),
        Err(e) if e.is::<crate::store::InvalidCredentials>() => {
            tracing::info!("legacy character-list credentials rejected");
            (
                [("content-type", "application/xml")],
                "<Error>Account credentials not valid</Error>",
            )
                .into_response()
        }
        Err(e) => error(e),
    }
}
async fn delete_character(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match admit(&a, &headers, peer) {
        Ok(true) => {}
        Ok(false) => return limited(),
        Err(e) => return error(e),
    }
    let result: Result<()> = async {
        let character: i32 = form
            .get("charId")
            .context("charId required")?
            .parse()
            .context("invalid charId")?;
        ensure!(character > 0, "invalid charId");
        ensure!(
            form.get("secret").is_none_or(|s| s.is_empty()),
            "external platform authentication is not implemented"
        );
        let guid = form.get("guid").context("guid required")?.clone();
        let password = form.get("password").context("password required")?.clone();
        let _authentication = a.authentication.read().await;
        let account = a.store.authenticate(guid, password).await?;
        let _claim = a.claim(account)?;
        lifecycle::account(&a, vec![account], "delete_character", move |a| async move {
            lifecycle::stage(Stage::Store);
            a.store.delete_character(account, character).await
        })
        .await
    }
    .await;
    let xml = match result {
        Ok(()) => "<Success/>".into(),
        Err(e) => {
            tracing::warn!(error=%e, "character deletion rejected");
            let message = if e.is::<crate::store::InvalidCredentials>() {
                "Account credentials not valid".into()
            } else {
                e.to_string()
            };
            format!("<Error>{}</Error>", xml_escape(&message))
        }
    };
    (
        [
            ("content-type", "application/xml"),
            ("cache-control", "no-store"),
        ],
        xml,
    )
        .into_response()
}
async fn account_request(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    axum::extract::Path(operation): axum::extract::Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match admit(&a, &headers, peer) {
        Ok(true) => {}
        Ok(false) => return limited(),
        Err(e) => return error(e),
    }
    if operation == "forgotPassword" {
        let result = async {
            ensure!(
                form.get("secret").is_none_or(|s| s.is_empty()),
                "external platform authentication is not implemented"
            );
            email::request_reset(
                &a,
                form.get("guid").context("guid required")?.clone(),
                request_ip(&a, &headers, peer)?,
            )
        }
        .await;
        return match result {
            Ok(()) => (
                [
                    ("content-type", "application/xml"),
                    ("cache-control", "no-store"),
                ],
                "<Success/>",
            )
                .into_response(),
            Err(e) => error(e),
        };
    }
    let result: Result<i32> = async {
        let guid = form.get("guid").context("guid required")?.clone();
        if operation == "changePassword" {
            ensure!(
                form.get("secret").is_none_or(|s| s.is_empty()),
                "external platform authentication is not implemented"
            );
            let password = form.get("password").context("password required")?.clone();
            ensure!(!password.is_empty(), crate::store::InvalidCredentials);
            let verifier = a
                .store
                .prepare_password(
                    form.get("newPassword")
                        .context("newPassword required")?
                        .clone(),
                )
                .await?;
            // Fence the current verifier through ownership and commit, without upgrading a read lock.
            let authentication = a.authentication.clone().write_owned().await;
            let id = a.store.authenticate(guid, password).await?;
            let _claim = a.claim(id)?;
            lifecycle::account(&a, vec![id], "change_password", move |a| async move {
                let _authentication = authentication;
                lifecycle::stage(Stage::Store);
                a.store.change_password(id, verifier).await
            })
            .await?;
            return Ok(id);
        }
        let _authentication = a.authentication.read().await;
        let id = match operation.as_str() {
            "register" => {
                a.store
                    .register(
                        guid,
                        form.get("newGUID").context("newGUID required")?.clone(),
                        form.get("newPassword")
                            .context("newPassword required")?
                            .clone(),
                    )
                    .await?
            }
            "verify" => {
                let password = form.get("password").context("password required")?.clone();
                ensure!(!password.is_empty(), "email and password required");
                a.store.authenticate(guid, password).await?
            }
            "sendVerifyEmail" => {
                ensure!(
                    form.get("secret").is_none_or(|s| s.is_empty()),
                    "external platform authentication is not implemented"
                );
                let password = form.get("password").context("password required")?.clone();
                ensure!(!password.is_empty(), "register before verifying an email");
                let id = a.store.authenticate(guid, password).await?;
                email::send(&a, id, request_ip(&a, &headers, peer)?).await?;
                id
            }
            "setName" => {
                ensure!(
                    form.get("secret").is_none_or(|s| s.is_empty()),
                    "external platform authentication is not implemented"
                );
                let id = a
                    .store
                    .authenticate(
                        guid,
                        form.get("password").context("password required")?.clone(),
                    )
                    .await?;
                let _claim = a.claim(id)?;
                let name = form.get("name").context("name required")?.clone();
                lifecycle::account(&a, vec![id], "choose_name", move |a| async move {
                    let _names = a.name_claims.lock().await;
                    let stopped = name_claims::prepare(&a, id, name.clone(), false)
                        .await?
                        .map_err(crate::store::Rejected)?;
                    let _gold = a.gold_updates.lock().await;
                    lifecycle::stage(Stage::Store);
                    match a.store.claim_name_choice(id, name, false, stopped).await? {
                        crate::store::NameChoice::Committed { .. } => Ok(()),
                        crate::store::NameChoice::Rejected(reason) => {
                            Err(crate::store::Rejected(reason).into())
                        }
                    }
                })
                .await?;
                id
            }
            "purchaseCharSlot" => {
                ensure!(
                    form.get("secret").is_none_or(|s| s.is_empty()),
                    "external platform authentication is not implemented"
                );
                let timer: i32 = form
                    .get("ignore")
                    .context("ignore timer required")?
                    .parse()
                    .context("invalid signed-32-bit ignore timer")?;
                let password = form.get("password").context("password required")?.clone();
                ensure!(
                    !password.is_empty(),
                    "Register an account before buying character slots."
                );
                let id = a.store.authenticate(guid, password).await?;
                let _claim = a.claim(id)?;
                lifecycle::account(
                    &a,
                    vec![id],
                    "purchase_character_slot",
                    move |a| async move {
                        lifecycle::stage(Stage::Store);
                        a.store.purchase_character_slot(id, timer).await
                    },
                )
                .await?;
                id
            }
            _ => bail!("account operation not implemented"),
        };
        Ok(id)
    }
    .await;
    let xml = match result {
        Ok(id) => {
            tracing::info!(account = id, operation, "account request completed");
            if operation == "verify" {
                // The selected dialog checks child presence, not a boolean: https://openrotmg.org/restoration/reference-data/client-123.5.1.swf
                match a.store.email_verified(id).await {
                    Ok(true) => "<Account><VerifiedEmail/></Account>".into(),
                    Ok(false) => "<Account/>".into(),
                    Err(e) => {
                        tracing::error!(account=id, error=%e, "read email verification state");
                        "<Error>Unable to read email verification state</Error>".into()
                    }
                }
            } else {
                "<Success/>".into()
            }
        }
        Err(e) => {
            tracing::warn!(error=%e, operation, "account request rejected");
            let tag = if e.is::<crate::store::SlotReplay>() {
                "FatalError"
            } else {
                "Error"
            };
            format!("<{tag}>{}</{tag}>", xml_escape(&e.to_string()))
        }
    };
    // The original account service carries semantic failures in XML, not HTTP error pages.
    (
        [
            ("content-type", "application/xml"),
            ("cache-control", "no-store"),
        ],
        xml,
    )
        .into_response()
}
async fn legends(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match admit(&a, &headers, peer) {
        Ok(true) => {}
        Ok(false) => return limited(),
        Err(e) => return error(e),
    }
    let result: Result<String> = async {
        let span = form.get("timespan").context("timespan required")?.clone();
        let account = form
            .get("accountId")
            .context("accountId required")?
            .parse()?;
        let character = form.get("charId").context("charId required")?.parse()?;
        a.store.legends(span, account, character).await
    }
    .await;
    match result {
        Ok(xml) => (
            [
                ("content-type", "application/xml"),
                ("cache-control", "no-store"),
            ],
            xml,
        )
            .into_response(),
        Err(e) => error(e),
    }
}
async fn fame(State(a): State<App>, Form(form): Form<HashMap<String, String>>) -> Response {
    let result: Result<String> = async {
        let account = form
            .get("accountId")
            .context("accountId required")?
            .parse()?;
        let character = form.get("charId").context("charId required")?.parse()?;
        a.store.fame(account, character).await
    }
    .await;
    match result {
        Ok(xml) => ([("content-type", "application/xml")], xml).into_response(),
        Err(e) => error(e),
    }
}
async fn swf(State(a): State<App>) -> Response {
    (
        [
            ("content-type", "application/x-shockwave-flash"),
            ("cache-control", "no-store"),
        ],
        a.swf.as_ref().clone(),
    )
        .into_response()
}
async fn discord_realm_liches(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(response) = hiscores::private_denial(&a, peer, &headers) {
        return response;
    }
    hiscores::json_result(
        a.world
            .directory(|d| Ok(d.realm_liches()))
            .await
            .map(|realms| serde_json::json!({"epoch": crate::audit::run_id(), "realms": realms})),
    )
}

async fn discord_realm_events(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(response) = hiscores::private_denial(&a, peer, &headers) {
        return response;
    }
    hiscores::json_result(
        a.world
            .directory(|d| d.realm_events())
            .await
            .map(|events| serde_json::json!({"epoch": crate::audit::run_id(), "events": events})),
    )
}

async fn discord_deaths(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(response) = hiscores::private_denial(&a, peer, &headers) {
        return response;
    }
    hiscores::json_result(a.store.discord_deaths())
}

async fn critical_incident(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(response) = hiscores::private_denial(&a, peer, &headers) {
        return response;
    }
    match a.world.supervisor.latest() {
        Ok(incident) => Json(serde_json::json!({"incident":incident.map(|i| serde_json::json!({
            "id":i.id,"unix_ms":i.unix_ms,"process":i.process,"revision":i.revision,
            "component":i.component,"failure":i.failure,"location":i.location,"context":i.context,
        }))})).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, self::error(error)).into_response(),
    }
}
async fn realmdex_stats(State(a): State<App>) -> Response {
    let (status, body) = match a.world.directory(|d| Ok(d.human_player_count())).await {
        Ok(players) => (StatusCode::OK, players.to_string()),
        Err(error) => {
            tracing::error!(%error, "RealmDex player count unavailable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "player count unavailable".into(),
            )
        }
    };
    (status, [("cache-control", "no-store")], body).into_response()
}
async fn health(State(a): State<App>) -> Response {
    let started = a.started;
    match a.world.directory(move |d| Ok(d.health(started))).await {
        Ok(mut v) => {
            v["bot_dialogue"] = crate::bots::dialogue::health(a.dialogue.as_deref());
            v["client_load_failures"] = a.diagnostics.client_load_failures().into();
            v["native_game"] = a
                .native
                .as_ref()
                .map(|native| serde_json::json!({"host":native.host,"port":2050}))
                .into();
            Json(v).into_response()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, error(e)).into_response(),
    }
}
async fn websocket(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<DiagnosticQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let origin = headers.get("origin").and_then(|v| v.to_str().ok());
    if origin != Some(a.origin.as_str()) {
        tracing::warn!(?origin, expected=%a.origin, "unapproved WebSocket origin");
        return (
            StatusCode::FORBIDDEN,
            "unapproved WebSocket origin; inspect the server log for received and expected origins",
        )
            .into_response();
    }
    match admit(&a, &headers, peer) {
        Ok(true) => {}
        Ok(false) => return limited(),
        Err(e) => return error(e),
    }
    let Ok(permit) = a.connections.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "game connection limit reached",
        )
            .into_response();
    };
    let browser = match query
        .diagnostics
        .as_deref()
        .map(|key| a.diagnostics.browser(key))
        .transpose()
    {
        Ok(browser) => browser,
        Err(e) => return error(e),
    };
    let user_agent = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(512).collect());
    let entry = match lifecycle::drain::entry(&a) {
        Ok(entry) => entry,
        Err(error) => return hiscores::json_error(StatusCode::SERVICE_UNAVAILABLE, error),
    };
    ws.max_message_size(1_048_576).on_upgrade(move |socket| {
        entry.scope(async move {
            let _permit = permit;
            connection(socket, a, user_agent, browser).await
        })
    })
}
#[derive(Deserialize)]
struct DiagnosticQuery {
    diagnostics: Option<String>,
}
fn fail(description: &str) -> Packet {
    let mut o = Writer::new();
    o.i32(0).utf(description);
    Packet { id: 0, body: o.0 }
}
struct NativeReader<'a>(Reader<'a>);
impl<'a> NativeReader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        self.0.take(n).context(CloseReason::Protocol)
    }
    fn done(&self) -> Result<()> {
        self.0.done().context(CloseReason::Protocol)
    }
}
macro_rules! native_readers {
    ($($method:ident: $ty:ty),*) => { impl NativeReader<'_> { $(fn $method(&mut self) -> Result<$ty> { self.0.$method().context(CloseReason::Protocol) })* } };
}
native_readers!(u8: u8, i16: i16, i32: i32, f32: f32, utf: String);
impl<'a> std::ops::Deref for NativeReader<'a> {
    type Target = Reader<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for NativeReader<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

fn slot(r: &mut Reader<'_>) -> Result<Slot> {
    Ok(Slot {
        object: r.i32()?,
        slot: r.u8()? as usize,
        kind: r.i16()? as i32,
    })
}
async fn persist(a: &App, plan: InventoryPlan) -> Result<()> {
    let event = plan.event_id().to_owned();
    tokio::time::timeout(std::time::Duration::from_secs(10),persist_inventory_event(a,plan)).await.with_context(||format!("inventory event {event} deadline unresolved; original reservation and plan retained, no refund/replay"))?
}
async fn persist_inventory_event(a: &App, plan: InventoryPlan) -> Result<()> {
    lifecycle::stage(Stage::Reservation);
    let plan = a.world.directory(move |d| d.stage_unlock(plan)).await?;
    let retained = plan.clone();
    let event = a
        .world
        .directory(move |d| d.retain_inventory_event(retained))
        .await?;
    persist_journaled_inventory(a, plan, event).await
}
async fn persist_journaled_inventory(
    a: &App,
    plan: InventoryPlan,
    event: crate::store::world_events::Event,
) -> Result<()> {
    lifecycle::stage(Stage::Store);
    a.store.prepare_world_event(event.clone()).await?;
    let existing = a
        .store
        .world_event(event.id.clone())
        .await?
        .context("prepared inventory event disappeared")?;
    if matches!(existing.status, 1 | 2) {
        return publish_committed_inventory(
            a,
            event,
            existing
                .result
                .context("committed inventory receipt absent")?,
            plan.collected.as_ref().map(|_| plan.account),
        )
        .await;
    }
    let store = a.store.for_world_event(event.clone())?;
    let _gold = if plan.vault_purchase.is_some() || plan.purchase.is_some() {
        Some(a.gold_updates.lock().await)
    } else {
        None
    };
    let collector = plan.collected.as_ref().map(|_| plan.account);
    let result = if let Some(purchase) = &plan.vault_purchase {
        store
            .purchase_vault(
                InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                },
                purchase.chest,
            )
            .await
            .map(|_| ())
    } else if let Some((_, purchase)) = &plan.purchase {
        store
            .purchase(
                InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                },
                purchase.clone(),
            )
            .await
            .map(|_| ())
    } else if let Some(pet) = plan.companion.as_ref().filter(|pet| pet.permanent) {
        store
            .select_companion(
                InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                },
                pet.source.slot,
                u16::try_from(pet.source.kind)?,
                pet.selected,
                a.content.clone(),
            )
            .await
            .map(|_| ())
    } else if let Some(slot) = plan.xp_boost {
        store
            .consume_xp_booster(
                InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                },
                (slot.object == plan.player).then_some(slot.slot),
                plan.vaults.clone(),
            )
            .await
            .map(|_| ())
    } else if let Some((slot, tex1, tex2)) = plan.appearance {
        let write = InventoryWrite {
            id: plan.character,
            account: plan.account,
            revision: plan.revision,
            items: plan.items.clone(),
        };
        let kind = u16::try_from(slot.kind)?;
        if slot.object == plan.player {
            store
                .consume_dye(write, slot.slot, kind, [tex1, tex2])
                .await
        } else {
            let reserved = plan.clone();
            match a
                .world
                .for_player(plan.player)
                .call(move |w| w.validate_ground_dye(&reserved))
                .await
            {
                Ok(()) => store.consume_ground_dye(write, kind, [tex1, tex2]).await,
                Err(error) => Err(error),
            }
        }
        .map(|_| ())
    } else if let Some((snapshot, slot, index, amount)) = &plan.stat_growth {
        store
            .consume_stat(
                snapshot.clone(),
                (slot.object == plan.player).then_some(slot.slot),
                *index,
                *amount,
                plan.vaults.clone(),
            )
            .await
            .map(|_| ())
    } else if let Some(source) = plan.potion {
        ensure!(
            source.object == plan.player
                && plan.bags.is_empty()
                && plan.vaults.is_empty()
                && plan.collected.is_none(),
            "inventory potion source must be the consuming actor"
        );
        store
            .consume_inventory_potion(
                InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                },
                source.slot,
                u16::try_from(source.kind)?,
            )
            .await
            .map(|_| ())
    } else {
        store
            .exchange_collected(
                vec![InventoryWrite {
                    id: plan.character,
                    account: plan.account,
                    revision: plan.revision,
                    items: plan.items.clone(),
                }],
                plan.vaults.clone(),
                plan.collected.clone(),
            )
            .await
            .map(|_| ())
    };
    let record = a
        .store
        .world_event(event.id.clone())
        .await?
        .context("inventory operation journal disappeared; full plan retained")?;
    if !matches!(record.status, 1 | 2) {
        return Err(result
            .err()
            .context("native inventory returned without committing its journal")?
            .context(format!(
                "inventory event {} pending; full original plan retained, no refund or publication",
                event.id
            )));
    }
    if let Err(error) = result {
        tracing::warn!(event=%event.id,error=%format_args!("{error:#}"),"inventory reply failed; exact committed journal outcome recovered without replay");
    }
    publish_committed_inventory(
        a,
        event,
        record.result.context("committed inventory result absent")?,
        collector,
    )
    .await
}
async fn publish_committed_inventory(
    a: &App,
    event: crate::store::world_events::Event,
    outcome: serde_json::Value,
    collector: Option<i32>,
) -> Result<()> {
    lifecycle::stage(Stage::Publication);
    let publish = event.clone();
    let late = a
        .world
        .directory(move |d| d.publish_inventory_event(&publish, &outcome))
        .await?;
    if let Some((deadline, at)) = late {
        a.store
            .record_late_inventory_publication(event.clone(), deadline, at)
            .await?;
    }
    a.store.publish_world_event(event.clone()).await?;
    a.world
        .directory(move |d| d.forget_inventory_event(&event.id))
        .await?;
    if let Some(account) = collector {
        gold::sync(a, account).await?;
    }
    lifecycle::stage(Stage::Settled);
    Ok(())
}
pub(crate) async fn inventory(
    a: &App,
    id: i32,
    prepare: impl FnOnce(&mut World) -> Result<Option<InventoryPlan>> + Send + 'static,
) -> Result<Result<bool>> {
    inventory_prepared(a, id, move |a| async move {
        a.world.for_player(id).call(move |w| Ok(prepare(w))).await
    })
    .await
}

pub(crate) async fn guarded_inventory(
    a: &App,
    id: i32,
    prepare: impl FnOnce(&mut World, crate::world::view::PlayerView) -> Result<Option<InventoryPlan>>
    + Send
    + 'static,
) -> Result<Result<bool>> {
    inventory_prepared(a, id, move |a| async move {
        a.world
            .for_player(id)
            .with_player_view(id, move |w, v| Ok(prepare(w, v)))
            .await
    })
    .await
}

async fn inventory_prepared<F, Fut>(a: &App, id: i32, prepare: F) -> Result<Result<bool>>
where
    F: FnOnce(App) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Result<Option<InventoryPlan>>>> + Send,
{
    lifecycle::player(a, id, "inventory", move |a| async move {
        lifecycle::stage(Stage::Reservation);
        match prepare(a.clone()).await? {
            Ok(Some(plan)) => {
                persist(&a, plan).await?;
                Ok(Ok(true))
            }
            Ok(None) => Ok(Ok(false)),
            Err(error) if lifecycle::rule_rejection(&error) => {
                lifecycle::stage(Stage::Rejected);
                Ok(Err(error))
            }
            Err(error) => Err(error),
        }
    })
    .await
}

enum CreditStep {
    Done,
    Held,
    Waiting(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
    Progress(Box<(lifecycle::Operation, i32, crate::store::Character)>),
}
/// Returns false while a staged terminal holds a recipient's progress: its journal receipt, published by a later
/// persistence tick, settles that credit, so the giver must not wait for it inside the tick.
async fn settle_giver_credits(a: &App, id: i32) -> Result<bool> {
    let account = a
        .world
        .for_player(id)
        .call(move |w| {
            Ok(w.players
                .get(&id)
                .context("credit giver missing")?
                .character
                .account)
        })
        .await?;
    let failure = lifecycle::failure_reporter(a, &[account], "causal_giver")?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let app = a.clone();
            let step = a
                .world
                .directory(move |d| {
                    let origin = d.location(id)?;
                    let p = &d.worlds[&origin].players[&id];
                    ensure!(
                        p.departing || p.death_pending,
                        "causal giver has not sealed terminal authority"
                    );
                    let giver = (p.character.account, id);
                    let character = p.character.id;
                    let recipients: Vec<_> = d
                        .worlds
                        .iter()
                        .flat_map(|(scope, w)| {
                            w.credit_recipients(character)
                                .into_iter()
                                .map(move |(recipient, account)| (*scope, recipient, account))
                        })
                        .collect();
                    let Some((scope, recipient, account)) = recipients.first().copied() else {
                        return Ok(CreditStep::Done);
                    };
                    if d.worlds[&scope].progress_held_by_terminal(recipient)? {
                        tracing::debug!(
                            giver = id,
                            recipient,
                            "causal credit awaits staged terminal receipt"
                        );
                        return Ok(CreditStep::Held);
                    }
                    match lifecycle::reserve_credit_recipient(&app, giver, (account, recipient))? {
                        lifecycle::CreditAdmission::Waiting(wait) => Ok(CreditStep::Waiting(wait)),
                        lifecycle::CreditAdmission::Reserved(guard) => {
                            let snapshot = d
                                .worlds
                                .get_mut(&scope)
                                .unwrap()
                                .pending_progress_where(|player, _| player == recipient)
                                .pop()
                                .context(
                                    "causal recipient has no admissible progress; source retained",
                                )?
                                .1;
                            Ok(CreditStep::Progress(Box::new((
                                *guard, recipient, snapshot,
                            ))))
                        }
                    }
                })
                .await?;
            match step {
                CreditStep::Done => return Ok(true),
                CreditStep::Held => return Ok(false),
                CreditStep::Waiting(wait) => wait.await,
                CreditStep::Progress(progress) => {
                    let (guard, recipient, snapshot) = *progress;
                    lifecycle::complete(guard, move |a| async move {
                        persist_progress_inner(&a, recipient, snapshot).await
                    })
                    .await?;
                }
            }
        }
    })
    .await
    .context("causal recipient completion deadline exceeded; sources retained")
    .and_then(|r| r);
    if let Err(error) = &result {
        failure(format!("{error:#}"));
    }
    result
}
async fn refresh_giver_credits(a: &App, id: i32) -> Result<()> {
    let character = a
        .world
        .for_player(id)
        .call(move |w| Ok(w.players[&id].character.id))
        .await?;
    let count = a.store.assist_count(character).await?;
    a.world
        .for_player(id)
        .call(move |w| w.refresh_giver_credits(id, count))
        .await
}

async fn persist_progress_inner(a: &App, id: i32, snapshot: crate::store::Character) -> Result<()> {
    let account = snapshot.account;
    let reservation = snapshot.clone();
    let assists = a
        .world
        .for_player(id)
        .call(move |w| w.progress_assists(id, &reservation))
        .await?;
    lifecycle::stage(Stage::Store);
    let result = a
        .store
        .progress_with_assists(snapshot.clone(), assists)
        .await
        .context("progress persistence failed");
    lifecycle::stage(Stage::Publication);
    let crossed_rank = a
        .world
        .for_player(id)
        .call(move |w| {
            let rank = w.class_quest_rank(id)?;
            w.committed(id, result)?;
            w.finish_progress(id, snapshot)?;
            Ok(w.class_quest_rank(id)? > rank)
        })
        .await?;
    if crossed_rank {
        gold::sync(a, account).await?;
    }
    Ok(())
}

async fn persist_death_inner(a: &App, death: PendingDeath) -> Result<()> {
    let PendingDeath {
        player: id,
        character: ch,
        killer,
        feed_damage,
    } = death;
    lifecycle::stage(Stage::Store);
    // Only worn amulets bypass death/grave/Fame, not backpack copies: https://github.com/Zolmex/kithio-as3-source/blob/d15f321edcce0ef890001890c6991c25a1b0f718/Server%20Source/wServer/realm/entities/player/Player.cs#L439-L466
    let slot = ch
        .items
        .iter()
        .take(4)
        .position(|kind| *kind >= 0 && a.content.objects[&(*kind as u16)].resurrects);
    if let Some(slot) = slot {
        let result = a
            .store
            .resurrect(ch, slot, a.content.clone())
            .await
            .context("resurrection persistence failed");
        lifecycle::stage(Stage::Publication);
        a.world
            .directory(move |d| d.finish_resurrection(id, result))
            .await
    } else {
        let result = a
            .store
            .settle_death(ch, killer, feed_damage)
            .await
            .context("death persistence failed");
        lifecycle::stage(Stage::Publication);
        a.world
            .for_player(id)
            .call(move |w| {
                w.committed(id, result)?;
                w.finish_death(id)
            })
            .await
    }
}
pub(crate) async fn persist_trade(a: &App, plan: TradePlan) -> Result<()> {
    let report_failure = lifecycle::failure_reporter(
        a,
        &plan.plans.iter().map(|p| p.account).collect::<Vec<_>>(),
        "trade",
    )?;
    let result = std::panic::AssertUnwindSafe(async {
        lifecycle::stage(Stage::Store);
        let id = plan.plans[0].player;
        let writes = plan
            .plans
            .iter()
            .map(|p| InventoryWrite {
                id: p.character,
                account: p.account,
                revision: p.revision,
                items: p.items.clone(),
            })
            .collect();
        let result = a
            .store
            .exchange_trade(plan.transaction.clone(), writes, plan.delivery.clone())
            .await;
        lifecycle::stage(Stage::Publication);
        a.world
            .for_player(id)
            .call(move |w| w.finish_trade(plan, result))
            .await
    })
    .catch_unwind()
    .await;
    match result {
        Ok(Ok(())) => {
            lifecycle::stage(Stage::Settled);
            Ok(())
        }
        Ok(Err(error)) => {
            report_failure(format!("{error:#}"));
            Err(error)
        }
        Err(panic) => {
            report_failure("trade completion task panicked".into());
            std::panic::resume_unwind(panic)
        }
    }
}

fn trade_offer(r: &mut Reader<'_>) -> Result<[bool; 12]> {
    ensure!(r.i16()? == 12, "trade offer must contain twelve slots");
    let mut values = [false; 12];
    for value in &mut values {
        let raw = r.u8()?;
        ensure!(raw <= 1, "invalid trade offer boolean");
        *value = raw == 1;
    }
    Ok(values)
}
fn player_text(r: &mut Reader<'_>) -> Result<String> {
    let text = r.utf()?;
    r.done()?;
    Ok(text)
}
struct PreparedTransfer {
    packet: Packet,
    reservation: crate::world::TransferReservation,
}
#[derive(Default)]
struct Session {
    account: Option<Owner>,
    player: Option<i32>,
    expected: Option<i32>,
    arrival: Option<crate::world::TransferArrival>,
    admission: Option<Vec<u8>>,
    initial_entry: Option<crate::world::realm_population::InitialEntryHold>,
    reconnecting: bool,
    easy: bool,
    transfer: Option<PreparedTransfer>,
    runtime: Option<tokio::runtime::Handle>,
    diagnostics: diagnostics::ConnectionDiagnostics,
}
fn collision_report(other: bool, r: &mut Reader<'_>) -> Result<()> {
    // Reports cannot grant hits: the actor advances and resolves projectiles itself.
    r.i32()?;
    r.u8()?;
    r.i32()?;
    if other {
        r.i32()?;
    }
    r.done()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyQueueError {
    Full,
    Closed,
}
impl std::fmt::Display for ReplyQueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Full => "connection reply queue is full",
            Self::Closed => "connection reply queue is closed",
        })
    }
}
impl std::error::Error for ReplyQueueError {}

fn enqueue_reply(tx: &mpsc::Sender<Packet>, packet: Packet) -> Result<()> {
    // This handler's caller is also the only consumer, so waiting for capacity deadlocks.
    tx.try_send(packet).map_err(|error| {
        match error {
            mpsc::error::TrySendError::Full(_) => ReplyQueueError::Full,
            mpsc::error::TrySendError::Closed(_) => ReplyQueueError::Closed,
        }
        .into()
    })
}

// Packets whose only effect is on the sender's World; a queued run of them shares one world job.
const INPUTS: [u8; 12] = [7, 11, 14, 22, 24, 38, 48, 51, 59, 64, 66, 76];
type Input = Box<dyn FnOnce(&mut World) -> Result<()> + Send>;

fn input(
    packet: &Packet,
    player: Option<i32>,
    received: std::time::Instant,
    testing: bool,
) -> Result<Option<Input>> {
    let mut r = NativeReader(Reader::new(&packet.body));
    let character = |what| player.ok_or_else(|| lifecycle::protocol(what));
    let input: Input = match packet.id {
        wire::UPDATE_ACK => {
            r.done()?;
            let Some(id) = player.filter(|_| testing) else {
                return Ok(None);
            };
            Box::new(move |w| {
                w.players
                    .get_mut(&id)
                    .context("native UPDATE_ACK player missing")?
                    .native_update_acked = true;
                Ok(())
            })
        }
        wire::MOVE => {
            let tick = r.i32()?;
            let time = r.i32()?;
            let pos = Pos {
                x: r.f32()?,
                y: r.f32()?,
            };
            let count = r.i16()?;
            ensure!(
                (0..=128).contains(&count),
                lifecycle::protocol("movement history too long")
            );
            for _ in 0..count {
                r.i32()?;
                r.f32()?;
                r.f32()?;
            }
            r.done()?;
            let id = character("MOVE before character")?;
            Box::new(move |w| {
                w.acknowledge_tick(id, tick, received)?;
                match w.audit_native(
                    id,
                    "move",
                    serde_json::json!({"tick":tick,"time":time,"x":pos.x,"y":pos.y}),
                    |w| w.native_move_received(id, pos, (time, received)),
                ) {
                    Ok(_) => Ok(()),
                    Err(e) if lifecycle::rule_rejection(&e) => {
                        w.correct_position(id, time, &e.to_string())
                    }
                    Err(error) => Err(error),
                }
            })
        }
        wire::PLAYER_SHOOT => {
            let time = r.i32()?;
            let bullet = r.u8()?;
            let kind = r.i16()? as u16;
            let pos = Pos {
                x: r.f32()?,
                y: r.f32()?,
            };
            let angle = r.f32()?;
            r.done()?;
            let id = character("shoot before character")?;
            Box::new(move |w| {
                match w.audit_native(id, "shot", serde_json::json!({"time":time,"bullet":bullet,"weapon":kind,"x":pos.x,"y":pos.y,"angle":angle}), |w| w.native_shoot_received(id, (time, received), bullet, kind, pos, angle)) {
                    Ok(_) => Ok(()),
                    Err(error)
                        if error
                            .downcast_ref::<crate::world::RejectedNativeShot>()
                            .is_some() =>
                    {
                        w.correct_native_shot(id, time, bullet, kind, &format!("{error:#}"))
                    }
                    Err(error) => Err(error),
                }
            })
        }
        64 => {
            let time = r.i32()?;
            let pos = Pos {
                x: r.f32()?,
                y: r.f32()?,
            };
            r.done()?;
            let id = character("ground damage before character")?;
            Box::new(move |w| w.ground_damage(id, time, pos))
        }
        wire::SHOOT_ACK => {
            let time = r.i32()?;
            r.done()?;
            let id = character("SHOOT ACK before character")?;
            Box::new(move |w| w.acknowledge_shoot(id, time))
        }
        24 => {
            let bullet = r.u8()?;
            let owner = r.i32()?;
            r.done()?;
            let id = character("hit report before character")?;
            Box::new(move |w| w.native_player_hit(id, owner, bullet))
        }
        14 => {
            let time = r.i32()?;
            r.done()?;
            let id = character("GOTO ACK before character")?;
            Box::new(move |w| w.acknowledge_goto(id, time))
        }
        59 => {
            character("area acknowledgement before character")?;
            r.i32()?;
            r.f32()?;
            r.f32()?;
            r.done()?;
            return Ok(None);
        }
        66 | 51 => {
            collision_report(packet.id == 66, &mut r).context(CloseReason::Protocol)?;
            return Ok(None);
        }
        76 => {
            let time = r.i32()?;
            let bullet = r.u8()?;
            let target = r.i32()?;
            let killed = r.u8()?;
            r.done()?;
            ensure!(
                killed <= 1,
                lifecycle::protocol("invalid predicted enemy death flag")
            );
            let id = character("enemy hit report before character")?;
            Box::new(move |w| w.native_enemy_hit(id, time, bullet, target, killed == 1))
        }
        48 => {
            r.done()?;
            return Ok(None);
        }
        id => unreachable!("packet {id} is not native input"),
    };
    Ok(Some(input))
}

async fn handle_inputs(
    a: &App,
    packets: Vec<(Packet, std::time::Instant)>,
    session: &Session,
) -> Result<()> {
    let testing = a.testing.is_some();
    let inputs = packets
        .iter()
        .map(|(packet, received)| {
            Ok((
                packet.id,
                input(packet, session.player, *received, testing)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let Some(id) = session.player else {
        return Ok(());
    };
    a.world
        .call(move |w| {
            for (packet, input) in inputs {
                let p = w.players.get(&id).context("player missing")?;
                // Resurrection is alive again, but its old scene must stay inert until the owned RECONNECT.
                if p.native_transferring()
                    || matches!(packet, 7 | 38) && (p.death_pending || !p.character.alive)
                {
                    tracing::debug!(
                        player = id,
                        packet,
                        "ignored queued command from dying or transferring character"
                    );
                } else if let Some(input) = input {
                    input(w)?;
                }
            }
            Ok(())
        })
        .await
}

async fn handle(
    a: &mut App,
    packets: Vec<(Packet, std::time::Instant)>,
    session: &mut Session,
    tx: &mpsc::Sender<Packet>,
    lost: &tokio::sync::watch::Sender<Option<&'static str>>,
) -> Result<()> {
    let entry = lifecycle::drain::entry(a)?;
    if let (Some(owner), Some(player)) = (&session.account, session.player) {
        owner.bind(player)?;
    }
    let mut owned_session = std::mem::take(session);
    let reply = tx.clone();
    let tx = tx.clone();
    let lost = lost.clone();
    let accounts = owned_session
        .account
        .as_ref()
        .map(|owner| vec![owner.id])
        .unwrap_or_default();
    let naming = packets.len() == 1 && packets[0].0.id == 33;
    if naming && let Some(owner) = &mut owned_session.account {
        owner.arm_cleanup(a, tokio::runtime::Handle::current());
    }
    let work = move |mut app: App| async move {
        let result = if INPUTS.contains(&packets[0].0.id) {
            entry
                .scope(handle_inputs(&app, packets, &owned_session))
                .await
        } else {
            let Ok([(packet, received)]) = <[_; 1]>::try_from(packets) else {
                unreachable!("only native input is batched")
            };
            entry
                .scope(handle_inner(
                    &mut app,
                    packet,
                    &mut owned_session,
                    &tx,
                    &lost,
                    received,
                ))
                .await
        };
        if let (Err(error), Some(owner)) = (&result, &owned_session.account) {
            lifecycle::observe(&app, owner.id, "native_packet", error);
        }
        Ok((app, owned_session, result))
    };
    // A bot's terminal assist credits may need this claimant's ordinary progress reservation.
    let (app, completed_session, result) = if naming {
        let app = a.clone();
        let request = crate::performance::REQUEST.try_with(Arc::clone).ok();
        tokio::spawn(
            async move {
                match request {
                    Some(request) => crate::performance::REQUEST.scope(request, work(app)).await,
                    None => work(app).await,
                }
            }
            .with_current_subscriber(),
        )
        .await
        .context("owned native name task failed")??
    } else {
        lifecycle::account(a, accounts, "native_packet", work).await?
    };
    *a = app;
    *session = completed_session;
    result?;
    if let Some(transfer) = session.transfer.take() {
        let id = session
            .player
            .context("prepared transfer lost its avatar")?;
        lifecycle::finalize_transfer(a, id, transfer.reservation)?
            .wait_transfer()
            .await?;
        session.player = None;
        // Admission must be released before RECONNECT can reach an immediate replacement HELLO.
        session
            .account
            .take()
            .context("transfer ownership missing")?
            .release();
        enqueue_reply(&reply, transfer.packet)?;
        session.reconnecting = true;
    }
    Ok(())
}

async fn handle_inner(
    a: &mut App,
    packet: Packet,
    session: &mut Session,
    tx: &mpsc::Sender<Packet>,
    lost: &tokio::sync::watch::Sender<Option<&'static str>>,
    received: std::time::Instant,
) -> Result<()> {
    let Session {
        account,
        player,
        expected,
        arrival,
        admission,
        initial_entry,
        reconnecting,
        easy,
        transfer: _,
        runtime,
        diagnostics,
    } = session;
    if *reconnecting {
        tracing::debug!(
            packet = packet.id,
            "discarded in-flight input after durable departure"
        );
        return Ok(());
    }
    // Resurrection is alive again, but its old scene must stay inert until the owned RECONNECT.
    if let Some(id) = *player
        && a.world
            .call(move |w| {
                let p = w.players.get(&id).context("player missing")?;
                Ok(p.native_transferring()
                    || matches!(packet.id, 7 | 38 | 30 | 65 | 33 | 42 | 3)
                        && (p.death_pending || !p.character.alive))
            })
            .await?
    {
        tracing::debug!(
            player = id,
            packet = packet.id,
            "ignored queued command from dying or transferring character"
        );
        return Ok(());
    }
    macro_rules! ensure_protocol {
        ($condition:expr, $($detail:tt)*) => { ensure!($condition, anyhow::anyhow!($($detail)*).context(CloseReason::Protocol)); };
    }
    let mut r = NativeReader(Reader::new(&packet.body));
    if packet.id == wire::BUY {
        let mut shape = NativeReader(Reader::new(&packet.body));
        shape.i32()?;
        shape.done()?;
    }
    match packet.id {
        wire::HELLO => {
            ensure_protocol!(account.is_none(), "duplicate HELLO");
            let version = r.utf()?;
            ensure_protocol!(version == "123.5.1", "unsupported client build {version}");
            let game = r.i32()?;
            let guid = a.keys.decrypt(&r.utf()?).context(CloseReason::Protocol)?;
            let password = a.keys.decrypt(&r.utf()?).context(CloseReason::Protocol)?;
            let secret = a.keys.decrypt(&r.utf()?).context(CloseReason::Protocol)?;
            ensure_protocol!(
                secret.is_empty(),
                "external platform authentication is not implemented"
            );
            let keytime = r.i32()?;
            let n = usize::try_from(r.i16()?).context(CloseReason::Protocol)?;
            ensure_protocol!(n == 0 || n == 16, "invalid transfer key size");
            let key = r.take(n)?.to_vec();
            ensure_protocol!(r.i32()? == 0, "map editor JSON not supported");
            for _ in 0..3 {
                r.utf()?;
            }
            // Only the Easy Client's shortcuts depend on this self-declared platform; it grants no authority.
            *easy = r.utf()? == "openrotmg-easy";
            r.done()?;
            let authentication = a.authentication.read().await;
            let registered = !password.is_empty();
            let id = a.store.authenticate(guid, password).await?;
            let mut owner = a.claim_session(id)?;
            if let Some(runtime) = runtime {
                owner.arm_cleanup(a, runtime.clone());
            }
            owner.registered = registered;
            *account = Some(owner);
            drop(authentication);
            lifecycle::account(a, vec![id], "login", move |a| async move {
                lifecycle::stage(Stage::Store);
                a.store.compete(id).await
            })
            .await?;
            let prepared = a
                .testing
                .as_ref()
                .map(|t| t.native_entry(id))
                .transpose()?
                .flatten();
            let transfer_key = (!key.is_empty()).then(|| key.clone());
            let (destination, character, transfer_arrival, entry_hold) = a
                .world
                .directory(move |d| {
                    if key.is_empty() {
                        if let Some((world, _)) = prepared {
                            ensure!(
                                d.worlds.contains_key(&world),
                                "prepared native world no longer exists"
                            );
                            Ok((world, None, None, d.hold_initial_entry(world)?))
                        } else {
                            let mut world = d.entry(game, id)?;
                            // Reconnecting straight to the Realm skipped the portal's lockout.
                            if d.realm_lockout(id, world) > 0 {
                                world = -2;
                            }
                            Ok((world, None, None, d.hold_initial_entry(world)?))
                        }
                    } else {
                        let (character, arrival) = d.consume(id, game, keytime, key)?;
                        Ok((game, Some(character), Some(arrival), None))
                    }
                })
                .await?;
            *expected = character;
            *arrival = transfer_arrival;
            *admission = transfer_key;
            *initial_entry = entry_hold;
            diagnostics.world = Some(destination);
            a.world = a.world.in_world(destination);
            let body = a.world.call(|w| Ok(w.map_info())).await?;
            enqueue_reply(
                tx,
                Packet {
                    id: wire::MAP_INFO,
                    body,
                },
            )?;
            tracing::info!(
                account = id,
                requested_world = game,
                actual_world = destination,
                "guest authenticated"
            );
        }
        wire::CREATE | wire::LOAD => {
            let _guild = a.guild_actions.lock().await;
            ensure_protocol!(player.is_none(), "character already loaded");
            let account = account
                .as_ref()
                .ok_or_else(|| lifecycle::protocol("HELLO required before character selection"))?
                .id;
            let ch = if packet.id == wire::CREATE {
                ensure_protocol!(
                    expected.is_none(),
                    "transfer requires LOAD of the existing character"
                );
                let kind = r.i16()? as u16;
                r.done()?;
                let class = a.content.get(kind).context(CloseReason::Protocol)?;
                ensure_protocol!(class.class == "Player", "unknown playable class");
                lifecycle::stage(Stage::Store);
                a.store.create(account, class).await?
            } else {
                let id = r.i32()?;
                r.done()?;
                ensure_protocol!(
                    expected.is_none_or(|bound| bound == id),
                    "transfer character mismatch"
                );
                a.store.load(account, id).await.map_err(|error| {
                    if matches!(
                        error.downcast_ref::<rusqlite::Error>(),
                        Some(rusqlite::Error::QueryReturnedNoRows)
                    ) {
                        error.context(CloseReason::Protocol)
                    } else {
                        error
                    }
                })?
            };
            let output = crate::world::Output {
                packets: tx.clone(),
                lost: lost.clone(),
            };
            let vault = if a
                .world
                .call(|w| Ok(w.template_id() == Some("vault")))
                .await?
            {
                Some(a.store.vaults(account).await?)
            } else {
                None
            };
            let lists = a.store.account_lists(account).await?;
            let presentation = a.store.presentation(account).await?;
            let legendary = a.store.is_legend(account).await?;
            let prepared = a
                .testing
                .as_ref()
                .map(|t| t.native_entry(account))
                .transpose()?
                .flatten();
            let ticket = admission.clone();
            let bind = lifecycle::binding(a, account)?;
            let transfer_arrival = arrival.take();
            let entry_hold = initial_entry.take();
            let destination = diagnostics.world.context("LOAD destination missing")?;
            let easy = *easy;
            lifecycle::stage(Stage::Publication);
            *player = Some(
                a.world
                    .directory(move |d| {
                        let entry_key = transfer_arrival
                            .as_ref()
                            .map(|_| ticket.clone().context("arrival admission key missing"))
                            .transpose()?;
                        if let Some(arrival) = transfer_arrival {
                            d.admit_transfer(arrival, account, ch.id, destination)?;
                        }
                        let w = d
                            .worlds
                            .get_mut(&destination)
                            .context("LOAD world missing")?;
                        if let Some(vault) = vault {
                            w.load_vaults(vault)?;
                        }
                        let id = w.enter_admitted(
                            ch,
                            Some(output),
                            prepared.map(|(_, pos)| pos),
                            presentation,
                            legendary,
                            ticket,
                            crate::world::Controller::Human,
                        )?;
                        w.players
                            .get_mut(&id)
                            .context("entered player missing")?
                            .easy = easy;
                        bind(id)?;
                        w.sync_account_lists(id, Some(lists))?;
                        if let Some(key) = entry_key {
                            d.complete_dungeon_entry(&key, id)?;
                        }
                        drop(entry_hold);
                        Ok(id)
                    })
                    .await?,
            );
            if expected.is_none() {
                let id = player.context("guild sign-on player missing")?;
                a.world.directory(move |d| d.guild_sign_on(id)).await?;
            }
            gold::sync(a, account).await?;
            if let Some(testing) = &a.testing {
                testing.native_entered(account)?;
            }
        }
        wire::CREATE_GUILD
        | wire::GUILD_INVITE
        | wire::JOIN_GUILD
        | wire::CHANGE_GUILD_RANK
        | wire::GUILD_REMOVE => {
            let mut shape = NativeReader(Reader::new(&packet.body));
            shape.utf()?;
            if packet.id == wire::CHANGE_GUILD_RANK {
                shape.i32()?;
            }
            shape.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("guild action before character"))?;
            guilds::native(a, id, packet.id, &mut r, tx, received).await?;
        }
        50 if guilds::merchant(
            a,
            player.ok_or_else(|| lifecycle::protocol("purchase before character"))?,
            &packet.body,
        )
        .await? =>
        {
            let id =
                player.ok_or_else(|| lifecycle::protocol("guild purchase before character"))?;
            guilds::native(a, id, packet.id, &mut r, tx, received).await?;
        }
        wire::PLAYER_TEXT => {
            let text = player_text(&mut r).context(CloseReason::Protocol)?;
            if text.trim().eq_ignore_ascii_case("/tutorial") {
                crate::world::validate_chat(&text)?;
                return reconnect(a, session, Reconnect::Tutorial, received).await;
            }
            let vault = text.trim().eq_ignore_ascii_case("/vault");
            if *easy && (vault || text.trim().eq_ignore_ascii_case("/realm")) {
                crate::world::validate_chat(&text)?;
                return reconnect(a, session, Reconnect::Shortcut { vault }, received).await;
            }
            if let Some((kind, name)) = guilds::chat_command(&text) {
                let id =
                    player.ok_or_else(|| lifecycle::protocol("guild command before character"))?;
                let mut body = Writer::new();
                body.utf(name);
                guilds::native(a, id, kind, &mut Reader::new(&body.0), tx, received).await?;
                return Ok(());
            }
            let guild_chat = text
                .split_whitespace()
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("/g") || s.eq_ignore_ascii_case("/guild"));
            // A revoked member must not receive chat between the database commit and cache publication.
            let _guild = if guild_chat {
                Some(a.guild_actions.lock().await)
            } else {
                None
            };
            let id = player.ok_or_else(|| lifecycle::protocol("chat before character"))?;

            if text
                .split_whitespace()
                .next()
                .is_some_and(|c| c.eq_ignore_ascii_case("/report"))
            {
                let reporter = account
                    .as_ref()
                    .context("authenticated session required")?
                    .id;
                let name = text.trim()["/report".len()..].trim();
                let reply = match moderation::report(a, reporter, id, name).await {
                    Ok(reply) => reply,
                    Err(error) if lifecycle::rule_rejection(&error) => error.to_string(),
                    Err(error) => {
                        tracing::error!(account=reporter, error=%format!("{error:#}"), "moderator report failed");
                        format!("Report failed: {error:#}")
                    }
                };
                enqueue_reply(tx, crate::world::chat_info(&reply))?;
            } else if text
                .split_whitespace()
                .next()
                .is_some_and(|c| c.eq_ignore_ascii_case("/kick"))
            {
                let moderator = account
                    .as_ref()
                    .context("authenticated session required")?
                    .id;
                let name = text.trim()["/kick".len()..].trim();
                let reply = match moderation::kick(a, moderator, id, name).await {
                    Ok(reply) => reply,
                    Err(error) if lifecycle::rule_rejection(&error) => error.to_string(),
                    Err(error) => {
                        tracing::error!(account=moderator, error=%format!("{error:#}"), "moderator kick failed");
                        format!("Kick failed: {error:#}")
                    }
                };
                enqueue_reply(tx, crate::world::chat_info(&reply))?;
            } else if text.split_whitespace().next() == Some("/bug") {
                let message = text.trim()["/bug".len()..].trim();
                let owner = account
                    .as_ref()
                    .context("authenticated session required")?
                    .id;
                match diagnostics::report(a, owner, id, message, diagnostics, None).await {
                    Ok(_) => enqueue_reply(tx, crate::world::chat_info("Bug report submitted."))?,
                    Err(error) => {
                        tracing::error!(account=owner, player=id, error=%error, "bug report failed");
                        enqueue_reply(
                            tx,
                            crate::world::chat_info(&format!("Could not save bug report: {error}")),
                        )?;
                    }
                }
            } else if matches!(
                text.trim(),
                "/discord" | "/discord recovery" | "/discord norecovery"
            ) {
                let result = async {
                    ensure!(a.discord_link_token.is_some(), lifecycle::controller("Discord linking is not configured"));
                    let owner = account.as_ref().context("authenticated session required")?;
                    ensure!(owner.registered, lifecycle::controller("sign into your registered account again before Discord account actions"));
                    let owner = owner.id;
                    lifecycle::stage(Stage::Store);
                    let reply = match text.trim() {
                        "/discord recovery" => {
                            let code = a.store.issue_recovery_code(owner).await?;
                            format!("Use /recover code:{code} with your linked Discord account within five minutes. This ENABLES that Discord account to reset your game password. Keep this code private. Use /discord norecovery to revoke permission.")
                        }
                        "/discord norecovery" => {
                            a.store.disable_recovery(owner).await?;
                            "Discord password recovery disabled. All recovery codes and reset links revoked.".into()
                        }
                        _ => "Use /link in Discord to link your game account.".into(),
                    };
                    lifecycle::stage(Stage::Settled);
                    Ok::<_, anyhow::Error>(reply)
                }.await;
                let reply = match result {
                    Ok(text) => text,
                    Err(error) if lifecycle::rule_rejection(&error) => {
                        lifecycle::stage(Stage::Rejected);
                        error.to_string()
                    }
                    Err(error) => return Err(error),
                };
                enqueue_reply(tx, crate::world::chat_private(&reply))?;
            } else if matches!(
                text.split_whitespace()
                    .next()
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("/ignore" | "/unignore" | "/lock")
            ) {
                let result = async {
                    crate::world::validate_chat(&text)?;
                    a.world
                        .directory(move |d| d.chat_permit(id, received))
                        .await?;
                    let args: Vec<_> = text.split_whitespace().collect();
                    let lock = args[0].eq_ignore_ascii_case("/lock");
                    ensure!(
                        args.len() == 2,
                        lifecycle::controller(if lock {
                            "Usage: /lock <player>"
                        } else {
                            "Usage: /ignore <player> or /unignore <player>"
                        })
                    );
                    let owner = account
                        .as_ref()
                        .context("authenticated session required")?
                        .id;
                    // Name commands resolve saved accounts, not nearby objects: https://github.com/moistosaurus/realm-src/blob/1855c017eab870d13f0b61b1cf0b9e66a01922ff/wServer/realm/commands/UnrankedCommands.cs#L358-L400
                    let target = a.store.account_named(args[1].into()).await?;
                    let add = !args[0].eq_ignore_ascii_case("/unignore");
                    let list = i32::from(!lock);
                    lifecycle::stage(Stage::Store);
                    let lists = a.store.edit_account_list(owner, list, add, target).await?;
                    lifecycle::stage(Stage::Publication);
                    a.world
                        .call(move |w| w.sync_account_lists(id, Some(lists)))
                        .await?;
                    lifecycle::stage(Stage::Settled);
                    tracing::info!(
                        player = id,
                        owner,
                        target,
                        list,
                        add,
                        "account list command committed"
                    );
                    Ok::<_, anyhow::Error>(if lock {
                        "Player locked."
                    } else if add {
                        "Player ignored."
                    } else {
                        "Player unignored."
                    })
                }
                .await;
                let reply = match result {
                    Ok(text) => crate::world::chat_info(text),
                    Err(error) if lifecycle::rule_rejection(&error) => {
                        lifecycle::stage(Stage::Rejected);
                        crate::world::chat_error(&error.to_string())
                    }
                    Err(error) => return Err(error),
                };
                enqueue_reply(tx, reply)?;
            } else if text
                .split_whitespace()
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("/swap"))
            {
                let result = async {
                    crate::world::validate_chat(&text)?;
                    a.world
                        .directory(move |d| d.chat_permit(id, received))
                        .await?;
                    let owner = account.as_ref().context("authenticated session required")?;
                    ensure!(
                        owner.registered,
                        lifecycle::controller("Register your account before swapping Fame.")
                    );
                    let fame = match text.split_whitespace().collect::<Vec<_>>()[..] {
                        [_, amount] => amount.parse::<i32>().ok().filter(|f| *f > 0 && f % 2 == 0),
                        _ => None,
                    }
                    .ok_or_else(|| {
                        lifecycle::controller(
                            "Usage: /swap <fame>. 2 Fame buys 1 Gold, so use an even amount.",
                        )
                    })?;
                    let account = owner.id;
                    let _gold = a.gold_updates.lock().await;
                    lifecycle::stage(Stage::Store);
                    let (fame_left, gold) = a.store.swap_fame(account, fame).await?;
                    tracing::info!(account, fame, fame_left, gold, "fame swapped for gold");
                    lifecycle::stage(Stage::Publication);
                    a.world
                        .for_player(id)
                        .call(move |w| {
                            let p = w.players.get_mut(&id).context("fame swap player missing")?;
                            (p.presentation.fame, p.presentation.credits) = (fame_left, gold);
                            Ok(())
                        })
                        .await?;
                    lifecycle::stage(Stage::Settled);
                    Ok::<_, anyhow::Error>(format!("Swapped {fame} Fame for {} Gold.", fame / 2))
                }
                .await;
                let reply = match result {
                    Ok(text) => crate::world::chat_info(&text),
                    Err(error) if lifecycle::rule_rejection(&error) => {
                        lifecycle::stage(Stage::Rejected);
                        crate::world::chat_error(&error.to_string())
                    }
                    Err(error) => return Err(error),
                };
                enqueue_reply(tx, reply)?;
            } else {
                let said = text.clone();
                match a.world.directory(move |d| d.chat(id, said, received)).await {
                    Ok(()) => {
                        if !text.starts_with('/')
                            && let Some(owner) = account
                        {
                            let mut society =
                                a.society.lock().expect("adventure registry poisoned");
                            society.heard_from(owner.id);
                        }
                        if let Some(service) = &a.dialogue {
                            service.translate_trade(a.world.clone(), a.content.clone(), id, text);
                        }
                    }
                    Err(error) => {
                        if !lifecycle::rule_rejection(&error) {
                            return Err(error);
                        }
                        tracing::warn!(player=id, error=%error, "local chat rejected");
                        enqueue_reply(tx, crate::world::chat_error(&error.to_string()))?;
                    }
                }
            }
        }
        wire::EDIT_ACCOUNT_LIST => {
            let list = r.i32()?;
            let add = r.u8()?;
            ensure_protocol!(add <= 1, "invalid account list operation");
            let target = r.i32()?;
            r.done()?;
            let id =
                player.ok_or_else(|| lifecycle::protocol("account list edit before character"))?;
            let owner = account
                .as_ref()
                .context("authenticated session required")?
                .id;
            let result = async {
                ensure_protocol!((0..=1).contains(&list), "invalid account list");
                let target = a
                    .world
                    .call(move |w| w.account_list_target(id, target))
                    .await?;
                lifecycle::stage(Stage::Store);
                let lists = a
                    .store
                    .edit_account_list(owner, list, add != 0, target)
                    .await?;
                lifecycle::stage(Stage::Publication);
                a.world
                    .call(move |w| w.sync_account_lists(id, Some(lists)))
                    .await?;
                lifecycle::stage(Stage::Settled);
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(error) = result {
                if !lifecycle::rule_rejection(&error) {
                    return Err(error);
                }
                tracing::warn!(player=id, list, target, error=%error, "account list edit rejected");
                // The selected client only adds to ACCOUNTLIST 0; a fresh session clears an optimistic lock.
                if list == 0 && add != 0 {
                    return Err(
                        error.context("Lock change failed; reconnect to refresh your player list")
                    );
                }
                lifecycle::stage(Stage::Publication);
                a.world
                    .call(move |w| w.sync_account_lists(id, None))
                    .await?;
                lifecycle::stage(Stage::Settled);
                enqueue_reply(tx, crate::world::chat_error(&error.to_string()))?;
            }
        }
        wire::BUY => {
            let merchant = r.i32()?;
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("purchase before character"))?;
            let registered = account
                .as_ref()
                .ok_or_else(|| lifecycle::protocol("purchase before HELLO"))?
                .registered;
            lifecycle::stage(Stage::Reservation);
            let plan = if registered {
                a.world.call(move |w| w.buy(id, merchant)).await
            } else {
                Err(lifecycle::controller(
                    "Register and sign in before buying items.",
                ))
            };
            match plan {
                Ok(plan) => persist(a, plan).await?,
                Err(error) if lifecycle::rule_rejection(&error) => {
                    lifecycle::stage(Stage::Rejected);
                    tracing::warn!(player=id, merchant, error=%error, "purchase rejected");
                    enqueue_reply(tx, crate::world::shop::reply(false, &error.to_string()))?;
                }
                Err(error) => return Err(error),
            }
        }
        wire::TELEPORT => {
            let target = r.i32()?;
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("teleport before character"))?;
            if let Err(error) = a
                .world
                .directory(move |d| d.teleport(id, target, received))
                .await
            {
                if !lifecycle::rule_rejection(&error) {
                    return Err(error);
                }
                tracing::warn!(player=id, target, error=%error, "teleport rejected");
                enqueue_reply(tx, crate::world::chat_error(&error.to_string()))?;
            }
        }
        wire::PONG => {
            let nonce = r.i32()?;
            r.i32()?;
            r.done()?;
            diagnostics.pong(nonce);
            if let (Some(testing), Some(player)) = (&a.testing, player) {
                testing.acknowledge_native(nonce, *player);
            }
        }
        30 => {
            let time = r.i32()?;
            let s = slot(&mut r).context(CloseReason::Protocol)?;
            let pos = Pos {
                x: r.f32()?,
                y: r.f32()?,
            };
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("item use before character"))?;
            lifecycle::stage(Stage::Reservation);
            match a
                .world
                .call(move |w| w.native_use_item(id, time, s, pos))
                .await
            {
                Ok(Some(plan)) => persist(a, plan).await?,
                Ok(None) => {}
                Err(error) if lifecycle::rule_rejection(&error) => {
                    lifecycle::stage(Stage::Rejected);
                    tracing::warn!(player=id, item=s.kind, slot=s.slot, error=%error, "item use rejected");
                    enqueue_reply(tx, crate::world::chat_error(&error.to_string()))?;
                    let mut out = Writer::new();
                    out.i32(1);
                    enqueue_reply(tx, Packet { id: 4, body: out.0 })?;
                }
                Err(error) => return Err(error),
            }
        }
        21 => {
            let name = r.utf()?;
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("trade request before character"))?;
            a.world.call(move |w| w.request_trade(id, name)).await?;
        }
        1 => {
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("trade cancel before character"))?;
            a.world
                .call(move |w| {
                    w.cancel_trade(id, "Trade cancelled.");
                    Ok(())
                })
                .await?;
        }
        37 => {
            let values = trade_offer(&mut r).context(CloseReason::Protocol)?;
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("trade change before character"))?;
            a.world.call(move |w| w.change_trade(id, values)).await?;
        }
        57 => {
            let mine = trade_offer(&mut r).context(CloseReason::Protocol)?;
            let theirs = trade_offer(&mut r).context(CloseReason::Protocol)?;
            r.done()?;
            let id = player.ok_or_else(|| lifecycle::protocol("trade accept before character"))?;
            lifecycle::stage(Stage::Reservation);
            if let Some(plan) = a
                .world
                .call(move |w| w.accept_trade(id, mine, theirs))
                .await?
            {
                persist_trade(a, plan).await?;
            }
        }
        35 | 65 => {
            let command = if packet.id == 65 {
                r.i32()?;
                r.f32()?;
                r.f32()?;
                InventoryCommand::Swap {
                    from: slot(&mut r).context(CloseReason::Protocol)?,
                    to: slot(&mut r).context(CloseReason::Protocol)?,
                }
            } else {
                InventoryCommand::Drop(slot(&mut r).context(CloseReason::Protocol)?)
            };
            r.done()?;
            let id =
                player.ok_or_else(|| lifecycle::protocol("inventory move before character"))?;
            lifecycle::stage(Stage::Reservation);
            if let Some(plan) = a
                .world
                .call(move |w| w.native_inventory_command(id, command))
                .await?
            {
                persist(a, plan).await?;
            }
        }
        33 => {
            let name = r.utf()?;
            r.done()?;
            let account = account
                .as_ref()
                .ok_or_else(|| lifecycle::protocol("name before HELLO"))?
                .id;
            name_claims::native(a, account, *player, name, tx).await?;
        }
        42 | 3 => {
            let _guild = a.guild_actions.lock().await;
            let portal = if packet.id == 3 { Some(r.i32()?) } else { None };
            r.done()?;
            player.ok_or_else(|| lifecycle::protocol("transfer before character"))?;
            let guild_portal = a
                .world
                .call(move |w| {
                    Ok(portal
                        .and_then(|p| w.entities.get(&p))
                        .is_some_and(|e| e.kind == 0x72f))
                })
                .await?;
            if guild_portal {
                let guild = a
                    .store
                    .guild(
                        account
                            .as_ref()
                            .ok_or_else(|| lifecycle::protocol("guild portal before HELLO"))?
                            .id,
                    )
                    .await?;
                a.world.directory(move |d| d.guild_instance(guild)).await?;
            }
            reconnect(a, session, Reconnect::Portal(portal), received).await?;
        }
        _ => {
            return Err(anyhow::anyhow!(CloseReason::Protocol).context(format!(
                "packet {} is not implemented in this development build",
                packet.id
            )));
        }
    }
    Ok(())
}

enum Reconnect {
    Portal(Option<i32>),
    Shortcut { vault: bool },
    Tutorial,
}

async fn reconnect(
    a: &App,
    session: &mut Session,
    request: Reconnect,
    received: std::time::Instant,
) -> Result<()> {
    let id = session.player.context("transfer before character")?;
    let transfer = a
        .world
        .directory(move |d| {
            let portal = match &request {
                Reconnect::Portal(portal) => *portal,
                Reconnect::Shortcut { .. } | Reconnect::Tutorial => None,
            };
            let (account, character, destination) = match request {
                Reconnect::Tutorial => {
                    d.chat_permit(id, received)?;
                    let p = &d.worlds[&d.location(id)?].players[&id];
                    (
                        p.character.account,
                        p.character.id,
                        d.entry(-1, p.character.account)?,
                    )
                }
                Reconnect::Portal(None) if d.location(id)? == -2 => {
                    tracing::debug!(
                        player = id,
                        "redundant Nexus escape acknowledged without transfer"
                    );
                    return Ok(None);
                }
                route @ (Reconnect::Portal(_) | Reconnect::Shortcut { .. }) => {
                    let routed = if let Reconnect::Shortcut { vault } = route {
                        d.chat_permit(id, received)
                            .and_then(|()| d.shortcut(id, vault))
                    } else {
                        d.destination(id, portal)
                    };
                    match routed {
                        Ok(destination) => destination,
                        Err(error) if lifecycle::rule_rejection(&error) => {
                            let message = crate::world::chat_error(&error.to_string());
                            crate::world::send(
                                &d.worlds[&d.location(id)?].players[&id],
                                message.id,
                                message.body,
                            );
                            return Ok(None);
                        }
                        Err(error) => return Err(error),
                    }
                }
            };
            let world = &d.worlds[&destination];
            if world.occupancy() >= world.max_players {
                tracing::info!(
                    player = id,
                    destination,
                    "portal transfer refused: destination full"
                );
                let message = crate::world::chat_info("Destination is full.");
                crate::world::send(
                    &d.worlds[&d.location(id)?].players[&id],
                    message.id,
                    message.body,
                );
                return Ok(None);
            }
            let (keytime, key, name) = d.issue(account, character, destination)?;
            let reservation = match d
                .bind_exit(id, portal, &key)
                .and_then(|()| d.reserve_transfer(key.clone()))
            {
                Ok(reservation) => reservation,
                Err(primary) => {
                    if let Err(cleanup) = d.cancel_admission(account, key) {
                        return Err(primary
                            .context(format!("transfer admission cleanup failed: {cleanup:#}")));
                    }
                    return Err(primary);
                }
            };
            Ok(Some((destination, keytime, key, name, reservation)))
        })
        .await?;
    let Some((destination, keytime, key, name, reservation)) = transfer else {
        return Ok(());
    };

    let mut o = Writer::new();
    o.utf(&name)
        .utf("")
        .i32(2050)
        .i32(destination)
        .i32(keytime)
        .i16(key.len() as i16);
    o.0.extend(&key);
    session.transfer = Some(PreparedTransfer {
        packet: Packet { id: 39, body: o.0 },
        reservation,
    });
    tracing::debug!(
        player = id,
        destination,
        "transfer prepared; retirement required before reconnect"
    );
    Ok(())
}

async fn connection(
    socket: WebSocket,
    a: App,
    user_agent: Option<String>,
    browser: Option<Arc<Mutex<diagnostics::Browser>>>,
) {
    let (wsout, wsin) = socket.split();
    connection_io(wsout, wsin, a, user_agent, browser).await;
}
async fn send_frame<S: futures_util::Sink<Message> + Unpin>(
    output: &mut S,
    message: Message,
    lost: &mut tokio::sync::watch::Receiver<Option<&'static str>>,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
    drain: &mut tokio::sync::watch::Receiver<u64>,
) -> std::result::Result<(), CloseReason> {
    let result = tokio::select! {
        biased;
        _ = drain.changed() => Err(CloseReason::Shutdown),
        _ = async { if lost.borrow().is_none() { let _ = lost.changed().await; } } => Err(CloseReason::Output),
        _ = async { if !*shutdown.borrow() { let _ = shutdown.changed().await; } } => Err(CloseReason::Shutdown),
        _ = async { match cancel { Some(mut cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } }, None => std::future::pending::<()>().await } } => Err(CloseReason::Controller),
        sent = tokio::time::timeout(std::time::Duration::from_secs(5), output.send(message)) => match sent {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(CloseReason::Transport),
            Err(_) => Err(CloseReason::Deadline),
        }
    };
    result
}

// Actor-awaiting handlers can starve a one-packet drain: https://docs.rs/tokio/1.53.2/tokio/macro.select.html#fairness
fn outgoing_burst(
    first: Packet,
    rx: &mut mpsc::Receiver<Packet>,
) -> impl Iterator<Item = (Packet, usize)> + '_ {
    let ready = rx.len();
    std::iter::once((first, ready + 1)).chain(
        std::iter::from_fn(move || rx.try_recv().ok().map(|packet| (packet, rx.len() + 1)))
            .take(ready),
    )
}

// Chat history spans scenes, but retired-world effects must not follow RECONNECT.
fn transfer_packets(
    rx: &mut mpsc::Receiver<Packet>,
    transfer: Packet,
) -> impl Iterator<Item = Packet> + '_ {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|p| p.id == wire::TEXT)
        .chain(std::iter::once(transfer))
}

#[test]
fn automatic_transfer_preserves_chat_order_but_discards_old_world_effects() {
    let (tx, mut rx) = mpsc::channel(4);
    for id in [wire::TEXT, wire::SHOW_EFFECT, wire::TEXT, wire::NEW_TICK] {
        tx.try_send(Packet {
            id,
            body: vec![rx.len() as u8],
        })
        .unwrap();
    }
    let reconnect = Packet {
        id: 39,
        body: vec![4],
    };
    let sent: Vec<_> = transfer_packets(&mut rx, reconnect)
        .map(|p| (p.id, p.body[0]))
        .collect();
    assert_eq!(sent, [(wire::TEXT, 0), (wire::TEXT, 2), (39, 4)]);
    assert!(rx.is_empty());
}

// Live Dec 12: a 64-packet queue peaked at 47 in ordinary play and overflowed during Oryx 2, disconnecting a healthy client.
const OUTPUT_QUEUE_PACKETS: usize = 256;

#[cfg(test)]
#[test]
fn cloud_volleys_drain_before_more_actor_work_without_buffering_or_starving_input() {
    let (tx, mut rx) = mpsc::channel::<Packet>(OUTPUT_QUEUE_PACKETS);
    let packet = |id, body| Packet { id, body };
    let mut written = Vec::new();
    let mut expected = Vec::new();
    for phase in 0..8 {
        for cloud in 0..10 {
            let body = vec![phase, cloud];
            tx.try_send(packet(19, body.clone()))
                .expect("cloud volleys filled the output queue");
            expected.push((19, body));
        }
        tx.try_send(packet(wire::NEW_TICK, vec![phase])).unwrap();
        expected.push((wire::NEW_TICK, vec![phase]));
        let first = rx.try_recv().unwrap();
        written.extend(outgoing_burst(first, &mut rx).map(|(packet, _)| (packet.id, packet.body)));
    }
    assert_eq!(written, expected);
    assert!(rx.is_empty());

    for n in 1..=2 {
        tx.try_send(packet(19, vec![n])).unwrap();
    }
    let first = rx.try_recv().unwrap();
    let mut burst = outgoing_burst(first, &mut rx);
    assert_eq!(tx.capacity(), OUTPUT_QUEUE_PACKETS - 1);
    tx.try_send(packet(19, vec![99])).unwrap();
    assert_eq!(burst.next().unwrap().0.body, [1]);
    assert_eq!(tx.capacity(), OUTPUT_QUEUE_PACKETS - 2);
    assert_eq!(burst.next().unwrap().0.body, [2]);
    assert!(burst.next().is_none());
    drop(burst);
    assert_eq!(rx.try_recv().unwrap().body, [99]);
    for _ in 0..OUTPUT_QUEUE_PACKETS {
        tx.try_send(packet(19, vec![])).unwrap();
    }
    assert!(matches!(
        tx.try_send(packet(19, vec![])),
        Err(mpsc::error::TrySendError::Full(_))
    ));
}

async fn connection_io<S, I>(
    mut wsout: S,
    wsin: I,
    mut a: App,
    user_agent: Option<String>,
    browser: Option<Arc<Mutex<diagnostics::Browser>>>,
) where
    S: futures_util::Sink<Message> + Unpin,
    I: futures_util::Stream<Item = std::result::Result<Message, axum::Error>>
        + Send
        + Unpin
        + 'static,
{
    let mut drain = lifecycle::drain::stopping(&a);
    let Ok(_connection) = lifecycle::drain::entry(&a) else {
        return;
    };
    let (tx, mut rx) = mpsc::channel::<Packet>(OUTPUT_QUEUE_PACKETS);
    let (lost, mut lost_rx) = tokio::sync::watch::channel(None);
    // Actor work and output backpressure must not manufacture late, clustered input receipts.
    let mut shutdown = a.shutdown.subscribe();
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(10));
    tokio::pin!(deadline);
    let mut codec = Codec::server();
    let mut session = Session {
        runtime: Some(tokio::runtime::Handle::current()),
        ..Session::default()
    };
    session.diagnostics.user_agent = user_agent;
    let (report_sender, mut report_requests) = mpsc::channel(1);
    if let Some(browser) = &browser {
        browser.lock().expect("browser poisoned").reports = Some(report_sender);
    }
    session.diagnostics.browser = browser;
    let (mut incoming, input_task) = input::receive(wsin, lost.clone(), a.world.clock.clone());
    let mut diagnostics_timer = tokio::time::interval(std::time::Duration::from_secs(30));
    diagnostics_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reconnect_sent = false;
    let mut deferred = None;
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(5));
    let mut audit = crate::audit::Window::new();
    let mut audit_timer = tokio::time::interval(std::time::Duration::from_secs(5));
    audit_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut serial = 0;
    let mut transfers = tokio::time::interval(std::time::Duration::from_millis(250));
    let mut testing_stop = a.testing.as_ref().map(|t| t.stopped.subscribe());
    let mut terminal_drain = false;
    let mut close_reason = CloseReason::Transport;
    macro_rules! send {
        ($message:expr) => {
            send_frame(
                &mut wsout,
                $message,
                &mut lost_rx,
                &mut shutdown,
                session.account.as_ref().and_then(|o| o.cancel.clone()),
                &mut drain,
            )
            .await
            .map_err(|reason| {
                close_reason = reason;
            })
        };
    }
    'connection: loop {
        if lost_rx.borrow().is_some() {
            close_reason = CloseReason::Output;
            break;
        }
        if *shutdown.borrow()
            || drain.has_changed().expect("live admission sender lost")
            || !lifecycle::drain::open(&a)
        {
            close_reason = CloseReason::Shutdown;
            break;
        }
        if session
            .account
            .as_ref()
            .and_then(|o| o.cancel.as_ref())
            .is_some_and(|c| *c.borrow())
        {
            close_reason = CloseReason::Controller;
            break;
        }
        tokio::select! {
            Some(request) = report_requests.recv() => diagnostics::from_session(&a, &session, request).await,
            _=async { match testing_stop.as_mut() { Some(stop) => { if stop.borrow().is_none() { let _ = stop.changed().await; } }, None => std::future::pending::<()>().await } } => {
                let player=session.player;
                let terminal=a.world.directory(move |d|Ok(d.worlds.values().flat_map(|w|w.players.iter()).any(|(id,p)|Some(*id)==player && (!p.character.alive || p.death_pending)))).await;
                match terminal {
                    // Ruffle can discard its queued DEATH frame if this socket closes first.
                    Ok(true) => {
                        terminal_drain=true;testing_stop=None;
                        deadline.as_mut().reset(tokio::time::Instant::now()+std::time::Duration::from_secs(5));
                    }
                    Ok(false) => {tracing::warn!("native test control stopped; closing living game connection");break;}
                    Err(error) => {tracing::error!(%error,"terminal native drain inspection failed");break;}
                }
            },
            event=async { match deferred.take() { Some(event) => Some(event), None => incoming.recv().await } }=>match event {
                Some(Incoming::Command(packet, received, bytes))=>{
                    if incoming.is_closed() { break; }
                    if a.testing.as_ref().is_some_and(|t| t.stopped.borrow().is_some()) { if terminal_drain {continue;} break; }
                    if !session.reconnecting {
                        let id=packet.id;
                        let queue_before=incoming.len();
                        let (mut packets, mut _bytes) = (vec![(packet, received)], vec![bytes]);
                        // Serial world round trips per packet cannot keep up with boss volleys while ticks overrun.
                        while INPUTS.contains(&id) && let Ok(next) = incoming.try_recv() {
                            match next {
                                Incoming::Command(packet, received, bytes) if INPUTS.contains(&packet.id) => { packets.push((packet, received)); _bytes.push(bytes); }
                                other => { deferred = Some(other); break; }
                            }
                        }
                        session.diagnostics.packets_in += packets.len() as u64;
                        for (packet, received) in &packets {
                            session.diagnostics.processed(packet.id);
                            audit.observe(packet, *received);
                        }
                        let handling = std::time::Instant::now();
                        let queued=a.world.clock.now().saturating_duration_since(received);
                        let requests=Arc::new(Mutex::new(crate::performance::Requests::default()));
                        let (cancel,session_player)=(session.account.as_ref().and_then(|o| o.cancel.clone()),session.player);
                        let testing=a.testing.clone();
                        let (mut sent, mut closed)=(Vec::new(), None);
                        let result={
                            let handling=crate::performance::REQUEST.scope(requests.clone(),handle(&mut a,packets,&mut session,&tx,&lost));
                            tokio::pin!(handling);
                            // In-game commands can wait on a lagging world while it keeps queueing updates; loads still reply only after entry.
                            loop { tokio::select!{ biased;
                                result=&mut handling=>break result,
                                Some(packet)=rx.recv(), if session_player.is_some() && closed.is_none() && !reconnect_sent=>{
                                    let (id, queued, sending)=(packet.id, rx.len()+1, std::time::Instant::now());
                                    let nonce=(id==wire::PING && packet.body.len()==4).then(|| i32::from_be_bytes(packet.body[..4].try_into().unwrap()));
                                    let frame=codec.frame(id,packet.body);
                                    if let (Some(testing),Some(player),Some(nonce))=(&testing,session_player,nonce) { testing.note_native_frame(nonce,player,&frame); }
                                    match send_frame(&mut wsout,Message::Binary(frame.into()),&mut lost_rx,&mut shutdown,cancel.clone(),&mut drain).await {
                                        Ok(())=>{
                                            sent.push((id, queued, sending.elapsed(), std::time::Instant::now()));
                                            if id==39 {reconnect_sent=true;deadline.as_mut().reset(tokio::time::Instant::now()+std::time::Duration::from_secs(10));}
                                        }
                                        Err(reason)=>closed=Some(reason),
                                    }
                                },
                            }}
                        };
                        for (id, queued, sending, at) in sent {
                            session.diagnostics.queue_high_water = session.diagnostics.queue_high_water.max(queued);
                            session.diagnostics.packets_out += 1;
                            if let Some(gap)=session.diagnostics.queued_packet_sent(id,at) {
                                tracing::warn!(target:"lag",player=session.player,world=session.diagnostics.world,gap_ms=gap.as_secs_f64()*1000.,"player update stall");
                            }
                            session.diagnostics.max_send_ms = session.diagnostics.max_send_ms.max(sending.as_secs_f64()*1000.0);
                        }
                        if let Some(reason)=closed { close_reason=reason; break 'connection; }
                        session.diagnostics.handled(diagnostics::CommandSample {packet:id,queued,handling:handling.elapsed(),queue_before,queue_after:incoming.len(),failed:result.is_err(),requests:requests.lock().expect("request timings poisoned").clone()});
                        if let Err(e)=result {
                            let rejected = lifecycle::rule_rejection(&e);
                            close_reason=if e.is::<ReplyQueueError>() { CloseReason::Output } else if rejected { CloseReason::Controller } else { e.downcast_ref::<CloseReason>().copied().unwrap_or(CloseReason::Internal) };
                            tracing::error!(account=session.account.as_ref().map(|o|o.id),player=session.player,packet=id,error=%format_args!("{e:#}"),"game command rejected");
                            if e.is::<ReplyQueueError>() { close_reason=CloseReason::Output;break 'connection; }
                            if e.downcast_ref::<CloseReason>() == Some(&CloseReason::Protocol) {
                                close_reason=CloseReason::Protocol;
                                let f=fail(&e.to_string());
                                let _=send!(Message::Binary(codec.frame(f.id,f.body).into()));
                                break 'connection;
                            }
                            if rejected && matches!(id,1|21|37|57) && let Some(player) = session.player {
                                let reason = e.to_string();
                                let closed = a.world.for_player(player).call(move |w| Ok(w.cancel_trade(player, &reason))).await;
                                match closed { Ok(true) => {}, Ok(false) => { let mut out = Writer::new(); out.i32(1).utf(&e.to_string()); if send!(Message::Binary(codec.frame(12,out.0).into())).is_err() {break 'connection;} }, Err(error) => { tracing::error!(%error,"trade rejection notification failed"); break 'connection; } }
                                continue;
                            }
                            if rejected && matches!(id,30|35|65) {
                                let mut o=Writer::new();o.i32(1);
                                if send!(Message::Binary(codec.frame(4,o.0).into())).is_err(){break 'connection;}
                                continue;
                            }
                            let f=fail(&e.to_string());
                            let _=send!(Message::Binary(codec.frame(f.id,f.body).into()));
                            break 'connection;
                        }
                    }
                },
                Some(Incoming::Ping(bytes))=>{if send!(Message::Pong(bytes)).is_err(){break}},
                None=>break,
            },
            _=transfers.tick(),if session.player.is_some() && !session.reconnecting=>{
                let player = session.player.expect("guarded loaded player");
                match automatic_transfer(&a, player).await {
                    Ok(Some(transfer)) => {
                        if transfer.player!=player || !transfer.output.packets.same_channel(&tx) {
                            tracing::error!(player,"automatic transfer recipient differs from owned session");
                            break;
                        }
                        session.player = None;
                        session.reconnecting = true;
                        session.account.take();
                        for packet in transfer_packets(&mut rx, transfer.packet()) {
                            if send!(Message::Binary(codec.frame(packet.id,packet.body).into())).is_err(){break 'connection;}
                            session.diagnostics.packets_out += 1;
                        }
                        reconnect_sent=true;
                        deadline.as_mut().reset(tokio::time::Instant::now()+std::time::Duration::from_secs(10));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::error!(player,%error,"automatic durable transfer failed");
                        let f=fail(&error.to_string());
                        let _=send!(Message::Binary(codec.frame(f.id,f.body).into()));
                        break;
                    }
                }
            },
            _=async {
                match session.account.as_ref().and_then(|o| o.cancel.clone()) {
                    Some(mut cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } }
                    None => std::future::pending::<()>().await,
                }
            }=>{tracing::info!(account=session.account.as_ref().map(|o|o.id),"closing requested game session");break;},
            _=shutdown.changed()=>{close_reason=CloseReason::Shutdown;break;},
            _=drain.changed()=>{close_reason=CloseReason::Shutdown;break;},
            _=lost_rx.changed()=>{close_reason=CloseReason::Output;tracing::warn!(player=session.player,"closing slow game connection before its state diverges");break;},
            _=&mut deadline,if terminal_drain || session.player.is_none() && (!session.reconnecting || reconnect_sent)=>{close_reason=CloseReason::Deadline;tracing::warn!(reconnecting=session.reconnecting,reconnect_sent,terminal_drain,"game selection, reconnect-close or terminal-drain deadline exceeded");break;},
            outgoing=rx.recv()=>{
                let Some(packet)=outgoing else {break};
                for (packet, queued) in outgoing_burst(packet, &mut rx) {
                    let id=packet.id;
                    let reconnect=id==39;
                    session.diagnostics.queue_high_water = session.diagnostics.queue_high_water.max(queued);
                    let nonce = (packet.id==wire::PING && packet.body.len()==4).then(|| i32::from_be_bytes(packet.body[..4].try_into().unwrap()));
                    let frame = codec.frame(packet.id,packet.body);
                    if let (Some(testing),Some(player),Some(nonce)) = (&a.testing,session.player,nonce) { testing.note_native_frame(nonce,player,&frame); }
                    let sending = std::time::Instant::now();
                    let result=send!(Message::Binary(frame.into()));
                    if result.is_err(){break 'connection;}
                    session.diagnostics.packets_out += 1;
                    if let Some(gap)=session.diagnostics.queued_packet_sent(id,std::time::Instant::now()) {
                        tracing::warn!(target:"lag",player=session.player,world=session.diagnostics.world,gap_ms=gap.as_secs_f64()*1000.,"player update stall");
                    }
                    session.diagnostics.max_send_ms = session.diagnostics.max_send_ms.max(sending.elapsed().as_secs_f64()*1000.0);
                    // Ruffle can discard unread TCP bytes when the proxy closes before its next frame.
                    if reconnect {reconnect_sent=true;deadline.as_mut().reset(tokio::time::Instant::now()+std::time::Duration::from_secs(10));break;}
                    if (terminal_drain || session.player.is_none() && (!session.reconnecting || reconnect_sent)) && deadline.is_elapsed()
                        || testing_stop.as_ref().is_some_and(|stop| stop.borrow().is_some()) {break;}
                }
            },
            _=audit_timer.tick()=>{audit.flush(session.account.as_ref().map(|o|o.id),session.player,session.diagnostics.world,false);},
            _=diagnostics_timer.tick(),if session.player.is_some()=>diagnostics::audit_session(&a,&session).await,
            _=ping.tick()=>{if session.account.is_some() && !a.world.clock.paused(){serial+=1;let mut o=Writer::new();o.i32(serial);
                session.diagnostics.sent(serial);
                let packet=Packet{id:wire::PING,body:o.0};
                if send!(Message::Binary(codec.frame(packet.id,packet.body).into())).is_err(){break;}}}
        }
    }
    // The input task closes its queue right after naming a cause, so the loop can see the closed queue first.
    if close_reason == CloseReason::Transport && lost_rx.borrow().is_some() {
        close_reason = CloseReason::Output;
    }
    input_task.abort();
    audit.flush(
        session.account.as_ref().map(|o| o.id),
        session.player,
        session.diagnostics.world,
        true,
    );
    // Publish custody before diagnostics; neither a cancelled socket task nor its sink owns cleanup.
    let cancelled_admission = session
        .admission
        .take()
        .zip(session.account.as_ref().map(|owner| owner.id));
    let dropped_account = session
        .account
        .as_ref()
        .filter(|_| !reconnect_sent && close_reason != CloseReason::Shutdown)
        .map(|owner| owner.id);
    let finalization = session
        .account
        .take()
        .map(|owner| owner.close(&a, close_reason));
    if let Some(id) = session.player {
        let diagnostic = diagnostics::disconnect(
            &a,
            id,
            dropped_account,
            &session.diagnostics,
            serde_json::json!({"reason":close_reason.to_string(),"cause":*lost_rx.borrow(),
            "input_queue_packets":incoming.len(),"output_queue_packets":rx.len(),"last_frame_age_ms":input_task.last_frame_age_ms()}),
        );
        if std::panic::AssertUnwindSafe(diagnostic)
            .catch_unwind()
            .await
            .is_err()
        {
            eprintln!(
                "native disconnect diagnostics panicked; finalization remains owned for avatar={id}"
            );
        }
    }
    if let Some((key, account)) = cancelled_admission
        && let Err(error) = a
            .world
            .directory(move |d| d.cancel_admission(account, key))
            .await
    {
        tracing::error!(account,%error,"disconnected admission cancellation failed");
    }
    if let Some(result) = finalization {
        let result = match result {
            Ok(Some(finalization)) => finalization.wait().await,
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::error!(player=?session.player,error=%error,"disconnect finalization failed");
        }
    }
}
pub(crate) async fn automatic_transfer(
    a: &App,
    id: i32,
) -> Result<Option<crate::world::ForcedTransfer>> {
    let transfer = a.world.directory(move |d| d.forced_transfer(id)).await?;
    if let Some(transfer) = transfer {
        if let Err(error) = depart(a, id).await {
            return a
                .world
                .directory(move |d| {
                    d.cancel_forced_transfer(&transfer);
                    Err(error)
                })
                .await;
        }
        return Ok(Some(transfer));
    }
    Ok(None)
}
pub(crate) async fn depart(a: &App, id: i32) -> Result<()> {
    // Legacy owned adapter continuations retain custody until their Phase2 conversion.
    if lifecycle::nested_operation() {
        return lifecycle::player(a, id, "departure", move |a| async move {
            depart_inner(&a, id).await
        })
        .await;
    }
    if !a
        .owners
        .lock()
        .expect("ownership registry poisoned")
        .values()
        .any(|c| c.matches_avatar(id))
    {
        lifecycle::player(a, id, "departure_binding", |_| async { Ok(()) }).await?;
    }
    lifecycle::finalize(a, id, CloseReason::Controller)?
        .wait()
        .await
}
enum DepartureStep {
    Save(crate::store::Character, Option<Vec<u8>>),
    Progress(crate::store::Character),
    Death(PendingDeath),
    Waiting,
}
async fn depart_inner(a: &App, id: i32) -> Result<()> {
    depart_inner_with_transfer(a, id, None).await.map(|_| ())
}
async fn depart_inner_with_transfer(
    a: &App,
    id: i32,
    key: Option<Vec<u8>>,
) -> Result<DepartureOutcome> {
    a.world
        .for_player(id)
        .call(move |w| w.stop_controller(id))
        .await?;
    a.world
        .directory(move |d| {
            let p = &d.worlds[&d.location(id)?].players[&id];
            ensure!(
                d.worlds
                    .values()
                    .all(|w| w.credit_recipients(p.character.id).is_empty()),
                "causal prerequisites require finalization outside an owned giver operation"
            );
            Ok(())
        })
        .await?;
    refresh_giver_credits(a, id).await?;
    lifecycle::stage(Stage::Reservation);
    let origin = a.world.directory(move |d| d.location(id)).await?;
    loop {
        lifecycle::stage(Stage::Reservation);
        let transfer = key.clone();
        let step = a
            .world
            .directory(move |d| {
                if let Some((ch, transfer)) = d.begin_source_departure(id, transfer)? {
                    return Ok(DepartureStep::Save(ch, transfer));
                }
                let scope = d.location(id)?;
                let w = d.worlds.get_mut(&scope).unwrap();
                // Departure already owns this generation, so the collector cannot admit its prerequisites.
                if let Some((_, snapshot)) =
                    w.pending_progress_where(|player, _| player == id).pop()
                {
                    return Ok(DepartureStep::Progress(snapshot));
                }
                if let Some(death) = w.pending_deaths_where(|player, _| player == id).pop() {
                    return Ok(DepartureStep::Death(death));
                }
                Ok(DepartureStep::Waiting)
            })
            .await?;
        let (ch, transfer) = match step {
            DepartureStep::Progress(snapshot) => {
                persist_progress_inner(a, id, snapshot).await?;
                continue;
            }
            DepartureStep::Death(death) => {
                persist_death_inner(a, death).await?;
                continue;
            }
            DepartureStep::Waiting => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                continue;
            }
            DepartureStep::Save(ch, transfer) => (ch, transfer),
        };
        let retirement = lifecycle::retirement(a, ch.account, id)?;
        lifecycle::stage(Stage::Store);
        let snapshot = ch.clone();
        let result = if ch.alive {
            a.store
                .progress(ch)
                .await
                .context("departure persistence failed")
        } else {
            Ok(())
        };
        lifecycle::stage(Stage::Publication);
        let outcome = a
            .world
            .directory(move |d| {
                let scope = d.location(id)?;
                d.worlds.get_mut(&scope).unwrap().committed(id, result)?;
                d.finish_source_departure(id, snapshot, transfer)
            })
            .await?;
        lifecycle::stage(Stage::Retirement);
        retirement()?;
        a.world
            .directory(move |d| {
                d.realm_departed(origin, id);
                Ok(())
            })
            .await?;
        lifecycle::stage(Stage::Settled);
        return Ok(outcome);
    }
}
#[derive(Deserialize)]
struct BotCreate {
    guid: String,
    world: i32,
}
async fn bot_create(
    State(a): State<App>,
    headers: HeaderMap,
    Json(input): Json<BotCreate>,
) -> Response {
    let result: Result<serde_json::Value> = async {
        control(&a, &headers)?;
        let acc = a.store.list(input.guid).await?;
        let mut owner = a.claim(acc.id)?;
        let account = acc.id;
        lifecycle::account(&a, vec![account], "script_entry", move |a| async move {
            owner.arm_cleanup(&a, tokio::runtime::Handle::current());
            lifecycle::stage(Stage::Store);
            let ch = if acc.characters.is_empty() {
                a.store.create(acc.id, a.content.get(WIZARD)?).await?
            } else {
                ensure!(acc.characters.len() == 1, "unexpected character count");
                acc.characters[0].clone()
            };
            let bind = lifecycle::binding(&a, acc.id)?;
            lifecycle::stage(Stage::Reservation);
            let (destination, entry_hold) = a
                .world
                .directory(move |d| {
                    let destination = d.entry(input.world, acc.id)?;
                    Ok((destination, d.hold_initial_entry(destination)?))
                })
                .await?;
            lifecycle::stage(Stage::Store);
            let presentation = a.store.presentation(acc.id).await?;
            let legendary = a.store.is_legend(acc.id).await?;
            lifecycle::stage(Stage::Publication);
            let id = a
                .world
                .in_world(destination)
                .call(move |w| {
                    let id = w.enter_at(ch, None, None, presentation, legendary)?;
                    bind(id)?;
                    drop(entry_hold);
                    Ok(id)
                })
                .await?;
            let mut bots = a.bots.lock().expect("bot ownership registry poisoned");
            ensure!(
                !bots.contains_key(&id),
                "script avatar already has a controller owner"
            );
            owner.publish_script(id)?;
            bots.insert(id, owner);
            lifecycle::stage(Stage::Settled);
            Ok(id)
        })
        .await
        .map(|id| serde_json::json!({"player":id}))
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(e),
    }
}
fn control(a: &App, headers: &HeaderMap) -> Result<()> {
    ensure!(
        !*a.shutdown.borrow() && lifecycle::drain::open(a),
        "server admission is frozen"
    );
    let token = a.control.as_ref().context("script control is disabled")?;
    ensure!(
        headers.get("authorization").and_then(|v| v.to_str().ok())
            == Some(format!("Bearer {token}").as_str()),
        "invalid control token"
    );
    Ok(())
}
#[derive(Deserialize)]
struct BotCommand {
    player: i32,
    action: Action,
}
async fn bot_action(
    State(a): State<App>,
    headers: HeaderMap,
    Json(input): Json<BotCommand>,
) -> Response {
    let result: Result<serde_json::Value> = async {
        control(&a, &headers)?;
        let id = input.player;
        inventory(&a, id, move |w| w.action(id, input.action)).await??;
        a.world.for_player(id).call(move |w| w.observe(id)).await
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(e),
    }
}
#[derive(Deserialize)]
struct BotTrade {
    player: i32,
    action: TradeAction,
}
async fn bot_trade(
    State(a): State<App>,
    headers: HeaderMap,
    Json(input): Json<BotTrade>,
) -> Response {
    let result: Result<serde_json::Value> = async {
        control(&a, &headers)?;
        let id = input.player;
        lifecycle::player(&a, id, "trade", move |a| async move {
            lifecycle::stage(Stage::Reservation);
            let prepared = a
                .world
                .for_player(id)
                .call(move |w| Ok(w.script_trade(id, input.action)))
                .await?;
            match prepared {
                Ok(Some(plan)) => persist_trade(&a, plan).await,
                Ok(None) => Ok(()),
                Err(error) => {
                    if lifecycle::rule_rejection(&error) {
                        lifecycle::stage(Stage::Rejected);
                    }
                    Err(error)
                }
            }
        })
        .await?;
        a.world.for_player(id).call(move |w| w.observe(id)).await
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(e),
    }
}
#[derive(Deserialize)]
struct ScriptStep {
    at_ms: u64,
    action: Option<Action>,
}
#[derive(Deserialize)]
struct Script {
    player: i32,
    steps: Vec<ScriptStep>,
}
async fn script(State(a): State<App>, headers: HeaderMap, Json(input): Json<Script>) -> Response {
    let result: Result<Vec<serde_json::Value>> = async {
        control(&a, &headers)?;
        ensure!(
            !input.steps.is_empty() && input.steps.len() <= 512,
            "script needs 1–512 steps"
        );
        let mut previous = 0;
        for s in &input.steps {
            ensure!(
                s.at_ms >= previous && s.at_ms <= 120000,
                "script times must be ordered and at most 120 seconds"
            );
            previous = s.at_ms;
        }
        let start = tokio::time::Instant::now();
        let mut shutdown=a.shutdown.subscribe();
        let mut drain=lifecycle::drain::stopping(&a);
        let mut frames = Vec::new();
        for step in input.steps {
            tokio::select!{_=tokio::time::sleep_until(start+std::time::Duration::from_millis(step.at_ms))=>{},_=shutdown.changed()=>bail!("server is shutting down"),_=drain.changed()=>bail!("server admission is frozen")};
            let id = input.player;
            if let Some(action) = step.action {
                inventory(&a, id, move |w| w.action(id, action)).await??;
            }
            frames.push(a.world.for_player(id).call(move |w| w.observe(id)).await?);
        }
        Ok(frames)
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(e),
    }
}
#[derive(Deserialize)]
struct MapView {
    player: Option<i32>,
}
async fn map(State(a): State<App>, headers: HeaderMap, Query(view): Query<MapView>) -> Response {
    let world = match view.player {
        Some(id) => a.world.for_player(id),
        None => a.world.in_world(-1),
    };
    let result: Result<Vec<u8>> = async {
        control(&a, &headers)?;
        world.call(move |w| w.inspect_map(view.player)).await
    }
    .await;
    match result {
        Ok(v) => ([(axum::http::header::CONTENT_TYPE, "application/json")], v).into_response(),
        Err(e) => error(e),
    }
}
#[derive(Deserialize)]
struct BotPlayer {
    player: i32,
}
async fn observe(
    State(a): State<App>,
    headers: HeaderMap,
    Json(input): Json<BotPlayer>,
) -> Response {
    let result: Result<serde_json::Value> = async {
        control(&a, &headers)?;
        a.world
            .directory(move |d| {
                let scope = d.location(input.player)?;
                let mut frame = d.worlds[&scope].observe(input.player)?;
                frame["player_view"] = serde_json::to_value(d.player_view(input.player)?)?;
                Ok(frame)
            })
            .await
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(e),
    }
}
async fn bot_leave(
    State(a): State<App>,
    headers: HeaderMap,
    Json(input): Json<BotPlayer>,
) -> Response {
    let result: Result<()> = async {
        control(&a, &headers)?;
        if let Some(finalization) = close_script(&a, input.player)? {
            finalization.wait().await?;
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => Json(serde_json::json!({"saved":true})).into_response(),
        Err(e) => error(e),
    }
}
fn close_script(a: &App, player: i32) -> Result<Option<lifecycle::Finalized>> {
    // Serialize map custody with registry publication, so a duplicate cannot see neither.
    let mut bots = a.bots.lock().expect("bot ownership registry poisoned");
    match bots.remove(&player) {
        Some(owner) => owner.close(a, CloseReason::Controller),
        None => lifecycle::join_script(a, player).map(Some),
    }
}
fn close_scripts(a: &App) -> Result<Vec<lifecycle::Finalized>> {
    let mut bots = a.bots.lock().expect("bot ownership registry poisoned");
    let mut completions = lifecycle::script_finalizations(a);
    for id in bots.keys().copied().collect::<Vec<_>>() {
        if let Some(completion) = bots
            .remove(&id)
            .expect("script owner")
            .close(a, CloseReason::Shutdown)?
        {
            completions.push(completion);
        }
    }
    Ok(completions)
}

pub(crate) async fn reconcile_world_origins(
    store: &Store,
    world: &Handle,
    census: Vec<String>,
) -> Result<Vec<(String, String)>> {
    let candidates = store.lost_world_candidates(census).await?;
    let absent = world
        .directory(move |d| Ok(d.confirm_lost_journal_origins(candidates)))
        .await?;
    store.reconcile_confirmed_lost_events(absent).await
}
/// Runs about once a minute, or again next tick while a full batch shows a backlog.
async fn journal_maintenance(
    a: &App,
    live: Vec<String>,
    ids: Vec<String>,
) -> Result<Vec<(String, String)>> {
    static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now = i64::try_from(std::time::UNIX_EPOCH.elapsed()?.as_secs())?;
    if now < NEXT.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    NEXT.store(now + 60, std::sync::atomic::Ordering::Relaxed);
    let reconciled = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        reconcile_world_origins(&a.store, &a.world, live.clone()),
    )
    .await
    .with_context(|| format!("Store reconciliation deadline unresolved; original live journal events={ids:?} retained"))??;
    match prune_journal_history(a, live, ids, now).await {
        Ok(backlog) if backlog || reconciled.len() >= 8 => {
            NEXT.store(now, std::sync::atomic::Ordering::Relaxed)
        }
        Ok(_) => {}
        Err(error) => {
            tracing::error!(error=%format_args!("{error:#}"),"journal retention failed; history retained")
        }
    }
    Ok(reconciled)
}
// Deploy rehearsals require a copied Store to survive a shadow run unchanged, bounded by update.py's SHADOW_READINESS_SECONDS plus its 20 s stop.
const JOURNAL_RETENTION_GRACE: std::time::Duration = std::time::Duration::from_secs(300);
/// Returns whether a full batch shows a remaining backlog.
async fn prune_journal_history(
    a: &App,
    live: Vec<String>,
    ids: Vec<String>,
    now: i64,
) -> Result<bool> {
    if a.started.elapsed() < JOURNAL_RETENTION_GRACE {
        return Ok(false);
    }
    let compacted = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        a.store.compact_settled_world_events(ids.clone()),
    )
    .await
    .context("journal compaction Store timeout; payloads retained")??;
    let (pruned, _) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        a.store.prune_settled_world_events(live, ids, now),
    )
    .await
    .context("journal retention Store timeout; history retained")??;
    Ok(pruned.max(compacted) >= crate::store::world_events::JOURNAL_PRUNE_BATCH)
}
enum PendingPlayerWork {
    InventoryCommand,
    Trade { key: i32, players: [i32; 2] },
    Progress(Box<crate::store::Character>),
}

async fn persist_queued_inventory_command(a: &App, id: i32) -> Result<()> {
    if let Some(plan) = a
        .world
        .for_player(id)
        .call(move |w| w.next_queued_inventory_command(id))
        .await?
    {
        persist(a, plan).await?;
    }
    Ok(())
}

/// Returns whether queued inventory work or terminal events were serviced, so the caller can poll again promptly.
pub(crate) async fn persistence_tick(a: &App) -> Result<bool> {
    let mut serviced_inventory = false;
    // Commit progress across worlds before death settlement so causal recipients stay durable.
    for world in a.world.worlds() {
        let app = a.clone();
        let Some(work) = world
            .registered_world(move |world| {
                let mut work = Vec::new();
                for (id, account) in world.ready_inventory_players() {
                    if let Some(guard) =
                        lifecycle::reserve_player(&app, account, id, "queued_inventory")?
                    {
                        work.push((guard, id, PendingPlayerWork::InventoryCommand));
                    }
                }
                for (key, owners) in world.ready_queued_trades() {
                    if let Some(guard) = lifecycle::reserve_players(&app, owners, "queued_trade")? {
                        let players = owners.map(|(_, player)| player);
                        work.push((guard, players[0], PendingPlayerWork::Trade { key, players }));
                    }
                }
                let mut owned = BTreeMap::new();
                let mut failure = None;
                let plans = world.pending_progress_where(|id, account| {
                    match lifecycle::reserve_player(&app, account, id, "progress") {
                        Ok(Some(guard)) => {
                            owned.insert(id, guard);
                            true
                        }
                        Ok(None) => false,
                        Err(error) => {
                            failure = Some(error);
                            false
                        }
                    }
                });
                if let Some(error) = failure {
                    return Err(error);
                }
                work.extend(plans.into_iter().map(|(id, snapshot)| {
                    (
                        owned.remove(&id).expect("reserved progress owner"),
                        id,
                        PendingPlayerWork::Progress(Box::new(snapshot)),
                    )
                }));
                Ok(work)
            })
            .await?
        else {
            continue;
        };
        serviced_inventory |= work
            .iter()
            .any(|(_, _, work)| !matches!(work, PendingPlayerWork::Progress(_)));
        // Every plan already holds its account; serial completion makes native input wait for unrelated saves.
        futures_util::future::join_all(work.into_iter().map(|(guard, id, work)| async move {
            if let Err(error) = lifecycle::complete(guard, move |a| async move {
                match work {
                    PendingPlayerWork::InventoryCommand => persist_queued_inventory_command(&a, id).await,
                    PendingPlayerWork::Trade { key, players } => {
                        if let Some(plan) = a.world.for_player(id)
                            .call(move |w| Ok(w.reserve_queued_trade(key, players))).await?
                        {
                            persist_trade(&a, plan).await?;
                        }
                        Ok(())
                    }
                    PendingPlayerWork::Progress(snapshot) => persist_progress_inner(&a, id, *snapshot).await,
                }
            })
            .await
            {
                tracing::error!(player=id,error=%format_args!("{error:#}"),"pending player work completion failed");
            }
        }))
        .await;
    }
    let mut live = Vec::new();
    let mut ids = a.world.directory(|d| Ok(d.inventory_journal_ids())).await?;
    for world in a.world.worlds() {
        if let Some((id, events)) = world
            .registered_world(|w| Ok((w.world_instance(), w.terminal_journal_ids())))
            .await?
        {
            live.push(id);
            ids.extend(events);
        }
    }
    let reconciled = journal_maintenance(a, live, ids).await?;
    a.world
        .directory(move |d| {
            d.retire_lost_inventory_events(reconciled.into_iter().map(|(id, _)| id).collect())
        })
        .await?;
    let retries = a.world.directory(|d| Ok(d.inventory_retries())).await?;
    for (plan, event) in retries {
        let id = event.id.clone();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            persist_journaled_inventory(a, plan, event),
        )
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::error!(event=%id,error=%format_args!("{error:#}"),"inventory event reconciliation retained original plan")
            }
            Err(error) => {
                tracing::error!(event=%id,%error,"inventory event Store timeout; original plan retained")
            }
        }
    }
    let worlds = a.world.worlds();
    let due = futures_util::future::join_all(
        worlds
            .iter()
            .map(|world| world.registered_world(|w| Ok(w.due_terminal_events()))),
    )
    .await;
    let mut owners = Vec::new();
    let mut batch = Vec::new();
    for (world, events) in worlds.iter().zip(due) {
        for event in events?.unwrap_or_default() {
            owners.push(world.clone());
            batch.push(event);
        }
    }
    let drained = !batch.is_empty();
    if drained {
        match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            a.store.coordinate_terminals(batch),
        )
        .await
        {
            Ok(Ok(outcomes)) => {
                futures_util::future::join_all(outcomes.into_iter().zip(owners).map(|((id, record), world)| async move {
                    let result = match record {
                        Ok(record) => world.call(move |w| w.finish_terminal_event(record)).await,
                        Err(error) => Err(error),
                    };
                    if let Err(error) = result {
                        tracing::error!(event=%id,error=%format_args!("{error:#}"),"terminal event retained for same-key reconciliation; no publication/reroll/refund");
                    }
                }))
                .await;
            }
            Ok(Err(error)) => {
                tracing::error!(error=%format_args!("{error:#}"),"terminal batch Store failure; original plans retained, no publication/reroll/refund")
            }
            Err(error) => {
                tracing::error!(%error,"terminal batch Store timeout; original plans retained, no publication/reroll/refund")
            }
        }
    }
    for world in worlds {
        let Some(ids) = world
            .registered_world(|w| Ok(w.terminal_publications()))
            .await?
        else {
            continue;
        };
        futures_util::future::join_all(ids.into_iter().map(|id| {
            let world = &world;
            async move {
            let diagnostic = id.clone();
            let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                let record = a
                    .store
                    .world_event(id.clone())
                    .await?
                    .context("native terminal publication lost durable event")?;
                a.store.publish_world_event(record.event).await?;
                world
                    .call(move |w| {
                        w.acknowledge_terminal_publication(id);
                        Ok(())
                    })
                    .await
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::error!(event=%diagnostic,error=%format_args!("{error:#}"),"terminal publication acknowledgement retained")
                }
                Err(error) => {
                    tracing::error!(event=%diagnostic,%error,"terminal publication acknowledgement Store timeout; original intent retained")
                }
            }
            }
        }))
        .await;
        let Some(events) = world.registered_world(|w| Ok(w.delivery_batch())).await? else {
            continue;
        };
        // Serial world round trips per live bag starve the next terminal receipt under sustained kills.
        // Fetch independently, then publish in the original event order under one world loan.
        let deliveries = futures_util::future::join_all(events.into_iter().map(|mut attempt| async move {
            let event = &attempt.event;
            let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                let expiry = std::mem::take(&mut attempt.expiry);
                if !expiry.is_empty() {
                    a.store.expire_world_entitlements(event.clone(), expiry).await?;
                }
                a.store.unpicked_entitlements(event.clone()).await
            }).await;
            match result {
                Ok(Ok(rows)) => Some((attempt, rows)),
                Ok(Err(error)) => {
                    tracing::error!(event=%event.id,error=%format_args!("{error:#}"),"entitlement delivery retains exact suffix");
                    None
                }
                Err(error) => {
                    tracing::error!(event=%event.id,%error,"entitlement delivery Store timeout; exact suffix retained");
                    None
                }
            }
        })).await;
        if deliveries.iter().any(Option::is_some) {
            world.registered_world(move |w| {
                for (attempt, rows) in deliveries.into_iter().flatten() {
                    let id = attempt.event.id.clone();
                    if let Err(error) = w.publish_delivery(attempt, rows) {
                        tracing::error!(event=%id,error=%format_args!("{error:#}"),"entitlement delivery retains exact suffix");
                    }
                }
                Ok(())
            }).await?;
        }
    }
    let mut dying = Vec::new();
    for world in a.world.worlds() {
        let app = a.clone();
        if let Some(candidates) = world
            .registered_world(move |world| {
                let mut candidates = Vec::new();
                for (id, p) in world
                    .players
                    .iter()
                    .filter(|(_, p)| p.death_pending && !p.death_started)
                {
                    if lifecycle::collector_death_candidate(&app, p.character.account, *id)? {
                        candidates.push(*id);
                    }
                }
                Ok(candidates)
            })
            .await?
        {
            dying.extend(candidates);
        }
    }
    let mut held = std::collections::BTreeSet::new();
    for id in dying {
        if settle_giver_credits(a, id).await? {
            refresh_giver_credits(a, id).await?;
        } else {
            held.insert(id);
        }
    }
    for world in a.world.worlds() {
        let app = a.clone();
        let held = held.clone();
        let Some(pending) = world
            .registered_world(move |world| {
                let mut owned = BTreeMap::new();
                let mut failure = None;
                let plans = world.pending_deaths_where(|id, account| {
                    if held.contains(&id) {
                        return false;
                    }
                    match lifecycle::reserve_player(&app, account, id, "death") {
                        Ok(Some(guard)) => {
                            owned.insert(id, guard);
                            true
                        }
                        Ok(None) => false,
                        Err(error) => {
                            failure = Some(error);
                            false
                        }
                    }
                });
                if let Some(error) = failure {
                    return Err(error);
                }
                Ok(plans
                    .into_iter()
                    .map(|death| {
                        (
                            owned.remove(&death.player).expect("reserved death owner"),
                            death,
                        )
                    })
                    .collect::<Vec<_>>())
            })
            .await?
        else {
            continue;
        };
        for (guard, death) in pending {
            let id = death.player;
            if let Err(error) = lifecycle::complete(guard, move |a| async move {
                persist_death_inner(&a, death).await
            })
            .await
            {
                tracing::error!(player=id,error=%format_args!("{error:#}"),"death completion failed");
            }
        }
    }
    Ok(drained || serviced_inventory)
}
fn client_assets(client: &std::path::Path) -> Router<App> {
    let mut router = Router::new();
    for (route, file) in [
        ("/", "index.html"),
        ("/index.html", "index.html"),
        ("/launcher.js", "launcher.js"),
        ("/draw.html", "draw.html"),
        ("/native-texture-editor.swf", "native-texture-editor.swf"),
    ] {
        router = router.route_service(
            route,
            tower_http::services::ServeFile::new(client.join(file)),
        );
    }
    router.nest_service(
        "/vendor",
        tower_http::services::ServeDir::new(client.join("vendor")),
    )
}

fn drop_rates<S: Clone + Send + Sync + 'static>(
    game: &crate::content::game::GameData,
    revision: Option<&str>,
) -> Result<axum::routing::MethodRouter<S>> {
    let drops = axum::body::Bytes::from(serde_json::to_vec(&crate::loot::catalogue::snapshot(
        game, revision,
    )?)?);
    Ok(get(move || {
        let body = drops.clone();
        async move {
            (
                [
                    ("content-type", "application/json"),
                    ("cache-control", "no-cache"),
                ],
                body,
            )
        }
    }))
}

fn routes(a: &App, client: PathBuf) -> Router {
    let app = Router::new()
        .route(
            "/legacy-api/picture/save",
            post(pictures::save).layer(DefaultBodyLimit::max(24 * 1024)),
        )
        .route(
            "/legacy-api/picture/get",
            post(pictures::get_picture).layer(DefaultBodyLimit::max(2048)),
        )
        .route(
            "/legacy-api/picture/{operation}",
            post(pictures::request).layer(DefaultBodyLimit::max(2048)),
        )
        .route("/legacy-api/char/list", post(chars))
        .route("/legacy-api/native-char/list", post(native_chars))
        .route("/legacy-api/native-char/fame", post(fame))
        .route("/legacy-api/native-char/delete", post(delete_character))
        .route("/legacy-api/char/fame", post(fame))
        .route("/legacy-api/char/delete", post(delete_character))
        .route("/legacy-api/account/{operation}", post(account_request))
        .route("/legacy-api/fame/list", post(legends))
        .route("/legacy-api/guild/{operation}", post(guilds::request))
        .nest_service("/sfx", tower_http::services::ServeDir::new(a.sfx.clone()))
        .route("/client.swf", get(swf))
        .route("/crossdomain.xml", get(native::http_policy))
        .route("/game", get(websocket))
        .route(
            "/api/diagnostics/{key}",
            post(diagnostics::browser_sample).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/client-load",
            post(diagnostics::client_load).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/bug-reports/{id}/diagnostics.json",
            get(diagnostics::attachment),
        )
        .route(
            "/api/diagnostics/{key}/report",
            post(diagnostics::submit).layer(DefaultBodyLimit::max(1_500_000)),
        )
        .route("/api/bug-reports/{id}/status", get(diagnostics::status))
        .route(
            "/api/bug-reports/{id}/screenshot.png",
            get(diagnostics::screenshot),
        )
        .route("/internal/discord/bugs", get(diagnostics::pending))
        .route("/internal/discord/bugs/{id}", post(diagnostics::receipt))
        .route("/api/updates", get(updates::feed))
        .route(
            "/internal/discord/updates",
            post(updates::sync).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route(
            "/api/drop-rates",
            drop_rates(
                a.content
                    .game
                    .as_deref()
                    .expect("startup requires owning GameData"),
                a.diagnostics.source_revision.as_deref(),
            )
            .expect("validated source-derived loot facts"),
        )
        .route("/api/hiscores", get(hiscores))
        .route("/api/collection/{account}", get(collection))
        .route("/api/graveyard", get(graveyard))
        .route("/internal/discord/announce", post(discord_announce))
        .route("/internal/discord/link", post(discord_link))
        .route("/internal/discord/link/start", post(browser_link::issue))
        .route("/internal/discord/link/status", post(browser_link::status))
        .route("/internal/discord/unlink", post(browser_link::unlink))
        .route("/api/account/browser", post(browser_link::browser))
        .route("/api/account/browser/close", post(browser_link::close))
        .route("/api/account/link/start", post(browser_link::start))
        .route("/api/account/link/complete", post(browser_link::complete))
        .route("/api/account/link/callback", get(browser_link::callback))
        .route("/internal/discord/gold", post(discord_gold))
        .route(
            "/internal/discord/realm-close/give",
            post(discord_give_realm_close),
        )
        .route("/internal/discord/close-realm", post(discord_close_realm))
        .route("/internal/discord/realm-liches", post(discord_realm_liches))
        .route("/internal/discord/realm-events", post(discord_realm_events))
        .route("/internal/discord/deaths", post(discord_deaths))
        .route("/internal/discord/kick", post(discord_kick))
        .route(
            "/internal/moderation/cheat-kick",
            post(moderation::cheat_kick),
        )
        .route("/internal/moderation/overlaps", post(moderation::overlaps))
        .route("/internal/discord/recover", post(discord_recover))
        .route("/api/account/recover", post(reset_password))
        .route("/api/account/verify-email", post(email::confirm));
    app.route("/dev/testing", post(testing::command))
        .route("/dev/join", post(bot_create))
        .route("/dev/action", post(bot_action))
        .route("/dev/trade", post(bot_trade))
        .route("/dev/script", post(script))
        .route("/dev/map", get(map))
        .route("/dev/observe", post(observe))
        .route("/dev/leave", post(bot_leave))
        .route_layer(axum::middleware::from_fn_with_state(
            a.clone(),
            lifecycle::drain::http_entry,
        ))
        .merge(account_export::routes(a))
        .merge(lifecycle::drain::routes())
        .route("/health", get(health))
        .route("/realmdex/stats", get(realmdex_stats))
        .route("/api/bots", get(crate::bots::cctv::list))
        .route("/api/bots/{name}/socket", get(bot_view::socket))
        .route("/api/bots/{name}/control", get(bot_view::control::socket))
        .route(
            "/api/bots/views/{view}/socket",
            get(bot_view::control::data),
        )
        .route(
            "/api/bots/{name}/perspective/{target}",
            get(bot_view::perspective::get),
        )
        .route_service(
            "/api/bots/{name}/view",
            tower_http::services::ServeFile::new(client.join("spectator.html")),
        )
        .route_service(
            "/api/bots/spectator.js",
            tower_http::services::ServeFile::new(client.join("spectator.js")),
        )
        .route_service(
            "/api/bots/client.swf",
            tower_http::services::ServeFile::new(client.join("spectator.swf")),
        )
        .route("/api/bots/{name}/stream", get(crate::bots::cctv::stream))
        .route(
            "/internal/discord/critical-incident",
            get(critical_incident),
        )
        .merge(client_assets(&client))
        .layer(DefaultBodyLimit::max(1_048_576))
        .with_state(a.clone())
}

mod desktop;

pub async fn serve(a: App, bind: SocketAddr, client: PathBuf, desktop: bool) -> Result<()> {
    crate::audit::record(
        "start",
        serde_json::json!({"revision":a.diagnostics.source_revision,"binary_sha256":a.diagnostics.binary_sha256,"prepared":a.testing.is_some()}),
    );
    let mut audit_shutdown = a.shutdown.subscribe();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = timer.tick() => crate::audit::record("heartbeat", serde_json::json!({})),
                _ = audit_shutdown.changed() => break,
            }
        }
    });
    let deaths = a.clone();
    a.world.supervisor.spawn("persistence", async move {
        let mut drained = false;
        loop {
            // Staged terminals hold world permits until their receipt, so drain them promptly but still yield.
            tokio::time::sleep(std::time::Duration::from_millis(if drained {
                5
            } else {
                50
            }))
            .await;
            drained = persistence_tick(&deaths).await?;
        }
    });
    // Deploy rehearsals send SIGTERM as soon as /health answers.
    #[cfg(not(windows))]
    let signal = shutdown_signal()?;
    #[cfg(windows)]
    let signal = async move {
        if desktop {
            // GUI-owned children need no console handler; their parent pipe owns shutdown.
            std::future::pending::<Result<()>>().await
        } else {
            shutdown_signal()?.await
        }
    };
    let parent = desktop.then(desktop::shutdown).transpose()?;
    let stop_requested = async move {
        match parent {
            Some(parent) => tokio::select! { result = signal => result, result = parent => result },
            None => signal.await,
        }
    };
    let listener = tokio::net::TcpListener::bind(bind).await.with_context(|| {
        format!("cannot listen on {bind}; another server may already use this port. Stop it and rerun ./run.sh")
    })?;
    let native = match &a.native {
        Some(config) => Some(
            tokio::net::TcpListener::bind(config.bind)
                .await
                .with_context(|| format!("cannot listen on native game address {}", config.bind))?,
        ),
        None => None,
    };
    if a.shore_bots {
        crate::bots::start(&a).await?;
    }
    let app = routes(&a, client);
    tracing::info!(address=%bind,origin=%a.origin,max_players=a.max_players,behind_proxy=a.behind_proxy,"game frontdoor listening");
    if !a.behind_proxy {
        eprintln!(
            "\nLocal server ready. Open: http://{bind}/\nLogs: the terminal and .local/server.log\n"
        );
    }
    let shutdown = a.clone();
    let failure = Arc::new(Mutex::new(None));
    let report = failure.clone();
    let (stopped, stop) = tokio::sync::watch::channel(false);
    let serving = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let result = drain_shutdown(&shutdown, stop_requested).await;
        if let Err(e) = result {
            tracing::error!(error=%e,"shutdown failed");
            *report.lock().expect("shutdown report poisoned") = Some(e);
        }
        stopped.send_replace(true);
    });
    supervise_serving(
        &a,
        async {
            match native {
                Some(listener) => {
                    tokio::try_join!(async { serving.await }, native::serve(a.clone(), listener))
                        .map(|_| ())
                }
                None => serving.await,
            }
        },
        &failure,
        stop,
    )
    .await
}
async fn drain_shutdown(a: &App, stop: impl Future<Output = Result<()>>) -> Result<()> {
    let request = stop.await;
    tracing::info!("saving active characters before shutdown");
    lifecycle::drain::prepare(a);
    a.shutdown.send_replace(true);
    lifecycle::drain::terminate(a).await?;
    request?;
    tracing::info!("shutdown persistence complete");
    Ok(())
}

async fn supervise_serving(
    a: &App,
    serving: impl std::future::Future<Output = std::io::Result<()>>,
    failure: &Mutex<Option<anyhow::Error>>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let (result, critical) = tokio::select! {
        incident = a.world.supervisor.failed() => {
            a.shutdown.send_replace(true);
            (Err(anyhow::anyhow!("critical {} worker {}; incident={}", incident.component, incident.failure, incident.id)), true)
        },
        result = serving => (result.map_err(anyhow::Error::from), false),
        _ = async { let _ = stop.changed().await; tokio::time::sleep(std::time::Duration::from_secs(1)).await; } => {
            (Err(anyhow::anyhow!("HTTP shutdown deadline exceeded")), false)
        }
    };
    let failure = failure.lock().expect("shutdown report poisoned").take();
    if let Some(error) = failure {
        // A second incident would replace the original critical diagnostic.
        if critical {
            let cause = result.expect_err("critical termination cannot succeed");
            return Err(error.context(format!("concurrent shutdown failure: {cause:#}")));
        }
        return failed_shutdown(a, error).await;
    }
    result
}
async fn failed_shutdown(a: &App, error: anyhow::Error) -> Result<()> {
    a.world
        .supervisor
        .failure("shutdown", anyhow::anyhow!("{error:#}"));
    a.world.supervisor.failed().await;
    Err(error)
}
#[cfg(unix)]
fn shutdown_signal() -> Result<impl std::future::Future<Output = Result<()>>> {
    use tokio::signal::unix::{SignalKind, signal};
    let (mut term, mut interrupt) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    );
    Ok(async move {
        tokio::select! {_=term.recv()=>{},_=interrupt.recv()=>{}};
        Ok(())
    })
}
#[cfg(not(unix))]
fn shutdown_signal() -> Result<impl std::future::Future<Output = Result<()>>> {
    Ok(async { Ok(tokio::signal::ctrl_c().await?) })
}

#[cfg(test)]
mod journal_retention_tests;
#[cfg(test)]
mod lifecycle_finalize_tests;
#[cfg(test)]
mod lock_command_tests;
#[cfg(test)]
mod portal_reach_tests;
