use super::*;
use crate::server::App;
use axum::{
    Json,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response, sse},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant, SystemTime},
};

const THOUGHTS: usize = 50;
const VIEWERS: usize = 32;
const VIEWERS_PER_IP: usize = 2;

// Telemetry and native viewers share bot identity, but have independent admission budgets.
#[derive(Default)]
pub(crate) struct Cctv(Mutex<Registry>);
#[derive(Default)]
struct Registry {
    feeds: BTreeMap<String, Feed>,
    ips: HashMap<(IpAddr, bool), usize>,
    perspective_reads: HashMap<IpAddr, (Instant, u8)>,
    views: HashMap<String, std::sync::Weak<crate::server::bot_view::control::View>>,
}
struct Feed {
    updated: Instant,
    frame: Value,
    session: Option<(i32, i32)>,
    thoughts: VecDeque<(u64, u128, String)>,
    plan: plan::Plan,
    shots: Vec<u8>,
    viewers: usize,
    // Bots refresh inputs 20 times a second; building JSON per refresh cost ~3% of bot CPU, so readers build it.
    live: Option<Live>,
}
struct Live {
    inputs: Option<crate::world::bot_inputs::Inputs>,
    tick: u64,
    x: f32,
    y: f32,
    aim: Option<f32>,
}
impl Registry {
    fn feed(&mut self, name: &str) -> &mut Feed {
        self.feeds.entry(name.to_owned()).or_insert_with(|| Feed {
            updated: Instant::now(),
            frame: Value::Null,
            session: None,
            thoughts: VecDeque::new(),
            plan: plan::Plan::default(),
            shots: Vec::new(),
            viewers: 0,
            live: None,
        })
    }
}
impl Feed {
    fn frame(&self) -> Value {
        let mut frame = self.frame.clone();
        if let Some(live) = &self.live {
            frame["inputs"] =
                serde_json::to_value(&live.inputs).expect("finite virtual input state");
            frame["tick"] = json!(live.tick);
            frame["x"] = json!(live.x);
            frame["y"] = json!(live.y);
            frame["aim"] = json!(live.aim);
        }
        frame
    }
    fn think(&mut self, text: String) {
        let seq = self.thoughts.back().map_or(1, |t| t.0 + 1);
        let at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("system clock before 1970")
            .as_millis();
        self.thoughts.push_back((seq, at, text));
        if self.thoughts.len() > THOUGHTS {
            self.thoughts.pop_front();
        }
    }
}

