use super::*;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

mod market;
pub(super) use market::{market_wording, private_offer};

// Room-wide publication throttling is not evidence of what a particular bot heard.
#[derive(Default)]
pub(super) struct PublicSpeech {
    recent: VecDeque<(i32, u64, String)>,
}
impl PublicSpeech {
    pub fn repeated(&self, world: i32, now: u64, text: &str) -> bool {
        self.recent.iter().any(|(room, at, old)| {
            *room == world
                && now.saturating_sub(*at) < 90_000
                && old.eq_ignore_ascii_case(text.trim())
        })
    }
    pub fn record(&mut self, world: i32, now: u64, text: &str) {
        self.recent.push_back((world, now, text.trim().into()));
        while self.recent.len() > 32 {
            self.recent.pop_front();
        }
    }
}

fn publication_at(created: Instant, profile: Profile, incoming: &str) -> Instant {
    let slot = persona::seed(profile.name) % 20;
    // Keep speaker phasing, but let the real composer account for outgoing typing time.
    created
        + Duration::from_millis(
            750 + slot * 60 + profile.reaction * 5 + incoming.chars().count().min(80) as u64 * 5,
        )
}

pub const MODEL: &str = "nvidia/nemotron-3.5-lightning-free";
const ENDPOINT: &str = "https://ai-gateway.vercel.sh/v1/chat/completions";
const DEADLINE: Duration = Duration::from_secs(8);
pub(super) const LEFT: &str = "speaker_left_perception";
/// How long a person's line stays worth an answer.
pub(super) const PATIENCE: Duration = Duration::from_secs(15);
fn reply_schema(payload: &Value) -> Value {
    let market_generation = payload["market_generation"] == true;
    let reply_limit = if market_generation || payload["market_translation"] == true {
        128
    } else {
        90
    };
    json!({"type":"object","properties":{
            "intent":{"type":"string","enum":payload["allowed_intents"],"description":if market_generation {"The sole allowed market intent."} else {"The choice you make."}},
            "reply":{"type":"string","maxLength":reply_limit,"description":if market_generation {"Three reusable templates separated by |, keeping literal {give}, {want}, @{name} slots. Never substitute items or names."} else {"What you type in chat; empty only when silent."}}},"required":["intent","reply"],"additionalProperties":false})
}

fn invitation(text: &str, name: &str) -> bool {
    let prefix = format!("{name}, ");
    text.strip_prefix(&prefix)
        .is_some_and(|question| question.contains('?') && proposes(question))
}
/// Whether the words ask someone along. Live, Dec 28 2026: "yeah sure u can come explore the beach with us?".
fn proposes(question: &str) -> bool {
    const ASKS: &str = "want|wanna|tryna|care to|come|join|lets|duo|team up|party|down|up for|ready|\
        u want|u wanna|u tryna|u down|u up for|u ready|u in|u coming|do u want|do u wanna|\
        can u come|can we|could we|should we|shall we|how about|what about|who wants|any1 want|any1 wanna";
    let words = crate::content::item_values::plain_name(question);
    let words = words
        .split(' ')
        .skip_while(|word| matches!(*word, "hey" | "yo" | "hi" | "so" | "ay"))
        .map(|word| match word {
            "you" | "ya" => "u",
            "anyone" => "any1",
            word => word,
        });
    let words = words.collect::<Vec<_>>().join(" ") + " ";
    ASKS.split('|')
        .any(|ask| words.starts_with(&format!("{ask} ")))
}
/// The model often left out the name or the question mark, so both are put in here.
fn ask_along(words: &str, name: &str) -> String {
    let mut words: Vec<_> = words.split_whitespace().collect();
    let named = |word: &&str| {
        let word = word.trim_matches(|c: char| c.is_ascii_punctuation());
        word.eq_ignore_ascii_case(name)
    };
    words.pop_if(|word| named(word));
    if words.first().is_some_and(named) {
        words.remove(0);
    }
    let words = words.join(" ");
    if words.contains('?') {
        return format!("{name}, {words}");
    }
    format!("{name}, {}?", words.trim_end_matches(['.', '!', ',']))
}

/// Whether the words are a line the scene already had, which small models like to send back.
fn copied(payload: &Value, reply: &Reply) -> bool {
    let plain = |text: &str| {
        let kept = text.chars().filter(|c| c.is_alphanumeric());
        kept.flat_map(char::to_lowercase).collect::<String>()
    };
    let words = plain(&reply.reply);
    !reply.wordless()
        && payload["scene"]["said"].as_array().is_some_and(|said| {
            said.iter()
                .any(|l| l.as_str().is_some_and(|l| plain(l) == words))
        })
}