impl Cctv {
    #[cfg(test)]
    pub(crate) fn test_catalogue() -> Arc<Self> {
        let cctv = Arc::new(Self::default());
        cctv.entered("A", 1, 11);
        cctv.entered("B", 2, 22);
        cctv
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.0.lock().expect("bot CCTV registry poisoned")
    }
    pub(super) fn entered(&self, name: &str, player: i32, account: i32) {
        let mut registry = self.lock();
        let feed = registry.feed(name);
        feed.session = Some((player, account));
        feed.shots.clear();
        feed.frame = Value::Null;
        feed.live = None;
        feed.updated = Instant::now();
    }
    pub(super) fn departed(&self, name: &str, player: i32, account: i32) {
        let mut registry = self.lock();
        if let Some(feed) = registry.feeds.get_mut(name)
            && feed.session == Some((player, account))
        {
            feed.session = None;
            feed.frame = Value::Null;
            feed.live = None;
            feed.shots.clear();
            feed.updated = Instant::now();
        }
    }
    fn live_bots(&self) -> Vec<Value> {
        let now = plan::now();
        self.lock().feeds.iter().filter(|(_,f)|f.session.is_some()).map(|(name,f)| {
            let mut bot = json!({"name":name,"age_ms":f.updated.elapsed().as_millis(),"viewers":f.viewers,"frame":f.frame()});
            bot.as_object_mut().expect("bot object").extend(f.plan.public(now).as_object().expect("plan object").clone());
            bot
        }).collect()
    }
    pub(crate) fn register_view(
        &self,
        view: &Arc<crate::server::bot_view::control::View>,
    ) -> Result<String, (StatusCode, String)> {
        let mut registry = self.lock();
        registry.views.retain(|_, view| view.strong_count() != 0);
        if registry.views.len() >= VIEWERS {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "native view registry is full; retry shortly".into(),
            ));
        }
        let token = format!("{:032x}", rand::random::<u128>());
        match registry.views.entry(token.clone()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Arc::downgrade(view));
                Ok(token)
            }
            std::collections::hash_map::Entry::Occupied(_) => Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "native view identifier collision".into(),
            )),
        }
    }
    pub(crate) fn view(&self, token: &str) -> Option<Arc<crate::server::bot_view::control::View>> {
        let weak = self.lock().views.get(token).cloned()?;
        weak.upgrade()
    }
    pub(crate) fn forget_view(&self, token: &str) {
        self.lock().views.remove(token);
    }
    pub(crate) fn binding(&self, name: &str) -> Option<(i32, i32)> {
        self.lock().feeds.get(name).and_then(|f| f.session)
    }
    pub(crate) fn account_session(&self, account: i32) -> Option<(String, i32)> {
        self.lock().feeds.iter().find_map(|(name, feed)| {
            let (player, owner) = feed.session?;
            (owner == account).then_some((name.clone(), player))
        })
    }
    pub(crate) fn perspective(
        &self,
        name: &str,
        source: i32,
        target: i32,
    ) -> Option<(String, i32, i32)> {
        let registry = self.lock();
        let (player, source_account) = registry.feeds.get(name)?.session?;
        if player != source || source == target {
            return None;
        }
        registry.feeds.iter().find_map(|(name, feed)| {
            let (player, account) = feed.session?;
            (player == target).then_some((name.clone(), source_account, account))
        })
    }
    pub(crate) fn allow_perspective(&self, ip: IpAddr) -> bool {
        let mut registry = self.lock();
        registry
            .perspective_reads
            .retain(|_, (start, _)| start.elapsed() < Duration::from_secs(1));
        if registry.perspective_reads.len() >= 1024 && !registry.perspective_reads.contains_key(&ip)
        {
            return false;
        }
        let (_, count) = registry
            .perspective_reads
            .entry(ip)
            .or_insert((Instant::now(), 0));
        *count = count.saturating_add(1);
        *count <= 8
    }
    pub(super) fn decided(
        &self,
        v: &PlayerView,
        d: &Decision,
        reason: String,
        intent: &Value,
        brain: &Brain,
        content: &Content,
    ) {
        let shots: Vec<u8> = v
            .projectiles
            .iter()
            .filter(|p| p.owner == v.session.player)
            .map(|p| p.id)
            .collect();
        let mut registry = self.lock();
        let feed = registry.feed(brain.mind.market.name.as_str());
        let fired = shots.iter().any(|id| !feed.shots.contains(id));
        let seen = feed.plan.events.back().map_or(0, |e| e.seq);
        // A new controller session numbers its events from one again.
        let seen = if brain.plan.events.back().is_some_and(|e| e.seq < seen) {
            0
        } else {
            seen
        };
        for event in brain.plan.events.iter().filter(|e| e.seq > seen) {
            feed.think(event.text());
        }
        // Cloning the event history on every decision was a third of this function's cost.
        if feed.plan.revision() != brain.plan.revision() {
            feed.plan = brain.plan.clone();
        }
        feed.live = None;
        feed.frame = json!({"class":content.objects[&v.character.class].name,"level":v.character.level,
            "hp":v.character.hp,"max_hp":v.character.stats[0],"mp":v.character.mp,"max_mp":v.character.stats[1],
            "world":v.map.name,"x":v.position.x,"y":v.position.y,"aim":actual_aim(v),"fired":fired,"inputs":v.inputs,"tick":v.tick,
            "character":v.session.character,"target":d.movement.map(|p|[p.x,p.y]),"goal":format!("{:?}",d.goal),"reason":reason,"intent":intent,
            "public_call":brain.calls.last,"acquisition":{"resources":brain.mind.market.resource_payload(),"selected_action":&d.item}});
        feed.session = Some((v.session.player, v.session.account));
        feed.shots = shots;
        feed.updated = Instant::now();
    }
    pub(super) fn inputs(&self, name: &str, v: &PlayerView) {
        let mut registry = self.lock();
        let feed = registry.feed(name);
        if feed.session == Some((v.session.player, v.session.account)) && !feed.frame.is_null() {
            feed.live = Some(Live {
                inputs: v.inputs.clone(),
                tick: v.tick,
                x: v.position.x,
                y: v.position.y,
                aim: actual_aim(v),
            });
        }
    }
    pub(super) fn heard(&self, name: &str, own: i32, packet: &Packet) -> Result<()> {
        if packet.id != wire::TEXT {
            return Ok(());
        }
        let mut r = Reader::new(&packet.body);
        r.utf()?;
        let actor = r.i32()?;
        r.i32()?;
        r.u8()?;
        let recipient = r.utf()?;
        let text = r.utf()?;
        // Private tells stay private; only the bot's own public chat is shown.
        if actor == own && recipient.is_empty() {
            self.lock().feed(name).think(format!("said: {text}"));
        }
        Ok(())
    }
    fn update(&self, name: &str, seen: u64) -> (String, u64) {
        let registry = self.lock();
        let feed = &registry.feeds[name];
        let thoughts: Vec<_> = feed
            .thoughts
            .iter()
            .filter(|t| t.0 > seen)
            .map(|(seq, at, text)| json!({"seq":seq,"at":at,"text":text}))
            .collect();
        let event = json!({"age_ms":feed.updated.elapsed().as_millis(),"frame":feed.frame(),
            "thoughts":thoughts});
        (
            event.to_string(),
            feed.thoughts.back().map_or(seen, |t| t.0),
        )
    }
}

fn actual_aim(v: &PlayerView) -> Option<f32> {
    let input = v.inputs.as_ref()?;
    input
        .cursor
        .filter(|_| input.fire)
        .map(|p| angle(v.position, p))
}

// Unnamed objects show their type name, as the native client does.
fn label<'a>(o: &'a crate::world::view::VisibleObject, content: &'a Content) -> &'a str {
    if o.name.is_empty() {
        &content.objects[&o.kind].name
    } else {
        &o.name
    }
}
pub(super) fn reason(
    activity: Activity,
    d: &Decision,
    v: &PlayerView,
    content: &Content,
) -> String {
    let named = |id: &i32| {
        v.objects.iter().find(|o| o.id == *id).map_or_else(
            || format!("out-of-sight object {id}"),
            |o| label(o, content).into(),
        )
    };
    let doing = match (&d.journey, &d.goal) {
        (Some(Journey::Portal(id)), _) => format!("entering {}", named(id)),
        (Some(Journey::Nexus), _) => "returning to the Nexus".into(),
        (Some(Journey::Regroup(id)), _) => format!("teleporting to {}", named(id)),
        (None, Goal::Recover) => "low health, backing off to recover".into(),
        (None, Goal::Remedy(id)) => format!("under threat, heading for {}", named(id)),
        (None, Goal::Breathe(..)) => "low on air, heading for a vent".into(),
        (None, Goal::Dodge) => "under threat, dodging".into(),
        (None, Goal::Fight(id)) => format!("fighting {}", named(id)),
        (None, Goal::Hunt(id)) => format!("hunting quest {}", named(id)),
        (None, Goal::Venture) => "heading to an observed band suited to this character".into(),
        (None, Goal::Bank(id)) => match &d.item {
            Some(Action::Swap { from, .. }) if from.object == *id => {
                "withdrawing observed goods from own Vault".into()
            }
            Some(Action::Swap { to, .. }) if to.object == *id => {
                "depositing observed goods in own Vault".into()
            }
            _ => "walking to own Vault chest".into(),
        },
        (None, Goal::Break(id)) => format!("breaking {}", named(id)),
        (None, Goal::Loot(id)) => format!("looting {}", named(id)),
        (None, Goal::Follow(id)) => format!("following {}", named(id)),
        (None, Goal::Gather(_)) => "regrouping with nearby players".into(),
        (None, Goal::Portal(id))
            if v.map.template.as_deref() == Some("realm") && d.movement.is_none() =>
        {
            format!("waiting at {} for company", named(id))
        }
        (None, Goal::Portal(id)) => format!("walking to {}", named(id)),
        (None, Goal::Revisit(..)) => "returning to remembered loot".into(),
        (None, Goal::Survey(..)) => "heading to a realm event".into(),
        (None, Goal::Explore(..)) => "exploring".into(),
        (None, Goal::Linger) => "keeping a personal Nexus spot".into(),
        (None, Goal::NexusNoRoom) => "waiting: no clear reachable Nexus spot".into(),
        (None, Goal::Wait) => "waiting".into(),
    };
    format!("{activity}: {doing}")
}