pub(super) struct Agreement {
    pub partner: String,
    pub player: i32,
    pub waiting: Option<Pos>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Intent {
    Follow,
    Wait,
    #[serde(rename = "stop")]
    Leave,
    Silent,
    Decline,
    Talk,
    Invite,
    Join,
    MarketAdvertise,
    MarketRefuse,
    MarketCounter,
    MarketBank,
    MarketFetch,
    MarketDeal,
    MarketAsk,
    MarketSorry,
    MarketThanks,
    MarketTranslate,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply {
    pub intent: Intent,
    pub reply: String,
}
impl Reply {
    /// Walking off or ignoring someone needs no words.
    pub(super) fn wordless(&self) -> bool {
        self.intent == Intent::Silent
            || self.reply.trim().is_empty()
                && matches!(self.intent, Intent::Leave | Intent::Decline)
    }
}
#[derive(Clone)]
pub(super) struct Request {
    pub speaker: i32,
    pub name: String,
    pub(super) session: (i32, i32, i32),
    pub(super) created: Instant,
    pub(super) payload: Value,
    pub(super) plan: Option<adventures::Plan>,
    /// Settled without the provider: plain commands, and facts it must not get wrong.
    pub(super) answer: Option<Reply>,
    /// A private message, answered privately.
    pub(super) whisper: bool,
}
#[derive(Debug)]
pub(super) struct Obsolete(pub &'static str);
impl std::fmt::Display for Obsolete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Obsolete {}

#[derive(Clone, Copy, Debug)]
pub(super) enum Failure {
    LocalCapacity,
    /// `automatic_available()` is checked before the spawned request is admitted; losing that race is a skip.
    AutomaticBudget,
    Error(&'static str),
}
impl Failure {
    fn reason(self) -> &'static str {
        match self {
            Self::LocalCapacity => "local_capacity",
            Self::AutomaticBudget => "request_budget_exhausted",
            Self::Error(reason) => reason,
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}
impl std::error::Error for Failure {}
const AUTOMATIC_BURST: f64 = 4.;
// A bucket of B tokens refilled at (800-B)/day can never admit more than 800 calls in any rolling day.
const AUTOMATIC_REFILL_PER_SECOND: f64 = (800. - AUTOMATIC_BURST) / 86400.;
struct Budget {
    minute: Instant,
    day: Instant,
    calls: u32,
    daily: u32,
    tokens: f64,
    refilled: Instant,
    successes: u64,
    failures: u64,
    local_capacity_denials: u64,
    last_error: Option<&'static str>,
    last_latency_ms: Option<u128>,
    contract_failed: bool,
    blocked_until: Instant,
}
impl Budget {
    fn new(now: Instant) -> Self {
        Self {
            minute: now,
            day: now,
            calls: 0,
            daily: 0,
            tokens: AUTOMATIC_BURST,
            refilled: now,
            successes: 0,
            failures: 0,
            local_capacity_denials: 0,
            last_error: None,
            last_latency_ms: None,
            contract_failed: false,
            blocked_until: now,
        }
    }
    fn automatic_tokens(&self, now: Instant) -> f64 {
        let refill = now.saturating_duration_since(self.refilled).as_secs_f64();
        (self.tokens + refill * AUTOMATIC_REFILL_PER_SECOND).min(AUTOMATIC_BURST)
    }
    // Ordinary automatic speech never spends the last token, so a speaker's first market
    // repertoire waits at most one refill interval however busy adventure dialogue is.
    fn automatic_resumes_in(&self, now: Instant, market: bool) -> Option<Duration> {
        let needed = if market { 1. } else { 2. };
        let window = |start: Instant, seconds: u64, full: bool| {
            Duration::from_secs(if full { seconds } else { 0 })
                .saturating_sub(now.saturating_duration_since(start))
        };
        let wait = [
            Duration::from_secs_f64(
                (needed - self.automatic_tokens(now)).max(0.) / AUTOMATIC_REFILL_PER_SECOND,
            ),
            self.blocked_until.saturating_duration_since(now),
            window(self.minute, 60, self.calls >= 24),
            window(self.day, 86400, self.daily >= 1000),
        ]
        .into_iter()
        .fold(Duration::ZERO, Duration::max);
        (!wait.is_zero()).then_some(wait)
    }
    fn admit(&mut self, now: Instant, payload: &Value) -> std::result::Result<(), Failure> {
        if self.contract_failed {
            return Err(Failure::Error("provider_contract_changed"));
        }
        if now < self.blocked_until {
            return Err(Failure::Error("rate_limited"));
        }
        if now.duration_since(self.minute) >= Duration::from_secs(60) {
            self.minute = now;
            self.calls = 0;
        }
        if now.duration_since(self.day) >= Duration::from_secs(86400) {
            self.day = now;
            self.daily = 0;
        }
        if payload["automatic"] == true {
            if self
                .automatic_resumes_in(now, payload["market_generation"] == true)
                .is_some()
            {
                return Err(Failure::AutomaticBudget);
            }
            self.tokens = self.automatic_tokens(now) - 1.;
            self.refilled = now;
        } else if self.calls >= 30 || self.daily >= 1000 {
            return Err(Failure::Error("request_budget_exhausted"));
        }
        self.calls += 1;
        self.daily += 1;
        Ok(())
    }
}
pub(crate) struct Service {
    client: reqwest::Client,
    key: reqwest::header::HeaderValue,
    endpoint: String,
    slots: Arc<Semaphore>,
    budget: Mutex<Budget>,
    voices: Mutex<market::Voices>,
    translations: Mutex<BTreeMap<String, Option<String>>>,
    haggles: Mutex<BTreeMap<i32, market::Haggle>>,
}
impl Service {
    pub fn configured(
        enabled: bool,
        state: &std::path::Path,
        test_state: bool,
    ) -> Result<Option<Arc<Self>>> {
        if !enabled {
            tracing::info!("bot dialogue explicitly disabled");
            return Ok(None);
        }
        let key = std::env::var("AI_GATEWAY_API_KEY").map_err(|_| {
            anyhow::anyhow!("bot_llm enabled: AI_GATEWAY_API_KEY is required and must be UTF-8")
        })?;
        let stub = std::env::var_os("OPENROTMG_TEST_DIALOGUE_ENDPOINT");
        ensure!(
            stub.is_none() || test_state,
            "OPENROTMG_TEST_DIALOGUE_ENDPOINT requires --test-state"
        );
        let endpoint = stub.as_deref().unwrap_or(ENDPOINT.as_ref());
        let endpoint = endpoint
            .to_str()
            .context("OPENROTMG_TEST_DIALOGUE_ENDPOINT must be UTF-8")?;
        let mut service = Self::new(&key, endpoint, DEADLINE)?;
        service.restore_voices(state.join("bot-market-repertoires.json"))?;
        tracing::info!(
            model = MODEL,
            provider = "nvidia",
            endpoint,
            "bot dialogue enabled; no provider/model fallback"
        );
        Ok(Some(Arc::new(service)))
    }
    pub(crate) fn new(key: &str, endpoint: &str, timeout: Duration) -> Result<Self> {
        ensure!(
            !key.trim().is_empty(),
            "bot_llm enabled: AI_GATEWAY_API_KEY is empty"
        );
        let mut key = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
            .context("invalid AI_GATEWAY_API_KEY header")?;
        key.set_sensitive(true);
        Ok(Self {
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(timeout)
                .connect_timeout(Duration::from_secs(3))
                .build()?,
            key,
            endpoint: endpoint.into(),
            slots: Arc::new(Semaphore::new(2)),
            voices: Mutex::default(),
            translations: Mutex::new(BTreeMap::new()),
            haggles: Mutex::default(),
            budget: Mutex::new(Budget::new(Instant::now())),
        })
    }
    fn automatic_ready(&self, market: bool) -> bool {
        let b = self.budget.lock().expect("dialogue budget poisoned");
        !b.contract_failed
            && self.slots.available_permits() > 0
            && b.automatic_resumes_in(Instant::now(), market).is_none()
    }
    pub(super) fn automatic_available(&self) -> bool {
        self.automatic_ready(false)
    }
    pub fn health(&self) -> Value {
        let b = self.budget.lock().expect("dialogue budget poisoned");
        let now = Instant::now();
        let remaining = Duration::from_secs(86400).saturating_sub(b.day.elapsed());
        let requests = if remaining.is_zero() { 0 } else { b.daily };
        let permits = self.slots.available_permits();
        let resumes = b.automatic_resumes_in(now, false);
        let status = if b.contract_failed {
            "error"
        } else if resumes.is_some() {
            "budget_exhausted"
        } else if b.last_error.is_some() {
            "error"
        } else if permits == 0 {
            "busy"
        } else {
            "ready"
        };
        json!({"enabled":true,"model":MODEL,"status":status,
            "automatic_resumes_in_seconds":resumes.map(|wait|wait.as_millis().div_ceil(1000)),
            "last_error":b.last_error,"successes":b.successes,"failures":b.failures,"daily_requests":requests,
            "local_capacity_denials":b.local_capacity_denials,
            "budget_scope":"process-local","budget_resets_on_restart":true,"budget_window_seconds":86400,
            "budget_window_resets_in_seconds":remaining.as_secs(),"provider_quota":"unknown",
            "automatic_limit":800,"automatic_tokens":b.automatic_tokens(now).floor(),
            "daily_limit":1000,"requests_remaining":1000u32.saturating_sub(requests),
            "contract_failed":b.contract_failed,"cooldown_seconds":b.blocked_until.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000),
            "last_latency_ms":b.last_latency_ms,"in_flight":2-permits})
    }
    pub(super) async fn ask(
        &self,
        payload: &Value,
        request: &str,
    ) -> std::result::Result<Reply, Failure> {
        let _permit = match self.slots.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                self.budget
                    .lock()
                    .expect("dialogue budget poisoned")
                    .local_capacity_denials += 1;
                return Err(Failure::LocalCapacity);
            }
            Err(tokio::sync::TryAcquireError::Closed) => {
                return Err(Failure::Error("service_closed"));
            }
        };
        self.budget
            .lock()
            .expect("dialogue budget poisoned")
            .admit(Instant::now(), payload)?;
        let market_generation = payload["market_generation"] == true;
        let translation = payload["market_translation"] == true;
        let reply_limit = if market_generation || translation {
            128
        } else {
            90
        };
        let schema = reply_schema(payload);
        let prompt = if market_generation {
            market::PROMPT
        } else if translation {
            market::TRANSLATE_PROMPT
        } else {
            conversation::VOICE
        };
        let mut messages = vec![json!({"role":"system","content":prompt})];
        match payload["scene"]["messages"].as_array() {
            Some(scene) => messages.extend(scene.iter().cloned()),
            // Trailing metadata produced chat-only acceptance in native probes; keep the request last.
            None => messages.push(json!({"role":"user","content":format!(
                "Game state:\n{payload}\n\nPlayer message:\n{}",
                payload["message"]
            )})),
        }
        let body = json!({"model":MODEL,"stream":false,"max_tokens":300,"temperature":if translation {0.0}else{0.7},"reasoning_effort":"none",
            "providerOptions":{"gateway":{"only":["nvidia"]}},
            "tools":[{"type":"function","function":{"name":"reply_to_player","description":"Choose the real action and a matching short reply.","parameters":schema,"strict":true}}],
            "tool_choice":{"type":"function","function":{"name":"reply_to_player"}},"parallel_tool_calls":false,
            "messages":messages});
        let mut response = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::AUTHORIZATION, self.key.clone())
            .json(&body)
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status();
        if status.as_u16() == 429 {
            let delay = match response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u32>().ok())
            {
                Some(seconds) => Duration::from_secs(seconds as u64),
                None => Duration::from_secs(60),
            };
            self.budget
                .lock()
                .expect("dialogue budget poisoned")
                .blocked_until = Instant::now() + delay;
            tracing::warn!(
                model = MODEL,
                retry_after_ms = delay.as_millis(),
                "bot dialogue provider rate limited; request failed without retry"
            );
            return Err(Failure::Error("rate_limited"));
        }
        if !status.is_success() {
            tracing::error!(
                model = MODEL,
                http_status = status.as_u16(),
                "bot dialogue provider rejected request"
            );
            return Err(Failure::Error("provider_rejected"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network_error)? {
            if bytes.len() + chunk.len() > 65536 {
                return Err(Failure::Error("response_too_large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| Failure::Error("invalid_response"))?;
        let choices = envelope["choices"]
            .as_array()
            .filter(|v| v.len() == 1)
            .ok_or(Failure::Error("invalid_response"))?;
        let gateway = &choices[0]["message"]["provider_metadata"]["gateway"];
        if envelope["model"] != MODEL
            || gateway["routing"]["canonicalSlug"] != MODEL
            || gateway["routing"]["finalProvider"] != "nvidia"
            || gateway["cost"] != "0"
        {
            self.budget
                .lock()
                .expect("dialogue budget poisoned")
                .contract_failed = true;
            tracing::error!(
                request,
                model = MODEL,
                "bot dialogue provider/model/zero-cost receipt changed; further requests blocked"
            );
            return Err(Failure::Error("provider_contract_changed"));
        }
        if choices[0]["finish_reason"] != "tool_calls" {
            return Err(Failure::Error("incomplete_response"));
        }
        let calls = choices[0]["message"]["tool_calls"]
            .as_array()
            .filter(|c| c.len() == 1)
            .ok_or(Failure::Error("invalid_response"))?;
        if calls[0]["type"] != "function" || calls[0]["function"]["name"] != "reply_to_player" {
            return Err(Failure::Error("invalid_response"));
        }
        let text = calls[0]["function"]["arguments"]
            .as_str()
            .ok_or(Failure::Error("invalid_response"))?;
        let mut reply: Reply =
            serde_json::from_str(text).map_err(|_| Failure::Error("invalid_response"))?;
        if !payload["allowed_intents"]
            .as_array()
            .is_some_and(|allowed| allowed.contains(&json!(reply.intent)))
        {
            return Err(Failure::Error("intent_not_offered"));
        }
        let length = reply.reply.encode_utf16().count();
        let name = payload["speaker"]["name"].as_str().unwrap_or_default();
        if reply.intent == Intent::Invite {
            reply.reply = ask_along(&reply.reply, name);
        }
        let said = &reply.reply;
        let reason = if !reply.wordless() && crate::world::chat::validate(said).is_err() {
            Some("reply_not_valid_chat")
        } else if said.encode_utf16().count() > reply_limit {
            Some("reply_too_long")
        } else if said.trim().starts_with('/') {
            Some("reply_is_a_command")
        } else if reply.intent == Intent::Invite && !invitation(said, name) {
            Some("invitation_proposes_nothing")
        } else {
            None
        };
        if let Some(reason) = reason {
            tracing::warn!(request,reason,length,intent=?reply.intent,"bot dialogue reply rejected");
            return Err(Failure::Error(reason));
        }
        tracing::info!(
            request,
            upstream = envelope["id"].as_str(),
            generation = gateway["generationId"].as_str(),
            model = MODEL,
            provider = "nvidia",
            cost = "0",
            "bot dialogue provider receipt verified"
        );
        Ok(reply)
    }
    pub(super) fn completed(
        &self,
        result: &std::result::Result<Reply, Failure>,
        elapsed: Duration,
    ) {
        let mut b = self.budget.lock().expect("dialogue budget poisoned");
        match result {
            // Admission denial is not a completed provider attempt.
            Err(Failure::LocalCapacity | Failure::AutomaticBudget) => {}
            Ok(_) => {
                b.last_latency_ms = Some(elapsed.as_millis());
                b.successes += 1;
                b.last_error = None;
            }
            Err(Failure::Error(reason)) => {
                b.last_latency_ms = Some(elapsed.as_millis());
                b.failures += 1;
                b.last_error = Some(*reason);
            }
        }
    }
}
pub(crate) fn health(service: Option<&Service>) -> Value {
    service.map_or_else(
        || json!({"enabled":false,"status":"disabled"}),
        Service::health,
    )
}
pub(super) async fn end_agreement(
    _app: &crate::server::App,
    brain: &mut Brain,
    reason: &'static str,
) {
    if let Some(agreement) = brain.agreement.take() {
        brain.companion = None;
        brain.invitation_until = 0;
        tracing::info!(
            player = brain.session.1,
            partner = agreement.player,
            reason,
            "bot dialogue agreement ended"
        );
    }
}

pub(super) fn supersede(pending: &mut Option<Pending>, request: &Request) -> bool {
    let same_speaker = pending.as_ref().is_some_and(|p| {
        p.request.session == request.session
            && p.request.speaker == request.speaker
            && p.request.name == request.name
            && p.request.created <= request.created
    });
    if same_speaker {
        let previous = pending.take().expect("superseded dialogue missing");
        tracing::info!(request=%previous.id,player=request.session.1,speaker=request.speaker,
            "bot dialogue superseded by newer message from same speaker");
    }
    same_speaker
}

pub(super) fn cancel(pending: &mut Option<Pending>) {
    if let Some(request) = pending.take() {
        request.task.abort();
        tracing::info!(request=%request.id, speaker=request.request.speaker,
            reason="session_changed", "bot dialogue canceled; pending intention not published");
    }
}

pub(super) fn skipped(interaction: &Request, request: Option<&str>, reason: &'static str) {
    tracing::info!(
        request,
        player = interaction.session.1,
        speaker = interaction.speaker,
        reason,
        "bot dialogue interaction skipped; no generated reply"
    );
}

pub(super) async fn failed(
    app: &crate::server::App,
    interaction: &Request,
    request: &str,
    reason: &'static str,
) {
    let speaker = interaction.speaker;
    if let Some(service) = &app.dialogue {
        service
            .budget
            .lock()
            .expect("dialogue budget poisoned")
            .last_error = Some(reason);
    }
    tracing::error!(
        request,
        speaker,
        reason,
        "bot dialogue interaction unavailable"
    );
}
fn network_error(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Error("timeout")
    } else {
        Failure::Error("transport_error")
    }
}

pub(super) struct Pending {
    pub request: Request,
    pub id: String,
    pub task: tokio::task::JoinHandle<std::result::Result<Reply, Failure>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Pending {
    pub fn start(service: Arc<Service>, request: Request, profile: Profile) -> Self {
        let id = format!("{:016x}", rand::random::<u64>());
        let payload = request.payload.clone();
        let log_id = id.clone();
        let bot = request.session.1;
        let speaker = request.speaker;
        let created = request.created;
        let task = tokio::spawn(async move {
            let start = Instant::now();
            let mut result = service.ask(&payload, &log_id).await;
            if let Ok(reply) = &mut result
                && reply.intent != Intent::Invite
                && social::phrases::Habits::of(profile.identity).shouts
            {
                reply.reply = reply.reply.to_uppercase();
            }
            service.completed(&result, start.elapsed());
            if payload["market_translation"] == true {
                return result;
            }
            if let Ok(reply) = &mut result
                && copied(&payload, reply)
            {
                tracing::info!(request=%log_id,player=bot,speaker,reason="copied_reply",intent=?reply.intent,
                    "bot dialogue reply dropped; it was already in the chat");
                // Whoever goes along or waits still says so.
                *reply = if matches!(reply.intent, Intent::Talk | Intent::Decline) {
                    Reply {
                        intent: Intent::Silent,
                        reply: String::new(),
                    }
                } else {
                    Reply {
                        intent: reply.intent,
                        reply: "k".into(),
                    }
                };
            }
            match &result {
                Ok(_) => {
                    tracing::info!(request=%log_id,player=bot,speaker,model=MODEL,elapsed_ms=start.elapsed().as_millis(),"bot dialogue provider succeeded")
                }
                Err(denied @ (Failure::LocalCapacity | Failure::AutomaticBudget)) => {
                    tracing::info!(request=%log_id,player=bot,speaker,reason=%denied,
                        "bot dialogue admission denied; no provider request")
                }
                Err(error) => {
                    tracing::error!(request=%log_id,player=bot,speaker,model=MODEL,elapsed_ms=start.elapsed().as_millis(),%error,"bot dialogue interaction failed")
                }
            }
            if result.is_ok() {
                let at = publication_at(
                    created,
                    profile,
                    payload["message"]
                        .as_str()
                        .expect("dialogue message missing"),
                );
                tracing::info!(request=%log_id,player=bot,wait_ms=at.saturating_duration_since(Instant::now()).as_millis(),"bot dialogue publication scheduled");
                tokio::time::sleep_until(at.into()).await;
            }
            result
        });
        Self { request, id, task }
    }
}

pub(super) async fn publish(
    app: &crate::server::App,
    brain: &mut Brain,
    request: &Request,
    reply: &Reply,
    v: &PlayerView,
) -> Result<bool> {
    brain.validate_dialogue(request, reply, v)?;
    ensure!(
        reply.intent != Intent::Invite || invitation(&reply.reply, &request.name),
        "invitation must address its recipient once and ask a question"
    );
    let text = reply.reply.clone();
    let player = v.session.player;
    let peer = request.speaker;
    let session = request.session;
    let received = app.world.clock.now();
    let plan = request.plan.clone();
    let society = app.society.clone();
    let content = app.content.clone();
    let owner = adventures::Member {
        account: v.session.account,
        name: brain.mind.market.name.as_str().into(),
    };
    let reply_intent = reply.intent;
    let parting = brain.parting(v, peer);
    #[cfg(test)]
    super::runtime::tests::dialogue_world_boundary(player).await;
    let published = app
        .world
        .directory(move |d| {
            let current = d.player_view(player)?;
            ensure!(
                (current.session.world, player, current.session.character) == session,
                "dialogue source session changed before submit"
            );
            if let Some(adventures::Plan::Invite { purpose, .. }) = &plan {
                ensure!(
                    purpose.ready(&current, &content)
                        && current
                            .objects
                            .iter()
                            .any(|p| p.id == peer && purpose.public_ready(p, &content)),
                    Obsolete("adventure_no_longer_ready")
                );
            }
            let now = d.tick * 50;
            let world = d.location(player)?;
            if let Some(unavailable) = d.worlds[&world].dialogue_participants(player, peer)? {
                return Err(anyhow::anyhow!(Obsolete(unavailable.reason())));
            }
            let mut state = society.lock().expect("adventure registry poisoned");
            if let Some(plan) = &plan {
                state.validate(owner.account, plan, now)?;
            }
            let optional = (reply_intent == Intent::Invite).then(|| {
                text.split_once(", ")
                    .expect("validated invitation prefix")
                    .1
                    .to_owned()
            });
            if let Some(body) = &optional
                && state.speech.repeated(world, now, body)
            {
                tracing::info!(
                    player,
                    world,
                    "optional invitation suppressed: recent public repeat"
                );
                return Ok(false);
            }
            d.submit_bot_chat(player, text.clone(), received)?;
            if let Some(body) = optional {
                state.speech.record(world, now, &body);
            }
            if reply_intent == Intent::Leave {
                state.leave(parting);
            }
            if let Some(plan) = plan
                && reply_intent == Intent::Invite
            {
                state.apply(owner, plan, false, now);
            }
            Ok(true)
        })
        .await
        .map_err(|error| {
            if error.is::<crate::world::bot_inputs::CompositionChanged>() {
                error.context(Obsolete("composition_inventory_changed"))
            } else {
                error
            }
        })?;
    if published && request.plan.is_none() {
        brain.apply_dialogue(request, reply, v);
    }
    Ok(published)
}

/// Whether plain chat reaches the person, if they are still in this world.
fn reads_chat(request: &Request, v: &PlayerView) -> Option<bool> {
    let person =
        (v.player_markers.iter()).find(|m| m.id == request.speaker && m.name == request.name)?;
    let nexus = v.map.template.as_deref() == Some("nexus");
    Some(!nexus || person.position.distance(v.position) < crate::world::chat::NEXUS_CHAT)
}
/// Someone who walked on through the Nexus can still get the answer as a private message.
pub(super) fn out_of_earshot(request: &Request, reply: &Reply, v: &PlayerView) -> bool {
    !request.whisper
        && request.plan.is_none()
        && request.created.elapsed() <= PATIENCE
        && matches!(reply.intent, Intent::Talk | Intent::Decline)
        && !reply.wordless()
        && reads_chat(request, v) == Some(false)
}

/// Acts on a settled intention; whether words are left to say.
pub(super) fn act(
    society: &mut adventures::Society,
    brain: &mut Brain,
    request: &mut Request,
    reply: &mut Reply,
    v: &PlayerView,
) -> Result<bool> {
    brain.validate_dialogue(request, reply, v)?;
    brain.apply_dialogue(request, reply, v);
    if let Some(plan) = request.plan.take() {
        let owner = adventures::Member {
            account: v.session.account,
            name: brain.mind.market.name.as_str().into(),
        };
        society.validate(owner.account, &plan, v.elapsed_ms)?;
        society.apply(owner, plan, reply.intent == Intent::Join, v.elapsed_ms);
    }
    if reply.intent == Intent::Leave {
        society.leave(brain.parting(v, request.speaker));
    }
    tracing::info!(player=v.session.player,speaker=request.speaker,intent=?reply.intent,"bot dialogue acted on");
    reply.intent = Intent::Talk;
    Ok(!reply.reply.trim().is_empty())
}

impl Brain {
    fn grouped(&self, v: &PlayerView, name: &str) -> bool {
        self.group.as_ref().is_some_and(|g| {
            !g.finished
                && g.members.iter().any(|m| {
                    v.objects
                        .iter()
                        .any(|p| p.name == name && p.account == Some(m.account))
                })
        })
    }
    /// Why this player can't follow or wait for `name` now, in words it can say.
    pub(super) fn tied(&self, v: &PlayerView, name: &str) -> Option<String> {
        if self.profile.seated {
            return Some("you are trading here".into());
        }
        if let Some(g) = self.group.as_ref().filter(|g| !g.finished)
            && !self.grouped(v, name)
        {
            let others = g.members.iter().map(|m| m.name.as_str());
            let others: Vec<_> = others.filter(|n| *n != self.mind.market.name).collect();
            return Some(if others.is_empty() {
                "you are in the middle of a run".into()
            } else {
                format!("you are playing with {}", others.join(", "))
            });
        }
        if let Some(o) = &self.offered
            && o.until > v.elapsed_ms
            && o.to.name != name
        {
            return Some(format!("you just asked {} to come along", o.to.name));
        }
        if let Some(a) = &self.agreement
            && v.time_ms < self.invitation_until
            && a.partner != name
        {
            let what = if a.waiting.is_some() {
                "waiting for"
            } else {
                "following"
            };
            return Some(format!("you are {what} {}", a.partner));
        }
        if (v.character.hp as f32 / v.character.stats[0] as f32) < self.profile.recovery + 0.1 {
            return Some("you are hurt".into());
        }
        (!v.lifecycle.alive
            || v.lifecycle.busy
            || v.lifecycle.departing
            || v.lifecycle.quarantined
            || v.character.conditions & (1 << 20) != 0)
            .then(|| "you are busy for a moment".into())
    }
    pub(super) fn dialogue_allowed(&self, v: &PlayerView, name: &str) -> Vec<Intent> {
        let mut allowed = vec![Intent::Talk, Intent::Decline];
        if self.tied(v, name).is_none() {
            allowed.extend([Intent::Follow, Intent::Wait]);
        }
        if self
            .agreement
            .as_ref()
            .is_some_and(|a| a.partner == name && v.time_ms < self.invitation_until)
            || self.grouped(v, name)
        {
            allowed.push(Intent::Leave);
        }
        allowed
    }
    pub(super) fn validate_dialogue(
        &self,
        request: &Request,
        reply: &Reply,
        v: &PlayerView,
    ) -> Result<()> {
        ensure!(
            request.payload["allowed_intents"]
                .as_array()
                .context("missing dialogue choices")?
                .contains(&serde_json::to_value(reply.intent)?),
            "dialogue intention not requested"
        );
        if let Some(plan) = &request.plan {
            plan.validate_owner(v.session.account)?;
        }
        ensure!(
            self.session == request.session
                && (v.session.world, v.session.player, v.session.character) == request.session,
            Obsolete("session_changed")
        );
        // Once typing starts the line is on its way, however slowly it is typed.
        ensure!(
            self.composing(composer::Source::Dialogue).is_some()
                || request.created.elapsed() <= PATIENCE,
            Obsolete("response_expired")
        );
        ensure!(
            v.lifecycle.alive
                && !v.lifecycle.death_pending
                && !v.lifecycle.departing
                && !v.lifecycle.quarantined
                && matches!(v.lifecycle.output, OutputState::Live),
            "dialogue controller unavailable"
        );
        // A yes is a yes, wherever its speaker is by now and whatever is being saved here.
        let joins = reply.intent == Intent::Join;
        ensure!(joins || !v.lifecycle.busy, Obsolete("controller_busy"));
        let near = || {
            v.objects.iter().any(|p| {
                p.id == request.speaker
                    && p.name == request.name
                    && p.hp > 0
                    && !p.equipped.is_empty()
                    && p.position.distance(v.position) <= 12.
            })
        };
        ensure!(
            joins
                || match reply.intent {
                    Intent::Follow | Intent::Wait | Intent::Invite => near(),
                    _ => reads_chat(request, v) == Some(true),
                },
            Obsolete(LEFT)
        );
        if request.plan.is_some() {
            ensure!(
                !matches!(reply.intent, Intent::Invite | Intent::Join) || self.agreement.is_none(),
                Obsolete("adventurer_no_longer_free")
            );
        } else {
            ensure!(
                reply.intent == Intent::Silent
                    || self
                        .dialogue_allowed(v, &request.name)
                        .contains(&reply.intent),
                Obsolete("no_longer_possible")
            );
        }
        Ok(())
    }
    pub(super) fn apply_dialogue(&mut self, request: &Request, reply: &Reply, v: &PlayerView) {
        match reply.intent {
            Intent::Follow | Intent::Wait => {
                self.companion = if reply.intent == Intent::Follow {
                    Some(request.speaker)
                } else {
                    None
                };
                self.invitation_until = v.time_ms + 120000;
                self.agreement = Some(Agreement {
                    partner: request.name.clone(),
                    player: request.speaker,
                    waiting: if reply.intent == Intent::Wait {
                        Some(v.position)
                    } else {
                        None
                    },
                });
            }
            Intent::Leave => {
                self.companion = None;
                self.agreement = None;
                self.invitation_until = 0;
            }
            Intent::Talk
            | Intent::Silent
            | Intent::Decline
            | Intent::Invite
            | Intent::Join
            | Intent::MarketAdvertise
            | Intent::MarketRefuse
            | Intent::MarketCounter
            | Intent::MarketBank
            | Intent::MarketFetch
            | Intent::MarketDeal
            | Intent::MarketAsk
            | Intent::MarketSorry
            | Intent::MarketThanks
            | Intent::MarketTranslate => {}
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn automatic_speech_is_paced_through_simulated_days() {
        let start = Instant::now();
        let mut budget = Budget::new(start);
        let ordinary = json!({"automatic":true});
        let admitted: Vec<u64> = (0..3 * 86400)
            .step_by(10)
            .filter(|s| {
                budget
                    .admit(start + Duration::from_secs(*s), &ordinary)
                    .is_ok()
            })
            .collect();
        for hour in 0..72 {
            let calls = admitted.iter().filter(|s| **s / 3600 == hour).count();
            assert!((32..=37).contains(&calls), "hour {hour}: {calls} calls");
        }
        let busiest_day = (0..admitted.len())
            .map(|i| admitted[i..].partition_point(|s| *s < admitted[i] + 86400))
            .max();
        assert!(busiest_day <= Some(800), "{busiest_day:?}");
    }

    #[test]
    fn ordinary_automatic_speech_never_takes_a_first_market_repertoire_token() {
        let now = Instant::now();
        let mut budget = Budget::new(now);
        let ordinary = json!({"automatic":true});
        let market = json!({"automatic":true,"market_generation":true});
        while budget.admit(now, &ordinary).is_ok() {}
        assert!(budget.admit(now, &market).is_ok());
        assert!(budget.admit(now, &market).is_err());
        assert!(
            budget.admit(now, &json!({})).is_ok(),
            "player replies keep the total budget"
        );
        let refill = Duration::from_secs_f64(1. / AUTOMATIC_REFILL_PER_SECOND + 1.);
        assert!(budget.admit(now + refill, &ordinary).is_err());
        assert!(budget.admit(now + refill, &market).is_ok());
    }

    #[test]
    fn health_reports_exhausted_automatic_budget_and_resume_time() {
        let service = Service::new("unused", "http://127.0.0.1:1", Duration::from_secs(1)).unwrap();
        assert_eq!(service.health()["status"], "ready");
        assert_eq!(
            service.health()["automatic_resumes_in_seconds"],
            Value::Null
        );
        {
            let mut budget = service.budget.lock().unwrap();
            budget.tokens = 0.;
            budget.refilled = Instant::now();
        }
        let health = service.health();
        assert!(!service.automatic_available());
        assert_eq!(health["status"], "budget_exhausted");
        let resume = health["automatic_resumes_in_seconds"].as_u64().unwrap();
        assert!((210..=218).contains(&resume), "{resume}");
    }
}

#[cfg(test)]
mod reply_tests {
    use super::*;
    use axum::{Json, Router, routing::post};

    #[test]
    fn an_invitation_gets_its_name_and_question_mark_from_code() {
        for (words, asked) in [
            ("wanna lvl up", "Rue, wanna lvl up?"),
            ("rue wanna lvl up?", "Rue, wanna lvl up?"),
            ("wanna lvl up, rue?", "Rue, wanna lvl up?"),
            (
                "want to duo? lvl 18s are decent",
                "Rue, want to duo? lvl 18s are decent",
            ),
            ("yo you down for snakes", "Rue, yo you down for snakes?"),
            ("come with me ye", "Rue, come with me ye?"),
        ] {
            assert_eq!(ask_along(words, "Rue"), asked);
            assert!(invitation(asked, "Rue"), "{asked}");
        }
        for words in [
            "yeah sure u can come explore the beach with us?",
            "ruei come",
            "sure lets go",
            "im going to the snake pit",
            "ok",
        ] {
            assert!(!invitation(&ask_along(words, "Rue"), "Rue"), "{words}");
        }
        assert!(!invitation(&ask_along("Rue?", "Rue"), "Rue"));
    }

    #[tokio::test]
    async fn chat_is_sent_as_turns_and_a_copied_line_is_not_said_again() {
        let (seen, answers) = (
            Arc::new(Mutex::new(Value::Null)),
            Arc::new(Mutex::new(vec![
                ("follow", "ya its me"),
                ("talk", "Ya, its me!"),
                ("talk", "top of nexus"),
            ])),
        );
        let provider = Router::new().route(
            "/",
            post({
                let seen = seen.clone();
                move |Json(body): Json<Value>| {
                    *seen.lock().unwrap() = body;
                    let (intent, reply) = answers.lock().unwrap().pop().unwrap();
                    let call = json!({"intent":intent,"reply":reply}).to_string();
                    async move {
                        Json(json!({"model":MODEL,"choices":[{"finish_reason":"tool_calls","message":{
                            "provider_metadata":{"gateway":{"cost":"0","routing":{"canonicalSlug":MODEL,"finalProvider":"nvidia"}}},
                            "tool_calls":[{"type":"function","function":{"name":"reply_to_player","arguments":call}}]}}]}))
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let service = Arc::new(Service::new("unused", &endpoint, Duration::from_secs(5)).unwrap());
        let turns = json!([{"role":"user","content":"facts"},{"role":"user","content":"Rue: where do i go"}]);
        let request = Request {
            speaker: 1,
            name: "Rue".into(),
            session: (1, 1, 1),
            created: Instant::now() - Duration::from_secs(5),
            payload: json!({"scene":{"messages":turns,"said":["where do i go","ya its me"]},
                "allowed_intents":["talk","follow","silent"],"message":"where do i go"}),
            plan: None,
            answer: None,
            whisper: false,
        };
        for expected in [
            (Intent::Talk, "top of nexus"),
            (Intent::Silent, ""),
            (Intent::Follow, "k"),
        ] {
            let mut pending = Pending::start(service.clone(), request.clone(), ARCHETYPES[0]);
            let reply = (&mut pending.task).await.unwrap().unwrap();
            assert_eq!(
                (reply.intent, reply.reply.to_lowercase().as_str()),
                expected
            );
        }
        let body = seen.lock().unwrap();
        assert_eq!(body["messages"][0]["content"], conversation::VOICE);
        assert_eq!(
            body["messages"].as_array().unwrap()[1..],
            turns.as_array().unwrap()[..]
        );
        assert_eq!(service.health()["failures"], 0, "a copy is no outage");
    }
}