pub(crate) struct Viewer {
    cctv: Arc<Cctv>,
    name: String,
    ip: IpAddr,
    native: bool,
}
impl Viewer {
    pub(crate) fn join(
        cctv: &Arc<Cctv>,
        name: &str,
        ip: IpAddr,
        native: bool,
    ) -> Result<Self, (StatusCode, String)> {
        let mut registry = cctv.lock();
        let Some((name, _)) = registry
            .feeds
            .get_key_value(name)
            .filter(|(_, f)| f.session.is_some())
        else {
            return Err((StatusCode::NOT_FOUND, format!("no live bot named {name}")));
        };
        let name = name.clone();
        if registry
            .ips
            .iter()
            .filter(|((_, kind), _)| *kind == native)
            .map(|(_, count)| count)
            .sum::<usize>()
            >= VIEWERS
        {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                format!("all {VIEWERS} bot viewer slots are in use; retry later"),
            ));
        }
        let mine = registry.ips.entry((ip, native)).or_default();
        if *mine >= VIEWERS_PER_IP {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                format!("at most {VIEWERS_PER_IP} bot streams per address; close another tab"),
            ));
        }
        *mine += 1;
        registry.feed(&name).viewers += 1;
        Ok(Self {
            cctv: cctv.clone(),
            name,
            ip,
            native,
        })
    }
}
impl Viewer {
    pub(crate) fn retarget(&mut self, name: &str, source: Option<i32>) -> Result<()> {
        let mut registry = self.cctv.lock();
        ensure!(
            source.is_none_or(|source| registry
                .feeds
                .get(&self.name)
                .and_then(|feed| feed.session)
                .is_some_and(|(player, _)| player == source)),
            "native perspective source changed"
        );
        ensure!(
            registry
                .feeds
                .get(name)
                .is_some_and(|feed| feed.session.is_some()),
            "target bot has no living session"
        );
        registry.feed(&self.name).viewers -= 1;
        registry.feed(name).viewers += 1;
        self.name = name.to_owned();
        Ok(())
    }
}
impl Drop for Viewer {
    fn drop(&mut self) {
        let mut registry = self.cctv.lock();
        registry.feed(&self.name).viewers -= 1;
        let mine = registry
            .ips
            .get_mut(&(self.ip, self.native))
            .expect("bot viewer address missing");
        *mine -= 1;
        if *mine == 0 {
            registry.ips.remove(&(self.ip, self.native));
        }
        tracing::info!(bot = self.name, "bot CCTV viewer left");
    }
}

pub(crate) async fn list(State(a): State<App>) -> Response {
    let bots = a.cctv.live_bots();
    let llm = dialogue::health(a.dialogue.as_deref());
    (
        [("cache-control", "no-store")],
        Json(json!({"bots":bots,"llm":llm})),
    )
        .into_response()
}

pub(crate) async fn stream(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let joined = crate::server::request_ip(&a, &headers, peer)
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))
        .and_then(|ip| Viewer::join(&a.cctv, &name, ip, false));
    let viewer = match joined {
        Ok(viewer) => viewer,
        Err((status, error)) => {
            tracing::warn!(bot = name, %status, error, "bot CCTV viewer rejected");
            return (status, Json(json!({"error":error}))).into_response();
        }
    };
    tracing::info!(bot = viewer.name, "bot CCTV viewer joined");
    let ticks = tokio::time::interval(Duration::from_millis(200));
    let state = (viewer, 0, ticks, a.shutdown.subscribe());
    let events = futures_util::stream::unfold(
        state,
        |(viewer, seen, mut ticks, mut shutdown)| async move {
            // Open streams would otherwise hold graceful HTTP shutdown past its deadline.
            tokio::select! {
                _ = ticks.tick() => {},
                _ = shutdown.wait_for(|stop| *stop) => return None,
            }
            viewer.cctv.binding(&viewer.name)?;
            let (event, seen) = viewer.cctv.update(&viewer.name, seen);
            let event = sse::Event::default().data(event);
            Some((
                Ok::<_, std::convert::Infallible>(event),
                (viewer, seen, ticks, shutdown),
            ))
        },
    );
    ([("cache-control", "no-store")], sse::Sse::new(events)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_keeps_saturated_native_admission_and_transfers_only_bot_count() {
        let cctv = Cctv::test_catalogue();
        let mut viewers = (1..=32)
            .map(|ip| Viewer::join(&cctv, "A", IpAddr::from([127, 0, 0, ip]), true).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            Viewer::join(&cctv, "A", IpAddr::from([127, 0, 0, 99]), true)
                .err()
                .unwrap()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        for _ in 0..20 {
            viewers[0].retarget("B", None).unwrap();
            viewers[0].retarget("A", None).unwrap();
        }
        viewers[0].retarget("B", None).unwrap();
        assert!(viewers[0].retarget("missing", None).is_err());
        {
            let registry = cctv.lock();
            assert_eq!(registry.ips.values().sum::<usize>(), 32);
            assert_eq!(registry.feeds["A"].viewers, 31);
            assert_eq!(registry.feeds["B"].viewers, 1);
        }
        drop(viewers);
        assert!(cctv.lock().ips.is_empty());
        let ip = IpAddr::from([127, 0, 0, 1]);
        let _one = Viewer::join(&cctv, "A", ip, true).unwrap();
        let _two = Viewer::join(&cctv, "B", ip, true).unwrap();
        assert_eq!(
            Viewer::join(&cctv, "A", ip, true).err().unwrap().0,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert!(Viewer::join(&cctv, "A", ip, false).is_ok());
    }

    #[test]
    fn perspective_retargets_recheck_source_at_commit() {
        let cctv = Cctv::test_catalogue();
        let mut viewer = Viewer::join(&cctv, "A", IpAddr::from([127, 0, 0, 1]), true).unwrap();
        cctv.entered("A", 3, 11);
        assert!(viewer.retarget("B", Some(1)).is_err());
        assert_eq!(cctv.lock().feeds["A"].viewers, 1);
        viewer.retarget("B", Some(3)).unwrap();
        assert_eq!(cctv.lock().feeds["B"].viewers, 1);
    }

    #[test]
    fn telemetry_aim_and_position_describe_actual_input_not_desired_decision() {
        let (content, mut view) = super::super::quest_tests::fixture();
        let mut inputs = crate::world::bot_inputs::Inputs::default();
        inputs.cursor = Some(Pos {
            x: view.position.x + 1.,
            y: view.position.y + 2.,
        });
        inputs.fire = true;
        view.inputs = Some(inputs);
        let decision = Decision {
            goal: Goal::Wait,
            movement: None,
            aim: Some(Pos { x: 0., y: 0. }),
            item: None,
            journey: None,
            chat: None,
        };
        let cctv = Cctv::default();
        cctv.entered("Triceps", view.session.player, view.session.account);
        cctv.decided(
            &view,
            &decision,
            "testing".into(),
            &Value::Null,
            &Brain::new(ARCHETYPES[0], &view),
            &content,
        );
        assert_eq!(
            cctv.live_bots()[0]["frame"]["aim"],
            json!(actual_aim(&view))
        );
        view.position.x += 3.;
        view.position.y -= 2.;
        view.tick += 1;
        cctv.inputs("Triceps", &view);
        let frame = &cctv.live_bots()[0]["frame"];
        assert_eq!(frame["x"], json!(view.position.x));
        assert_eq!(frame["y"], json!(view.position.y));
        assert_eq!(frame["tick"], json!(view.tick));
        assert_eq!(frame["aim"], json!(actual_aim(&view)));
        assert!(frame["inputs"].get("desired").is_none());
        view.inputs.as_mut().unwrap().fire = false;
        cctv.inputs("Triceps", &view);
        assert!(cctv.live_bots()[0]["frame"]["aim"].is_null());
        let mut brain = Brain::new(ARCHETYPES[0], &view);
        brain
            .plan
            .start(view.time_ms, plan::Owner::Goal, "testing plan".into());
        cctv.decided(
            &view,
            &decision,
            "testing".into(),
            &Value::Null,
            &brain,
            &content,
        );
        assert_eq!(cctv.live_bots()[0]["step"]["target"], "testing plan");
        assert_eq!(cctv.live_bots()[0]["events"][0]["reason"], "testing plan");
    }
}
