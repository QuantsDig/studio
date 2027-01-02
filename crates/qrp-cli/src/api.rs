//! The Service's HTTP API and the screen's static files (docs/spec/runtime.md §1.2).
//!
//! JSON over HTTP on 127.0.0.1. A request must name a loopback `Host` (and `Origin`, when it
//! has one) or the one public origin of `public-origin` (a reverse proxy such as
//! `tailscale serve`), and a `POST` / `PUT` must be `Content-Type: application/json`, so
//! another site open in the browser cannot drive the API. Responses never carry an API key.
//! With `lan-access`, a peer on the home LAN (not loopback) is served only what `lan::allows`
//! lists, under a LAN `Host` / `Origin`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use qrp_data::{DataPlane, Date};
use serde_json::{Value, json};

use crate::clock;
use crate::error::Error;
use crate::features;
use crate::fetch::{self, Providers};
use crate::home::Home;
use crate::http::{Request, Response};
use crate::lan::{self, Lan};
use crate::queue::{Origin, Queue, Refusal, Source, State as TaskState, Task};
use crate::setup::{self, Settings};
use crate::strategies;

/// From how long an answer of `/api/health` is written to the log (the time is the Data
/// Plane's opening).
const SLOW_HEALTH: Duration = Duration::from_secs(1);

/// How many tasks the screen's snapshot lists, newest first.
const LISTED_TASKS: usize = 20;
/// The seconds a trial over a real pair whose history is being taken in is asked to wait (the
/// rounds take about a day of bars per batch, 30 batches a minute).
const REAL_HISTORY_RETRY_S: u32 = 30;
/// How many unconfirmed plans are kept; older ones are forgotten.
const KEPT_PLANS: usize = 16;
/// The largest J-Quants requests per minute accepted (above the largest plan's 500).
const MAX_PER_MINUTE: u64 = 100_000;

pub struct App {
    pub build_id: String,
    pub data_root: PathBuf,
    /// The built screen (`web/` next to the binary in a release).
    pub web_dir: PathBuf,
    pub providers: Arc<Providers>,
    /// The account/market providers (provider.md): connections kept for the screen.
    hub: crate::provider_hub::Hub,
    live: Arc<crate::fx_live::FxLive>,
    /// The synthetic currency rates of the install's demo, while it is active (demo_synth.rs).
    demo_synth: Mutex<Option<Arc<crate::demo_synth::DemoSynth>>>,
    /// The hub of the made-up currency pair's place, while the pair is on (fx_synthetic.rs).
    fx_synthetic: Mutex<Option<Arc<crate::fx_synthetic::Synth>>>,
    /// The crypto trades written down for a while (crypto_ticks.rs).
    crypto_ticks: Arc<crate::crypto_ticks::CryptoTicks>,
    /// The features a handed-out build keeps shut (shut.rs); none in any other build.
    shut: crate::shut::Shut,
    /// What `fx-follow` follows, when the Service runs its rounds.
    follow: Option<Arc<crate::fx_follow::Settings>>,
    /// What `crypto-follow` follows, in the same way.
    crypto_follow: Option<Arc<crate::fx_follow::Settings>>,
    /// The authority (`host[:port]`) of the public origin `https://<authority>`, if any.
    public: Option<String>,
    /// The home-LAN networks (`lan-access`), if the screen is open to them.
    lan: Option<Lan>,
    /// The remote entry's origin (`remote-entry`), if the Service has the second door.
    remote: Option<crate::remote::Remote>,
    /// The token every call on the remote entry must carry (`remote-token`), if one is set.
    remote_token: Option<crate::remote::Token>,
    /// QQL computations in flight on the remote entry.
    remote_gate: crate::remote::Gate,
    /// The public demo's fence, when `public-demo` makes the Service one (public_demo.rs).
    public_demo: Option<crate::public_demo::PublicDemo>,
    state: Mutex<State>,
    previews: Arc<features::Previews>,
    /// The port this Service's screen is served on.
    port: u16,
    notifier: Arc<crate::notify::Notifier>,
    /// The speed runs the screen starts (bench.rs).
    bench: crate::bench::Runs,
    /// The event run by a program outside this binary (`bench_accel`).
    bench_accel: crate::bench_accel::Accel,
    /// Where a speed result is sent when a person sends it (bench_send.rs).
    bench_sender: crate::bench_send::Sender,
}

/// The body of a `POST /mcp` on the remote entry: Streamable HTTP's one-message-per-POST form
/// with no session and no server-sent events (every tool is request and answer; `GET` and
/// `DELETE` are 405). The caller has checked `Host` and `Origin`.
fn remote_mcp_body(request: &Request) -> Result<&str, Response> {
    if request.method != "POST" {
        return Err(Response::error(
            405,
            "METHOD_NOT_ALLOWED",
            "/mcp takes POST (one JSON-RPC message per request)",
        ));
    }
    if !request
        .content_type
        .as_deref()
        .is_some_and(|t| t.starts_with("application/json"))
    {
        return Err(Response::error(
            415,
            "UNSUPPORTED_MEDIA_TYPE",
            "the body must be application/json",
        ));
    }
    std::str::from_utf8(&request.body)
        .map_err(|_| Response::error(400, "INVALID_JSON", "the body is not UTF-8"))
}

/// What the Service keeps in memory only: connection checks and unconfirmed plans. Both are
/// gone after a restart; the screen then checks and plans again.
#[derive(Default)]
struct State {
    jquants_check: Option<Check>,
    boj_check: Option<Check>,
    plans: Vec<Plan>,
    next_plan: u64,
}

#[derive(Clone)]
struct Check {
    /// J-Quants: the subscription's first and latest day. 日本銀行: no first day, the latest
    /// day with a value.
    result: Result<(Option<Date>, Date), String>,
    checked_at: String,
}

#[derive(Clone)]
struct Plan {
    id: String,
    source: Source,
    from: Date,
    to: Date,
    daily: bool,
}

type Answer = Result<Response, Response>;

impl App {
    /// The demo's synthetic rates while the demo is active. Once its mark is gone (the person
    /// left it, or the fetched data took its place) the hub is dropped, which stops the
    /// provider's process; its files go with the demo's place at the next start.
    fn demo_synth(&self) -> Option<Arc<crate::demo_synth::DemoSynth>> {
        let mut kept = self
            .demo_synth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.is_some() && !crate::demo::active(&self.data_root) {
            *kept = None;
        }
        kept.clone()
    }

    /// The hub of the made-up currency pair while the pair is on. Once its mark is gone the
    /// hub is dropped, which stops the provider's process, and what the receiver holds of the
    /// pair is forgotten; its files go with the place at the next start.
    fn fx_synthetic(&self) -> Option<Arc<crate::fx_synthetic::Synth>> {
        let mut kept = self
            .fx_synthetic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.is_some() && !crate::fx_synthetic::active(&self.data_root) {
            *kept = None;
            self.live.forget(crate::fx_synthetic::PAIR);
        }
        kept.clone()
    }

    /// The pair of the demo's synthetic rates (or the made-up pair) a `POST /qql/run` asks of
    /// whose history is still being taken in for the first time, when there is one. None for a
    /// query of other pairs, one that plans only (`explain`), and a pair whose taking in has
    /// ended in any way.
    ///
    /// Also a pair of `fx-follow` whose history is being taken in (its rounds are catching up,
    /// or the pair was just added): it waits only when the period ends after what has come,
    /// because the bars are taken oldest first and the earlier ones are all there. The second
    /// of the answer is how far it has come (None for the synthetic pairs, which wait whole).
    fn history_starting(
        &self,
        body: &Value,
    ) -> Option<(&'static str, Option<crate::fx_follow::Reach>)> {
        if crate::qql::plan_asked(body) {
            return None;
        }
        let (demo, made_up) = (self.demo_synth(), self.fx_synthetic());
        if demo.is_none()
            && made_up.is_none()
            && self.follow.is_none()
            && self.crypto_follow.is_none()
        {
            return None;
        }
        let pairs = crate::qql::fx_pairs_asked(&self.data_root, body);
        if let Some(pair) = pairs.iter().find(|pair| {
            demo.as_ref().is_some_and(|demo| demo.is_taking_in(pair))
                || (**pair == crate::fx_synthetic::PAIR
                    && made_up.as_ref().is_some_and(|synth| synth.is_taking_in()))
        }) {
            return Some((pair, None));
        }
        // While the demo is active the pairs are the demo's (its own place), not the ones
        // `fx-follow` takes in.
        if demo.is_some() {
            return None;
        }
        let end = body["query"]["to"]
            .as_str()
            .and_then(qrp_qql::fx::instant)
            .map(|micros| micros.div_euclid(1_000_000));
        pairs.into_iter().find_map(|pair| {
            let reach = [&self.follow, &self.crypto_follow]
                .into_iter()
                .flatten()
                .find_map(|follow| follow.catching_up(pair))?;
            let short = match (reach, end) {
                (crate::fx_follow::Reach::Through(through), Some(end)) => through < end,
                _ => true,
            };
            short.then_some((pair, Some(reach)))
        })
    }

    /// `POST /api/fx/synthetic` `{"on": bool, "human_confirmed": true}`: turns the made-up
    /// currency pair on or off (runtime.md §1.6.2). On:
    /// the place, its mark and the bundled synthetic provider. Off: the mark is removed, the
    /// provider stops, and the place goes at the next start with every bar kept of the pair.
    fn set_fx_synthetic(&self, body: &Value) -> Answer {
        let Some(on) = body["on"].as_bool() else {
            return Err(Response::error(
                400,
                "INVALID_REQUEST",
                "on は true か false です",
            ));
        };
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(Response::error(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です",
            ));
        }
        // Until the install's demo stops showing invented rates under real pairs' names, the
        // two are not shown at once (both run the same bundled provider).
        if on && crate::demo::active(&self.data_root) {
            return Err(Response::error(
                409,
                "DEMO_ACTIVE",
                "合成データの間は、為替の画面に合成のレートがもう出ています。架空の通貨ペアは、合成データを外した後に入れられます",
            ));
        }
        let mut kept = self
            .fx_synthetic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if on && kept.is_none() {
            crate::fx_synthetic::turn_on(&self.data_root)
                .map_err(|error| internal(Error::Io("the made-up pair's place".into(), error)))?;
            *kept = crate::fx_synthetic::open(&self.data_root, &self.build_id, &self.live);
            if kept.is_none() {
                let _ = crate::fx_synthetic::turn_off(&self.data_root);
                return Err(Response::error(
                    500,
                    "FX_SYNTHETIC_NOT_STARTED",
                    "架空の通貨ペアを始められませんでした（Service のログに理由があります）",
                ));
            }
        } else if !on && crate::fx_synthetic::active(&self.data_root) {
            crate::fx_synthetic::turn_off(&self.data_root)
                .map_err(|error| internal(Error::Io("the made-up pair's place".into(), error)))?;
            *kept = None;
            self.live.forget(crate::fx_synthetic::PAIR);
        }
        Ok(Response::json(200, &json!({"fx_synthetic": {"on": on}})))
    }

    /// The providers' API: the Service's hub, and while the demo is active the demo's
    /// synthetic provider beside it (its row in the list, and the calls that name it).
    fn providers(&self, method: &str, rest: &[&str], body: &Value) -> Option<Answer> {
        if self.shut.names().is_empty() {
            return self.providers_all(method, rest, body);
        }
        // The providers of the markets of a shut feature are not listed and not approved.
        let shut_provider = |row: &Value| {
            self.shut.shuts_provider(
                row["name"].as_str().unwrap_or_default(),
                row["spec"]["markets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
        };
        if let [name, ..] = rest
            && !matches!(*name, "rescan")
        {
            let listed = crate::provider_hub::route(&self.hub, "GET", &[], &Value::Null)?;
            let listed: Value = listed
                .ok()
                .and_then(|r| serde_json::from_slice(&r.body).ok())
                .unwrap_or_default();
            let shut = listed["providers"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["name"].as_str() == Some(*name) && shut_provider(row))
            });
            if shut {
                return Some(Err(Response::error(
                    404,
                    "FEATURE_SHUT",
                    "this provider is not served by this version",
                )));
            }
        }
        let answer = self.providers_all(method, rest, body)?;
        Some(answer.map(|response| {
            let Ok(mut list) = serde_json::from_slice::<Value>(&response.body) else {
                return response;
            };
            let Some(rows) = list["providers"].as_array_mut() else {
                return response;
            };
            rows.retain(|row| !shut_provider(row));
            Response::json(response.status, &list)
        }))
    }

    fn providers_all(&self, method: &str, rest: &[&str], body: &Value) -> Option<Answer> {
        // The hub of invented rates beside the Service's own: the demo's, else the made-up
        // pair's (the pair is not turned on while the demo is active).
        let (demo, made_up) = (self.demo_synth(), self.fx_synthetic());
        let synth = match (&demo, &made_up) {
            (Some(demo), _) => &demo.hub,
            (None, Some(made_up)) => &made_up.hub,
            (None, None) => return crate::provider_hub::route(&self.hub, method, rest, body),
        };
        match (method, rest) {
            ("GET", []) | ("POST", ["rescan"]) => {
                let own = crate::provider_hub::route(&self.hub, method, rest, body)?;
                let demo = crate::provider_hub::route(synth, "GET", &[], body)?;
                Some(own.map(|own| {
                    let mut list: Value = serde_json::from_slice(&own.body).unwrap_or_default();
                    let rows = demo
                        .ok()
                        .and_then(|demo| serde_json::from_slice::<Value>(&demo.body).ok())
                        .and_then(|demo| demo["providers"].as_array().cloned())
                        .unwrap_or_default();
                    if let Some(providers) = list["providers"].as_array_mut() {
                        providers.extend(rows);
                    }
                    Response::json(200, &list)
                }))
            }
            (_, [name, ..]) if *name == crate::demo_synth::NAME => {
                crate::provider_hub::route(synth, method, rest, body)
            }
            _ => crate::provider_hub::route(&self.hub, method, rest, body),
        }
    }

    /// One fetch of the 1-minute bars of `pair` from `provider` for `fx-follow` or
    /// `crypto-follow` (fx_follow.rs): the history fetch the screen asks for, confirmed by the
    /// file the person wrote.
    pub fn follow(
        &self,
        kind: &crate::fx_follow::Kind,
        provider: &str,
        pair: &str,
    ) -> (u16, Value) {
        let body = json!({"market": kind.market, "id": kind.dataset, "symbol": pair,
            "fetch": true, "human_confirmed": true});
        let response = match self.hub.history_as(provider, &body, true) {
            Ok(response) | Err(response) => response,
        };
        let value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        (response.status, value)
    }

    /// One call of the hub for `provider_data_follow.rs`: the plan of the dataset (`fetch`
    /// false) or one batch of it, confirmed by the file the person wrote. The terms are not
    /// confirmed here: a dataset whose terms were not confirmed by hand is refused by the hub.
    pub fn follow_data(&self, provider: &str, dataset: &str, fetch: bool) -> (u16, Value) {
        let body = if fetch {
            json!({"id": dataset, "fetch": true, "human_confirmed": true})
        } else {
            json!({"id": dataset})
        };
        let response = match self.hub.data(provider, &body) {
            Ok(response) | Err(response) => response,
        };
        let value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        (response.status, value)
    }

    /// Removes the days' files of the bars made from the rates that are no longer read
    /// ([`crate::fx_live::FxLive::roll`]). Nothing is done when the history cannot be opened.
    pub fn roll_fx_live(&self) {
        let now = crate::clock::now_millis() as i64;
        let log = |line| crate::fx_view::fx_log(&self.data_root, line);
        if let Ok(view) = features::open_view(&self.data_root) {
            crate::fx_live::FxLive::roll(
                &self.data_root,
                &view,
                &qrp_data::FX_REAL_PAIRS,
                now,
                &log,
            );
        }
        // The made-up pair's files, against the history its own place holds.
        if let Some(synth) = self.fx_synthetic()
            && let Ok(view) = qrp_data::DataPlane::new(&synth.place).open_view()
        {
            let pairs = [crate::fx_synthetic::PAIR];
            crate::fx_live::FxLive::roll(&self.data_root, &view, &pairs, now, &log);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        build_id: String,
        data_root: PathBuf,
        web_dir: PathBuf,
        providers: Arc<Providers>,
        public: Option<String>,
        lan: Option<Lan>,
        previews: Arc<features::Previews>,
        port: u16,
        notifier: Arc<crate::notify::Notifier>,
    ) -> App {
        // Plugins shipped with a release sit next to the binary, as `web/` does.
        let hub = crate::provider_hub::Hub::open(
            &data_root,
            &web_dir.with_file_name("plugins"),
            &build_id,
        )
        .with_previews(Arc::clone(&previews));
        let live = crate::fx_live::FxLive::new(&data_root);
        {
            // A finished live bar: the pair's signals look at it, on a thread of their own.
            let (root, previews) = (data_root.clone(), Arc::clone(&previews));
            let settled = (root.clone(), Arc::clone(&previews));
            // Every rate: a held position whose stop or take-profit it reaches is called out
            // of at once (the look itself is a comparison; the writing is on its own thread).
            // The made-up pair's signals are those of its place (fx_synthetic.rs).
            let made_up = crate::fx_synthetic::PAIR;
            let place = crate::fx_synthetic::dir(&data_root);
            let rated = (data_root.clone(), place.clone());
            live.on_rate(Box::new(move |pair, bid, ask, at| {
                let root = if pair == made_up { &rated.1 } else { &rated.0 };
                crate::fx_watch::rate(root, pair, (bid, ask), at);
            }));
            let receiver = Arc::downgrade(&live);
            live.on_finished(Box::new(move |pair, closing| {
                let root = if pair == made_up { &place } else { &root };
                let (root, previews, receiver) =
                    (root.clone(), Arc::clone(&previews), receiver.clone());
                std::thread::spawn(move || {
                    if let Some(live) = receiver.upgrade() {
                        crate::fx_watch::live_bar(&root, &previews, &live, pair, Some(closing));
                    }
                });
            }));
            // A minute no pair gets a bar of any more: the signals that waited for a pair
            // their rules read look again.
            let (root, previews) = settled;
            let receiver = Arc::downgrade(&live);
            live.on_settled(Box::new(move || {
                let (root, previews, receiver) =
                    (root.clone(), Arc::clone(&previews), receiver.clone());
                std::thread::spawn(move || {
                    if let Some(live) = receiver.upgrade() {
                        crate::fx_watch::live_settled(&root, &previews, &live);
                        if crate::fx_synthetic::active(&root) {
                            let place = crate::fx_synthetic::dir(&root);
                            crate::fx_watch::live_settled(&place, &previews, &live);
                        }
                        // The records on the reference rates look when their file is new.
                        crate::fx_daily::reference_seen(&root, &previews, &live);
                    }
                });
            }));
        }
        {
            // The bars the signals read are made before the first bar comes, off this thread.
            let (root, previews) = (data_root.clone(), Arc::clone(&previews));
            std::thread::spawn(move || {
                crate::fx_watch::read_ahead(&root, &previews);
                if crate::fx_synthetic::active(&root) {
                    crate::fx_watch::read_ahead(&crate::fx_synthetic::dir(&root), &previews);
                }
            });
        }
        let crypto_ticks = crate::crypto_ticks::CryptoTicks::new(&data_root);
        let hub = hub.with_receivers(Some(Arc::clone(&live)), Some(Arc::clone(&crypto_ticks)));
        let demo_synth = Mutex::new(crate::demo_synth::open(&data_root, &build_id));
        let fx_synthetic = Mutex::new(crate::fx_synthetic::open(&data_root, &build_id, &live));
        App {
            live,
            crypto_ticks,
            demo_synth,
            fx_synthetic,
            follow: None,
            shut: crate::shut::Shut::none(),
            crypto_follow: None,
            build_id,
            data_root,
            web_dir,
            providers,
            hub,
            public,
            lan,
            remote: None,
            remote_token: None,
            remote_gate: crate::remote::Gate::default(),
            public_demo: None,
            state: Mutex::new(State::default()),
            previews,
            port,
            notifier,
            bench: Default::default(),
            bench_accel: Default::default(),
            bench_sender: Default::default(),
        }
    }

    /// Keeps the features of `shut` shut: 404 `FEATURE_SHUT` on their API, their providers out of
    /// the list, and `shut` in `GET /api/health` (shut.rs).
    pub fn with_shut(mut self, shut: crate::shut::Shut) -> App {
        self.shut = shut;
        self
    }

    /// Gives the Service its remote entry (remote.rs).
    pub fn with_follow(mut self, follow: Arc<crate::fx_follow::Settings>) -> App {
        self.follow = Some(follow);
        self
    }

    pub fn with_remote(mut self, remote: Option<crate::remote::Remote>) -> App {
        self.remote = remote;
        self
    }

    /// Gives the Service what `crypto-follow` follows.
    pub fn with_crypto_follow(mut self, follow: Arc<crate::fx_follow::Settings>) -> App {
        self.crypto_follow = Some(follow);
        self
    }

    /// Makes the Service a public demo: every request, from any peer, is served only as
    /// the fence lists it (public_demo.rs).
    pub fn with_public_demo(mut self, demo: Option<crate::public_demo::PublicDemo>) -> App {
        self.public_demo = demo;
        self
    }

    /// Makes the remote entry ask for `remote-token` on every call (remote.rs).
    pub fn with_remote_token(mut self, token: Option<crate::remote::Token>) -> App {
        self.remote_token = token;
        self
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queue(&self) -> Queue {
        Queue::new(&self.data_root)
    }

    pub fn handle(&self, request: &Request) -> Response {
        self.route(request).unwrap_or_else(|response| response)
    }

    /// A request on the remote entry's port (remote.rs): the origin's host, then only the calls
    /// the entry lists, then the same handlers as the screen's port.
    pub fn handle_remote(&self, request: &Request) -> Response {
        self.route_remote(request)
            .unwrap_or_else(|response| response)
    }

    fn route_remote(&self, request: &Request) -> Answer {
        let Some(remote) = &self.remote else {
            return Err(Response::error(404, "NOT_FOUND", "no such API"));
        };
        if !request
            .host
            .as_deref()
            .is_some_and(|host| remote.is_origin(host))
        {
            return Err(Response::error(
                403,
                "FORBIDDEN_HOST",
                "Host must be the origin of remote-entry",
            ));
        }
        if let Some(origin) = &request.origin
            && !origin.eq_ignore_ascii_case(&remote.origin())
        {
            return Err(Response::error(
                403,
                "FORBIDDEN_ORIGIN",
                "Origin must be the origin of remote-entry",
            ));
        }
        // Before the path is looked at: without the token nothing of this door is told.
        if let Some(token) = &self.remote_token
            && !request
                .bearer
                .as_deref()
                .is_some_and(|presented| token.matches(presented))
        {
            return Err(Response::error(
                401,
                "REMOTE_TOKEN_NEEDED",
                "この入口はトークンが要ります。QuantsDig を動かしている機械の remote-token の1行を、Authorization: Bearer <トークン> のヘッダーで送ってください",
            ));
        }
        refuse_unsafe_path(&request.path)?;
        let method = request.method.as_str();
        if request.path == "/mcp" {
            return self.remote_mcp(remote, request);
        }
        let Some(api) = request.path.strip_prefix("/api/") else {
            return Err(Response::error(404, "NOT_FOUND", "no such API"));
        };
        let segments: Vec<&str> = api.split('/').collect();
        if !crate::remote::allows(method, &segments) {
            return Err(Response::error(
                403,
                "REMOTE_NOT_ALLOWED",
                "この入口から呼べるのは、QQLの実行と結果の取得・Strategyの一覧と登録・ルール・healthだけです。それ以外は、QuantsDig を動かしているMac本体の画面(http://127.0.0.1)からだけできます",
            ));
        }
        if remote.read_only && crate::remote::changes(method, &segments) {
            return Err(Response::error(
                403,
                "REMOTE_READ_ONLY",
                "この入口は読むだけです(remote-entry の read-only)。Strategy の保存と削除はできません",
            ));
        }
        // A place is held until the answer is made; QQL runs are not streamed.
        let _place = if crate::remote::is_heavy(method, &segments) {
            Some(self.remote_gate.enter().ok_or_else(|| {
                Response::error(
                    429,
                    "REMOTE_BUSY",
                    "この入口では、QQLの計算を同時に2つまでしか動かしません。少し待ってやり直してください",
                )
            })?)
        } else {
            None
        };
        self.dispatch(request, &segments)
    }

    /// `POST /mcp` on the remote entry: a request gets its answer as `application/json`, a
    /// notification 202. A tool's call that computes takes one of the entry's places for
    /// computations. The tools ask this Service on its screen's port.
    fn remote_mcp(&self, remote: &crate::remote::Remote, request: &Request) -> Answer {
        self.mcp(request, remote.read_only, self.public.as_deref())
    }

    /// `POST /mcp` on the screen's own port, for an AI client that speaks MCP over HTTP
    /// (docs/spec/runtime.md §1.3): the same tools as the remote entry's, saving and deleting
    /// a Strategy among them (the user 2026-12-17). The caller refused a LAN peer (the LAN
    /// table has no `/mcp`) and a Host or Origin that is not this machine's or `public-origin`;
    /// what is left came through this machine, as for every other request of the screen
    /// (the user 2026-12-19).
    fn local_mcp(&self, request: &Request) -> Answer {
        self.mcp(request, false, None)
    }

    /// One `POST /mcp`, whichever door it came by (the caller checked who asks).
    fn mcp(&self, request: &Request, read_only: bool, screen: Option<&str>) -> Answer {
        let body = remote_mcp_body(request)?;
        let _place = if crate::mcp::remote_computes(body) {
            Some(self.remote_gate.enter().ok_or_else(|| {
                Response::error(
                    429,
                    "REMOTE_BUSY",
                    "この入口では、計算を同時に2つまでしか動かしません。少し待ってやり直してください",
                )
            })?)
        } else {
            None
        };
        let port = self.port;
        Ok(
            match crate::mcp::handle_remote(body, read_only, port, screen) {
                Some(answer) => Response::json(200, &answer),
                None => Response {
                    status: 202,
                    content_type: "application/json",
                    body: Vec::new(),
                    cacheable: false,
                    gzipped: false,
                    stream: None,
                    retry_after: None,
                },
            },
        )
    }

    /// A request to a public demo (public_demo.rs): from any peer, loopback too (a health
    /// probe goes through the table like a visitor). `Host` is whatever the front gives the
    /// demo; an `Origin` must be the demo's own, and the call must be one the table lists.
    fn route_public_demo(
        &self,
        demo: &crate::public_demo::PublicDemo,
        request: &Request,
    ) -> Answer {
        let Some(host) = request.host.as_deref().filter(|host| !host.is_empty()) else {
            return Err(Response::error(403, "FORBIDDEN_HOST", "Host is needed"));
        };
        if let Some(origin) = &request.origin
            && !origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"))
                .is_some_and(|authority| authority.eq_ignore_ascii_case(host))
        {
            return Err(Response::error(
                403,
                "FORBIDDEN_ORIGIN",
                "Origin must be this demo's own",
            ));
        }
        refuse_unsafe_path(&request.path)?;
        let method = request.method.as_str();
        let Some(api) = request.path.strip_prefix("/api/") else {
            return match method {
                "GET" => Ok(self.static_file(&request.path, request.gzip())),
                _ => Err(Response::error(
                    405,
                    "METHOD_NOT_ALLOWED",
                    "only GET serves the screen",
                )),
            };
        };
        let segments: Vec<&str> = api.split('/').collect();
        if !crate::public_demo::allows(method, &segments) {
            return Err(Response::error(
                403,
                "PUBLIC_DEMO_NOT_ALLOWED",
                crate::public_demo::refusal(method, &segments),
            ));
        }
        if crate::public_demo::machine_only(method, &segments) && !request.peer.is_loopback() {
            return Err(Response::error(
                403,
                "PUBLIC_DEMO_NOT_ALLOWED",
                "この口は、この機械からだけ答えます",
            ));
        }
        // The pair the demo shows has its history in before anything is answered: a trial
        // over a part of the bars would give another result than the whole (found at the
        // container's start), and a probe of `health` asks whether the demo is ready.
        if crate::fx_synthetic::active(&self.data_root)
            && !crate::public_demo::answers_while_starting(method, &segments)
            && !self.fx_synthetic().is_some_and(|synth| synth.is_ready())
        {
            return Err(Response::error(
                503,
                "PUBLIC_DEMO_STARTING",
                "公開デモを起こしています。数秒待ってやり直してください",
            )
            .retrying_after(crate::public_demo::STARTING_RETRY_S));
        }
        let _place = if crate::public_demo::is_trial(method, &segments) {
            if let Ok(body) = serde_json::from_slice::<Value>(&request.body)
                && let Some(why) = crate::public_demo::trial_refusal(&segments, &body)
            {
                return Err(Response::error(403, "PUBLIC_DEMO_NOT_ALLOWED", why));
            }
            Some(demo.trial().ok_or_else(|| {
                Response::error(
                    429,
                    "PUBLIC_DEMO_BUSY",
                    "公開デモが混んでいます。少し待ってやり直してください",
                )
            })?)
        } else {
            None
        };
        self.dispatch(request, &segments)
    }

    fn route(&self, request: &Request) -> Answer {
        if let Some(demo) = &self.public_demo {
            return self.route_public_demo(demo, request);
        }
        let public = self.public.as_deref();
        // A peer that is not this machine (and not a reverse proxy on it) is a LAN peer.
        let lan_peer = !request.peer.is_loopback();
        if lan_peer {
            self.check_lan(request)?;
        } else {
            if !request
                .host
                .as_deref()
                .is_some_and(|host| loopback_authority(host) || Some(host) == public)
            {
                return Err(Response::error(
                    403,
                    "FORBIDDEN_HOST",
                    "Host must be 127.0.0.1, localhost or the host of public-origin",
                ));
            }
            if let Some(origin) = &request.origin
                && !origin
                    .strip_prefix("http://")
                    .is_some_and(loopback_authority)
                && (public.is_none() || origin.strip_prefix("https://") != public)
            {
                return Err(Response::error(
                    403,
                    "FORBIDDEN_ORIGIN",
                    "Origin must be 127.0.0.1, localhost or public-origin",
                ));
            }
        }
        refuse_unsafe_path(&request.path)?;
        let method = request.method.as_str();
        if request.path == "/mcp" {
            // The LAN table lists no `/mcp`: a LAN peer's tools would be the screen's own.
            if lan_peer {
                return Err(Response::error(
                    403,
                    "LAN_LOCAL_ONLY",
                    "この入口(/mcp)は、QuantsDig を動かしているMac本体の画面(http://127.0.0.1)からだけ使えます",
                ));
            }
            return self.local_mcp(request);
        }
        let Some(api) = request.path.strip_prefix("/api/") else {
            return match method {
                "GET" => Ok(self.static_file(&request.path, request.gzip())),
                _ => Err(Response::error(
                    405,
                    "METHOD_NOT_ALLOWED",
                    "only GET serves the screen",
                )),
            };
        };
        let segments: Vec<&str> = api.split('/').collect();
        if lan_peer && !lan::allows(method, &segments) {
            return Err(Response::error(
                403,
                "LAN_LOCAL_ONLY",
                "この操作(認証情報・予算などの設定・データ取得・Live口座・通知)は、QuantsDig を動かしているMac本体の画面(http://127.0.0.1)からだけできます",
            ));
        }
        // What is refused to a LAN peer is refused above. Every other request came through
        // this machine (its own screen, or the proxy of public-origin on it) and does whatever
        // the screen does: the orders, the marks, the rates written down, the consent and
        // the rest are not kept to this machine's own screen (the user, 2026-12-19: the
        // Service is also put on another machine, and who may reach it is the entry's
        // matter, the tailnet's ACL today).
        self.dispatch(request, &segments)
    }

    /// One look at the plans of the orders pressed for by hand (fx_orders.rs).
    pub(crate) fn look_at_fx_orders(&self) {
        let tell = |subject: &str, text: &str| {
            self.notifier.send_all(&self.data_root, subject, text);
        };
        // The made-up pair's, at its venue, after the Service's own. Nobody is notified of
        // it: what is filled there is invented, and a notice of it would read as one of a
        // real order.
        let synth = self.fx_synthetic();
        let mut desks: Vec<crate::fx_orders::Looked<'_>> =
            vec![(&self.data_root, &self.hub, &tell)];
        if let Some(synth) = &synth {
            desks.push((&synth.place, &synth.hub, &|_, _| {}));
        }
        crate::fx_orders::look(&desks, &self.live);
    }

    /// One look at the orders sent for the signals of marked bindings (fx_auto.rs).
    pub(crate) fn look_at_fx_auto(&self) {
        let tell = |subject: &str, text: &str| {
            self.notifier.send_all(&self.data_root, subject, text);
        };
        // The made-up pair's too (as [`App::look_at_fx_orders`]: nobody is notified).
        let synth = self.fx_synthetic();
        let mut desks: Vec<crate::fx_orders::Looked<'_>> =
            vec![(&self.data_root, &self.hub, &tell)];
        if let Some(synth) = &synth {
            desks.push((&synth.place, &synth.hub, &|_, _| {}));
        }
        crate::fx_orders::auto::look(&desks, &self.live);
    }

    /// The data root and the hub the currency orders of `request` go by: the made-up pair's
    /// place and its hub for an account of the made-up venue, the Service's own otherwise.
    fn fx_orders_of(
        &self,
        request: &Request,
        body: &Value,
    ) -> Option<Arc<crate::fx_synthetic::Synth>> {
        crate::fx_orders::account_named(&request.method, &request.query, body)
            .filter(|id| crate::fx_synthetic::is_account(id))
            .and_then(|_| self.fx_synthetic())
    }

    /// The API under `/api/` (the segments after `api/`), once the caller has decided that the
    /// request may reach it (`route` for the screen's port, `route_remote` for the remote entry).
    fn dispatch(&self, request: &Request, segments: &[&str]) -> Answer {
        let method = request.method.as_str();
        // A feature the handed-out build keeps shut has no API here (shut.rs).
        if let Some(feature) = segments.first().and_then(|first| self.shut.api_of(first)) {
            return Err(Response::error(
                404,
                "FEATURE_SHUT",
                &format!("{feature} is not served by this version"),
            ));
        }
        let body = match method {
            "POST" | "PUT" => {
                if !request
                    .content_type
                    .as_deref()
                    .is_some_and(|t| t.starts_with("application/json"))
                {
                    return Err(Response::error(
                        415,
                        "UNSUPPORTED_MEDIA_TYPE",
                        "the body must be application/json",
                    ));
                }
                serde_json::from_slice::<Value>(&request.body)
                    .map_err(|_| Response::error(400, "INVALID_JSON", "the body is not JSON"))?
            }
            _ => Value::Null,
        };
        // A QQL query (or a Strategy to save) that names an asset of a shut feature is refused
        // as its API is: its path (`/api/qql/run`) is not the feature's, but the trial would be
        // of nothing the build has.
        if matches!(segments.first(), Some(&"qql" | &"strategies"))
            && !self.shut.names().is_empty()
            && let Some(feature) = self
                .shut
                .asset_in(&body.to_string())
                .or_else(|| self.shut.import_in(&body))
        {
            return Err(Response::error(
                404,
                "FEATURE_SHUT",
                &format!("{feature} is not served by this version"),
            ));
        }
        match (method, segments) {
            ("GET", ["health"]) => Ok(self.health()),
            // Asked by `start`: that this build answers, and nothing of the data.
            ("GET", ["alive"]) => Ok(Response::json(200, &json!({"build_id": self.build_id}))),
            ("GET", ["consent"]) => crate::consent::read(&self.data_root),
            // A person reads the texts and presses (the body says so, consent.rs).
            ("POST", ["consent"]) => crate::consent::agree(&self.data_root, &body, &self.build_id),
            ("GET", ["lot-sizes"]) => crate::lot_sizes::read(&self.data_root),
            // A unit changes the quantities of every later run: a person tells it.
            ("POST", ["lot-sizes"]) => crate::lot_sizes::tell(&self.data_root, &body),
            ("GET", ["mcp"]) => self.mcp_config(),
            ("GET", ["rules"]) => Ok(crate::rules::respond(&self.build_id)),
            // The handbook's text as the tools handbook_read and handbook_search give it (compiled in, no data).
            ("GET", ["handbook"]) => Ok(crate::mcp_handbook::respond(false, &request.query)),
            ("GET", ["handbook", "search"]) => {
                Ok(crate::mcp_handbook::respond(true, &request.query))
            }
            ("POST", ["earnings-calendar"]) => {
                crate::earnings_calendar::earnings_calendar(&self.data_root, &body)
            }
            ("GET", ["setup"]) => self.snapshot(),
            ("PUT", ["setup", "credentials", "jquants"]) => self.save_credential(&body),
            ("PUT", ["setup", "jquants", "rate-limit"]) => self.save_rate_limit(&body),
            ("POST", ["setup", source, "check"]) => self.check(source_of(source)?),
            ("PUT", ["setup", "jquants", "daily"]) => self.save_daily(&body),
            ("PUT", ["setup", "settings"]) => self.save_settings(&body),
            ("POST", ["setup", "demo", "finish"]) => self.finish_demo(&body),
            ("POST", ["fx", "synthetic"]) => self.set_fx_synthetic(&body),
            ("GET", ["bench"]) => {
                let mut state = self.bench.state();
                state["accel"] = self.bench_accel.state();
                Ok(Response::json(200, &state))
            }
            // It takes this machine's processor for a few seconds: started at its own screen only.
            ("POST", ["bench"]) => self.start_bench(&body),
            ("POST", ["bench", "accel"]) => self.start_bench_accel(&body),
            ("POST", ["bench", "accel", "stop"]) => self.stop_bench_accel(),
            ("GET", ["bench", "outgoing"]) => self.bench_outgoing(&request.query),
            ("POST", ["bench", "send"]) => self.bench_send(&body),
            ("POST", ["bench", "withdraw"]) => self.bench_withdraw(&body),
            ("POST", ["bench", "forget"]) => self.bench_forget(&body),
            ("POST", ["setup", "upgrade"]) => self.upgrade(&body),
            ("POST", ["setup", "plans"]) => self.plan(&body),
            ("POST", ["setup", "plans", id, "confirm"]) => self.confirm(id, &body),
            ("POST", ["setup", "tasks", id, "cancel"]) => self.cancel(task_id(id)?),
            ("POST", ["setup", "tasks", id, "resume"]) => self.resume(task_id(id)?),
            (_, ["features", rest @ ..]) => features::route(
                &self.data_root,
                &self.previews,
                method,
                rest,
                &request.query,
                &body,
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["parts", rest @ ..]) => crate::parts::route(&self.data_root, method, rest, &body)
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["strategies", rest @ ..]) => {
                let body =
                    crate::run_setup::with_declared_rules(body, "INVALID_PREVIEW", |name| {
                        self.hub.account_rules(name)
                    })?;
                strategies::route(
                    &self.data_root,
                    &self.previews,
                    &self.build_id,
                    method,
                    rest,
                    &body,
                )
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            ("GET", ["fx", "ticker"]) => match self.demo_synth() {
                Some(synth) => crate::fx_view::ticker(&synth.place, &synth.hub, &synth.live),
                None => crate::fx_view::ticker(&self.data_root, &self.hub, &self.live),
            },
            ("GET", ["fx", "stream"]) => match self.demo_synth() {
                Some(synth) => synth.live.stream(&request.query),
                None => self.live.stream(&request.query),
            },
            ("GET" | "PUT", ["fx", "follow"]) => match &self.follow {
                None => Err(Response::error(
                    404,
                    "FX_FOLLOW_UNAVAILABLE",
                    "この起動では為替の足の取り込みを回していません",
                )),
                Some(follow) if method == "GET" => follow.read(),
                Some(follow) => {
                    follow.put(&body, &|line| crate::fx_view::fx_log(&self.data_root, line))
                }
            },
            ("GET" | "PUT", ["crypto", "follow"]) => match &self.crypto_follow {
                None => Err(Response::error(
                    404,
                    "CRYPTO_FOLLOW_UNAVAILABLE",
                    "この起動では暗号資産の足の取り込みを回していません",
                )),
                Some(follow) if method == "GET" => follow.read(),
                Some(follow) => {
                    follow.put(&body, &|line| crate::fx_view::fx_log(&self.data_root, line))
                }
            },
            ("GET", ["fx", "ticks", "capture"]) => self.live.ticks().read(),
            ("PUT", ["fx", "ticks", "capture"]) => self.live.ticks().put(&body, self.live.now_ms()),
            ("GET", ["crypto", "ticks", "capture"]) => self.crypto_ticks.read(),
            ("GET", ["fx", "ticks", "bars" | "held", ..]) => crate::tick_bars::route(
                crate::tick_bars::Source::Fx,
                &self.data_root,
                &self.previews,
                method,
                &segments[2..],
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            ("PUT", ["crypto", "ticks", "capture"]) => self.crypto_ticks.put(&body),
            // The latest trades pushed (crypto_push.rs): the same as the reads of `recent`, one open stream for them.
            ("GET", ["crypto", "stream"]) => self.crypto_ticks.stream(&request.query),
            ("GET", ["crypto", "ticks", "recent", symbol, rest @ ..]) => {
                let place = match rest {
                    [] => None,
                    [day, at] => Some((*day, *at)),
                    _ => return Err(Response::error(404, "NOT_FOUND", "no such API")),
                };
                crate::tick_bars::recent(&self.data_root, symbol, place, &|key| {
                    self.crypto_ticks.writing(key)
                })
            }
            ("GET", ["fx", "ticks", "drift", pair, from, to]) => {
                crate::fx_ticks::drift(&self.data_root, pair, from, to)
            }
            ("GET", ["fx", "live", pair]) => self.live.read(pair),
            ("GET", ["fx", "live", pair, "compare", day]) => features::open_view(&self.data_root)
                .and_then(|view| self.live.compare(&view, pair, day)),
            ("GET", ["fx", "shapes", pair, frame]) => {
                crate::fx_view::shapes(&self.data_root, &self.previews, pair, frame, &request.query)
            }
            // Shut with the rest of `/api/crypto/` where it is shut (not a door of the demo).
            ("GET", ["crypto", "shapes", symbol, frame]) => crate::crypto_view::shapes(
                &self.data_root,
                &self.previews,
                symbol,
                frame,
                &request.query,
            ),
            ("GET", ["fx", "auto", "outcomes"]) => {
                let made_up = self.fx_orders_of(request, &body);
                crate::fx_orders::route(
                    made_up.as_ref().map_or(&self.data_root, |s| &s.place),
                    made_up.as_ref().map_or(&self.hub, |s| &s.hub),
                    &self.live,
                    method,
                    &["auto", "outcomes"],
                    &request.query,
                    &body,
                )
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            // Whether the ledgers of an account are there, and making a ledger that was made and is gone again (this screen only); and the
            // person's word that a plan that holds an AI's new orders back was looked at.
            (_, ["fx", "ledger"])
            | (_, ["fx", "ledger", "restart"])
            | (_, ["fx", "ledger", "checked"])
            | (_, ["fx", "orders", "checked"]) => {
                let made_up = self.fx_orders_of(request, &body);
                crate::fx_orders::route(
                    made_up.as_ref().map_or(&self.data_root, |s| &s.place),
                    made_up.as_ref().map_or(&self.hub, |s| &s.hub),
                    &self.live,
                    method,
                    &segments[1..],
                    &request.query,
                    &body,
                )
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            (_, ["fx", rest @ ("orders" | "positions" | "auto" | "book")]) => {
                let made_up = self.fx_orders_of(request, &body);
                crate::fx_orders::route(
                    made_up.as_ref().map_or(&self.data_root, |s| &s.place),
                    made_up.as_ref().map_or(&self.hub, |s| &s.hub),
                    &self.live,
                    method,
                    std::slice::from_ref(rest),
                    &request.query,
                    &body,
                )
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            (_, ["fx", "daily", rest @ ..]) => crate::fx_daily::route(
                &self.data_root,
                &self.previews,
                &self.live,
                method,
                rest,
                &body,
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["fx", rest @ ..]) => {
                // While the demo is active the pairs and the bars are the demo's (its Data
                // Plane and the live bars of its synthetic rates); the rest stays the home's.
                let synth = match (method, rest) {
                    ("GET", ["pairs"] | ["bars", ..]) => self.demo_synth(),
                    _ => None,
                };
                let root = synth.as_ref().map_or(&self.data_root, |synth| &synth.place);
                let answer = crate::fx_view::route(root, &self.previews, method, rest, &body)
                    .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")));
                // A pair of the demo whose history is still being taken in says so
                // (`taking_in`): what it holds now is not all it will hold, and the examples
                // of `qql_examples` are placed on the days it will hold.
                match (&synth, answer) {
                    (Some(synth), Ok(response)) if matches!(rest, ["pairs"]) => {
                        let mut pairs: Value =
                            serde_json::from_slice(&response.body).unwrap_or_default();
                        for row in pairs["pairs"].as_array_mut().into_iter().flatten() {
                            if row["pair"]
                                .as_str()
                                .is_some_and(|pair| synth.is_taking_in(pair))
                            {
                                row["taking_in"] = json!(true);
                            }
                        }
                        Ok(Response::json(response.status, &pairs))
                    }
                    (_, answer) => answer,
                }
            }
            (_, ["crypto", rest @ ..]) => crate::crypto_view::route(
                &self.data_root,
                &self.previews,
                self.crypto_follow.as_deref(),
                method,
                rest,
                &body,
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            // A trial over a pair whose history is still being taken in for the first time
            // reads the bars that are in, the old ones first, and would answer as if they
            // were all: it is asked to wait instead. A sweep begun on it too.
            ("POST", ["qql", "run"] | ["qql", "sweeps"])
                if self.history_starting(&body).is_some() =>
            {
                let (pair, reach) = self.history_starting(&body).unwrap_or_default();
                let (ja, en) = (
                    |seconds| crate::public_demo::not_ready_ja(seconds),
                    |seconds| crate::public_demo::not_ready_en(seconds),
                );
                Err(match reach {
                    None => {
                        let seconds = crate::public_demo::STARTING_RETRY_S;
                        Response::error(
                            503,
                            "FX_HISTORY_STARTING",
                            &format!(
                                "{pair} の合成の履歴を取り込んでいます（途中の足だけで試算すると、期間の終わりが欠けた結果になるので、試算を断っています）。{} / The synthetic history of {pair} is being taken in (a run on the bars that are in so far would miss the end of the period, so it is refused). {}",
                                ja(seconds),
                                en(seconds)
                            ),
                        )
                        .retrying_after(seconds)
                    }
                    Some(reach) => {
                        let (through_ja, through_en) = match reach {
                            crate::fx_follow::Reach::Through(at) => {
                                let at = qrp_provider::time::format_rfc3339_utc(at);
                                (
                                    format!("（{at} まで入りました）"),
                                    format!(" (in through {at})"),
                                )
                            }
                            crate::fx_follow::Reach::Nothing => (String::new(), String::new()),
                        };
                        Response::error(
                            503,
                            "FX_HISTORY_STARTING",
                            &format!(
                                "{pair} の履歴を取り込んでいます{through_ja}。期間の終わりまで入ってから試算します（途中の足だけで試算すると、期間の終わりが欠けた結果になるため）。{} / The history of {pair} is being taken in{through_en}. A run is made once the bars reach the end of the period (a run on the bars that are in so far would miss the end of it). {}",
                                ja(REAL_HISTORY_RETRY_S),
                                en(REAL_HISTORY_RETRY_S)
                            ),
                        )
                        .retrying_after(REAL_HISTORY_RETRY_S)
                    }
                })
            }
            // The runs of the history, without running anything (the tool qql_results).
            ("GET", ["qql", "history"]) => crate::qql::history(&self.data_root, &request.query),
            // The rows done of a sweep (the page's `offset`, `limit`, `order_by` are the query).
            ("GET", ["qql", "sweeps", id, "rows"]) => crate::qql_sweep::rows(id, &request.query),
            (_, ["qql", rest @ ..]) => {
                crate::qql::route(&self.data_root, &self.previews, method, rest, &body)
                    .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            ("GET", ["live-report"]) => crate::live_report::get(&self.data_root),
            (_, ["reports", rest @ ..]) => crate::report::route(&self.data_root, method, rest)
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["notify", rest @ ..]) => {
                crate::notify::route(&self.notifier, &self.data_root, method, rest, &body)
                    .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            // Why the data may be in a new place (the desktop app could not choose between homes of earlier names); what the app told.
            (_, ["earlier-homes", rest @ ..]) => crate::earlier_homes::route(
                method,
                rest,
                std::env::var(crate::earlier_homes::ENV).ok().as_deref(),
            ),
            (_, ["updates", rest @ ..]) => {
                crate::updates::route(&self.data_root, method, rest, &body)
                    .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            (_, ["providers", rest @ ..]) => self
                .providers(method, rest, &body)
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["accounts", rest @ ..]) => {
                crate::accounts::route(&self.data_root, &self.hub, method, rest, &body)
                    .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            (_, ["practices", rest @ ..]) => crate::practices::route(
                &self.data_root,
                &self.previews,
                &self.build_id,
                method,
                rest,
                &body,
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["operations", rest @ ..]) => crate::operations::route(
                &self.data_root,
                &self.previews,
                &self.build_id,
                method,
                rest,
                &body,
            )
            .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API"))),
            (_, ["tradings", rest @ ..]) => {
                let body =
                    crate::run_setup::with_declared_rules(body, "INVALID_TRADING", |name| {
                        self.hub.account_rules(name)
                    })?;
                crate::tradings::route(
                    &self.data_root,
                    &self.previews,
                    &self.build_id,
                    method,
                    rest,
                    &body,
                )
                .unwrap_or_else(|| Err(Response::error(404, "NOT_FOUND", "no such API")))
            }
            _ => Err(Response::error(404, "NOT_FOUND", "no such API")),
        }
    }

    /// A LAN peer must be inside an allowed network and name the Service by a LAN address or
    /// a `.local` name (not `localhost`, not a name of someone else's DNS), and so must its
    /// `Origin`, which is `http://` here.
    fn check_lan(&self, request: &Request) -> Result<(), Response> {
        let Some(lan) = &self.lan else {
            return Err(Response::error(
                403,
                "FORBIDDEN_PEER",
                "the Service is not open to the LAN",
            ));
        };
        if !lan.allows_peer(request.peer) {
            return Err(Response::error(
                403,
                "FORBIDDEN_PEER",
                "this address is not in lan-access",
            ));
        }
        if !request
            .host
            .as_deref()
            .is_some_and(|host| lan.allows_authority(host))
        {
            return Err(Response::error(
                403,
                "FORBIDDEN_HOST",
                "Host must be this machine's LAN address or its .local name with the Service's port",
            ));
        }
        if let Some(origin) = &request.origin
            && !origin
                .strip_prefix("http://")
                .is_some_and(|authority| lan.allows_authority(authority))
        {
            return Err(Response::error(
                403,
                "FORBIDDEN_ORIGIN",
                "Origin must be this machine's LAN address or its .local name",
            ));
        }
        Ok(())
    }

    fn health(&self) -> Response {
        let started = std::time::Instant::now();
        let readable =
            self.data_root.is_dir() && DataPlane::new(&self.data_root).open_view().is_ok();
        // Said in the log when slow: `doctor` or a screen waited for it.
        if started.elapsed() >= SLOW_HEALTH {
            eprintln!(
                "qrp service: /api/health took {} ms to open the Data Plane",
                started.elapsed().as_millis()
            );
        }
        Response::json(
            200,
            &json!({"build_id": self.build_id, "data_root_readable": readable,
                "shut": self.shut.names()}),
        )
    }

    /// `GET /api/mcp`: how an AI client registers `quantsdig mcp --read-only` for this home (the
    /// screen shows it to copy). `stable`: the command follows `current` over an `update`
    /// (a shell on Unix); where it is false (Windows) the command names this build's binary
    /// and is copied again after an `update`.
    fn mcp_config(&self) -> Answer {
        let internal = |error: Error| {
            eprintln!("qrp service: mcp: {error}");
            Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
        };
        let root = self.data_root.parent().ok_or_else(|| {
            Response::error(500, "INTERNAL", "the data root is not inside a home")
        })?;
        let home = Home::at(root.to_path_buf());
        let build = home.current().map_err(internal)?;
        let exe = home
            .release(&build)
            .join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX));
        let home_text = root.display().to_string();
        let (command, args, stable) = if cfg!(windows) {
            (
                exe.display().to_string(),
                vec!["mcp", "--read-only"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                false,
            )
        } else {
            (
                "/bin/sh".to_owned(),
                vec!["-c".to_owned(), crate::home::shell_exec("mcp --read-only")],
                true,
            )
        };
        Ok(Response::json(
            200,
            &json!({
                "command": command,
                "args": args,
                "env": {crate::home::HOME_VARS.0: home_text},
                "stable": stable,
            }),
        ))
    }

    /// `GET /api/setup`: everything the data settings screen shows.
    fn snapshot(&self) -> Answer {
        // A Data Plane of an older format is shown as such (the screen is where it is set up
        // again), with no coverage, and so is a sealed one whose key is not on this machine;
        // any other failure is the Service's.
        let (view, outdated, key_missing) = match DataPlane::new(&self.data_root).open_view() {
            Ok(view) => (Some(view), false, false),
            Err(qrp_data::Error::Outdated) => (None, true, false),
            Err(error) if crate::features::key_missing(&error) => (None, false, true),
            Err(error) => {
                return Err(internal(Error::Op(format!("open the Data Plane: {error}"))));
            }
        };
        let tasks = self.queue().tasks().map_err(internal)?;
        let fetched_at = |source: Source| {
            tasks
                .iter()
                .filter(|t| t.source == source && t.state == TaskState::Completed)
                .filter_map(|t| t.finished_at.clone())
                .max()
        };
        let jquants_coverage = view
            .as_ref()
            .and_then(|v| v.daily_market_coverage())
            .map(|c| {
                json!({"first": c.first, "last": c.last, "instruments": c.instruments,
                   "fetched_at": fetched_at(Source::Jquants)})
            });
        let boj_coverage = view.as_ref().and_then(|v| v.fx_usdjpy_range()).map(|(first, last)| {
            json!({"first": first, "last": last, "fetched_at": fetched_at(Source::Boj)})
        });
        let (per_minute, rate_limit_error) = match fetch::jquants_per_minute(&self.data_root) {
            Ok(n) => (Some(n), None),
            Err(code) => (None, Some(code)),
        };
        let daily = setup::daily(&self.data_root).map_err(internal)?;
        let settings = setup::settings(&self.data_root).map_err(internal)?;
        let state = self.state();
        let listed: Vec<&Task> = tasks.iter().rev().take(LISTED_TASKS).collect();
        // The built-in sources as declared (data.md §2.3), with what this data root holds of
        // each: read from the manifest's ranges and the files' presence, nothing is scanned.
        let covered = view
            .as_ref()
            .map(|v| v.relation_coverage())
            .unwrap_or_default();
        let sources: Vec<Value> = qrp_data::BUILTIN_SOURCES
            .iter()
            .map(|source| {
                let relations: Vec<Value> = covered
                    .iter()
                    .filter(|c| source.relations.contains(&c.relation))
                    .map(|c| {
                        json!({"relation": c.relation, "rows": c.rows,
                            "first": c.range.map(|r| r.0), "last": c.range.map(|r| r.1)})
                    })
                    .collect();
                let series: Vec<Value> = source
                    .series
                    .iter()
                    .map(|name| {
                        let kept = self.data_root.join("series").join(name).is_file();
                        json!({"file": name, "kept": kept})
                    })
                    .collect();
                let holds = covered
                    .iter()
                    .any(|c| source.relations.contains(&c.relation) && c.rows > 0)
                    || series.iter().any(|s| s["kept"] == Value::Bool(true));
                json!({
                    "id": source.id, "name": source.name, "kind": "DATA",
                    "markets": source.markets, "needs_key": source.needs_key,
                    "arrival": source.arrival.code(), "holds": holds,
                    "relations": relations, "series": series,
                })
            })
            .collect();
        // The kinds of real data this data root holds (the demo's synthetic bars are not
        // counted: `demo` tells of them).
        let data_kinds = json!({
            "jp_equity": view.as_ref().is_some_and(|v| v.daily_market_coverage().is_some()),
            "fx": view.as_ref().is_some_and(|v| v.fx_bar_m1_coverage().is_some()),
        });
        Ok(Response::json(
            200,
            &json!({
                "jquants": {
                    "credential": self.credential_state(),
                    "rate_limit_per_minute": per_minute,
                    "rate_limit_error": rate_limit_error,
                    "connection": state.jquants_check.as_ref().map(|c| check_json(Source::Jquants, c)),
                    "daily": daily,
                    "daily_hour_jst": crate::daily::hour_of(&daily),
                    "daily_compute_hour_jst": crate::compute::hour_of(&daily),
                    "coverage": jquants_coverage,
                },
                "boj": {
                    "connection": state.boj_check.as_ref().map(|c| check_json(Source::Boj, c)),
                    "coverage": boj_coverage,
                },
                "sources": sources,
                "data_kinds": data_kinds,
                "settings": settings,
                "demo": crate::demo::active(&self.data_root),
                "showcase": qrp_data::showcase::is_showcase(&self.data_root),
                // Whether this Service is a public demo (public_demo.rs): the screen narrows its
                // home to what the demo serves.
                "public_demo": self.public_demo.is_some(),
                // The made-up currency pair beside the real ones (runtime.md §1.6.2).
                "fx_synthetic": {
                    "on": crate::fx_synthetic::active(&self.data_root),
                    "pair": crate::fx_synthetic::PAIR,
                    "shown_as": crate::fx_synthetic::SHOWN_AS,
                    // The account of the made-up venue, while the pair is on.
                    "account": self.fx_synthetic()
                        .and_then(|synth| crate::fx_synthetic::account(&synth.place).ok()),
                },
                // The Data Plane is of the previous format: it is fetched again (or moved by
                // `quantsdig upgrade-data-plane`); `coverage` is null until then.
                "data_plane_format_outdated": outdated,
                "data_key_missing": key_missing,
                "data_sealed": DataPlane::new(&self.data_root).sealed(),
                "tasks": listed,
            }),
        ))
    }

    /// The report the doors that send one send: the last
    /// run of a bench that is sent (`sendable` of `GET /api/bench`). A run of another bench
    /// is never a body sent.
    fn bench_report(&self, asked: Option<&str>) -> Result<Value, Response> {
        let bench = match asked {
            None => crate::bench::SENDABLE[0],
            Some(asked) => crate::bench::SENDABLE
                .iter()
                .copied()
                .find(|known| *known == asked)
                .ok_or_else(|| {
                    Response::error(
                        400,
                        "INVALID_BENCH",
                        &format!(
                            "bench は {} のどれかです",
                            crate::bench::SENDABLE.join("・")
                        ),
                    )
                })?,
        };
        self.bench
            .last_of(bench)
            .ok_or_else(|| Response::error(404, "BENCH_NO_RESULT", "送れる結果がまだありません"))
    }

    /// `GET /api/bench/outgoing`: the very body a sending of the last run sends (the report
    /// and `machine`), where it goes, and the results sent so far (bench_send.rs).
    fn bench_outgoing(&self, query: &str) -> Answer {
        let asked = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("bench="));
        let report = self.bench_report(asked)?;
        crate::bench_send::outgoing(&self.data_root, &report).map(|body| Response::json(200, &body))
    }

    /// `POST /api/bench/send` `{"digest": …, "seen": …, "human_confirmed": true}`: sends the
    /// last run, whose body must be to the letter the one the person read (`seen` of
    /// `outgoing`; the `digest` alone is the same for a run measured again).
    fn bench_send(&self, body: &Value) -> Answer {
        let report = match &body["bench"] {
            Value::Null => self.bench_report(None)?,
            asked => self.bench_report(Some(asked.as_str().unwrap_or_default()))?,
        };
        confirmed(body)?;
        if body["digest"].as_str().is_none() || body["digest"] != report["digest"] {
            return Err(Response::error(
                409,
                "BENCH_RESULT_CHANGED",
                "見ていた結果と最新の結果が違います。もう一度確かめてください",
            ));
        }
        let seen = body["seen"].as_str().unwrap_or_default();
        self.bench_sender
            .send(&self.data_root, &report, seen)
            .map(|sent| Response::json(200, &sent))
    }

    /// `POST /api/bench/forget` `{"human_confirmed": true}`: takes back everything this
    /// installation sent and removes its id and keys; the next sending is another machine's.
    fn bench_forget(&self, body: &Value) -> Answer {
        confirmed(body)?;
        self.bench_sender
            .forget(&self.data_root)
            .map(|done| Response::json(200, &done))
    }

    /// `POST /api/bench/withdraw` `{"id": …, "human_confirmed": true}`: takes a sent result
    /// back with the key kept here.
    fn bench_withdraw(&self, body: &Value) -> Answer {
        confirmed(body)?;
        let id = body["id"]
            .as_str()
            .ok_or_else(|| Response::error(400, "INVALID_ID", "id が必要です"))?;
        self.bench_sender
            .withdraw(&self.data_root, id)
            .map(|done| Response::json(200, &done))
    }

    /// `POST /api/bench` `{"bench"?: name}`: measures this machine as `quantsdig bench` does, on
    /// a thread of its own; `GET /api/bench` tells when it is done (docs/spec/runtime.md §1).
    fn start_bench(&self, body: &Value) -> Answer {
        let bench = match &body["bench"] {
            Value::Null => crate::bench::BENCHES[0],
            asked => crate::bench::BENCHES
                .iter()
                .copied()
                .find(|known| asked == known)
                .ok_or_else(|| {
                    Response::error(
                        400,
                        "INVALID_BENCH",
                        &format!("bench は {} のどれかです", crate::bench::BENCHES.join("・")),
                    )
                })?,
        };
        // A run is over its bench's years: `years` may be left out, and names them if written.
        let years = crate::bench::years_of(bench);
        if !body["years"].is_null() && body["years"].as_u64() != Some(years as u64) {
            return Err(Response::error(
                400,
                "INVALID_YEARS",
                &format!("{bench} は {years} 年分で測ります（years は省けます）"),
            ));
        }
        if self.bench_accel.is_running() {
            return Err(Response::error(409, "BENCH_RUNNING", "いま測っています"));
        }
        if !self.bench.start(bench).map_err(|error| {
            Response::error(500, "BENCH_FAILED", &format!("測り始められません: {error}"))
        })? {
            return Err(Response::error(409, "BENCH_RUNNING", "いま測っています"));
        }
        Ok(Response::json(202, &self.bench.state()))
    }

    /// `POST /api/bench/accel` `{"stages"?: [pairs…]}`: runs the event of the program outside this binary
    /// (`bench_accel`, docs/spec/runtime.md §1) on a thread of its own; `GET /api/bench` (`accel`) tells how far it
    /// is and when it is done. At most one run of any bench at a time.
    fn start_bench_accel(&self, body: &Value) -> Answer {
        use crate::bench_accel::{Refused, STAGES_DEFAULT, STAGES_OFFERED};
        let invalid = || {
            Response::error(
                400,
                "INVALID_STAGES",
                &format!(
                    "stages は {:?} から1〜{} つです",
                    STAGES_OFFERED,
                    STAGES_OFFERED.len()
                ),
            )
        };
        let mut stages: Vec<u64> = match &body["stages"] {
            Value::Null => STAGES_DEFAULT.to_vec(),
            Value::Array(list) => list
                .iter()
                .map(|n| {
                    n.as_u64()
                        .filter(|n| STAGES_OFFERED.contains(n))
                        .ok_or_else(invalid)
                })
                .collect::<Result<_, _>>()?,
            _ => return Err(invalid()),
        };
        stages.sort_unstable();
        stages.dedup();
        if stages.is_empty() {
            return Err(invalid());
        }
        if self.bench.is_running() {
            return Err(Response::error(409, "BENCH_RUNNING", "いま測っています"));
        }
        match self.bench_accel.start(&stages) {
            Ok(()) => {}
            Err(Refused::Running) => {
                return Err(Response::error(409, "BENCH_RUNNING", "いま測っています"));
            }
            Err(Refused::Unavailable(why)) => {
                return Err(Response::error(409, "ACCEL_UNAVAILABLE", &why));
            }
            Err(Refused::Failed(why)) => {
                return Err(Response::error(
                    500,
                    "BENCH_FAILED",
                    &format!("測り始められません: {why}"),
                ));
            }
        }
        let mut state = self.bench.state();
        state["accel"] = self.bench_accel.state();
        Ok(Response::json(202, &state))
    }

    /// `POST /api/bench/accel/stop`: asks the run going on to stop after the stage it is in; it ends with the stages
    /// it has (`stopped: true`). 409 `NOT_RUNNING` where none is going on.
    fn stop_bench_accel(&self) -> Answer {
        if !self.bench_accel.stop() {
            return Err(Response::error(409, "NOT_RUNNING", "測っていません"));
        }
        Ok(Response::json(202, &self.bench_accel.state()))
    }

    /// `POST /api/setup/demo/finish` `{"human_confirmed": true}`: switches to the days fetched
    /// so far, the way out when the fetch will not complete (runtime.md §1.6).
    fn finish_demo(&self, body: &Value) -> Answer {
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(Response::error(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です",
            ));
        }
        let refuse = |code, message| Err(Response::error(409, code, message));
        if !crate::demo::active(&self.data_root) {
            return refuse("DEMO_NOT_ACTIVE", "合成データは使っていません");
        }
        if self.queue().active(Source::Jquants).map_err(internal)? {
            return refuse(
                "DEMO_FETCH_ACTIVE",
                "取得が動いています。終わると自動で切り替わります",
            );
        }
        crate::demo::finish(&self.data_root).map_err(internal)?;
        // The synthetic provider stops with the demo.
        drop(self.demo_synth());
        Ok(Response::json(200, &json!({"demo": false})))
    }

    /// `POST /api/setup/upgrade` `{"human_confirmed": true}`: moves a Data Plane of the
    /// previous format to the current one, the screen's `quantsdig upgrade-data-plane`
    /// (`fetch::upgrade`). Only a move that asks no source (format 6 or later: the relations
    /// added since begin empty, and the `fins` files are written again with the cash flow
    /// columns unknown) is taken here; it keeps the earlier view and its files until the next
    /// publish. An older format is refused: it is fetched again,
    /// or moved with the command, which asks J-Quants day by day.
    fn upgrade(&self, body: &Value) -> Answer {
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(Response::error(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です",
            ));
        }
        let refuse = |code, message: &str| Err(Response::error(409, code, message));
        let plane = DataPlane::new(&self.data_root);
        match plane.open_view() {
            Err(qrp_data::Error::Outdated) => {}
            Ok(_) => return Ok(Response::json(200, &json!({"upgraded": false}))),
            Err(error) if crate::features::key_missing(&error) => {
                return refuse(
                    "DATA_KEY_MISSING",
                    "データの鍵がこの機械にありません。データ設定で実データを取り直してください",
                );
            }
            Err(error) => {
                return Err(internal(Error::Op(format!("open the Data Plane: {error}"))));
            }
        }
        if plane
            .upgrade_asks_sources()
            .map_err(|e| internal(Error::Op(e.to_string())))?
        {
            return refuse(
                "DATA_PLANE_UPGRADE_ASKS_SOURCES",
                "この形式はJ-Quantsに日ごとに問い合わせて移します。データ設定で実データを取り直すか、ターミナルで quantsdig upgrade-data-plane を実行してください",
            );
        }
        // A fetch holds `write.lock` while it runs; the move waits for none.
        let tasks = self.queue().tasks().map_err(internal)?;
        if tasks
            .iter()
            .any(|t| matches!(t.state, TaskState::Queued | TaskState::Running))
        {
            return refuse(
                "DATA_FETCH_ACTIVE",
                "取得が動いています。終わってからもう一度押してください",
            );
        }
        let unasked =
            |_: Date| -> std::result::Result<Option<Vec<u8>>, qrp_data::Error> { Ok(None) };
        match plane.upgrade(unasked, unasked, unasked) {
            Ok(qrp_data::Upgrade::Upgraded { view, .. }) => Ok(Response::json(
                200,
                &json!({"upgraded": true, "view": view}),
            )),
            Ok(qrp_data::Upgrade::Unchanged) => {
                Ok(Response::json(200, &json!({"upgraded": false})))
            }
            Err(error) => Err(internal(Error::Op(format!(
                "upgrade the Data Plane: {error}"
            )))),
        }
    }

    /// The J-Quants key: `CONFIGURED`, `MISSING`, `NOT_PRIVATE` or `LOCKED` (kept, and
    /// wrapped with a key this machine does not hold: to be entered again); never the key.
    fn credential_state(&self) -> &'static str {
        match fetch::credential(&self.data_root) {
            Ok(_) => "CONFIGURED",
            Err(code) if code.ends_with("_NOT_PRIVATE") => "NOT_PRIVATE",
            Err(_) if crate::secret_file::locked(&fetch::credential_path(&self.data_root)) => {
                "LOCKED"
            }
            Err(_) => "MISSING",
        }
    }

    /// `PUT /api/setup/credentials/jquants` `{"api_key"}`. Forgets the J-Quants connection
    /// check and unconfirmed plans, which were made with the previous key.
    fn save_credential(&self, body: &Value) -> Answer {
        let key = body["api_key"].as_str().unwrap_or_default();
        if !setup::valid_key(key) {
            return Err(Response::error(
                400,
                "INVALID_API_KEY",
                "APIキーは空白を含まない英数字・記号で入力してください",
            ));
        }
        setup::write_credential(&self.data_root, key).map_err(internal)?;
        let mut state = self.state();
        state.jquants_check = None;
        state.plans.retain(|p| p.source != Source::Jquants);
        Ok(Response::json(
            200,
            &json!({"credential": self.credential_state()}),
        ))
    }

    /// `PUT /api/setup/jquants/rate-limit` `{"per_minute"}`.
    fn save_rate_limit(&self, body: &Value) -> Answer {
        let per_minute = body["per_minute"]
            .as_u64()
            .filter(|n| (1..=MAX_PER_MINUTE).contains(n))
            .ok_or_else(|| {
                Response::error(
                    400,
                    "INVALID_RATE_LIMIT",
                    "1分あたりの上限は1以上の整数です",
                )
            })?;
        setup::write_rate_limit(&self.data_root, per_minute as u32).map_err(internal)?;
        Ok(Response::json(
            200,
            &json!({"rate_limit_per_minute": per_minute}),
        ))
    }

    /// `POST /api/setup/{jquants|boj}/check`: one request to the provider. The answer is the
    /// check, successful or not; it is kept until the key changes or the Service restarts.
    fn check(&self, source: Source) -> Answer {
        let result = match source {
            Source::Jquants => fetch::check_jquants(&self.data_root, &self.providers.jquants)
                .map(|(start, end)| (Some(start), end)),
            Source::Boj | Source::Fred => {
                let today = clock::jst_day_hour(clock::now_secs()).0;
                fetch::check_boj(&self.providers.boj, today).map(|latest| (None, latest))
            }
        };
        let check = Check {
            result,
            checked_at: clock::now_utc(),
        };
        let answer = check_json(source, &check);
        *check_slot(&mut self.state(), source) = Some(check);
        Ok(Response::json(200, &answer))
    }

    /// `PUT /api/setup/jquants/daily` `{"enabled": false}`, `{"hour_jst": 0..=23}` or
    /// `{"compute_hour_jst": 0..=23}` (both hours may come together): turns the daily fetch
    /// off, or sets the JST hour from which the day's run is due, or the JST hour from which
    /// the compute of the day after it is due. Enabling goes through a plan's Confirm, since
    /// it starts unattended fetches.
    fn save_daily(&self, body: &Value) -> Answer {
        let invalid = |message: &str| Response::error(400, "INVALID_DAILY", message);
        let hour_of = |name: &str| -> std::result::Result<Option<u32>, Response> {
            match body.get(name) {
                None => Ok(None),
                Some(value) => match value.as_u64().filter(|hour| *hour < 24) {
                    Some(hour) => Ok(Some(hour as u32)),
                    None => Err(invalid(&format!("{name} は0から23の整数です"))),
                },
            }
        };
        let hour = hour_of("hour_jst")?;
        let compute_hour = hour_of("compute_hour_jst")?;
        let disable = match body["enabled"].as_bool() {
            Some(false) => true,
            Some(true) => {
                return Err(Response::error(
                    409,
                    "DAILY_REQUIRES_CONFIRM",
                    "日次取得は取得計画の確認（Confirm）で有効にします",
                ));
            }
            None if hour.is_some() || compute_hour.is_some() => false,
            None => return Err(invalid("enabled は真偽値です")),
        };
        let daily = setup::update_daily(&self.data_root, |d| {
            if disable {
                d.enabled = false;
            }
            if hour.is_some() {
                d.hour_jst = hour;
            }
            if compute_hour.is_some() {
                d.compute_hour_jst = compute_hour;
            }
        })
        .map_err(internal)?;
        Ok(Response::json(200, &json!({"daily": daily})))
    }

    /// `PUT /api/setup/settings` `{"target_gross_budget_jpy", "minimum_purchasable_lots",
    /// "withholding_tax", "budget_follows_cash"}`: the first two positive integers; the tax
    /// option a boolean, on when absent; the budget option a boolean, off when absent.
    fn save_settings(&self, body: &Value) -> Answer {
        let positive = |name: &str| body[name].as_u64().filter(|&n| n > 0);
        let (Some(budget), Some(lots)) = (
            positive("target_gross_budget_jpy"),
            positive("minimum_purchasable_lots"),
        ) else {
            return Err(Response::error(
                400,
                "INVALID_SETTINGS",
                "予算と最低単元数は1以上の整数です",
            ));
        };
        let withholding_tax = match &body["withholding_tax"] {
            Value::Null => true,
            Value::Bool(b) => *b,
            _ => {
                return Err(Response::error(
                    400,
                    "INVALID_SETTINGS",
                    "withholding_tax は真偽値です",
                ));
            }
        };
        let budget_follows_cash = match &body["budget_follows_cash"] {
            Value::Null => false,
            Value::Bool(b) => *b,
            _ => {
                return Err(Response::error(
                    400,
                    "INVALID_SETTINGS",
                    "budget_follows_cash は真偽値です",
                ));
            }
        };
        let settings = Settings {
            target_gross_budget_jpy: budget,
            minimum_purchasable_lots: lots,
            withholding_tax,
            budget_follows_cash,
        };
        setup::write_settings(&self.data_root, settings).map_err(internal)?;
        Ok(Response::json(200, &json!({"settings": settings})))
    }

    /// `POST /api/setup/plans` `{"source", "from", "to", "daily"}`: a plan to confirm. Needs a
    /// successful connection check of the source; a J-Quants period must lie in the
    /// subscription's days. The daily fetch is J-Quants only.
    fn plan(&self, body: &Value) -> Answer {
        let source = source_of(body["source"].as_str().unwrap_or_default())?;
        let day = |name: &str| body[name].as_str().and_then(Date::parse);
        let (Some(from), Some(to)) = (day("from"), day("to")) else {
            return Err(Response::error(
                400,
                "INVALID_PLAN",
                "期間はYYYY-MM-DDで指定します",
            ));
        };
        if from > to {
            return Err(Response::error(
                400,
                "INVALID_PLAN",
                "開始日は終了日以前にします",
            ));
        }
        let daily = match body.get("daily") {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) if source == Source::Jquants => true,
            Some(Value::Bool(true)) => {
                return Err(Response::error(
                    400,
                    "DAILY_NOT_SUPPORTED",
                    "日次取得はJ-Quantsだけです",
                ));
            }
            Some(_) => return Err(Response::error(400, "INVALID_PLAN", "daily は真偽値です")),
        };
        let mut state = self.state();
        let checked = check_slot(&mut state, source)
            .as_ref()
            .and_then(|c| c.result.clone().ok());
        let Some((start, end)) = checked else {
            let code = match source {
                Source::Jquants => "JQUANTS_NOT_CHECKED",
                Source::Boj | Source::Fred => "BOJ_NOT_CHECKED",
            };
            return Err(Response::error(409, code, "先に接続を確認してください"));
        };
        if let Some(start) = start
            && (from < start || to > end)
        {
            return Err(Response::error(
                400,
                "PLAN_OUT_OF_RANGE",
                &format!("期間は契約で取得できる {start} 〜 {end} の中で指定します"),
            ));
        }
        state.next_plan += 1;
        let plan = Plan {
            id: format!("plan-{}", state.next_plan),
            source,
            from,
            to,
            daily,
        };
        state.plans.push(plan.clone());
        let excess = state.plans.len().saturating_sub(KEPT_PLANS);
        state.plans.drain(..excess);
        let estimate = match source {
            Source::Jquants => jquants_estimate(&self.data_root, from, to),
            Source::Boj | Source::Fred => Value::Null,
        };
        let mut answer = plan_json(&plan);
        answer["estimate"] = estimate;
        Ok(Response::json(200, &answer))
    }

    /// `POST /api/setup/plans/{id}/confirm` `{"human_confirmed": true}`: queues the plan's
    /// task and, for J-Quants, sets the daily fetch as the plan says. A plan is confirmed once.
    fn confirm(&self, id: &str, body: &Value) -> Answer {
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(Response::error(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です",
            ));
        }
        let not_found = || {
            Response::error(
                404,
                "PLAN_NOT_FOUND",
                "計画がありません。もう一度計画を確認してください",
            )
        };
        if !self.state().plans.iter().any(|p| p.id == id) {
            return Err(not_found());
        }
        // Data that cannot be opened on this machine (sealed, and its key is not here) is
        // moved aside before the fetch: a fetch builds on the current view, and would stop at
        // it (data.md 4.14). Nothing is deleted. The new Data Plane gets its key at once, so
        // that the first publish is written sealed.
        //
        // The plan is taken only after this: a folder that cannot be moved (on Windows, while
        // another program has a file of it open) leaves the plan, and the same press works
        // once that program is closed.
        let set_aside = {
            let plane = DataPlane::new(&self.data_root);
            let stamp = crate::clock::now_utc().replace(['-', ':'], "");
            let aside = plane.set_aside_unreadable(&stamp).map_err(|error| {
                eprintln!(
                    "qrp service: the Data Plane that cannot be opened was not moved aside: {error}"
                );
                Response::error(
                    409,
                    "DATA_NOT_SET_ASIDE",
                    "この機械では開けないデータのフォルダ（data-plane）を、よけられませんでした。ほかのプログラムがこのフォルダやその中のファイルを開いていないか確かめ、閉じてから、もう一度押してください。データはそのままで、取得は始まっていません",
                )
            })?;
            if let Some(aside) = &aside {
                eprintln!(
                    "qrp service: the Data Plane could not be opened with this machine's key; moved to {} before fetching again",
                    aside.display()
                );
                if let Err(error) = plane.seal(true) {
                    eprintln!("qrp service: the new Data Plane stays plain: {error}");
                }
            }
            aside.and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        };
        let plan = {
            let mut state = self.state();
            let index = state
                .plans
                .iter()
                .position(|p| p.id == id)
                .ok_or_else(not_found)?;
            state.plans.remove(index)
        };
        let task = self
            .queue()
            .enqueue(plan.source, plan.from, plan.to, Origin::Confirm)
            .map_err(internal)?;
        if plan.source == Source::Jquants {
            setup::update_daily(&self.data_root, |daily| {
                daily.enabled = plan.daily;
                if plan.daily {
                    daily.start = Some(plan.from);
                }
            })
            .map_err(internal)?;
        }
        Ok(Response::json(
            202,
            &json!({"task": task, "set_aside": set_aside}),
        ))
    }

    /// `POST /api/setup/tasks/{id}/cancel`.
    fn cancel(&self, id: u64) -> Answer {
        match self.queue().cancel(id).map_err(internal)? {
            Ok(task) => Ok(Response::json(200, &json!({"task": task}))),
            Err(refusal) => Err(refused(
                refusal,
                "TASK_NOT_CANCELLABLE",
                "終了したtaskは中断できません",
            )),
        }
    }

    /// `POST /api/setup/tasks/{id}/resume`.
    fn resume(&self, id: u64) -> Answer {
        match self.queue().resume(id).map_err(internal)? {
            Ok(task) => Ok(Response::json(202, &json!({"task": task}))),
            Err(refusal) => Err(refused(
                refusal,
                "TASK_NOT_RESUMABLE",
                "再開できるのは再開していない失敗taskだけです",
            )),
        }
    }

    /// A file of the built screen; any other path without an extension is a screen route and
    /// gets `index.html`. A built file (`assets/`) goes as the gzipped copy the build put beside
    /// it when `gzip` (`Request::gzip`) and the copy is there.
    fn static_file(&self, path: &str, gzip: bool) -> Response {
        let relative = path.trim_start_matches('/');
        let not_found = || Response::error(404, "NOT_FOUND", "no such file");
        // No hidden file, and nothing Windows reads as a drive or a stream (`C:`, `file:stream`).
        if relative
            .split('/')
            .any(|part| part.starts_with('.') || part.contains(':'))
        {
            return not_found();
        }
        let file = self.web_dir.join(relative);
        let last = relative.rsplit('/').next().unwrap_or_default();
        // A directory with a trailing slash is its `index.html` (the handbook under `/handbook/`).
        let directory_index = file.join("index.html");
        let (file, name) = if !relative.is_empty() && file.is_file() {
            (file, last)
        } else if path.ends_with('/') && !relative.is_empty() && directory_index.is_file() {
            (directory_index, "index.html")
        } else if last.contains('.') {
            return not_found();
        } else {
            (self.web_dir.join("index.html"), "index.html")
        };
        let cacheable = relative.starts_with("assets/");
        let copy = if gzip && cacheable {
            let mut copy = file.clone().into_os_string();
            copy.push(".gz");
            fs::read(copy).ok()
        } else {
            None
        };
        let gzipped = copy.is_some();
        // The screen of a public demo is told so by its page (`<meta name="qrp-public-demo">`), so that its first reads leave out what
        // the fence refuses (403s in the console otherwise: 検証 2026-12-23). The deploy's build puts it in; the
        // Service puts it in too, so that a screen built any other way is told the same.
        let screen_page = self.public_demo.is_some() && file == self.web_dir.join("index.html");
        match copy.map_or_else(|| fs::read(&file), Ok) {
            Ok(body) if screen_page => Response {
                status: 200,
                content_type: content_type(name),
                body: mark_public_demo(body),
                cacheable,
                gzipped,
                stream: None,
                retry_after: None,
            },
            Ok(body) => Response {
                status: 200,
                content_type: content_type(name),
                body,
                cacheable,
                gzipped,
                stream: None,
                retry_after: None,
            },
            Err(_) => Response::error(
                404,
                "SCREEN_NOT_BUILT",
                "the dist has no built screen (web/)",
            ),
        }
    }
}

/// The screen's page with the public demo's mark after `<head>`, when it has none (a page without `<head>` is left as it is).
fn mark_public_demo(body: Vec<u8>) -> Vec<u8> {
    const MARK: &str = r#"<meta name="qrp-public-demo" content="1">"#;
    let Ok(text) = String::from_utf8(body.clone()) else {
        return body;
    };
    if text.contains(r#"name="qrp-public-demo""#) {
        return body;
    }
    match text.find("<head>") {
        Some(at) => {
            let end = at + "<head>".len();
            format!("{}{MARK}{}", &text[..end], &text[end..]).into_bytes()
        }
        None => body,
    }
}

fn check_slot(state: &mut State, source: Source) -> &mut Option<Check> {
    match source {
        Source::Jquants => &mut state.jquants_check,
        Source::Boj | Source::Fred => &mut state.boj_check,
    }
}

fn check_json(source: Source, check: &Check) -> Value {
    match (&check.result, source) {
        (Ok((start, end)), Source::Jquants) => {
            json!({"ok": true, "start": start, "end": end, "checked_at": check.checked_at})
        }
        (Ok((_, latest)), Source::Boj | Source::Fred) => {
            json!({"ok": true, "latest": latest, "checked_at": check.checked_at})
        }
        (Err(code), _) => json!({"ok": false, "error": code, "checked_at": check.checked_at}),
    }
}

/// The upper bound of a J-Quants plan's requests and time (setup screen): the calendar and
/// TOPIX, then the daily bars, the master, the valuation, `fins/summary` and `fins/earnings-date`
/// of every weekday in the period (holidays and pages make the real count differ), spaced by the saved requests per minute. Null when the
/// saved limit cannot be read.
fn jquants_estimate(data_root: &Path, from: Date, to: Date) -> Value {
    let Ok(per_minute) = fetch::jquants_per_minute(data_root) else {
        return Value::Null;
    };
    // 1970-01-01 (day 0) was a Thursday: weekday 0..=4 is Monday..Friday.
    let weekdays = (from.0..=to.0)
        .filter(|d| (d + 3).rem_euclid(7) < 5)
        .count() as u64;
    let requests = 2 + 5 * weekdays;
    let per_minute = u64::from(per_minute);
    json!({
        "requests": requests,
        "per_minute": per_minute,
        "minutes": requests.div_ceil(per_minute),
    })
}

fn plan_json(plan: &Plan) -> Value {
    json!({
        "plan_id": plan.id,
        "source": plan.source,
        "from": plan.from,
        "to": plan.to,
        "target": match plan.source {
            Source::Jquants => "ALL_INSTRUMENTS",
            Source::Boj | Source::Fred => "USDJPY",
        },
        "daily": plan.daily,
    })
}

fn source_of(name: &str) -> Result<Source, Response> {
    match name {
        "jquants" => Ok(Source::Jquants),
        "boj" => Ok(Source::Boj),
        _ => Err(Response::error(
            404,
            "NOT_FOUND",
            "the source is jquants or boj",
        )),
    }
}

fn task_id(text: &str) -> Result<u64, Response> {
    text.parse()
        .map_err(|_| Response::error(404, "TASK_NOT_FOUND", "no such task"))
}

fn refused(refusal: Refusal, code: &str, message: &str) -> Response {
    match refusal {
        Refusal::NotFound => Response::error(404, "TASK_NOT_FOUND", "no such task"),
        Refusal::State => Response::error(409, code, message),
    }
}

/// A step that goes out of this machine or cannot be undone takes a person's confirmation.
fn confirmed(body: &Value) -> Result<(), Response> {
    if body["human_confirmed"] == Value::Bool(true) {
        return Ok(());
    }
    Err(Response::error(
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
        "human_confirmed: true が必要です",
    ))
}

fn internal(error: Error) -> Response {
    eprintln!("qrp service: {error}");
    Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
}

/// `127.0.0.1` or `localhost`, with or without a port.
/// The authority of a `public-origin` line: exactly `https://<host>[:<port>]` in lower case, no
/// path, so it compares equal to the `Host` and `Origin` a browser sends through the proxy.
pub fn public_authority(text: &str) -> Result<String, String> {
    let line = text.trim();
    let refuse = || {
        format!(
            "public-origin must be one origin like https://mac.example.ts.net (lower case, no path), not {line:?}"
        )
    };
    let authority = line.strip_prefix("https://").ok_or_else(refuse)?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    // A browser omits the default port 443, so `:443` would never match.
    let port_ok = port.is_none_or(|p| {
        !p.is_empty() && !p.starts_with('0') && p.parse::<u16>().is_ok_and(|n| n != 443)
    });
    if host_ok && port_ok && !loopback_authority(authority) {
        Ok(authority.to_owned())
    } else {
        Err(refuse())
    }
}

/// Whether a part of a path starts as a Windows drive does (`C:`, `C:name`): joined to a
/// directory, such a part replaces it. Ids with a colon further in (`equity:0`) are not such.
fn drive_prefixed(part: &[u8]) -> bool {
    part.len() >= 2 && part[0].is_ascii_alphabetic() && part[1] == b':'
}

/// Refuses a path with a part that names another directory when it is joined to one: `.`,
/// `..`, or anything with a backslash (Windows reads it as a separator, so `a\..\..\b` in one
/// part would leave the directory) or a NUL. Parts of a path become file names under the web
/// directory and ids under the data root; no screen route, file or id has such a part.
fn refuse_unsafe_path(path: &str) -> Result<(), Response> {
    if path.split('/').any(|part| {
        part == "."
            || part == ".."
            || part.contains(['\\', '\0'])
            || drive_prefixed(part.as_bytes())
    }) {
        return Err(Response::error(
            400,
            "INVALID_PATH",
            "the path has a part that is not a name",
        ));
    }
    Ok(())
}

fn loopback_authority(authority: &str) -> bool {
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    matches!(host, "127.0.0.1" | "localhost")
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// The directory of the built screen in a release: `web/` next to the binary.
pub fn web_dir(exe: &Path) -> PathBuf {
    exe.with_file_name("web")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    const PORT: u16 = 8000;

    fn app(lan: Option<&str>) -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        crate::consent::tests::agree_all(&data_root);
        let app = App::new(
            "t".into(),
            data_root,
            dir.path().join("web"),
            Arc::new(Providers::from_env().unwrap()),
            None,
            lan.map(|text| Lan::parse(text, PORT).unwrap()),
            Arc::new(features::Previews::new(
                qrp_data::schedule::Scheduler::for_host(),
            )),
            PORT,
            Arc::new(crate::notify::Notifier::from_env().unwrap()),
        );
        (app, dir)
    }

    fn request(peer: &str, method: &str, path: &str, host: &str, origin: Option<&str>) -> Request {
        Request {
            peer: peer.parse::<IpAddr>().unwrap(),
            method: method.into(),
            path: path.split('?').next().unwrap().into(),
            query: path.split_once('?').map_or("", |(_, q)| q).into(),
            host: Some(host.into()),
            origin: origin.map(str::to_owned),
            content_type: Some("application/json".into()),
            bearer: None,
            forwarded: false,
            accepts_gzip: false,
            body: b"{}".to_vec(),
        }
    }

    /// A built file goes gzipped (the copy the build made) to a request that crossed a network;
    /// this machine's own screen, a request that does not take gzip, and a file without a copy
    /// get the file as it is.
    #[test]
    fn a_built_file_goes_as_its_gzipped_copy_over_a_network() {
        let (app, dir) = app(None);
        let assets = dir.path().join("web/assets");
        fs::create_dir_all(&assets).unwrap();
        fs::write(assets.join("index-1.js"), b"plain").unwrap();
        fs::write(assets.join("index-1.js.gz"), b"zipped").unwrap();
        fs::write(assets.join("small-1.js"), b"small").unwrap();
        let get = |path: &str, forwarded: bool, accepts_gzip: bool| {
            let request = Request {
                method: "GET".into(),
                forwarded,
                accepts_gzip,
                ..request("127.0.0.1", "GET", path, "127.0.0.1:8000", None)
            };
            let response = app.handle(&request);
            (response.status, response.gzipped, response.body)
        };
        assert_eq!(
            get("/assets/index-1.js", true, true),
            (200, true, b"zipped".to_vec())
        );
        assert_eq!(
            get("/assets/index-1.js", false, true),
            (200, false, b"plain".to_vec())
        );
        assert_eq!(
            get("/assets/index-1.js", true, false),
            (200, false, b"plain".to_vec())
        );
        assert_eq!(
            get("/assets/small-1.js", true, true),
            (200, false, b"small".to_vec())
        );
    }

    fn code(app: &App, request: &Request) -> (u16, String) {
        let response = app.handle(request);
        let body: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        (
            response.status,
            body["error"]["code"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    }

    /// The public demo (public_demo.rs): a peer of any address is served only what the table
    /// lists, with the Host the front gives and an Origin that is the demo's own; the
    /// credentials, the settings, the data fetch, the accounts and the orders are refused
    /// before the Service's own routes see them, and nothing is written for a refused call.
    #[test]
    fn a_public_demo_serves_only_the_calls_of_its_table() {
        let (app, dir) = app(None);
        let app = app.with_public_demo(Some(crate::public_demo::PublicDemo::parse("").unwrap()));
        let root = dir.path().join("data");
        let call = |peer: &str, method: &str, path: &str, host: &str, origin: Option<&str>| {
            code(&app, &request(peer, method, path, host, origin))
        };
        // Any peer, any Host the front gives: the table decides.
        for peer in ["127.0.0.1", "8.8.8.8", "203.0.113.9", "2001:db8::1"] {
            assert_eq!(
                call(peer, "GET", "/api/health", "demo-abc.a.run.app", None),
                (200, String::new()),
                "{peer}"
            );
            assert_eq!(
                call(peer, "GET", "/api/rules", "10.1.2.3:8080", None),
                (200, String::new()),
                "{peer}"
            );
        }
        // `start`'s question is this machine's alone, and is answered while the history is
        // not in. The screen is told it is a demo.
        assert_eq!(
            call("127.0.0.1", "GET", "/api/alive", "127.0.0.1:8000", None).0,
            200
        );
        assert_eq!(
            call("8.8.8.8", "GET", "/api/alive", "demo-abc.a.run.app", None),
            (403, "PUBLIC_DEMO_NOT_ALLOWED".into())
        );
        let setup = app.handle(&request(
            "8.8.8.8",
            "GET",
            "/api/setup",
            "demo-abc.a.run.app",
            None,
        ));
        let setup: Value = serde_json::from_slice(&setup.body).unwrap();
        assert_eq!(setup["public_demo"], true);
        // The AI tools (`/mcp`) and the saves of a 分析指標 and a 部品 are not served: `/mcp`
        // is outside `/api/`, which a demo answers with GET only.
        for peer in ["127.0.0.1", "8.8.8.8"] {
            assert_eq!(
                call(peer, "POST", "/mcp", "demo-abc.a.run.app", None).0,
                405,
                "{peer}"
            );
            for path in ["/api/features", "/api/parts"] {
                assert_eq!(
                    call(peer, "POST", path, "demo-abc.a.run.app", None),
                    (403, "PUBLIC_DEMO_NOT_ALLOWED".into()),
                    "{peer} {path}"
                );
            }
        }
        // An Origin is the demo's own (either scheme), or the call is refused.
        let host = "demo-abc.a.run.app";
        for origin in ["https://demo-abc.a.run.app", "http://DEMO-abc.a.run.app"] {
            assert_eq!(
                call("8.8.8.8", "GET", "/api/health", host, Some(origin)).0,
                200,
                "{origin}"
            );
        }
        for origin in [
            "https://evil.example",
            "https://demo-abc.a.run.app.evil.example",
            "https://demo-abc.a.run.app:444",
            "null",
        ] {
            assert_eq!(
                call("8.8.8.8", "GET", "/api/health", host, Some(origin)),
                (403, "FORBIDDEN_ORIGIN".into()),
                "{origin}"
            );
        }
        let mut hostless = request("8.8.8.8", "GET", "/api/health", host, None);
        hostless.host = None;
        assert_eq!(code(&app, &hostless), (403, "FORBIDDEN_HOST".into()));
        // What the table does not list, with a body that would work on the Service itself.
        let credential = Request {
            body: br#"{"api_key":"k-1234567890","human_confirmed":true}"#.to_vec(),
            ..request(
                "8.8.8.8",
                "PUT",
                "/api/setup/credentials/jquants",
                host,
                None,
            )
        };
        assert_eq!(
            code(&app, &credential),
            (403, "PUBLIC_DEMO_NOT_ALLOWED".into())
        );
        for (method, path) in [
            ("PUT", "/api/setup/settings"),
            ("POST", "/api/setup/plans"),
            ("POST", "/api/fx/orders"),
            ("PUT", "/api/fx/watch/XTS_JPY/s1/auto"),
            ("GET", "/api/accounts"),
            ("GET", "/api/providers"),
            ("PUT", "/api/fx/ticks/capture"),
            ("POST", "/api/fx/log"),
            ("POST", "/api/notify/test"),
            ("POST", "/api/qql/window"),
            ("POST", "/api/strategies/preview"),
            ("POST", "/api/consent"),
            ("GET", "/api/mcp"),
        ] {
            assert_eq!(
                call("127.0.0.1", method, path, "127.0.0.1:8000", None),
                (403, "PUBLIC_DEMO_NOT_ALLOWED".into()),
                "{method} {path}"
            );
        }
        let wrote = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains("credential"));
        assert!(!wrote, "a refused call writes nothing");
        // The screen is served by GET, and by nothing else.
        assert_eq!(call("8.8.8.8", "POST", "/", host, None).0, 405);
        // Only a trial of the currency rules runs; a trial that is one reaches the Service.
        let run = |body: &str| Request {
            body: body.as_bytes().to_vec(),
            ..request("8.8.8.8", "POST", "/api/qql/run", host, None)
        };
        for body in [
            r#"{"query":{"kind":"instruments"}}"#,
            r#"{"query":{"kind":"fx_trial"},"stream":true}"#,
        ] {
            assert_eq!(
                code(&app, &run(body)),
                (403, "PUBLIC_DEMO_NOT_ALLOWED".into())
            );
        }
        let (status, why) = code(&app, &run(r#"{"query":{"kind":"fx_trial"}}"#));
        assert!(!why.starts_with("PUBLIC_DEMO"), "{status} {why}");
    }

    /// While the made-up pair's history is not in, a public demo says "not yet" to every call
    /// of its table (with when to ask again) and still refuses what is not in it; the screen's
    /// files are served.
    #[test]
    fn a_public_demo_whose_history_is_not_in_says_not_yet() {
        let (app, dir) = app(None);
        let app = app.with_public_demo(Some(crate::public_demo::PublicDemo::parse("").unwrap()));
        crate::fx_synthetic::turn_on(&dir.path().join("data")).unwrap();
        let host = "demo-abc.a.run.app";
        for (method, path) in [
            ("GET", "/api/health"),
            ("GET", "/api/fx/pairs"),
            ("POST", "/api/qql/run"),
            ("GET", "/api/strategies"),
        ] {
            let asked = request("8.8.8.8", method, path, host, None);
            let answer = app.handle(&asked);
            assert_eq!(answer.status, 503, "{method} {path}");
            assert_eq!(
                answer.retry_after,
                Some(crate::public_demo::STARTING_RETRY_S)
            );
            let body: Value = serde_json::from_slice(&answer.body).unwrap();
            assert_eq!(body["error"]["code"], "PUBLIC_DEMO_STARTING");
        }
        assert_eq!(
            code(
                &app,
                &request("8.8.8.8", "GET", "/api/accounts", host, None)
            ),
            (403, "PUBLIC_DEMO_NOT_ALLOWED".into())
        );
        assert_eq!(
            code(&app, &request("127.0.0.1", "GET", "/api/alive", host, None)).0,
            200
        );
        let page = app.handle(&request("8.8.8.8", "GET", "/", host, None));
        assert_ne!(page.status, 503);
    }

    /// A public demo that is busy says so at once. One keeps nothing of a visitor's: a save, a
    /// delete and a binding are refused whoever asks, with the reason, and what a visitor
    /// reads is the same for every other.
    #[test]
    fn a_public_demo_that_is_busy_says_so_and_keeps_nothing_of_a_visitor() {
        let (app, dir) = app(None);
        let host = "demo-abc.a.run.app";
        let trial = Request {
            body: br#"{"query":{"kind":"fx_trial"}}"#.to_vec(),
            ..request("8.8.8.8", "POST", "/api/qql/run", host, None)
        };
        let busy = app.with_public_demo(Some(crate::public_demo::PublicDemo::with_limits(0)));
        assert_eq!(code(&busy, &trial), (429, "PUBLIC_DEMO_BUSY".into()));
        // Reading is not a place of the trials.
        let read = request("8.8.8.8", "GET", "/api/strategies", host, None);
        assert_eq!(code(&busy, &read).0, 200);
        let (app, dir2) = self::app(None);
        let demo = app.with_public_demo(Some(crate::public_demo::PublicDemo::with_limits(1)));
        for (method, path) in [
            ("POST", "/api/strategies"),
            ("POST", "/api/strategies/s1/delete"),
            ("PUT", "/api/fx/watch/XTS_JPY/s1"),
        ] {
            // Two visitors, two peers: neither can keep anything for the other to see.
            for peer in ["8.8.8.8", "9.9.9.9"] {
                let refused = demo.handle(&request(peer, method, path, host, None));
                assert_eq!(refused.status, 403, "{method} {path}");
                assert!(
                    String::from_utf8_lossy(&refused.body).contains("PUBLIC_DEMO_NOT_ALLOWED")
                        && String::from_utf8_lossy(&refused.body).contains("保存"),
                    "{method} {path}"
                );
            }
        }
        assert!(!dir.path().join("data").join("strategies").exists());
        assert!(!dir2.path().join("data").join("strategies").exists());
        assert_eq!(code(&demo, &read).0, 200);
        // The editor's Help, which the screen of a new Strategy reads, is a read.
        let help = request("8.8.8.8", "GET", "/api/features/help", host, None);
        assert_eq!(code(&demo, &help).0, 200);
    }

    /// A sweep of more runs than the synchronous sweep takes (docs/spec/qql.md 2.11f): over the
    /// made-up pair's bars it is begun, told of as it goes, stopped, paged while it is partial,
    /// gone on, and finished; its rows are those of the synchronous sweep; it is refused over
    /// real bars, refused again when too many go, and refused to go on over other data.
    #[test]
    fn a_sweep_of_more_runs_than_the_synchronous_one_takes_goes_stops_and_goes_on() {
        let (app, dir) = app(None);
        let local = "127.0.0.1:8000";
        let root = dir.path().join("data");
        let first = qrp_data::Date::parse("2024-03-18").unwrap().0 as i64 * 86_400_000_000;
        let put = |place: &Path, pair: &str, level: f64, from: i64| {
            let bars: Vec<qrp_data::FxBar> = (0..180)
                .map(|m| qrp_data::FxBar {
                    open_time: from + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                })
                .collect();
            let plane = qrp_data::DataPlane::new(place);
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(pair, &bars).unwrap();
            ingest.publish().unwrap();
        };
        put(&root, "USD_JPY", 150.0, first);
        let call = |method: &str, path: &str, body: Option<Value>| -> (u16, Value) {
            let asked = Request {
                body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
                ..request("127.0.0.1", method, path, local, None)
            };
            let response = app.handle(&asked);
            (
                response.status,
                serde_json::from_slice(&response.body).unwrap_or(Value::Null),
            )
        };
        // Before the pair is on: refused with the reason.
        let vary = |asset: &str,
                    windows: std::ops::RangeInclusive<i64>,
                    holds: std::ops::RangeInclusive<i64>| {
            json!({
                "kind": "fx_trial_vary", "asset": asset, "frame": "m15",
                "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
                "let": {"fast": "ema(m.close, n, start=first)"},
                "long": {"entry": "m.close >= fast", "max_bars": "held"},
                "vary": [
                    {"name": "n", "values": windows.collect::<Vec<_>>()},
                    {"name": "held", "values": holds.collect::<Vec<_>>()},
                ],
            })
        };
        let made = qrp_qql::fx::MADE_UP_ASSET;
        let (status, refused) = call(
            "POST",
            "/api/qql/sweeps",
            Some(json!({"query": vary(made, 1..=4, 1..=6)})),
        );
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("FX_SYNTHETIC_OFF"))
        );
        let on = json!({"on": true, "human_confirmed": true});
        assert_eq!(call("POST", "/api/fx/synthetic", Some(on)).0, 200);
        let place = crate::fx_synthetic::dir(&root);
        put(&place, crate::fx_synthetic::PAIR, 100.0, first);
        // A sweep, like a trial, waits while the history of the pair is being taken in.
        let (status, waiting) = call(
            "POST",
            "/api/qql/sweeps",
            Some(json!({"query": vary(made, 1..=4, 1..=6)})),
        );
        assert_eq!(
            (status, &waiting["error"]["code"]),
            (503, &json!("FX_HISTORY_STARTING")),
            "{waiting}"
        );
        // The refusal says what to do, in both languages and with the seconds: the stdio MCP
        // drops `Retry-After`, so an AI reads it from the words only.
        let words = waiting["error"]["message"].as_str().unwrap();
        for part in [
            "準備中です",
            "2秒ほどあけて",
            "同じ問い合わせを1つずつ、数回まで",
            "人に伝えて",
            "neither an empty result nor a success",
            "Wait about 2 seconds",
            "one at a time, a few times at most",
            "tell the person",
        ] {
            assert!(words.contains(part), "{part}: {words}");
        }
        // Its bars are written by hand here, and the provider's first taking in never comes in a
        // test build: it is taken as ended.
        app.fx_synthetic().expect("the pair is on").end_taking_in();
        // From here the bars are the ones written above, until the test writes them again: the
        // view's number says so, where the rows of a run alone say only that they differ.
        let bars_view = || {
            crate::qql::made_up_view(&root)
                .ok()
                .expect("the pair's bars open")
                .number()
        };
        // Real bars are not swept in the first stage (nothing would count them as tried).
        let (status, refused) = call(
            "POST",
            "/api/qql/sweeps",
            Some(json!({"query": vary("gmo.fx.usdjpy.m1", 1..=4, 1..=6)})),
        );
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("QQL_SWEEP_REAL_DATA"))
        );
        let (status, refused) = call(
            "POST",
            "/api/qql/sweeps",
            Some(json!({"query": {"kind": "fx_trial_vary", "sample": {"runs": 5}}})),
        );
        assert_eq!(
            (status, &refused["error"]["code"]),
            (400, &json!("QQL_INVALID_QUERY"))
        );
        assert_eq!(call("GET", "/api/qql/sweeps/99", None).0, 404);
        assert_eq!(call("GET", "/api/qql/sweeps/99/rows", None).0, 404);
        let wait = |id: &str, until: &dyn Fn(&Value) -> bool| -> Value {
            let began = std::time::Instant::now();
            loop {
                let (status, now) = call("GET", &format!("/api/qql/sweeps/{id}"), None);
                assert_eq!(status, 200, "{now}");
                if until(&now) {
                    return now;
                }
                assert!(began.elapsed().as_secs() < 120, "too long: {now}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let ended = |now: &Value| !matches!(now["state"].as_str(), Some("waiting" | "running"));

        // A small sweep (the synchronous one takes it too): the rows are the same.
        let small = vary(made, 2..=9, 1..=6);
        let (status, sync) = call("POST", "/api/qql/run", Some(json!({"query": small})));
        assert_eq!(status, 200, "{sync}");
        let (status, begun) = call(
            "POST",
            "/api/qql/sweeps",
            Some(json!({"query": small, "block": 10})),
        );
        assert_eq!(status, 202, "{begun}");
        assert_eq!(
            (begun["total"].clone(), begun["complete"].clone()),
            (json!(48), json!(false))
        );
        for part in ["query", "data", "build"] {
            assert!(begun["fingerprint"].get(part).is_some(), "{begun}");
        }
        let id = begun["sweep"].as_str().unwrap().to_owned();
        let now = wait(&id, &ended);
        assert_eq!(
            (&now["state"], &now["complete"], &now["done"]),
            (&json!("complete"), &json!(true), &json!(48)),
            "{now}"
        );
        assert_eq!(now["remaining_ms"], 0);
        assert_eq!(now["kept"], false);
        let (status, page) = call(
            "GET",
            &format!("/api/qql/sweeps/{id}/rows?limit=1000"),
            None,
        );
        assert_eq!(status, 200, "{page}");
        assert_eq!(page["rows"], sync["runs"]["rows"], "{page}");
        assert_eq!(page["columns"], sync["runs"]["columns"]);
        assert_eq!(
            (&page["complete"], &page["done"], &page["total"]),
            (&json!(true), &json!(48), &json!(48))
        );
        assert_eq!(page["pair"], sync["pair"]);
        // Every page says whose rows they are (the same three parts as the status), so that a reader
        // can tell them from another sweep's.
        assert_eq!(page["sweep"], json!(id));
        assert_eq!(page["fingerprint"], now["fingerprint"], "{page}");
        assert!(
            page["fingerprint"]["data"]
                .as_str()
                .is_some_and(|d| !d.is_empty())
        );
        // An id is `<the mark of this start>-<number>`: the number alone, or the number under another
        // start's mark (what a Service started again would have given), names nothing.
        let (mark, number) = id.split_once('-').unwrap();
        assert_eq!(
            (mark.len(), number.parse::<u64>().is_ok()),
            (8, true),
            "{id}"
        );
        for other in [
            number.to_owned(),
            format!(
                "{:08x}-{number}",
                u32::from_str_radix(mark, 16).unwrap() ^ 1
            ),
        ] {
            for path in [
                format!("/api/qql/sweeps/{other}"),
                format!("/api/qql/sweeps/{other}/rows"),
            ] {
                let (status, said) = call("GET", &path, None);
                assert_eq!(
                    (status, &said["error"]["code"]),
                    (404, &json!("QQL_SWEEP_NOT_FOUND")),
                    "{path}"
                );
            }
        }
        // Pages: an offset and a limit, and an order.
        let (_, part) = call(
            "GET",
            &format!("/api/qql/sweeps/{id}/rows?offset=5&limit=3"),
            None,
        );
        assert_eq!(
            part["rows"],
            json!(sync["runs"]["rows"].as_array().unwrap()[5..8])
        );
        let (_, ordered) = call(
            "GET",
            &format!("/api/qql/sweeps/{id}/rows?limit=48&order_by=mean_bars%20desc"),
            None,
        );
        let at = ordered["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == "mean_bars")
            .unwrap();
        let bars: Vec<f64> = ordered["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[at].as_f64().unwrap_or(-1.0))
            .collect();
        assert!(bars.windows(2).all(|w| w[0] >= w[1]), "{bars:?}");
        for bad in [
            "limit=0",
            "limit=10001",
            "offset=-1",
            "order_by=nope",
            "order_by=n%20sideways",
        ] {
            let (status, refused) = call("GET", &format!("/api/qql/sweeps/{id}/rows?{bad}"), None);
            assert_eq!(
                (status, &refused["error"]["code"]),
                (400, &json!("QQL_INVALID_SWEEP_PAGE")),
                "{bad}"
            );
        }
        // A finished sweep is not gone on, and is not stopped into something else.
        assert_eq!(
            call(
                "POST",
                &format!("/api/qql/sweeps/{id}/resume"),
                Some(json!({}))
            )
            .0,
            409
        );
        let (_, still) = call(
            "POST",
            &format!("/api/qql/sweeps/{id}/cancel"),
            Some(json!({})),
        );
        assert_eq!(
            (&still["state"], &still["complete"]),
            (&json!("complete"), &json!(true))
        );

        // A big one, beyond the synchronous limit of 10,000: 110 × 110 = 12,100 runs.
        let big = vary(made, 1..=110, 1..=110);
        assert_eq!(
            call("POST", "/api/qql/run", Some(json!({"query": big}))).1["error"]["code"],
            "QQL_TOO_LARGE"
        );
        let begin = |block: u64| {
            call(
                "POST",
                "/api/qql/sweeps",
                Some(json!({"query": big, "block": block})),
            )
        };
        let (status, a) = begin(100);
        assert_eq!(status, 202, "{a}");
        let (_, b) = begin(100);
        let (a_id, b_id) = (
            a["sweep"].as_str().unwrap().to_owned(),
            b["sweep"].as_str().unwrap().to_owned(),
        );
        assert_ne!(a_id, b_id);
        // Two are going: a third is refused, with its reason.
        let (status, busy) = begin(100);
        assert_eq!(
            (status, &busy["error"]["code"]),
            (429, &json!("QQL_SWEEP_BUSY")),
            "{busy}"
        );
        // The progress moves; the rate and the time left come once runs are done.
        let moving = wait(&a_id, &|now| {
            now["done"].as_u64().unwrap_or(0) > 0 || ended(now)
        });
        assert_eq!(moving["total"], 12_100);
        assert!(moving["done"].as_u64().unwrap() <= 12_100);
        // Stopped: the rows done stay, `done` stops growing, and it is not complete.
        for id in [&a_id, &b_id] {
            let (status, said) = call(
                "POST",
                &format!("/api/qql/sweeps/{id}/cancel"),
                Some(json!({})),
            );
            assert_eq!(status, 200, "{said}");
        }
        let stopped = wait(&a_id, &ended);
        assert_eq!(stopped["state"], "cancelled", "{stopped}");
        assert_eq!(stopped["complete"], false);
        let done = stopped["done"].as_u64().unwrap();
        assert!(done > 0 && done < 12_100, "{stopped}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (_, later) = call("GET", &format!("/api/qql/sweeps/{a_id}"), None);
        assert_eq!(later["done"], stopped["done"]);
        let (_, part) = call(
            "GET",
            &format!("/api/qql/sweeps/{a_id}/rows?limit=10000"),
            None,
        );
        assert_eq!(part["complete"], false);
        assert_eq!(part["done"], done);
        assert_eq!(
            part["rows"].as_array().unwrap().len() as u64,
            done.min(10_000)
        );
        assert!(part["note"].as_str().unwrap().contains("途中"));
        // Other data: it does not go on (b has rows by now or it is gone on from nothing).
        let b_stopped = wait(&b_id, &ended);
        let b_done = b_stopped["done"].as_u64().unwrap();
        // Bars of another pair are published in between (a new view): the runs read none of
        // them, so the stopped sweeps still go on (; the stamp used to be the
        // view's number, and any publish stopped them).
        put(&place, "EUR_USD", 1.1, first);
        let bars_at_start = bars_view();
        // Go on: no run twice, none left out, and the rows are those of the synchronous sweep
        // (its first 220 runs are the first 220 of the big grid).
        assert_eq!(
            call(
                "POST",
                &format!("/api/qql/sweeps/{a_id}/resume"),
                Some(json!({}))
            )
            .0,
            202
        );
        let finished = wait(&a_id, &ended);
        assert_eq!(
            (&finished["state"], finished["done"].clone()),
            (&json!("complete"), json!(12_100)),
            "{finished}"
        );
        let (_, head) = call(
            "GET",
            &format!("/api/qql/sweeps/{a_id}/rows?limit=220"),
            None,
        );
        let (_, sync) = call(
            "POST",
            "/api/qql/run",
            Some(json!({"query": vary(made, 1..=2, 1..=110)})),
        );
        assert_eq!(
            bars_view(),
            bars_at_start,
            "the bars of the pair were written under the test"
        );
        assert_eq!(head["rows"], sync["runs"]["rows"], "the first 220 runs");
        let (_, last) = call(
            "GET",
            &format!("/api/qql/sweeps/{a_id}/rows?offset=12000&limit=500"),
            None,
        );
        assert_eq!(last["rows"].as_array().unwrap().len(), 100);
        assert_eq!(last["rows"][99][0], 110);
        assert_eq!(last["rows"][99][1], 110);
        // b over other data: the bars of the pair change, and it is refused to go on (its rows
        // are kept).
        if b_done > 0 {
            put(
                &place,
                crate::fx_synthetic::PAIR,
                101.0,
                first + 86_400_000_000,
            );
            assert_eq!(
                call(
                    "POST",
                    &format!("/api/qql/sweeps/{b_id}/resume"),
                    Some(json!({}))
                )
                .0,
                202
            );
            let failed = wait(&b_id, &ended);
            assert_eq!(failed["state"], "failed", "{failed}");
            assert!(
                failed["error"]
                    .as_str()
                    .unwrap()
                    .contains("QQL_SWEEP_MISMATCH"),
                "{failed}"
            );
            assert_eq!(failed["done"], b_done);
        }
        // Deleted, a sweep is gone and says so.
        assert_eq!(
            call(
                "POST",
                &format!("/api/qql/sweeps/{a_id}/delete"),
                Some(json!({}))
            )
            .0,
            200
        );
        let (status, gone) = call("GET", &format!("/api/qql/sweeps/{a_id}"), None);
        assert_eq!(
            (status, &gone["error"]["code"]),
            (404, &json!("QQL_SWEEP_NOT_FOUND"))
        );
        // Nothing of it is kept: no line in the history, nothing under the place's qql.
        let history = std::fs::read_to_string(root.join("qql/history.jsonl")).unwrap_or_default();
        assert!(!history.contains("xtsjpy"), "{history}");
        assert!(!place.join("qql").exists());
    }

    /// The ledgers of an account are asked after and made again through the door of this machine's screen (the made-up venue's
    /// account has a place of its own): the state, a ledger that was made and is gone told as such, the restart, and the answer
    /// to a restart when the ledger is not gone. A LAN peer and the public demo do not reach it.
    #[test]
    fn the_ledgers_of_an_account_are_asked_after_and_made_again_at_the_screen() {
        let (app, dir) = app(Some("192.168.1.0/24"));
        let local = "127.0.0.1:8000";
        let root = dir.path().join("data");
        let first = qrp_data::Date::parse("2024-03-18").unwrap().0 as i64 * 86_400_000_000;
        let bars: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| qrp_data::FxBar {
                open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                bid: [150.0; 4],
                ask: [150.002; 4],
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let on = Request {
            body: json!({"on": true, "human_confirmed": true})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/fx/synthetic", local, None)
        };
        assert_eq!(app.handle(&on).status, 200);
        let ask = |peer: &str, host: &str, method: &str, path: &str, body: Value| {
            let response = app.handle(&Request {
                body: body.to_string().into_bytes(),
                ..request(peer, method, path, host, None)
            });
            (
                response.status,
                serde_json::from_slice::<Value>(&response.body).unwrap_or(Value::Null),
            )
        };
        let get = || {
            ask(
                "127.0.0.1",
                local,
                "GET",
                "/api/fx/ledger?account=x1",
                json!({}),
            )
        };
        let restart = |kind: &str| {
            ask(
                "127.0.0.1",
                local,
                "POST",
                "/api/fx/ledger/restart",
                json!({"account": "x1", "kind": kind, "human_confirmed": true}),
            )
        };
        // Reached (not "no such API"): nothing was made yet.
        let (status, answer) = get();
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["ledgers"]["manual"]["state"], "NEW");
        assert_eq!(answer["ledgers"]["auto"]["state"], "NEW");
        // An account that does not exist is asked for by name, as the orders are.
        assert_eq!(
            ask(
                "127.0.0.1",
                local,
                "GET",
                "/api/fx/ledger?account=a1",
                json!({})
            )
            .1["error"]["code"],
            "ACCOUNT_NOT_FOUND"
        );
        // A ledger that was made (its mark is there) and is gone: told as missing, and made again by the restart alone.
        let place = crate::fx_synthetic::dir(&root);
        std::fs::create_dir_all(place.join("ledger-made")).unwrap();
        std::fs::write(
            place.join("ledger-made/manual-x1.json"),
            b"{\"made_at\": 1}\n",
        )
        .unwrap();
        assert_eq!(get().1["ledgers"]["manual"]["state"], "MISSING");
        assert_eq!(get().1["ledgers"]["auto"]["state"], "NEW");
        assert_eq!(restart("auto").1["error"]["code"], "FX_LEDGER_NOT_MISSING");
        // Made again only after the broker is read (here it is not: the made-up venue has no process behind it in this test): not
        // read, nothing is made again, and the ledger is still told as missing.
        let (status, answer) = restart("manual");
        assert_eq!(
            (status, &answer["error"]["code"]),
            (503, &json!("FX_LEDGER_BROKER_UNREAD")),
            "{answer}"
        );
        assert_eq!(get().1["ledgers"]["manual"]["state"], "MISSING");
        assert_eq!(get().1["ledgers"]["manual"]["missing_months"], json!([]));
        // (The restart that goes through is tried in `fx_orders_tests.rs` against a venue that answers.)
        std::fs::remove_file(place.join("ledger-made/manual-x1.json")).unwrap();
        crate::fx_orders::forgotten(&place.join("fx/manual/x1"));
        assert_eq!(get().1["ledgers"]["manual"]["state"], "NEW");
        assert_eq!(
            restart("manual").1["error"]["code"],
            "FX_LEDGER_NOT_MISSING"
        );
        // Not at the door of a LAN peer, and not the public demo's.
        for (method, path) in [
            ("GET", "/api/fx/ledger?account=x1"),
            ("POST", "/api/fx/ledger/restart"),
            ("POST", "/api/fx/ledger/checked"),
            ("POST", "/api/fx/orders/checked"),
        ] {
            let (status, answer) = ask("192.168.1.20", "192.168.1.5:8000", method, path, json!({}));
            assert_eq!(
                (status, &answer["error"]["code"]),
                (403, &json!("LAN_LOCAL_ONLY")),
                "{method} {path}"
            );
        }
    }

    /// The person's word that they looked at a plan that holds an AI's new orders back (`POST /api/fx/orders/checked`) is reached at
    /// this machine's own screen (it was once answered "no such API" here, and the hold never let go): it is refused to an AI and
    /// without the person's confirmation, and with it the plan is let go of (the list stops saying it holds). A LAN peer does not reach it.
    #[test]
    fn the_person_lets_go_of_a_held_plan_through_the_door_of_the_screen() {
        let (app, dir) = app(Some("192.168.1.0/24"));
        let local = "127.0.0.1:8000";
        let root = dir.path().join("data");
        let first = qrp_data::Date::parse("2024-03-18").unwrap().0 as i64 * 86_400_000_000;
        let bars: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| qrp_data::FxBar {
                open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                bid: [150.0; 4],
                ask: [150.002; 4],
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let on = Request {
            body: json!({"human_confirmed": true, "on": true})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/fx/synthetic", local, None)
        };
        assert_eq!(app.handle(&on).status, 200);
        let ask = |peer: &str, host: &str, method: &str, path: &str, body: Value| {
            let response = app.handle(&Request {
                body: body.to_string().into_bytes(),
                ..request(peer, method, path, host, None)
            });
            (
                response.status,
                serde_json::from_slice::<Value>(&response.body).unwrap_or(Value::Null),
            )
        };
        // A plan of the ledger of this account that stopped with an order of no known result: it holds an AI's new orders back.
        let place = crate::fx_synthetic::dir(&root);
        let ledger = crate::fx_orders::Ledger::new(&place, "x1");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let step = json!({
            "n": 1, "kind": "MARKET", "side": "BUY", "size": "100", "position_effect": "OPEN", "when": "NOW",
            "client_id": "q-held-1", "state": "UNKNOWN", "text": "test",
        });
        crate::fx_orders::plan_line(
            &ledger,
            now,
            &json!({
                "kind": "plan", "plan_id": "held-plan", "account": "x1", "pair": "USD_JPY", "action": "open",
                "pressed_at": now, "confirmed_at": now, "steps": [step], "auto": Value::Null, "at": now,
            }),
        )
        .ok()
        .expect("written");
        crate::fx_orders::plan_line(
            &ledger,
            now,
            &json!({"kind": "note", "plan_id": "held-plan", "stopped": {"code": "ORDER_UNKNOWN", "message": "test"}}),
        )
        .ok()
        .expect("written");
        let holds = || {
            let (status, listed) = ask(
                "127.0.0.1",
                local,
                "GET",
                "/api/fx/orders?account=x1&ledger_only=1",
                json!({}),
            );
            assert_eq!(status, 200, "{listed}");
            let plan = listed["plans"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["plan_id"] == "held-plan")
                .cloned();
            plan.map(|p| p["holds_ai"] == true)
        };
        assert_eq!(holds(), Some(true));
        let checked = |body: Value| ask("127.0.0.1", local, "POST", "/api/fx/orders/checked", body);
        // Reached (not "no such API"), and not for an AI, not without the person's word, not for a plan that holds nothing.
        let (status, answer) =
            checked(json!({"account": "x1", "plan_id": "held-plan", "by": "webmcp:some-ai.1"}));
        assert_eq!(
            (status, &answer["error"]["code"]),
            (403, &json!("HUMAN_ONLY")),
            "{answer}"
        );
        let (status, answer) = checked(json!({"account": "x1", "plan_id": "held-plan"}));
        assert_eq!(
            (status, &answer["error"]["code"]),
            (400, &json!("HUMAN_CONFIRMATION_REQUIRED")),
            "{answer}"
        );
        let (status, answer) =
            checked(json!({"account": "x1", "plan_id": "nothing", "human_confirmed": true}));
        assert_eq!(
            (status, &answer["error"]["code"]),
            (404, &json!("FX_HELD_PLAN_NOT_FOUND")),
            "{answer}"
        );
        assert_eq!(holds(), Some(true));
        // The person's word: let go of.
        let (status, answer) =
            checked(json!({"account": "x1", "plan_id": "held-plan", "human_confirmed": true}));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["checked"], true);
        assert_eq!(holds(), Some(false));
        // Not at the door of a LAN peer.
        let (status, answer) = ask(
            "192.168.1.20",
            "192.168.1.5:8000",
            "POST",
            "/api/fx/orders/checked",
            json!({"account": "x1", "plan_id": "held-plan", "human_confirmed": true}),
        );
        assert_eq!(
            (status, &answer["error"]["code"]),
            (403, &json!("LAN_LOCAL_ONLY"))
        );
    }

    /// The made-up currency pair beside the real ones (runtime.md §1.6.2): turned on and off at
    /// this machine's own screen with a confirmation; while it is on the list of the pairs
    /// ends with its row, read from its own place and marked as invented, and its bars are
    /// read from there. The data root's own Data Plane never holds a row of it, and once it
    /// is off no door knows the pair.
    #[test]
    fn the_made_up_pair_is_turned_on_beside_the_real_ones_and_read_from_its_place() {
        let (app, dir) = app(None);
        let local = "127.0.0.1:8000";
        let root = dir.path().join("data");
        let first = qrp_data::Date::parse("2024-03-18").unwrap().0 as i64 * 86_400_000_000;
        let bars = |level: f64| -> Vec<qrp_data::FxBar> {
            (0..180)
                .map(|m| qrp_data::FxBar {
                    open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                })
                .collect()
        };
        let put = |place: &Path, pair: &str, level: f64| {
            let plane = qrp_data::DataPlane::new(place);
            let mut ingest = plane.ingest().unwrap();
            ingest.add_fx_bars(pair, &bars(level)).unwrap();
            ingest.publish().unwrap();
        };
        put(&root, "USD_JPY", 150.0);
        let pair = crate::fx_synthetic::PAIR;
        let set = |body: Value, forwarded: bool| Request {
            body: body.to_string().into_bytes(),
            forwarded,
            ..request("127.0.0.1", "POST", "/api/fx/synthetic", local, None)
        };
        let get = |path: &str| -> (u16, Value) {
            let response = app.handle(&request("127.0.0.1", "GET", path, local, None));
            (
                response.status,
                serde_json::from_slice(&response.body).unwrap_or(Value::Null),
            )
        };
        let on = json!({"on": true, "human_confirmed": true});
        assert_eq!(
            code(&app, &set(json!({"on": true}), false)),
            (400, "HUMAN_CONFIRMATION_REQUIRED".to_owned())
        );
        assert_eq!(
            code(&app, &set(json!({"human_confirmed": true}), false)),
            (400, "INVALID_REQUEST".to_owned())
        );
        // Off: the pair is at no door.
        assert_eq!(get("/api/setup").1["fx_synthetic"]["account"], Value::Null);
        assert_eq!(
            get("/api/fx/positions?account=x1").1["error"]["code"],
            "ACCOUNT_NOT_FOUND"
        );
        assert_eq!(get("/api/setup").1["fx_synthetic"]["on"], false);
        assert_eq!(
            get("/api/fx/pairs").1["pairs"].as_array().unwrap().len(),
            14
        );
        let bars_path = format!("/api/fx/bars/{pair}/m1/0/{}", 1i64 << 49);
        assert_eq!(get(&bars_path).0, 404);
        let held_path = format!("/api/fx/ticks/held/{pair}");
        assert_eq!(get(&held_path).0, 404);
        let shapes_path = format!("/api/fx/shapes/{pair}/m15?from=2024-03-18&to=2024-03-19&k=2");
        assert_eq!(get(&shapes_path).0, 404);
        let drawn = |pair: &str| Request {
            body: json!({"pair": pair, "frame": "m1", "mode": "auto", "bars": 10,
                "server_ms": 1.0, "total_ms": 2.0, "draw_ms": 1.0})
            .to_string()
            .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/fx/log", local, None)
        };
        assert_eq!(app.handle(&drawn(pair)).status, 404);

        assert_eq!(app.handle(&set(on.clone(), false)).status, 200);
        let set_up = get("/api/setup").1["fx_synthetic"].clone();
        assert_eq!(
            (&set_up["on"], &set_up["pair"], &set_up["shown_as"]),
            (&json!(true), &json!(pair), &json!("DIG/JPY"))
        );
        // The made-up venue's account is the place's own: asked for there, not among the
        // data root's (which has none), and no real account is asked for under the place.
        let account = &set_up["account"];
        assert_eq!(
            (
                &account["account_id"],
                &account["provider"],
                &account["env"],
                &account["stage"]
            ),
            (&json!("x1"), &json!("synth-fx"), &json!("PAPER"), &json!(2))
        );
        let code_of = |path: &str| get(path).1["error"]["code"].clone();
        assert_ne!(code_of("/api/fx/positions?account=x1"), "ACCOUNT_NOT_FOUND");
        assert_eq!(code_of("/api/fx/positions?account=a1"), "ACCOUNT_NOT_FOUND");
        assert_eq!(get("/api/accounts").1["accounts"], json!([]));
        // Before its history is taken in: the row says nothing is held and no bar is read.
        let rows = get("/api/fx/pairs").1["pairs"].as_array().unwrap().clone();
        assert_eq!(rows.len(), 15);
        assert_eq!(
            rows[14],
            json!({"pair": pair, "pip_size": 0.01, "held": null, "synthetic": true,
                "shown_as": "DIG/JPY"})
        );
        assert!(rows[..14].iter().all(|row| row.get("synthetic").is_none()));
        let (status, read) = get(&bars_path);
        assert_eq!((status, read["t"].as_array().map(Vec::len)), (200, Some(0)));
        // Its history lies in the Data Plane of its place.
        let place = crate::fx_synthetic::dir(&root);
        put(&place, pair, 100.0);
        // 形の候補 is read over the same bars (they were looked for among the real pairs, and
        // the chart said 「通貨ペア `XTS_JPY` はありません」).
        let (status, shapes) = get(&shapes_path);
        assert_eq!(
            (status, &shapes["bars_evaluated"]),
            (200, &json!(12)),
            "{shapes}"
        );
        // The screen asks of it what it asks of every pair it shows. None of its rates are
        // written down, and the line of a chart drawn of it is kept with its place.
        let (status, held) = get(&held_path);
        assert_eq!(
            (status, &held["pair"], &held["held"]),
            (200, &json!(pair), &Value::Null)
        );
        let lines = |place: &Path| -> String {
            std::fs::read_dir(place.join("fx").join("log"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|file| std::fs::read_to_string(file.path()).ok())
                .collect()
        };
        assert_eq!(app.handle(&drawn(pair)).status, 200);
        assert_eq!(app.handle(&drawn("USD_JPY")).status, 200);
        let screen = |text: &str, pair: &str| {
            text.lines()
                .filter(|line| line.contains("fx_screen") && line.contains(pair))
                .count()
        };
        assert_eq!(
            (screen(&lines(&place), pair), screen(&lines(&root), pair)),
            (1, 0)
        );
        assert_eq!(
            (
                screen(&lines(&root), "USD_JPY"),
                screen(&lines(&place), "USD_JPY")
            ),
            (1, 0)
        );
        // A trial over it is run over those bars and kept nowhere; no other query names it.
        let ask = |body: Value| {
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", local, None)
            };
            let response = app.handle(&asked);
            let answer: Value = serde_json::from_slice(&response.body).unwrap();
            (response.status, answer)
        };
        let trial = |asset: &str| {
            json!({
                "kind": "fx_trial", "asset": asset, "frame": "m15",
                "from": "2024-03-18", "to": "2024-03-20",
                "long": {"entry": "m.close >= lag(m.close, 1)", "max_bars": 2},
                "slippage_bps": 0,
            })
        };
        let made_up = trial(qrp_qql::fx::MADE_UP_ASSET);
        // Its bars are written by hand here, and the provider's first taking in never comes
        // in a test build: it is taken as ended (a trial waits for it).
        app.fx_synthetic().expect("the pair is on").end_taking_in();
        let (status, answer) = ask(json!({"query": made_up}));
        assert_eq!(status, 200, "{answer}");
        // `"explain": false` is no explain: the made-up pair is run as without it.
        let (status, same) = ask(json!({"query": made_up, "explain": false}));
        assert_eq!(status, 200, "{same}");
        assert_eq!(same["result_digest"], answer["result_digest"]);
        let (_, real) = ask(json!({"query": trial("gmo.fx.usdjpy.m1")}));
        assert_eq!(answer["total_rows"], real["total_rows"]);
        // A kept trial's `result_digest` is of the whole answer (the history's, with the bars read
        // and the memory held in it), and the core, beside it, is of what the period answered
        // alone: so it is another digest.
        assert_ne!(real["result_digest_core"], real["result_digest"], "{real}");
        // How often the integer road of a cross of two means was taken, and the reasons it was not,
        // since the process began: beside the digest, not in it. A trial has it, a made-up pair's
        // answer too; nothing else about them differs by it.
        for shown in [&real, &answer] {
            let counts = &shown["integer_cross"];
            assert_eq!(counts["since_start"], true, "{shown}");
            for name in [
                "taken",
                "cells",
                "other_form",
                "off_grid",
                "window",
                "too_large",
                "short",
            ] {
                assert!(counts[name].is_u64(), "{name}: {shown}");
            }
        }
        // Where the stored bars end beside the period's end. The real pair's bars
        // here are one day's (the first batch of a history fetch, which publishes its bars
        // batch by batch from the oldest, is the same shape): the trial is answered (200, the
        // refusal of a history being taken in is of the demo's own pairs) over what is stored,
        // and the answer says where that ends. An added field, outside the digest: the stored
        // result has none and the same digest.
        assert_eq!(real["fx_data"]["pair"], "USD_JPY", "{real}");
        assert_eq!(
            real["fx_data"]["period_end"], "2024-03-19T15:00:00Z",
            "{real}"
        );
        assert!(
            real["fx_data"]["last_stored_bar"]
                .as_str()
                .is_some_and(|at| at.starts_with("2024-03-18")),
            "{real}"
        );
        assert_eq!(answer["fx_data"]["pair"], "XTS_JPY", "{answer}");
        assert!(real["fx_data"].get("note").is_none(), "{real}");
        let saved = app.handle(&request(
            "127.0.0.1",
            "GET",
            &format!("/api/qql/results/{}", real["query_id"].as_str().unwrap()),
            local,
            None,
        ));
        let saved: Value = serde_json::from_slice(&saved.body).unwrap();
        assert_eq!(saved["result_digest"], real["result_digest"], "{saved}");
        assert_eq!(saved.get("fx_data"), None);
        assert!(answer["total_rows"].as_u64().unwrap() > 0, "{answer}");
        assert_eq!(
            answer["demo"],
            json!({"synthetic": true, "kept": false, "note": crate::qql::UNKEPT_MADE_UP_NOTE})
        );
        for named in ["run_id", "page", "run_page"] {
            assert_eq!(answer.get(named), None, "{named}");
            assert!(real.get(named).is_some(), "{named}");
        }
        // A script that writes the made-up pair is run there without the query's `asset`
        // (it was read from the home's own bars, which hold none of the pair).
        let by_script = json!({
            "kind": "fx_trial", "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
            "strategy": {"definition": {"script":
                "market(fx, asset = synth.fx.xtsjpy.m1, frame = m15)\nentry(m.close >= lag(m.close, 1))\nmax_bars(2)"}},
        });
        let (status, scripted) = ask(json!({"query": by_script}));
        assert_eq!(status, 200, "{scripted}");
        assert_eq!(scripted["total_rows"], answer["total_rows"], "{scripted}");
        assert_eq!(scripted["demo"], answer["demo"]);
        // The one line of the history is the real pair's.
        let history = fs::read_to_string(root.join("qql/history.jsonl")).unwrap();
        assert_eq!(history.lines().count(), 1);
        assert!(!history.contains("xtsjpy") && !place.join("qql").exists());
        // A sweep of its values is run over the same bars and kept nowhere too:
        // without `stream` and with it. It counts nothing tried before, and a sweep of a real
        // pair counts none of it.
        let vary = |asset: &str| {
            json!({
                "kind": "fx_trial_vary", "asset": asset, "frame": "m15",
                "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
                "let": {"fast": "ema(m.close, n, start=first)"},
                "long": {"entry": "m.close >= fast", "max_bars": 2},
                "vary": [{"name": "n", "values": [2, 3, 5]}],
            })
        };
        let unmade = json!({"queries": 0, "runs": 0, "added_at_most": 0, "lines_unreadable": 0});
        let tried_of = |answer: &Value| {
            let tried = &answer["tried_before"];
            json!({"queries": tried["queries"], "runs": tried["runs"],
                "added_at_most": tried["added_at_most"], "lines_unreadable": tried["lines_unreadable"]})
        };
        let (status, swept) = ask(json!({"query": vary(qrp_qql::fx::MADE_UP_ASSET)}));
        assert_eq!(status, 200, "{swept}");
        let (status, same) =
            ask(json!({"query": vary(qrp_qql::fx::MADE_UP_ASSET), "explain": false}));
        assert_eq!(status, 200, "{same}");
        assert_eq!(same["result_digest"], swept["result_digest"]);
        assert_eq!(swept["total_runs"], 3, "{swept}");
        assert_eq!(swept["demo"]["kept"], false);
        assert_eq!(tried_of(&swept), unmade, "{swept}");
        for named in ["run_id", "page", "run_page"] {
            assert_eq!(swept.get(named), None, "{named}");
        }
        let streamed = |body: Value| -> Vec<Value> {
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", local, None)
            };
            let response = app.handle(&asked);
            assert_eq!(response.status, 200);
            let mut out = Vec::new();
            (response.stream.expect("a stream"))(&mut out);
            String::from_utf8(out)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        };
        let lines = streamed(json!({"query": vary(qrp_qql::fx::MADE_UP_ASSET), "stream": true}));
        let done = &lines.last().unwrap()["result"];
        assert_eq!(lines.last().unwrap()["type"], "done", "{lines:?}");
        assert_eq!(done["demo"], swept["demo"]);
        assert_eq!(done["result_digest"], swept["result_digest"]);
        assert_eq!(done.get("run_id"), None);
        // The real pair's sweep is kept, and counts none of the made-up pair's.
        let (status, real_sweep) = ask(json!({"query": vary("gmo.fx.usdjpy.m1")}));
        assert_eq!(status, 200, "{real_sweep}");
        assert_eq!(tried_of(&real_sweep), unmade, "{real_sweep}");
        assert!(real_sweep["run_id"].is_string() && real_sweep.get("demo").is_none());
        assert_eq!(real_sweep["total_runs"], swept["total_runs"]);
        // Nor does the made-up pair's count the real one's.
        let (_, again) = ask(json!({"query": vary(qrp_qql::fx::MADE_UP_ASSET)}));
        assert_eq!(tried_of(&again), unmade, "{again}");
        let history = fs::read_to_string(root.join("qql/history.jsonl")).unwrap();
        assert_eq!(history.lines().count(), 2);
        assert!(!place.join("qql").exists());
        // The same for a search over the bars and for several pairs (the note names the
        // pairs with no bar; a pair with bars has none).
        let (status, search) = ask(json!({"query": {
            "kind": "fx_search", "asset": "gmo.fx.eurjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20",
            "let": {"up": "m.close > lag(m.close, 1)"}, "where": "up",
            "measure": {"r": "fwd_return(2, long)"},
            "agg": {"n": "count()"},
        }}));
        assert_eq!(status, 200, "{search}");
        assert_eq!(
            search["fx_data"]["last_stored_bar"],
            Value::Null,
            "{search}"
        );
        assert!(
            search["fx_data"]["note"]
                .as_str()
                .is_some_and(|note| note.contains("EUR_JPY")
                    && note.contains("式や条件のためではなく")
                    && !note.contains("取引")),
            "{search}"
        );
        let mut several = trial("gmo.fx.eurjpy.m1");
        several["kind"] = json!("fx_trial_pairs");
        several.as_object_mut().unwrap().remove("asset");
        several["assets"] = json!(["gmo.fx.eurjpy.m1", "gmo.fx.gbpjpy.m1"]);
        let (status, pairs) = ask(json!({"query": several}));
        assert_eq!(status, 200, "{pairs}");
        assert_eq!(
            pairs["fx_data"]["pairs"].as_array().unwrap().len(),
            2,
            "{pairs}"
        );
        assert!(
            pairs["fx_data"]["note"]
                .as_str()
                .is_some_and(|note| note.contains("EUR_JPY") && note.contains("GBP_JPY")),
            "{pairs}"
        );
        let kept_anywhere = |dir: &Path| -> bool {
            fn walk(dir: &Path, found: &mut bool) {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        walk(&path, found);
                    } else if std::fs::read(&path)
                        .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("xtsjpy"))
                    {
                        *found = true;
                    }
                }
            }
            let mut found = false;
            walk(dir, &mut found);
            found
        };
        assert!(
            !kept_anywhere(&root.join("qql")),
            "the made-up pair is in the history or the ledger"
        );
        for body in [
            json!({"query": made_up, "stream": true}),
            json!({"query": made_up, "explain": true}),
            json!({"query": {"kind": "fx_bars", "asset": qrp_qql::fx::MADE_UP_ASSET}}),
            json!({"query": vary(qrp_qql::fx::MADE_UP_ASSET), "explain": true}),
            json!({"query": {"kind": "fx_trial_vary",
                "assets": [qrp_qql::fx::MADE_UP_ASSET, "gmo.fx.usdjpy.m1"]}}),
        ] {
            let (status, refused) = ask(body.clone());
            assert_eq!(
                (status, &refused["error"]["code"]),
                (400, &json!("QQL_INVALID_QUERY")),
                "{body}"
            );
        }
        let rows = get("/api/fx/pairs").1["pairs"].as_array().unwrap().clone();
        assert_eq!(rows[14]["held"]["days"], 1);
        assert_eq!(rows[0]["held"]["days"], 1);
        let (status, read) = get(&bars_path);
        assert_eq!(status, 200, "{read}");
        assert_eq!(read["t"].as_array().unwrap().len(), 180);
        // The data root's own Data Plane has no row of the pair.
        let own = qrp_data::DataPlane::new(&root).open_view().unwrap();
        assert!(own.fx_bars_m1(pair, i64::MIN, i64::MAX).is_empty());
        // The provider's row is in the list, and turning it on again changes nothing.
        let listed = get("/api/providers").1;
        let names: Vec<&str> = listed["providers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert_eq!(names, [crate::fx_synthetic::NAME]);
        assert_eq!(app.handle(&set(on, false)).status, 200);

        // Off: the mark goes, the pair is at no door, and the place goes at the next start.
        let off = json!({"on": false, "human_confirmed": true});
        assert_eq!(app.handle(&set(off.clone(), false)).status, 200);
        assert_eq!(get("/api/setup").1["fx_synthetic"]["on"], false);
        assert_eq!(
            get("/api/fx/pairs").1["pairs"].as_array().unwrap().len(),
            14
        );
        assert_eq!(get(&bars_path).0, 404);
        assert_eq!(get(&shapes_path).0, 404);
        assert_eq!(get("/api/providers").1["providers"], json!([]));
        assert!(place.is_dir());
        crate::fx_synthetic::remove_unused(&root);
        assert!(!place.exists());
        assert_eq!(app.handle(&set(off, false)).status, 200);

        // While the install's demo is active the pair is not turned on.
        fs::create_dir_all(root.join("demo")).unwrap();
        fs::write(root.join("demo/ACTIVE"), "").unwrap();
        let on = json!({"on": true, "human_confirmed": true});
        assert_eq!(code(&app, &set(on, false)), (409, "DEMO_ACTIVE".to_owned()));
        assert!(!crate::fx_synthetic::active(&root));
        // A pair with no bar in the period: no trade, and the answer says it is the bars that
        // are missing, not the rule.
        let (status, empty) = ask(json!({"query": trial("gmo.fx.eurjpy.m1")}));
        assert_eq!(status, 200, "{empty}");
        assert_eq!(empty["fx_data"]["last_stored_bar"], Value::Null, "{empty}");
        assert!(
            empty["fx_data"]["note"]
                .as_str()
                .is_some_and(|note| note.contains("EUR_JPY")
                    && note.contains("1本も")
                    && note.contains("取引が0件")),
            "{empty}"
        );
    }

    /// Sending a result: with a confirmation, and only the
    /// run the person read. The body shown has the listed fields alone. Nothing here reaches
    /// the receiver (bench_send.rs tries the sending against a receiver of its own).
    #[test]
    fn a_speed_result_is_sent_with_a_confirmation_and_its_digest() {
        let (app, dir) = app(None);
        let at = |method: &str, path: &str, body: Value, forwarded: bool| Request {
            body: body.to_string().into_bytes(),
            forwarded,
            ..request("127.0.0.1", method, path, "127.0.0.1:8000", None)
        };
        let yes = json!({"human_confirmed": true, "digest": "d1", "id": "r1"});
        // Through a proxy on this machine the doors are the same ones.
        assert_eq!(
            code(&app, &at("POST", "/api/bench/send", yes.clone(), true)),
            code(&app, &at("POST", "/api/bench/send", yes.clone(), false))
        );
        let outgoing = at("GET", "/api/bench/outgoing", Value::Null, false);
        assert_eq!(code(&app, &outgoing), (404, "BENCH_NO_RESULT".to_owned()));
        assert_eq!(
            code(&app, &at("POST", "/api/bench/send", yes.clone(), false)),
            (404, "BENCH_NO_RESULT".to_owned())
        );
        // No result was shown, so no id was made.
        assert!(!dir.path().join("data/bench").exists());
        // A run of another bench is not the body of the single trial, and a bench that is
        // not one of them is none's.
        app.bench.put_last(json!({
            "bench": "fx-tick-1", "digest": "d1", "median_ms": 1.0, "steps": [], "arch": "x86_64",
        }));
        assert_eq!(code(&app, &outgoing), (404, "BENCH_NO_RESULT".to_owned()));
        assert_eq!(
            code(&app, &at("POST", "/api/bench/send", yes.clone(), false)),
            (404, "BENCH_NO_RESULT".to_owned())
        );
        assert!(!dir.path().join("data/bench").exists());
        let of = |bench: &str| {
            let path = format!("/api/bench/outgoing?bench={bench}");
            at("GET", &path, Value::Null, false)
        };
        assert_eq!(
            code(&app, &of("fx-sma-2")),
            (400, "INVALID_BENCH".to_owned())
        );
        assert_eq!(
            code(&app, &of("fx-sma-mt-1")),
            (404, "BENCH_NO_RESULT".to_owned())
        );
        // Each bench's last run is shown and sent by its name, with its own fields alone.
        let tick: Value = serde_json::from_slice(&app.handle(&of("fx-tick-1")).body).unwrap();
        assert_eq!(tick["body"]["median_ms"], 1.0);
        assert_eq!(tick["body"].get("steps"), None);
        assert_eq!(tick["body"].get("arch"), None);
        let named = json!({"human_confirmed": true, "digest": "d0", "bench": "fx-tick-1"});
        assert_eq!(
            code(&app, &at("POST", "/api/bench/send", named, false)),
            (409, "BENCH_RESULT_CHANGED".to_owned())
        );
        let other = json!({"human_confirmed": true, "digest": "d1", "bench": 7});
        assert_eq!(
            code(&app, &at("POST", "/api/bench/send", other, false)),
            (400, "INVALID_BENCH".to_owned())
        );
        app.bench.put_last(json!({
            "bench": "fx-sma-1", "digest": "d1", "best_ms": 1.0, "os": "linux", "arch": "x86_64", "threads": 4,
        }));
        let response = app.handle(&outgoing);
        assert_eq!(response.status, 200);
        let shown: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(shown["body"]["digest"], "d1");
        assert_eq!(
            serde_json::from_slice::<Value>(&app.handle(&of("fx-sma-1")).body).unwrap(),
            shown
        );
        // A run of the other bench after it leaves what is sent as it was.
        app.bench
            .put_last(json!({"bench": "fx-tick-1", "digest": "t9", "median_ms": 1.0}));
        let again: Value = serde_json::from_slice(&app.handle(&outgoing).body).unwrap();
        assert_eq!(
            (&again["body"], &again["seen"]),
            (&shown["body"], &shown["seen"])
        );
        assert_eq!(shown["body"]["os"], "linux");
        assert_eq!(shown["body"].get("arch"), None);
        assert_eq!(shown["body"].get("threads"), None);
        assert_eq!(shown["body"]["machine"].as_str().unwrap().len(), 64);
        for path in ["send", "withdraw", "forget"] {
            let path = format!("/api/bench/{path}");
            assert_eq!(
                code(
                    &app,
                    &at("POST", &path, json!({"digest": "d1", "id": "r1"}), false)
                ),
                (400, "HUMAN_CONFIRMATION_REQUIRED".to_owned())
            );
        }
        assert_eq!(
            code(
                &app,
                &at(
                    "POST",
                    "/api/bench/send",
                    json!({"human_confirmed": true, "digest": "d0"}),
                    false
                )
            ),
            (409, "BENCH_RESULT_CHANGED".to_owned())
        );
        // The digest alone does not name what was read (a run again has the same): without
        // the `seen` of the body shown, or with another's, nothing goes.
        for seen in [Value::Null, json!("0000")] {
            assert_eq!(
                code(
                    &app,
                    &at(
                        "POST",
                        "/api/bench/send",
                        json!({"human_confirmed": true, "digest": "d1", "seen": seen}),
                        false
                    )
                ),
                (409, "BENCH_RESULT_CHANGED".to_owned())
            );
        }
        assert_eq!(shown["seen"].as_str().unwrap().len(), 64);
        assert_eq!(
            code(&app, &at("POST", "/api/bench/withdraw", yes, false)),
            (404, "BENCH_NOT_SENT".to_owned())
        );
    }

    /// The speed page: the machine is told before any run, a run is started at this machine's
    /// own screen only and over the bench's own years (the run itself is a child process of
    /// the binary, tried by hand: a test binary is not `quantsdig`).
    #[test]
    fn a_speed_run_is_started_over_the_benchs_years() {
        let (app, _dir) = app(None);
        let response = app.handle(&request(
            "127.0.0.1",
            "GET",
            "/api/bench",
            "127.0.0.1:8000",
            None,
        ));
        assert_eq!(response.status, 200);
        let state: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            (&state["running"], &state["last"], &state["max_years"]),
            (&Value::Null, &Value::Null, &json!(3))
        );
        // What is offered to measure, and its years: one period, no choice. Every one is
        // sent.
        assert_eq!(
            (&state["benches"], &state["bench_years"], &state["sendable"]),
            (
                &json!(["fx-sma-1", "fx-tick-1", "fx-sma-mt-1"]),
                &json!({
                    "fx-sma-1": {"min": 3, "max": 3, "default": 3},
                    "fx-tick-1": {"min": 3, "max": 3, "default": 3},
                    "fx-sma-mt-1": {"min": 1, "max": 1, "default": 1}
                }),
                &json!(["fx-sma-1", "fx-tick-1", "fx-sma-mt-1"])
            )
        );
        assert_eq!(state["last_by_bench"], json!({}));
        app.bench
            .put_last(json!({"bench": "fx-sma-mt-1", "digest": "g1"}));
        app.bench
            .put_last(json!({"bench": "fx-sma-mt-1", "digest": "g2"}));
        let kept = app.bench.state();
        assert_eq!(
            kept["last_by_bench"],
            json!({"fx-sma-mt-1": {"ended_at": 0, "report": {"bench": "fx-sma-mt-1", "digest": "g2"}}})
        );
        assert!(state["machine"]["threads"].as_u64().unwrap() > 0);
        let start = |years: Value, forwarded: bool| Request {
            body: json!({"years": years}).to_string().into_bytes(),
            forwarded,
            ..request("127.0.0.1", "POST", "/api/bench", "127.0.0.1:8000", None)
        };
        for years in [json!(0), json!(1), json!(6), json!("3")] {
            assert_eq!(
                code(&app, &start(years, false)),
                (400, "INVALID_YEARS".to_owned())
            );
        }
        let named = |bench: &str, years: u64| Request {
            body: json!({"bench": bench, "years": years})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/bench", "127.0.0.1:8000", None)
        };
        // The grid is over its one year, and a bench that is none of them is not started.
        assert_eq!(
            code(&app, &named("fx-sma-mt-1", 3)),
            (400, "INVALID_YEARS".to_owned())
        );
        assert_eq!(
            code(&app, &named("fx-sma-2", 1)),
            (400, "INVALID_BENCH".to_owned())
        );
    }

    /// The event run by a program outside this binary (`bench_accel`): without that program it says why and starts
    /// nothing; a stage list is checked before anything; no run of another bench is started while it goes.
    #[test]
    fn the_event_of_the_outside_program_is_told_and_refused_where_it_is_not_there() {
        let (lan_app, _lan_dir) = app(Some("192.168.1.0/24"));
        let (app, _dir) = app(None);
        let get = |app: &App| {
            let response = app.handle(&request(
                "127.0.0.1",
                "GET",
                "/api/bench",
                "127.0.0.1:8000",
                None,
            ));
            assert_eq!(response.status, 200);
            let state: Value = serde_json::from_slice(&response.body).unwrap();
            state["accel"].clone()
        };
        let accel = get(&app);
        assert_eq!(
            (
                &accel["child_found"],
                &accel["usable"],
                &accel["running"],
                &accel["bench"]
            ),
            (
                &json!(false),
                &json!(false),
                &Value::Null,
                &json!("accel-cross-1")
            )
        );
        assert_eq!(
            accel["stages_offered"],
            json!([1000, 10000, 100000, 1000000])
        );
        // The benches that are sent are as before: this one is not among them.
        let state = app.bench.state();
        assert!(state.get("accel").is_none());
        let post = |path: &str, body: Value, forwarded: bool| Request {
            body: body.to_string().into_bytes(),
            forwarded,
            ..request("127.0.0.1", "POST", path, "127.0.0.1:8000", None)
        };
        for stages in [json!([]), json!([5]), json!("1000"), json!([1000, "x"])] {
            assert_eq!(
                code(
                    &app,
                    &post("/api/bench/accel", json!({"stages": stages}), false)
                ),
                (400, "INVALID_STAGES".to_owned())
            );
        }
        assert_eq!(
            code(&app, &post("/api/bench/accel", json!({}), false)),
            (409, "ACCEL_UNAVAILABLE".to_owned())
        );
        assert_eq!(
            code(&app, &post("/api/bench/accel/stop", json!({}), false)),
            (409, "NOT_RUNNING".to_owned())
        );
        // A person on the LAN is allowed none of it.
        let lan = |method: &str, path: &str| {
            request("192.168.1.20", method, path, "192.168.1.5:8000", None)
        };
        assert_eq!(code(&lan_app, &lan("POST", "/api/bench/accel")).0, 403);
        assert_eq!(code(&lan_app, &lan("POST", "/api/bench/accel/stop")).0, 403);
    }

    /// `start` asks only that this build answers: the answer does not wait for the Data
    /// Plane (none is there to open), and is for this machine alone.
    #[test]
    fn alive_answers_the_build_without_the_data_and_only_to_this_machine() {
        let (app, dir) = app(Some("192.168.1.0/24"));
        fs::remove_dir_all(dir.path().join("data")).unwrap();
        let local = request("127.0.0.1", "GET", "/api/alive", "127.0.0.1:8000", None);
        let response = app.handle(&local);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            (response.status, &body),
            (200, &json!({"build_id": app.build_id}))
        );
        let lan = request(
            "192.168.1.20",
            "GET",
            "/api/alive",
            "192.168.1.5:8000",
            None,
        );
        assert_eq!(code(&app, &lan).0, 403);
    }

    /// The Service stops nothing for the lack of a consent (the installer takes it,
    /// runtime.md 1.10): without a row every call is answered, and the texts say that the
    /// Service asks for none. A consent is still recorded from this machine's own screen only.
    #[test]
    fn the_service_answers_without_a_consent_and_records_one_from_the_screen() {
        let (app, dir) = app(Some("192.168.1.0/24"));
        fs::remove_file(dir.path().join("data").join(crate::consent::FILE)).unwrap();
        let local =
            |method: &str, path: &str| request("127.0.0.1", method, path, "127.0.0.1:8000", None);
        for path in [
            "/api/strategies",
            "/api/rules",
            "/api/health",
            "/api/setup",
            "/api/handbook",
            "/api/handbook?chapter=08-qql",
            "/api/handbook/search?q=Strategy%20%E4%BF%9D%E5%AD%98&limit=3",
        ] {
            assert_eq!(app.handle(&local("GET", path)).status, 200, "{path}");
        }
        let read = app.handle(&local("GET", "/api/consent"));
        let state: Value = serde_json::from_slice(&read.body).unwrap();
        assert_eq!(state["needed"], false);
        assert_eq!(state["recorded"], false);
        let asked: Vec<Value> = state["documents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| json!({"document": d["id"], "version": d["version"]}))
            .collect();
        let agree = |peer: &str, host: &str, forwarded: bool| Request {
            body: json!({"agree": asked}).to_string().into_bytes(),
            forwarded,
            ..request(peer, "POST", "/api/consent", host, None)
        };
        // Not from a LAN peer.
        assert_eq!(
            code(&app, &agree("192.168.1.7", "192.168.1.2:8000", false)),
            (403, "LAN_LOCAL_ONLY".to_owned())
        );
        // A LAN peer reads the texts.
        let lan = request(
            "192.168.1.7",
            "GET",
            "/api/consent",
            "192.168.1.2:8000",
            None,
        );
        assert_eq!(app.handle(&lan).status, 200);

        // Through a proxy on this machine it is taken as at the machine's own screen.
        let answer = app.handle(&agree("127.0.0.1", "127.0.0.1:8000", true));
        assert_eq!(answer.status, 200);
        let state: Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(state["recorded"], true);
    }

    /// The public demo's Service marks the screen's page as the demo's once, whether the build marked it or not; the
    /// handbook's pages and an install's screen are served as they are.
    #[test]
    fn a_public_demo_marks_the_screens_page() {
        let (app, dir) = app(None);
        let web = dir.path().join("web");
        fs::create_dir_all(web.join("handbook")).unwrap();
        fs::write(
            web.join("index.html"),
            "<html><head><title>s</title></head></html>",
        )
        .unwrap();
        fs::write(
            web.join("handbook").join("index.html"),
            "<html><head></head></html>",
        )
        .unwrap();
        let mark = r#"<meta name="qrp-public-demo" content="1">"#;
        let get = |app: &App, path| {
            String::from_utf8(
                app.handle(&request("127.0.0.1", "GET", path, "127.0.0.1:8000", None))
                    .body,
            )
            .unwrap()
        };
        assert!(!get(&app, "/").contains("qrp-public-demo"));
        let demo = app.with_public_demo(Some(crate::public_demo::PublicDemo::parse("").unwrap()));
        assert_eq!(
            get(&demo, "/"),
            format!("<html><head>{mark}<title>s</title></head></html>")
        );
        assert_eq!(get(&demo, "/fx"), get(&demo, "/"));
        assert!(!get(&demo, "/handbook/").contains("qrp-public-demo"));
        // Marked by the build already: not twice.
        fs::write(
            web.join("index.html"),
            format!("<html><head>{mark}</head></html>"),
        )
        .unwrap();
        assert_eq!(get(&demo, "/").matches("qrp-public-demo").count(), 1);
    }

    /// A directory with a trailing slash is served as its `index.html` (the handbook under
    /// `/handbook/`); without the slash, and for a directory with no `index.html`, the path is a
    /// screen route as before; a file is the file, and a hidden or escaping path is refused.
    #[test]
    fn a_directory_with_a_slash_is_its_index() {
        let (app, dir) = app(None);
        let handbook = dir.path().join("web").join("handbook");
        fs::create_dir_all(handbook.join("empty")).unwrap();
        fs::write(dir.path().join("web").join("index.html"), "screen").unwrap();
        fs::write(handbook.join("index.html"), "handbook").unwrap();
        fs::write(handbook.join("00-intro.html"), "chapter").unwrap();
        let get = |path| {
            let response = app.handle(&request("127.0.0.1", "GET", path, "127.0.0.1:8000", None));
            (
                response.status,
                String::from_utf8(response.body).unwrap_or_default(),
            )
        };
        assert_eq!(get("/handbook/"), (200, "handbook".into()));
        assert_eq!(get("/handbook/00-intro.html"), (200, "chapter".into()));
        assert_eq!(get("/handbook"), (200, "screen".into()));
        assert_eq!(get("/handbook/empty/"), (200, "screen".into()));
        assert_eq!(get("/handbook/missing.html").0, 404);
        assert_eq!(get("/"), (200, "screen".into()));
        // A part that would leave the directory (on Windows a backslash separates, and a
        // drive or an absolute path replaces the directory it is joined to) is refused
        // before it is joined, at the screen and at the API.
        fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        for path in [
            "/handbook\\..\\..\\secret.txt",
            "/..\\secret.txt",
            "/C:\\secret.txt",
            "/handbook/../../secret.txt",
            "/api/strategies/..\\..",
            "/api/tradings/../x",
            "/api/health/.",
        ] {
            let response = app.handle(&request("127.0.0.1", "GET", path, "127.0.0.1:8000", None));
            let body: Value = serde_json::from_slice(&response.body).unwrap();
            assert_eq!(
                (response.status, body["error"]["code"].as_str()),
                (400, Some("INVALID_PATH")),
                "{path}"
            );
        }
        // A part that starts as a drive does is refused at the door, for the API too; a colon
        // further in is an id's (a chart's `equity:0`) and reaches its route.
        for path in [
            "/C:secret.txt",
            // Written with slashes only, as a browser's address bar sends it.
            "/C:/Windows/win.ini",
            "/C:",
            "/api/tradings/C:",
            "/api/qql/runs/c:x",
        ] {
            let (status, body) = get(path);
            assert!(status == 400 && body.contains("INVALID_PATH"), "{path}");
        }
        assert!(
            !get("/api/qql/results/r1/charts/equity:0")
                .1
                .contains("INVALID_PATH")
        );
        assert_eq!(get("/handbook/00-intro.html:stream").0, 404);
    }

    /// While the demo is active a trial of the currency rules runs over the demo's bars and
    /// is kept nowhere (the user's decisions, 2026-12-16 and 2026-12-19): its answer names no run and no page and says what it was
    /// run on; no history, no ledger of tries. Every other query stays refused.
    #[test]
    fn a_currency_trial_on_the_demo_is_answered_and_kept_nowhere() {
        let (app, dir) = app(None);
        let demo = dir.path().join("data/demo");
        fs::create_dir_all(&demo).unwrap();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bars: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| {
                let level = 150.0 + m as f64 * 0.001;
                qrp_data::FxBar {
                    open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                }
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&demo);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        fs::write(demo.join("ACTIVE"), "").unwrap();
        let ask = |body: Value| {
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
            };
            let response = app.handle(&asked);
            let answer: Value = serde_json::from_slice(&response.body).unwrap();
            (response.status, answer)
        };
        let trial = json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20",
            "long": {"entry": "m.close > lag(m.close, 1)", "max_bars": 2},
            "slippage_bps": 0,
        });
        let (status, answer) = ask(json!({"query": trial}));
        assert_eq!(status, 200, "{answer}");
        // The same trades as over the same bars held for real (the test above).
        assert_eq!(answer["total_rows"], 3);
        assert_eq!(answer["summary"]["long"]["reasons"]["MAX_BARS"], 3);
        assert_eq!(
            answer["demo"],
            json!({"synthetic": true, "kept": false, "note": crate::qql::UNKEPT_NOTE})
        );
        for named in ["run_id", "page", "run_page"] {
            assert_eq!(answer.get(named), None, "{named}");
        }
        assert!(answer["query_id"].is_string() && answer["result_digest"].is_string());
        // The digest of a run kept nowhere is already of what the period answered: its core.
        assert_eq!(
            answer["result_digest_core"], answer["result_digest"],
            "{answer}"
        );
        // A trial that is refused is not kept either.
        let (status, refused) = ask(json!({"query": {"kind": "fx_trial"}}));
        assert_eq!(status, 400, "{refused}");
        // A sweep of its values runs on the demo's bars and is kept nowhere too (
        // S2), with and without `stream`, counting nothing tried before.
        let vary = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
            "long": {"entry": "m.close > lag(m.close, 1)", "max_bars": "n"},
            "vary": [{"name": "n", "values": [1, 2, 3]}],
        });
        let none_before = |answer: &Value| {
            let tried = &answer["tried_before"];
            (tried["queries"].clone(), tried["runs"].clone())
        };
        let (status, swept) = ask(json!({"query": vary}));
        assert_eq!(status, 200, "{swept}");
        assert_eq!(swept["total_runs"], 3, "{swept}");
        assert_eq!(
            swept["demo"],
            json!({"synthetic": true, "kept": false, "note": crate::qql::UNKEPT_NOTE})
        );
        assert_eq!(none_before(&swept), (json!(0), json!(0)), "{swept}");
        for named in ["run_id", "page", "run_page"] {
            assert_eq!(swept.get(named), None, "{named}");
        }
        // `"explain": false` is no explain: the tool of MCP writes it beside every query it runs
        //, and the run is the same one.
        for body in [
            json!({"query": vary, "explain": false}),
            json!({"query": trial, "explain": false}),
        ] {
            let (status, same) = ask(body.clone());
            assert_eq!(status, 200, "{body}: {same}");
        }
        let (_, again) = ask(json!({"query": vary, "explain": false}));
        assert_eq!(again["result_digest"], swept["result_digest"]);
        let streamed = Request {
            body: json!({"query": vary, "stream": true})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
        };
        let response = app.handle(&streamed);
        assert_eq!(response.status, 200);
        let mut out = Vec::new();
        (response.stream.expect("a stream"))(&mut out);
        let last: Value =
            serde_json::from_str(String::from_utf8(out).unwrap().lines().last().unwrap()).unwrap();
        assert_eq!(last["type"], "done", "{last}");
        assert_eq!(last["result"]["demo"], swept["demo"]);
        assert_eq!(last["result"]["result_digest"], swept["result_digest"]);
        assert_eq!(last["result"].get("run_id"), None);
        // Nothing was written: no history, no ledger of tries, in neither place.
        for root in [dir.path().join("data"), demo.clone()] {
            assert!(!root.join("qql").exists(), "{}", root.display());
        }
        // The other queries, and a trial asked as a stream, are refused as before.
        for body in [
            json!({"query": {"kind": "fx_search"}}),
            json!({"query": {"kind": "fx_trial_pairs"}}),
            json!({"query": trial, "stream": true}),
            json!({}),
        ] {
            let (status, answer) = ask(body);
            assert_eq!(
                (status, &answer["error"]["code"]),
                (409, &json!("DEMO_ACTIVE"))
            );
        }
        // The words say where `explain` is written: above the query, not inside it (a person
        // who wrote it inside the query was refused again).
        let (_, answer) = ask(json!({"query": {"kind": "search"}}));
        let message = answer["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("query の中ではなく") && message.contains("qql_run の引数 explain"),
            "{message}"
        );
        // Switched to real data, with bars of their own (not the demo's): the sweep reads
        // them, is kept, and counts none of what was tried on the demo's.
        fs::remove_file(demo.join("ACTIVE")).unwrap();
        let held: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| {
                let level = 150.0 + m as f64 * 0.0005 - (m % 7) as f64 * 0.003;
                qrp_data::FxBar {
                    open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                }
            })
            .collect();
        let real = qrp_data::DataPlane::new(&dir.path().join("data"));
        let mut ingest = real.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &held).unwrap();
        ingest.publish().unwrap();
        let (status, kept) = ask(json!({"query": vary}));
        assert_eq!(status, 200, "{kept}");
        assert!(
            kept["run_id"].is_string() && kept.get("demo").is_none(),
            "{kept}"
        );
        assert_eq!(none_before(&kept), (json!(0), json!(0)), "{kept}");
        // Its rows are the real bars' (each the trial of its value over them), not the demo's.
        assert_ne!(kept["runs"]["rows"], swept["runs"]["rows"], "{kept}");
        assert_ne!(kept["result_digest"], swept["result_digest"]);
        // The result of a sweep says nothing of how much data was read: its core is its digest.
        assert_eq!(kept["result_digest_core"], kept["result_digest"], "{kept}");
        let columns = kept["runs"]["columns"].as_array().unwrap();
        let trades = columns.iter().position(|c| c == "trades").unwrap();
        for row in kept["runs"]["rows"].as_array().unwrap() {
            let mut one = trial.clone();
            one["long"]["max_bars"] = row[0].clone();
            let (status, alone) = ask(json!({"query": one}));
            assert_eq!(status, 200, "{alone}");
            assert_eq!(row[trades], alone["total_rows"], "{row} {alone}");
        }
        // The sweep and the trials of its values: the real runs, and no line of the demo's.
        let history = fs::read_to_string(dir.path().join("data/qql/history.jsonl")).unwrap();
        assert_eq!(history.lines().count(), 1 + 3);
    }

    /// The currency bars follow the rules of every other query (the user's decision,
    /// 2026-11-25: QRP is used by its owner only, so the bars get no door of their own): a LAN
    /// peer, the public origin and the remote entry run them as this machine's screen does.
    #[test]
    fn the_currency_bars_are_read_at_every_door_like_other_data() {
        let (app, dir) = app(Some("192.168.1.0/24\n"));
        let mut app = app.with_remote(Some(
            crate::remote::Remote::parse("8801 https://mac.example.ts.net:8443", PORT).unwrap(),
        ));
        app.public = Some("mac.example.ts.net".into());
        let run = |peer: &str, host: &str, kind: &str, caller: &str| {
            let mut request = request(peer, "POST", "/api/qql/run", host, None);
            request.body = json!({
                "caller": caller,
                "query": {
                    "kind": kind, "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
                    "from": "2024-02-01", "to": "2024-02-02",
                },
            })
            .to_string()
            .into_bytes();
            request
        };
        let local = "127.0.0.1:8000";
        let lan_host = "192.168.1.5:8000";
        for request in [
            run("127.0.0.1", local, "fx_bars", "screen"),
            run("127.0.0.1", local, "fx_search", "cli"),
            run("127.0.0.1", local, "fx_trial", "ai"),
            run("127.0.0.1", "mac.example.ts.net", "fx_bars", "screen"),
            run("192.168.1.20", lan_host, "fx_bars", "screen"),
            run("192.168.1.20", lan_host, "fx_bars", "ai"),
            run("192.168.1.20", lan_host, "fx_trial", "screen"),
        ] {
            let (status, code) = code(&app, &request);
            assert!(status != 403, "{status} {code}");
        }
        let remote = run("127.0.0.1", "mac.example.ts.net:8443", "fx_bars", "screen");
        assert_ne!(app.handle_remote(&remote).status, 403);

        // With bars to read (synthetic): the screen's run answers them, and its saved result
        // is read at every door.
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bars: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| {
                let level = 150.0 + m as f64 * 0.001;
                qrp_data::FxBar {
                    open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                }
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&dir.path().join("data"));
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let mut asked = run("127.0.0.1", local, "fx_bars", "screen");
        asked.body = json!({"query": {
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
            "from": "2024-03-18", "to": "2024-03-20",
        }})
        .to_string()
        .into_bytes();
        let response = app.handle(&asked);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{answer}");
        assert_eq!(answer["rows"].as_array().unwrap().len(), 3);
        let run_id = answer["run_id"].as_str().unwrap();
        for path in [
            format!("/api/qql/runs/{run_id}"),
            format!("/api/qql/runs/{run_id}/charts"),
            format!("/api/qql/results/{}", answer["query_id"].as_str().unwrap()),
        ] {
            let response = app.handle(&request("127.0.0.1", "GET", &path, local, None));
            assert_eq!(response.status, 200, "{path}");
            let owner = request("127.0.0.1", "GET", &path, "mac.example.ts.net", None);
            assert_eq!(app.handle(&owner).status, 200, "{path} (public-origin)");
            let lan = request("192.168.1.20", "GET", &path, lan_host, None);
            assert_eq!(app.handle(&lan).status, 200, "{path} (LAN)");
            let remote = request("127.0.0.1", "GET", &path, "mac.example.ts.net:8443", None);
            assert_eq!(
                app.handle_remote(&remote).status,
                200,
                "{path} (remote entry)"
            );
        }
        let saved = app.handle(&request(
            "127.0.0.1",
            "GET",
            &format!("/api/qql/runs/{run_id}"),
            local,
            None,
        ));
        let saved: Value = serde_json::from_slice(&saved.body).unwrap();
        assert_eq!(saved["result"]["kind"], "fx_bars");
        // The declared relations are listed through the same entrance (none here).
        let mut asked = run("127.0.0.1", local, "series_catalog", "screen");
        asked.body = json!({"query": {"kind": "series_catalog"}})
            .to_string()
            .into_bytes();
        let response = app.handle(&asked);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{answer}");
        assert_eq!(answer["relations"], json!([]));
        let mut asked = run("127.0.0.1", local, "series_rows", "screen");
        asked.body =
            json!({"query": {"kind": "series_rows", "relation": "mock.x.v1", "entity": "a"}})
                .to_string()
                .into_bytes();
        let response = app.handle(&asked);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(answer["error"]["code"], "QQL_SERIES_NOT_FOUND", "{answer}");
        // A search over the same bars runs and is read back the same way.
        let mut asked = run("127.0.0.1", local, "fx_search", "screen");
        asked.body = json!({"query": {
            "kind": "fx_search", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20",
            "let": {"up": "m.close > lag(m.close, 1)"}, "where": "up",
            "measure": {"r": "fwd_return(2, long)"},
            "agg": {"n": "count()", "known": "known(r)"},
        }})
        .to_string()
        .into_bytes();
        let response = app.handle(&asked);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{answer}");
        // Twelve bars, each above the one before it; the first has none before it (11 rows),
        // and the last two have no close two bars later (the columns are `known`, then `n`).
        assert_eq!(answer["columns"], json!(["known", "n"]));
        assert_eq!(answer["rows"], json!([[9, 11]]));
        let path = format!("/api/qql/runs/{}", answer["run_id"].as_str().unwrap());
        let saved = app.handle(&request("127.0.0.1", "GET", &path, local, None));
        let saved: Value = serde_json::from_slice(&saved.body).unwrap();
        assert_eq!(saved["result"]["kind"], "fx_search");
        assert_eq!(saved["result"]["unknown_rows"], 1);
        // And a trial on them.
        let mut asked = run("127.0.0.1", local, "fx_trial", "screen");
        asked.body = json!({"query": {
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20",
            "long": {"entry": "m.close > lag(m.close, 1)", "max_bars": 2},
            "slippage_bps": 0,
        }})
        .to_string()
        .into_bytes();
        let response = app.handle(&asked);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{answer}");
        // Twelve rising bars: decided on bars 1, 4 and 7 (held over two bars each, sold at
        // the open after them); the entry of bar 10 is still held on the last bar.
        assert_eq!(answer["total_rows"], 3);
        assert_eq!(answer["open_position"]["side"], "long");
        assert_eq!(answer["summary"]["long"]["reasons"]["MAX_BARS"], 3);
        // The demo's currency example, placed on the days the pair holds, finds the
        // bars: its period ends at the end of the last day. A period before the bars says in
        // English too that it is the bars that are missing.
        let response = app.handle(&request("127.0.0.1", "GET", "/api/fx/pairs", local, None));
        let pairs: Value = serde_json::from_slice(&response.body).unwrap();
        let mut examples = crate::explore::qql_examples(Some("fx_trial"));
        crate::explore::place_fx_examples(
            &mut examples,
            &pairs,
            qrp_data::Date::parse("2024-03-20").unwrap(),
        );
        let mut query = examples["examples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "fx_trial_rsi_pullback")
            .unwrap()["query"]
            .clone();
        assert_eq!(
            (&query["from"], &query["to"]),
            (&json!("2024-03-18"), &json!("2024-03-19"))
        );
        let mut ran = Vec::new();
        for (from, to) in [("2024-03-18", "2024-03-19"), ("2020-01-06", "2020-02-03")] {
            query["from"] = json!(from);
            query["to"] = json!(to);
            let mut asked = run("127.0.0.1", local, "fx_trial", "screen");
            asked.body = json!({"query": query}).to_string().into_bytes();
            let response = app.handle(&asked);
            let answer: Value = serde_json::from_slice(&response.body).unwrap();
            assert_eq!(response.status, 200, "{answer}");
            ran.push(answer["fx_data"].clone());
        }
        assert_eq!(ran[0]["last_stored_bar"], "2024-03-18T02:59:00Z", "{ran:?}");
        assert_eq!(ran[0]["period_end"], "2024-03-18T15:00:00Z", "{ran:?}");
        assert!(ran[0].get("note").is_none(), "{ran:?}");
        assert_eq!(ran[1]["last_stored_bar"], Value::Null, "{ran:?}");
        assert!(
            ran[1]["note"]
                .as_str()
                .is_some_and(|note| note.contains("USD_JPY の足が")
                    && note.contains("No 1-minute bar of USD_JPY lies in this period")),
            "the reason is told in English too: {ran:?}"
        );
        let lan = request("192.168.1.20", "GET", &path, lan_host, None);
        assert_eq!(app.handle(&lan).status, 200);
        // The trial's days: every trade closed on the one day there is (the columns are the
        // day, the trades, the sums, then the reasons).
        let days = answer["trade_days"]["rows"].as_array().unwrap();
        assert_eq!(days.len(), 1, "{answer}");
        assert_eq!(
            (&days[0][0], &days[0][1]),
            (&json!("2024-03-18"), &json!(3))
        );
        assert_eq!(days[0][7], 3);
        // One day of it: the one-minute bars and the trades held in it, the open one beside
        // them; in another frame when one is named. Read at the screen of this machine only.
        let trial_run = answer["run_id"].as_str().unwrap();
        let day_path = format!("/api/qql/runs/{trial_run}/fx_day/2024-03-18");
        let response = app.handle(&request("127.0.0.1", "GET", &day_path, local, None));
        let day: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{day}");
        assert_eq!(day["frame"], "m1");
        assert_eq!(day["bars"]["rows"].as_array().unwrap().len(), 180);
        assert_eq!(day["bars"]["rows"][0][0], "2024-03-18T09:00+09:00");
        assert_eq!(day["trades"].as_array().unwrap().len(), 3);
        assert_eq!(day["trades"][0]["reason"], "MAX_BARS");
        assert_eq!(day["trades"][0]["stop_price"], Value::Null);
        assert_eq!(day["open_position"]["side"], "long");
        let response = app.handle(&request(
            "127.0.0.1",
            "GET",
            &format!("{day_path}/m15"),
            local,
            None,
        ));
        let coarse: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(coarse["bars"]["rows"].as_array().unwrap().len(), 12);
        assert_eq!(coarse["trades"], day["trades"]);
        // A day without bars is an empty day, not an error; a bad day or frame is refused.
        let empty = app.handle(&request(
            "127.0.0.1",
            "GET",
            &format!("/api/qql/runs/{trial_run}/fx_day/2024-03-19"),
            local,
            None,
        ));
        let empty: Value = serde_json::from_slice(&empty.body).unwrap();
        assert_eq!(empty["bars"]["rows"], json!([]));
        for bad in ["20240318", "2024-03-18/m7"] {
            let path = format!("/api/qql/runs/{trial_run}/fx_day/{bad}");
            let request = request("127.0.0.1", "GET", &path, local, None);
            assert_eq!(code(&app, &request), (400, "QQL_INVALID_QUERY".into()));
        }
        // A LAN peer reads the days as the other screens' results (the remote entry serves
        // QQL runs and results only, so not this path).
        let lan = request("192.168.1.20", "GET", &day_path, lan_host, None);
        assert_eq!(app.handle(&lan).status, 200);
        let remote = request(
            "127.0.0.1",
            "GET",
            &day_path,
            "mac.example.ts.net:8443",
            None,
        );
        assert_eq!(app.handle_remote(&remote).status, 403);
        // Only a trial has days to read.
        let other = format!("/api/qql/runs/{run_id}/fx_day/2024-03-18");
        let asked = request("127.0.0.1", "GET", &other, local, None);
        assert_eq!(code(&app, &asked), (400, "QQL_INVALID_QUERY".into()));

        // The screen's view of the pairs (design 2026-11-25-minute-view): every pair of the
        // table in its order, what is held of each, and the bars of one over a span as columns.
        let response = app.handle(&request("127.0.0.1", "GET", "/api/fx/pairs", local, None));
        let pairs: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{pairs}");
        let rows = pairs["pairs"].as_array().unwrap();
        assert_eq!(rows.len(), qrp_data::FX_REAL_PAIRS.len());
        assert_eq!(rows[0]["pair"], "USD_JPY");
        assert_eq!(rows[0]["held"]["days"], 1);
        assert_eq!(
            rows[0]["last"]["t"],
            (first + 179 * qrp_data::FX_MINUTE_MICROS) / 1000
        );
        assert_eq!(rows[0]["last"]["bid"], 150.179);
        assert_eq!(rows[0]["previous_close"], Value::Null);
        assert_eq!(rows[1]["held"], Value::Null, "no bar of EUR/JPY");
        let ms = |micros: i64| micros / 1000;
        let span = format!(
            "/api/fx/bars/USD_JPY/m15/{}/{}",
            ms(first),
            ms(first + 180 * qrp_data::FX_MINUTE_MICROS)
        );
        let response = app.handle(&request("127.0.0.1", "GET", &span, local, None));
        let bars: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{bars}");
        assert_eq!(bars["t"].as_array().unwrap().len(), 12);
        assert_eq!(bars["t"][0], ms(first));
        assert_eq!(bars["bid"][0][0], 150.0, "the open of the first minute");
        assert_eq!(bars["bid"][3][0], 150.014, "the close of the 15th minute");
        assert_eq!(bars["minutes"][0], 15);
        assert_eq!(bars["truncated"], false);
        for (path, refusal) in [
            ("/api/fx/bars/XXX_JPY/m15/0/1", (404, "FX_PAIR_NOT_FOUND")),
            ("/api/fx/bars/USD_JPY/m7/0/1", (400, "INVALID_FRAME")),
            ("/api/fx/bars/USD_JPY/m15/5/5", (400, "INVALID_RANGE")),
            ("/api/fx/bars/USD_JPY/m15/a/5", (400, "INVALID_RANGE")),
        ] {
            let asked = request("127.0.0.1", "GET", path, local, None);
            assert_eq!(code(&app, &asked), (refusal.0, refusal.1.into()));
        }
        // The shapes for the chart's reading again: the result of `fx_shapes`, kept nowhere
        // (no line of the QQL history, no ids). 2024-03-18 09:00 to 12:00 in Japan.
        let history = || {
            qrp_qql::History::new(dir.path())
                .read_counting()
                .unwrap()
                .0
                .len()
        };
        let before = history();
        let shapes_path =
            "/api/fx/shapes/USD_JPY/m15?from=2024-03-18T09%3A00&to=2024-03-18T12:00&k=2";
        let response = app.handle(&request("127.0.0.1", "GET", shapes_path, local, None));
        let shapes: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{shapes}");
        assert_eq!(shapes["kind"], "fx_shapes");
        assert_eq!(
            (&shapes["bars_evaluated"], &shapes["k"]),
            (&json!(12), &json!(2))
        );
        assert_eq!(shapes["live"]["minutes"], 0);
        assert!(shapes["query_id"].is_null() && shapes["run_id"].is_null());
        // The stretches of wider points come when asked for.
        assert!(shapes.get("wide").is_none());
        let wider = format!("{shapes_path}&k_wide=3&same_within=0.2");
        let response = app.handle(&request("127.0.0.1", "GET", &wider, local, None));
        let wide: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{wide}");
        assert_eq!(
            (&wide["wide"]["k"], &wide["wide"]["same_within"]),
            (&json!(3), &json!(0.2))
        );
        assert!(wide["wide"]["segments"].is_array());
        assert_eq!(history(), before);
        for (path, refusal) in [
            ("/api/fx/shapes/XXX_JPY/m15?k=2", (404, "FX_PAIR_NOT_FOUND")),
            (
                "/api/fx/shapes/USD_JPY/m15?from=2024-03-18&to=2024-03-19",
                (400, "QQL_INVALID_QUERY"),
            ),
            (
                "/api/fx/shapes/USD_JPY/m15?from=2024-03-18&to=2024-03-19&k=2&asset=x",
                (400, "QQL_INVALID_QUERY"),
            ),
        ] {
            let asked = request("127.0.0.1", "GET", path, local, None);
            assert_eq!(code(&app, &asked), (refusal.0, refusal.1.into()));
        }
        let lan = request("192.168.1.20", "GET", shapes_path, lan_host, None);
        assert_eq!(app.handle(&lan).status, 200);
        let remote = request(
            "127.0.0.1",
            "GET",
            shapes_path,
            "mac.example.ts.net:8443",
            None,
        );
        assert_eq!(app.handle_remote(&remote).status, 403);
        // What is followed is a setting of this machine: read and changed at its own screen,
        // not from the home LAN and not at the remote entry. This app runs no rounds.
        let follow = request("127.0.0.1", "GET", "/api/fx/follow", local, None);
        assert_eq!(code(&app, &follow), (404, "FX_FOLLOW_UNAVAILABLE".into()));
        let app = app.with_follow(crate::fx_follow::Settings::new(
            dir.path().join("fx-follow"),
            None,
        ));
        assert_eq!(app.handle(&follow).status, 200);
        let mut set = request("127.0.0.1", "PUT", "/api/fx/follow", local, None);
        set.body = json!({"human_confirmed": true, "every": 15,
            "pairs": [{"provider": "gmo-fx", "pair": "USD_JPY"}]})
        .to_string()
        .into_bytes();
        let response = app.handle(&set);
        let followed: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{followed}");
        assert_eq!(
            (&followed["on"], &followed["every"]),
            (&json!(true), &json!(15))
        );
        assert!(dir.path().join("fx-follow").exists());
        for method in ["GET", "PUT"] {
            let mut lan = request("192.168.1.20", method, "/api/fx/follow", lan_host, None);
            lan.body = set.body.clone();
            assert_eq!(app.handle(&lan).status, 403, "{method}");
            let mut remote = request(
                "127.0.0.1",
                method,
                "/api/fx/follow",
                "mac.example.ts.net:8443",
                None,
            );
            remote.body = set.body.clone();
            assert_eq!(app.handle_remote(&remote).status, 403, "{method}");
        }
        // Read at every screen, a LAN peer's included; the remote entry serves QQL only.
        // The screen's own timings go to the Service log: numbers and names only.
        let mut logged = request("127.0.0.1", "POST", "/api/fx/log", local, None);
        logged.body = json!({"pair": "USD_JPY", "frame": "m5", "mode": "auto", "bars": 600,
            "server_ms": 4, "total_ms": 9.5, "draw_ms": 2.1})
        .to_string()
        .into_bytes();
        assert_eq!(app.handle(&logged).status, 200);
        // The bars of seconds are logged too, a width not drawn is not.
        let mut seconds = request("127.0.0.1", "POST", "/api/fx/log", local, None);
        for (frame, status) in [("s5", 200), ("s30", 200), ("s7", 400)] {
            seconds.body = json!({"pair": "USD_JPY", "frame": frame, "mode": "manual", "bars": 120,
                "server_ms": 4, "total_ms": 9.5, "draw_ms": 2.1})
            .to_string()
            .into_bytes();
            assert_eq!(app.handle(&seconds).status, status, "{frame}");
        }
        // 並べる: the count of charts laid out comes with each line.
        let mut grid = request("127.0.0.1", "POST", "/api/fx/log", local, None);
        grid.body =
            json!({"pair": "EUR_JPY", "frame": "m5", "mode": "grid", "charts": 14, "bars": 600,
            "server_ms": 4, "total_ms": 9.5, "draw_ms": 2.1, "calc_ms": 0.8, "lines": 3})
            .to_string()
            .into_bytes();
        assert_eq!(app.handle(&grid).status, 200);
        grid.body =
            json!({"pair": "EUR_JPY", "frame": "m5", "mode": "grid", "charts": 0, "bars": 600,
            "server_ms": 4, "total_ms": 9.5, "draw_ms": 2.1})
            .to_string()
            .into_bytes();
        assert_eq!(code(&app, &grid), (400, "INVALID_LOG".into()));
        let mut odd = request("127.0.0.1", "POST", "/api/fx/log", local, None);
        odd.body = json!({"pair": "USD_JPY", "frame": "m5", "mode": "auto", "bars": "x"})
            .to_string()
            .into_bytes();
        assert_eq!(code(&app, &odd), (400, "INVALID_LOG".into()));
        let mut lan_log = request(
            "192.168.1.20",
            "POST",
            "/api/fx/log",
            "192.168.1.5:8000",
            None,
        );
        lan_log.body = logged.body.clone();
        assert_eq!(app.handle(&lan_log).status, 200);
        // The signals bound to the pairs (none yet), read and changed at every screen.
        let response = app.handle(&request("127.0.0.1", "GET", "/api/fx/watch", local, None));
        assert_eq!(response.status, 200);
        let mut put = request(
            "192.168.1.20",
            "PUT",
            "/api/fx/watch/USD_JPY/s1",
            "192.168.1.5:8000",
            None,
        );
        put.body = json!({"human_confirmed": true, "version": null})
            .to_string()
            .into_bytes();
        assert_ne!(code(&app, &put).0, 403);
        // The latest rates come from a provider that grants them; there is none here.
        // (Run on a weekend, the answer is that the market is closed, and no provider is asked.)
        let closed = crate::fx_live::closed_for_the_weekend(crate::clock::now_millis() as i64);
        let none = if closed {
            (200, String::new())
        } else {
            (404, "FX_QUOTES_UNAVAILABLE".into())
        };
        let ticker = request("127.0.0.1", "GET", "/api/fx/ticker", local, None);
        assert_eq!(code(&app, &ticker), none);
        let ticker = request(
            "192.168.1.20",
            "GET",
            "/api/fx/ticker",
            "192.168.1.5:8000",
            None,
        );
        assert_eq!(code(&app, &ticker), none);
        // The push of the live rates opens at every screen's door (an event stream).
        for (peer, host) in [("127.0.0.1", local), ("192.168.1.20", "192.168.1.5:8000")] {
            let stream = request(peer, "GET", "/api/fx/stream?pairs=USD_JPY", host, None);
            let response = app.handle(&stream);
            assert_eq!(response.status, 200, "{peer}");
            assert_eq!(response.content_type, "text/event-stream");
        }
        let unknown = request("127.0.0.1", "GET", "/api/fx/stream?pairs=XXX", local, None);
        assert_eq!(code(&app, &unknown), (404, "FX_PAIR_NOT_FOUND".into()));
        for path in ["/api/fx/pairs", "/api/fx/watch", span.as_str()] {
            let lan = request("192.168.1.20", "GET", path, "192.168.1.5:8000", None);
            assert_eq!(app.handle(&lan).status, 200, "{path}");
            let remote = request("127.0.0.1", "GET", path, "mac.example.ts.net:8443", None);
            assert_eq!(app.handle_remote(&remote).status, 403);
        }
    }

    /// The screen's view of the crypto assets: what is held of each symbol and the bars of one
    /// over a span, in the currency view's shape with the volume (synthetic values). This
    /// machine's own screen reads them; a LAN peer and the remote door do not.
    #[test]
    fn the_crypto_view_answers_what_came_through_this_machine() {
        let (app, dir) = app(Some("192.168.1.0/24\n"));
        let local = "127.0.0.1:8000";
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bars: Vec<qrp_data::CryptoBar> = (0..180)
            .map(|k| qrp_data::CryptoBar {
                open_time: first + k * qrp_data::FX_MINUTE_MICROS,
                prices: [100_000.0 + k as f64; 4],
                // Nothing traded in the second quarter of an hour.
                volume: if (15..30).contains(&k) { 0.0 } else { 0.5 },
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&dir.path().join("data"));
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let ms = |micros: i64| micros / 1000;

        let response = app.handle(&request(
            "127.0.0.1",
            "GET",
            "/api/crypto/symbols",
            local,
            None,
        ));
        let symbols: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{symbols}");
        let rows = symbols["pairs"].as_array().unwrap();
        assert_eq!(rows.len(), qrp_data::CRYPTO_SYMBOLS.len());
        assert_eq!(rows[0]["pair"], "BTC_JPY");
        assert_eq!(rows[0]["held"]["first"], ms(first));
        assert_eq!(
            rows[0]["held"]["last"],
            ms(first + 179 * qrp_data::FX_MINUTE_MICROS)
        );
        assert_eq!(rows[0]["held"]["minutes"], 180);
        assert_eq!(rows[0]["last"]["bid"], 100_179.0);
        assert_eq!(rows[0]["last"]["ask"], 100_179.0);
        assert_eq!(rows[1]["held"], Value::Null, "no bar of the second symbol");
        assert_eq!(symbols["max_bars"], crate::fx_view::MAX_BARS);
        // The weekly maintenance expected: two hours and ten minutes from Saturday 09:00 in
        // Japan (00:00 UTC).
        let closed = &symbols["closed_windows"][0];
        assert_eq!(closed["length_ms"], 130 * 60_000);
        assert_eq!(closed["every_ms"], 7 * 24 * 3_600_000_i64);
        let start = closed["first"].as_i64().unwrap();
        assert_eq!(start.rem_euclid(24 * 3_600_000), 0);
        assert!(qrp_data::Market::Crypto.closed(start));

        let span = format!(
            "/api/crypto/bars/BTC_JPY/m15/{}/{}",
            ms(first),
            ms(first + 180 * qrp_data::FX_MINUTE_MICROS)
        );
        let response = app.handle(&request("127.0.0.1", "GET", &span, local, None));
        let read: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{read}");
        assert_eq!(read["t"].as_array().unwrap().len(), 12);
        assert_eq!(read["t"][0], ms(first));
        assert_eq!(read["bid"][0][0], 100_000.0, "the open of the first minute");
        assert_eq!(read["bid"][3][0], 100_014.0, "the close of the 15th minute");
        assert_eq!(read["ask"], read["bid"], "the trades' prices on both sides");
        assert_eq!(read["minutes"][0], 15);
        assert_eq!(read["volume"][0], 7.5);
        assert_eq!(read["volume"][1], 0.0);
        assert_eq!(read["untraded"][0], false);
        assert_eq!(read["untraded"][1], true);
        assert_eq!(read["pip_size"], 1.0);
        assert_eq!(read["truncated"], false);
        for (path, refusal) in [
            (
                "/api/crypto/bars/DOGE_JPY/m15/0/1",
                (404, "CRYPTO_SYMBOL_NOT_FOUND"),
            ),
            ("/api/crypto/bars/BTC_JPY/m7/0/1", (400, "INVALID_FRAME")),
            ("/api/crypto/bars/BTC_JPY/m15/5/5", (400, "INVALID_RANGE")),
            ("/api/crypto/orders", (404, "NOT_FOUND")),
        ] {
            let asked = request("127.0.0.1", "GET", path, local, None);
            assert_eq!(code(&app, &asked), (refusal.0, refusal.1.into()));
        }
        // No other door reads them.
        for path in ["/api/crypto/symbols", span.as_str(), "/api/crypto/watch"] {
            let lan = request("192.168.1.20", "GET", path, "192.168.1.5:8000", None);
            assert_eq!(app.handle(&lan).status, 403, "{path}");
            let remote = request("127.0.0.1", "GET", path, "mac.example.ts.net:8443", None);
            assert_eq!(app.handle_remote(&remote).status, 404, "{path}");
        }
        // The Strategies bound to the symbols: read and bound by what came through this machine
        // (its own screen, the proxy of `public-origin`), not by a LAN peer.
        let watch = request("127.0.0.1", "GET", "/api/crypto/watch", local, None);
        assert_eq!(app.handle(&watch).status, 200);
        let bind = |peer: &str, host: &str| Request {
            body: json!({"human_confirmed": true, "version": 1, "signal": true,
                "spread_bps": 2, "carry_bps_per_day": 4})
            .to_string()
            .into_bytes(),
            ..request(peer, "PUT", "/api/crypto/watch/BTC_JPY/s1", host, None)
        };
        let lan = bind("192.168.1.20", "192.168.1.5:8000");
        assert_eq!(app.handle(&lan).status, 403);
        let remote = bind("127.0.0.1", "mac.example.ts.net:8443");
        assert_eq!(app.handle_remote(&remote).status, 404);
        let own = bind("127.0.0.1", local);
        assert_eq!(code(&app, &own), (404, "STRATEGY_NOT_FOUND".to_owned()));
        // What the proxy of this machine handed on is served as the screen's own is.
        let mut handed = bind("127.0.0.1", local);
        handed.forwarded = true;
        assert_eq!(code(&app, &handed), (404, "STRATEGY_NOT_FOUND".to_owned()));
        // What is followed minute by minute is this machine's setting, as the currency
        // pairs' is: its own file, its own symbols, and no other door.
        let follow = request("127.0.0.1", "GET", "/api/crypto/follow", local, None);
        assert_eq!(
            code(&app, &follow),
            (404, "CRYPTO_FOLLOW_UNAVAILABLE".to_owned())
        );
        let app = app.with_crypto_follow(crate::fx_follow::Settings::of(
            &crate::fx_follow::CRYPTO,
            dir.path().join("crypto-follow"),
            None,
        ));
        let set = |peer: &str, host: &str, provider: &str, pair: &str| Request {
            body: json!({"human_confirmed": true, "every": 5,
                "pairs": [{"provider": provider, "pair": pair}]})
            .to_string()
            .into_bytes(),
            ..request(peer, "PUT", "/api/crypto/follow", host, None)
        };
        let lan = set("192.168.1.20", "192.168.1.5:8000", "gmo-coin", "BTC_JPY");
        assert_eq!(app.handle(&lan).status, 403);
        let remote = set(
            "127.0.0.1",
            "mac.example.ts.net:8443",
            "gmo-coin",
            "BTC_JPY",
        );
        assert_eq!(app.handle_remote(&remote).status, 404);
        let other = set("127.0.0.1", local, "gmo-fx", "USD_JPY");
        assert_eq!(
            code(&app, &other),
            (400, "INVALID_CRYPTO_FOLLOW".to_owned())
        );
        assert!(!dir.path().join("crypto-follow").exists());
        let response = app.handle(&set("127.0.0.1", local, "gmo-coin", "BTC_JPY"));
        let followed: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{followed}");
        assert_eq!(
            (&followed["on"], &followed["every"], &followed["pairs"]),
            (
                &json!(true),
                &json!(5),
                &json!([{"provider": "gmo-coin", "pair": "BTC_JPY", "last": null}])
            )
        );
        assert_eq!(followed["pair_choices"], json!(qrp_data::CRYPTO_SYMBOLS));
        let written = std::fs::read_to_string(dir.path().join("crypto-follow")).unwrap();
        assert!(
            written.ends_with("every 5\ngmo-coin BTC_JPY\n"),
            "{written}"
        );
        assert!(!dir.path().join("fx-follow").exists());
    }

    /// The shapes of a crypto symbol: `fx_shapes` read on the trade prices (synthetic values),
    /// the same whatever spread is assumed, and no other door than the crypto view's.
    #[test]
    fn the_crypto_shapes_are_the_trade_prices_whatever_the_spread() {
        let (app, dir) = app(Some("192.168.1.0/24\n"));
        let local = "127.0.0.1:8000";
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        // Up and down by 100 every 20 minutes: points to find.
        let bars: Vec<qrp_data::CryptoBar> = (0..180)
            .map(|k| {
                let price = 100_000.0 + 10.0 * ((k % 20) as f64 - 10.0).abs();
                qrp_data::CryptoBar {
                    open_time: first + k * qrp_data::FX_MINUTE_MICROS,
                    prices: [price, price + 5.0, price - 5.0, price],
                    volume: 0.5,
                }
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&dir.path().join("data"));
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
        ingest.publish().unwrap();

        let path = "/api/crypto/shapes/BTC_JPY/m5?from=2024-03-18T09%3A00&to=2024-03-18T12:00&k=1";
        let response = app.handle(&request("127.0.0.1", "GET", path, local, None));
        let shapes: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{shapes}");
        assert_eq!(shapes["kind"], "fx_shapes");
        assert_eq!(shapes["bars_evaluated"], 36);
        assert!(!shapes["points"].as_array().unwrap().is_empty(), "{shapes}");
        assert_eq!(shapes["prices"], crate::crypto_view::SHAPES_PRICES);
        assert!(shapes["query_id"].is_null() && shapes["run_id"].is_null());
        // The trade prices themselves: the highest of a peak's bar, the lowest of a valley's.
        let points = shapes["points"].as_array().unwrap();
        assert_eq!(points[0]["side"], "valley");
        assert_eq!(points[0]["price"], 99_995.0);
        assert_eq!(points[1]["price"], 100_105.0);
        // The same query with a spread assumed: the points at the same times and sides (a
        // high is lowered a little, as the middle's high is kept within half the spread).
        let view = plane.open_view().unwrap();
        let wide = qrp_qql::fx_shapes::compile(&json!({
            "kind": "fx_shapes", "asset": "gmo.crypto.btcjpy.m1", "frame": "m5",
            "from": "2024-03-18T09:00", "to": "2024-03-18T12:00", "k": 1, "spread_bps": 25,
        }))
        .unwrap();
        let wide = qrp_qql::fx_shapes::run(&view, &wide).unwrap();
        let at = |points: &Value| -> Vec<(Value, Value)> {
            points
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p["time"].clone(), p["side"].clone()))
                .collect()
        };
        assert_eq!(at(&wide["points"]), at(&shapes["points"]));
        assert_ne!(wide["points"][1]["price"], 100_105.0);
        for (path, refusal) in [
            (
                "/api/crypto/shapes/DOGE_JPY/m5?k=1",
                (404, "CRYPTO_SYMBOL_NOT_FOUND"),
            ),
            (
                "/api/crypto/shapes/BTC_JPY/m5?from=2024-03-18&to=2024-03-19&k=1&spread_bps=25",
                (400, "QQL_INVALID_QUERY"),
            ),
        ] {
            let asked = request("127.0.0.1", "GET", path, local, None);
            assert_eq!(code(&app, &asked), (refusal.0, refusal.1.into()));
        }
        let lan = request("192.168.1.20", "GET", path, "192.168.1.5:8000", None);
        assert_eq!(app.handle(&lan).status, 403);
        let remote = request("127.0.0.1", "GET", path, "mac.example.ts.net:8443", None);
        assert_eq!(app.handle_remote(&remote).status, 404);
    }

    /// A handed-out build keeps the crypto feature shut (docs/release/shut.json): its API
    /// answers 404 `FEATURE_SHUT` (the signals and the follow settings too), `GET /api/health`
    /// names it, and the currency API and the rest are served as before; the home opens it
    /// again by name.
    #[test]
    fn a_shut_feature_has_no_api_and_the_home_opens_it_again() {
        let list = r#"{"shut": [{"feature": "crypto", "since": "2026-12-16", "why": "x",
            "words": ["w"], "api": ["crypto"], "assets": ["gmo.crypto."], "markets": ["CRYPTO"],
            "providers": ["gmo-coin"]}]}"#;
        let local = "127.0.0.1:8000";
        let get =
            |app: &App, path: &str| code(app, &request("127.0.0.1", "GET", path, local, None));
        let (open, _dir) = app(None);
        assert_ne!(get(&open, "/api/crypto/symbols").1, "FEATURE_SHUT");
        let (shut, _dir) = app(None);
        let shut = shut.with_shut(crate::shut::Shut::handed_out(list, None));
        for path in [
            "/api/crypto/symbols",
            "/api/crypto/bars/BTC_JPY/m15/0/1",
            "/api/crypto/shapes/BTC_JPY/m15?k=2",
            "/api/crypto/watch",
            "/api/crypto/follow",
            "/api/crypto/ticks/capture",
        ] {
            assert_eq!(get(&shut, path), (404, "FEATURE_SHUT".into()), "{path}");
        }
        let put = Request {
            body: b"{}".to_vec(),
            ..request(
                "127.0.0.1",
                "PUT",
                "/api/crypto/watch/BTC_JPY/s1",
                local,
                None,
            )
        };
        assert_eq!(code(&shut, &put), (404, "FEATURE_SHUT".into()));
        assert_ne!(get(&shut, "/api/fx/pairs").1, "FEATURE_SHUT");
        // A QQL query that names a crypto asset (its `asset`, its `assets`, the `asset =` of
        // a script) is refused the same way, though its path is not the feature's; one of a
        // currency pair is not; the home that opens the feature, and a build that is not
        // handed out, serve it.
        let run = |app: &App, query: Value| {
            let asked = Request {
                body: json!({ "query": query }).to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", local, None)
            };
            code(app, &asked)
        };
        let trial = |asset: &str| {
            json!({"kind": "fx_trial", "asset": asset, "frame": "m1", "spread_bps": 20,
                "from": "2026-11-23", "to": "2026-11-24", "slippage_bps": 0,
                "carry_bps_per_day": 4, "long": {"entry": "m.close > 1", "max_bars": 2}})
        };
        let queries = [
            trial("gmo.crypto.btcjpy.m1"),
            json!({"kind": "fx_trial_vary", "assets": ["gmo.crypto.btcjpy.m1", "gmo.crypto.ethjpy.m1"]}),
            json!({"kind": "fx_trial", "from": "2026-11-23", "to": "2026-11-24", "strategy":
                {"definition": {"script":
                    "market(fx, asset = gmo.crypto.btcjpy.m1, frame = m5)\nentry(m.close > 1)"}}}),
        ];
        for query in &queries {
            assert_eq!(
                run(&shut, query.clone()),
                (404, "FEATURE_SHUT".into()),
                "{query}"
            );
            let (plain, _dir) = app(None);
            assert_ne!(run(&plain, query.clone()).1, "FEATURE_SHUT", "{query}");
        }
        assert_ne!(
            run(&shut, trial("gmo.fx.usdjpy.m1")).1,
            "FEATURE_SHUT",
            "a currency pair is served"
        );
        let (opened, _dir) = app(None);
        let opened = opened.with_shut(crate::shut::Shut::handed_out(list, Some("crypto\n")));
        assert_ne!(
            run(&opened, trial("gmo.crypto.btcjpy.m1")).1,
            "FEATURE_SHUT"
        );
        let health = shut.handle(&request("127.0.0.1", "GET", "/api/health", local, None));
        let health: Value = serde_json::from_slice(&health.body).unwrap();
        assert_eq!(health["shut"], json!(["crypto"]));
        let (opened, _dir) = app(None);
        let opened = opened.with_shut(crate::shut::Shut::handed_out(list, Some("crypto\n")));
        assert_ne!(get(&opened, "/api/crypto/symbols").1, "FEATURE_SHUT");
        let health = opened.handle(&request("127.0.0.1", "GET", "/api/health", local, None));
        let health: Value = serde_json::from_slice(&health.body).unwrap();
        assert_eq!(health["shut"], json!([]));
    }

    /// A handed-out build keeps `import alt` shut (docs/release/shut.json G5): a query
    /// or a Strategy to save that writes the line is refused as a shut feature's is, and a
    /// build that is not handed out, or a home that opens the feature, serves it.
    #[test]
    fn a_strategy_that_reads_a_declared_series_is_refused_by_a_handed_out_build() {
        let list = r#"{"shut": [{"feature": "alt-series", "since": "2026-12-26", "why": "x",
            "words": [], "imports": ["alt"]}]}"#;
        let local = "127.0.0.1:8000";
        let script = "import primary jquants.equity.daily as c\nimport alt mock.d.v1 key X max_age none as f\nentry(f.x > 0 & c.close > 0)";
        let post = |app: &App, path: &str, body: Value| {
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", path, local, None)
            };
            code(app, &asked)
        };
        let query = json!({"query": {"kind": "instruments", "strategy": {"definition": {"script": script}}}});
        let saved = json!({"name": "s", "definition": {"script": script}});
        let (shut, _dir) = app(None);
        let shut = shut.with_shut(crate::shut::Shut::handed_out(list, None));
        for (path, body) in [("/api/qql/run", &query), ("/api/strategies", &saved)] {
            assert_eq!(
                post(&shut, path, body.clone()),
                (404, "FEATURE_SHUT".into()),
                "{path}"
            );
            let (plain, _dir) = app(None);
            assert_ne!(post(&plain, path, body.clone()).1, "FEATURE_SHUT", "{path}");
            let (opened, _dir) = app(None);
            let opened =
                opened.with_shut(crate::shut::Shut::handed_out(list, Some("alt-series\n")));
            assert_ne!(
                post(&opened, path, body.clone()).1,
                "FEATURE_SHUT",
                "{path}"
            );
        }
        // The line is read as the parser reads it: more blanks, a tab, a full-width space and
        // a Windows line end do not hide it, in the script or in the declarations of a
        // definition; a word of it in a comment, in a name or in the middle of a line is not
        // an import.
        for written in [
            "import  alt mock.d.v1 key X as f",
            "import\talt\tmock.d.v1 key X as f",
            "  import\u{3000}alt mock.d.v1 as f",
        ] {
            let script =
                format!("import primary jquants.equity.daily as c\r\n{written}\r\nentry(f.x > 0)");
            let by_script = json!({"query": {"kind": "instruments",
                "strategy": {"definition": {"script": script}}}});
            let by_declarations = json!({"name": "s", "definition":
                {"declarations": format!("{written}\n"), "entry": "f.x > 0"}});
            assert_eq!(
                post(&shut, "/api/qql/run", by_script),
                (404, "FEATURE_SHUT".into()),
                "{written:?}"
            );
            assert_eq!(
                post(&shut, "/api/strategies", by_declarations),
                (404, "FEATURE_SHUT".into()),
                "{written:?}"
            );
        }
        for harmless in [
            "# import alt mock.d.v1 max_age none as f\nentry(c.close > 0)",
            "// import alt mock.d.v1 max_age none as f\nentry(c.close > 0)",
            "entry(c.close > 0) import alt mock.d.v1 max_age none as f",
            "important alt notes\nentry(c.close > 0)",
        ] {
            let body = json!({"query": {"kind": "instruments", "strategy": {"definition":
                {"script": format!("import primary jquants.equity.daily as c\n{harmless}")}}}});
            assert_ne!(
                post(&shut, "/api/qql/run", body).1,
                "FEATURE_SHUT",
                "{harmless:?}"
            );
        }
        // A script that does not write the line is served.
        let plain_script = json!({"query": {"kind": "instruments", "strategy": {"definition":
            {"script": "import primary jquants.equity.daily as c\nentry(c.close > 0)"}}}});
        assert_ne!(post(&shut, "/api/qql/run", plain_script).1, "FEATURE_SHUT");
    }

    /// 2026-12-22: the screen offers only crypto symbols beside a crypto symbol, but the
    /// Service is what refuses a query that mixes a currency pair and a crypto symbol in
    /// `assets` (their spread and carry are not the same), whichever writes it: the trial and
    /// the vary alike (`fx_trial_pairs` and `fx_trial_vary`), before anything is read.
    #[test]
    fn the_service_refuses_a_currency_pair_and_a_crypto_symbol_in_one_query() {
        let (app, _dir) = app(None);
        let local = "127.0.0.1:8000";
        let rules = json!({"frame": "h1", "from": "2026-11-23", "to": "2026-11-24",
            "slippage_bps": 0, "spread_bps": 20, "carry_bps_per_day": 4,
            "let": {"fast": "ema(m.close, n)"},
            "long": {"entry": "m.close > fast", "max_bars": 2}});
        let with = |kind: &str, assets: Value, vary: bool| {
            let mut query = rules.clone();
            query["kind"] = json!(kind);
            query["assets"] = assets;
            if vary {
                query["vary"] = json!([{"name": "n", "values": [5, 10]}]);
            } else {
                query["let"] = json!({"fast": "ema(m.close, 5)"});
            }
            query
        };
        for (kind, vary) in [("fx_trial_pairs", false), ("fx_trial_vary", true)] {
            for assets in [
                json!(["gmo.crypto.btcjpy.m1", "gmo.fx.usdjpy.m1"]),
                json!(["gmo.fx.usdjpy.m1", "gmo.crypto.ethjpy.m1"]),
            ] {
                let query = with(kind, assets, vary);
                let asked = Request {
                    body: json!({ "query": query }).to_string().into_bytes(),
                    ..request("127.0.0.1", "POST", "/api/qql/run", local, None)
                };
                let response = app.handle(&asked);
                let body: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
                assert_eq!(response.status, 400, "{query} {body}");
                assert_eq!(body["error"]["code"], "QQL_INVALID_QUERY", "{query} {body}");
                assert!(
                    body["error"]["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("混ぜられません")),
                    "{query} {body}"
                );
            }
        }
    }

    /// An AI client speaks MCP to the screen's own port: the Strategy tools (saving and
    /// deleting too), no operation and no order, to what came through this machine (its own
    /// screen or the proxy of `public-origin`), not to a LAN peer, a page of another site or
    /// a name that is not this machine's.
    #[test]
    fn the_screens_port_serves_the_strategy_tools_through_this_machine() {
        let (app, _dir) = app(Some("192.168.1.0/24"));
        let local = "127.0.0.1:8000";
        let rpc = |body: &str| {
            let mut asked = request("127.0.0.1", "POST", "/mcp", local, None);
            asked.body = body.as_bytes().to_vec();
            let answer = app.handle(&asked);
            (
                answer.status,
                serde_json::from_slice::<Value>(&answer.body).unwrap_or(Value::Null),
            )
        };
        let (status, answer) = rpc(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        assert_eq!(status, 200);
        let names: Vec<&str> = answer["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        for served in [
            "qql_run",
            "strategy_check",
            "strategy_save",
            "strategy_delete",
            "feature_save",
            "part_save",
        ] {
            assert!(names.contains(&served), "{served}");
        }
        for absent in ["start", "stop", "update", "fetch", "install"] {
            assert!(!names.contains(&absent), "{absent}");
        }
        assert!(
            !names
                .iter()
                .any(|name| ["order", "auto", "tick", "key", "consent"]
                    .iter()
                    .any(|word| name.contains(word))),
            "{names:?}"
        );
        let (status, answer) = rpc(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"stop","arguments":{}}}"#,
        );
        assert_eq!(status, 200);
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("is not served")
        );
        let (status, _) = rpc(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert_eq!(status, 202);
        assert_eq!(
            app.handle(&request("127.0.0.1", "GET", "/mcp", local, None))
                .status,
            405
        );
        // Not a LAN peer, not a page of another site, not a name that is not this machine's.
        // What a proxy of this machine handed on is served, as every request of the screen is
        // (the user 2026-12-19).
        let mut lan = request("192.168.1.20", "POST", "/mcp", "192.168.1.5:8000", None);
        lan.body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec();
        assert_eq!(code(&app, &lan), (403, "LAN_LOCAL_ONLY".into()));
        let mut handed = request("127.0.0.1", "POST", "/mcp", local, None);
        handed.forwarded = true;
        handed.body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec();
        assert_eq!(app.handle(&handed).status, 200);
        let page = request(
            "127.0.0.1",
            "POST",
            "/mcp",
            local,
            Some("https://example.com"),
        );
        assert_eq!(app.handle(&page).status, 403);
        let named = request("127.0.0.1", "POST", "/mcp", "example.com", None);
        assert_eq!(app.handle(&named).status, 403);
    }

    /// A peer on the home LAN uses the screen (view, try, save and delete); it does not touch
    /// credentials, settings or a Live account, and nothing outside the listed networks or names gets in. Without
    /// `lan-access` no LAN peer is served at all. Loopback is unchanged.
    #[test]
    fn a_lan_peer_is_served_only_what_it_may() {
        let (app, _dir) = app(Some("192.168.1.0/24\n"));
        let host = "192.168.1.5:8000";
        let lan = |method, path| request("192.168.1.20", method, path, host, None);
        assert_eq!(code(&app, &lan("GET", "/api/health")).0, 200);
        assert_eq!(code(&app, &lan("GET", "/api/strategies")).0, 200);
        // The ledger of approximations and conventions is read-only text.
        assert_eq!(code(&app, &lan("GET", "/api/rules")).0, 200);
        // The screen itself.
        assert_ne!(code(&app, &lan("GET", "/setup")).0, 403);
        // Writes are for the machine itself.
        for (method, path) in [
            ("PUT", "/api/setup/credentials/jquants"),
            ("PUT", "/api/setup/settings"),
            ("POST", "/api/setup/plans"),
            ("GET", "/api/accounts"),
            ("POST", "/api/accounts"),
            ("POST", "/api/accounts/a1"),
            ("POST", "/api/accounts/a1/real"),
            ("POST", "/api/accounts/a1/check"),
            ("GET", "/api/providers"),
            ("POST", "/api/providers/rescan"),
            ("POST", "/api/providers/p1/approve"),
            ("POST", "/api/providers/p1/settings"),
            ("POST", "/api/providers/p1/check"),
            ("POST", "/api/providers/p1/install"),
            ("POST", "/api/providers/p1/start"),
            ("POST", "/api/providers/p1/stop"),
            ("POST", "/api/providers/p1/doctor"),
            ("POST", "/api/providers/p1/accounts"),
            ("POST", "/api/providers/p1/read"),
            ("PUT", "/api/notify/line"),
            ("PUT", "/api/tradings"),
            ("GET", "/api/operations"),
            ("POST", "/api/operations"),
            ("POST", "/api/operations/o1/stop"),
            ("GET", "/api/practices"),
            ("POST", "/api/practices"),
            ("POST", "/api/orders"),
        ] {
            assert_eq!(
                code(&app, &lan(method, path)),
                (403, "LAN_LOCAL_ONLY".to_owned()),
                "{method} {path}"
            );
        }
        // Saving and deleting are the screen's own work, so the LAN rule does not stop them
        // (the handlers answer for the empty body).
        for (method, path) in [
            ("POST", "/api/strategies"),
            ("POST", "/api/strategies/s1/delete"),
            ("POST", "/api/features"),
            ("POST", "/api/tradings"),
            ("POST", "/api/tradings/t1/stop"),
            ("POST", "/api/tradings/t1/delete"),
        ] {
            assert_ne!(
                code(&app, &lan(method, path)).1,
                "LAN_LOCAL_ONLY",
                "{method} {path}"
            );
        }
        // The same request from this machine is not held back by the LAN rule.
        let local = |method, path| request("127.0.0.1", method, path, "127.0.0.1:8000", None);
        assert_ne!(
            code(&app, &local("GET", "/api/accounts")).1,
            "LAN_LOCAL_ONLY"
        );
        assert_ne!(
            code(&app, &local("PUT", "/api/setup/settings")).1,
            "LAN_LOCAL_ONLY"
        );
        // The providers' list is this machine's own: nothing placed, nothing connected.
        assert_eq!(
            code(&app, &local("GET", "/api/providers")),
            (200, String::new())
        );
        // Host and Origin must be the LAN's own names; a rebinding page's name is refused.
        for (host, origin) in [
            ("evil.example:8000", None),
            ("127.0.0.1:8000", None),
            ("localhost:8000", None),
            ("192.168.1.5:9999", None),
            ("192.168.1.5:8000", Some("http://evil.example")),
            ("192.168.1.5:8000", Some("https://192.168.1.5:8000")),
            ("192.168.1.5:8000", Some("null")),
        ] {
            let r = request("192.168.1.20", "GET", "/api/health", host, origin);
            let want = if origin.is_some() && host == "192.168.1.5:8000" {
                "FORBIDDEN_ORIGIN"
            } else {
                "FORBIDDEN_HOST"
            };
            assert_eq!(code(&app, &r), (403, want.to_owned()), "{host} {origin:?}");
        }
        let same = request(
            "192.168.1.20",
            "GET",
            "/api/health",
            host,
            Some("http://192.168.1.5:8000"),
        );
        assert_eq!(code(&app, &same).0, 200);
        // A peer outside the networks, and one inside when the file is absent.
        let outside = request(
            "192.168.2.20",
            "GET",
            "/api/health",
            "192.168.2.5:8000",
            None,
        );
        assert_eq!(code(&app, &outside), (403, "FORBIDDEN_PEER".to_owned()));
        let (closed, _dir2) = app_without_lan();
        let r = request("192.168.1.20", "GET", "/api/health", host, None);
        assert_eq!(code(&closed, &r), (403, "FORBIDDEN_PEER".to_owned()));
    }

    /// The crypto chart while only past minute bars are held, the taking-in of minute bars is off and
    /// the trades are being written down (synthetic values): each door answers what it
    /// reads, through a stop and a start again, and `symbols` says in one answer where the last
    /// minute bar is and whether the taking-in is on.
    #[test]
    fn the_crypto_chart_with_only_past_minute_bars_and_trades_written_down_says_what_is_old() {
        let (app, dir) = app(Some("192.168.1.0/24\n"));
        let local = "127.0.0.1:8000";
        let day_ms = 24 * 3_600_000_i64;
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bars: Vec<qrp_data::CryptoBar> = (0..180)
            .map(|k| qrp_data::CryptoBar {
                open_time: first + k * qrp_data::FX_MINUTE_MICROS,
                prices: [100_000.0 + k as f64; 4],
                volume: 0.5,
            })
            .collect();
        let plane = qrp_data::DataPlane::new(&dir.path().join("data"));
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let get = |app: &App, path: &str| -> Value {
            let r = app.handle(&request("127.0.0.1", "GET", path, local, None));
            let mut v: Value = serde_json::from_slice(&r.body).unwrap();
            v["status"] = r.status.into();
            v
        };
        let put = |stop: bool| -> Value {
            let mut r = request("127.0.0.1", "PUT", "/api/crypto/ticks/capture", local, None);
            r.body = if stop {
                json!({"human_confirmed": true, "stop": true})
            } else {
                json!({"human_confirmed": true, "pairs": ["BTC_JPY"]})
            }
            .to_string()
            .into_bytes();
            let r = app.handle(&r);
            serde_json::from_slice(&r.body).unwrap()
        };
        let last_bar = (first + 179 * qrp_data::FX_MINUTE_MICROS) / 1000;
        // Trades two days after the last minute bar.
        let t0 = (last_bar / day_ms + 2) * day_ms + 3_600_000;
        let day = qrp_data::Date((t0 / day_ms) as i32).to_string();
        let folder = dir.path().join("data/crypto/ticks/BTC_JPY");
        std::fs::create_dir_all(&folder).unwrap();
        let lines: String = (0..5)
            .map(|i| {
                format!(
                    "[{}, 5, null, \"BUY\", \"15000{i}\", \"0.1\"]\n",
                    t0 + i * 1000
                )
            })
            .collect();
        std::fs::write(folder.join(format!("{day}.ndjson")), lines).unwrap();
        let trades_in = |label: &str, expect: usize| {
            let recent = get(&app, "/api/crypto/ticks/recent/BTC_JPY");
            assert_eq!(
                recent["trades"].as_array().unwrap().len(),
                expect,
                "{label}: {recent}"
            );
            recent
        };
        let seconds = || {
            get(
                &app,
                &format!(
                    "/api/crypto/ticks/bars/BTC_JPY/1/{}/{}",
                    t0 - 60_000,
                    t0 + 60_000
                ),
            )
        };
        let minutes = |frame: &str| {
            get(
                &app,
                &format!(
                    "/api/crypto/bars/BTC_JPY/{frame}/{}/{}",
                    t0 - 3_600_000,
                    t0 + 60_000
                ),
            )
        };
        // Written down only after a person starts it: the files are there, the trades are not read.
        assert_eq!(get(&app, "/api/crypto/ticks/capture")["capturing"], false);
        let off = trades_in("not started", 0);
        assert_eq!(off["writing"], false);
        // What the files hold is read either way: the held span and the bars of seconds.
        let held = get(&app, "/api/crypto/ticks/held/BTC_JPY");
        assert_eq!(
            (held["held"]["first"].clone(), held["held"]["last"].clone()),
            (json!(t0), json!(t0 + 4_000))
        );
        assert_eq!(seconds()["t"].as_array().unwrap().len(), 5);
        // The minute bars end where they were taken in: none over the trades' hour, in any frame.
        for frame in ["m1", "m15", "h1"] {
            let read = minutes(frame);
            assert_eq!(
                (read["status"].clone(), read["total"].clone()),
                (json!(200), json!(0)),
                "{frame}"
            );
        }
        // The one answer that says where the minute bars end: the last minute, and the taking-in
        // (null where the Service has no such setting, as here).
        let symbols = get(&app, "/api/crypto/symbols");
        assert_eq!(symbols["pairs"][0]["held"]["last"], last_bar);
        assert_eq!(symbols["pairs"][0]["follow"], Value::Null);
        assert_eq!(symbols["pairs"][0]["live_to"], Value::Null);

        let started = put(false);
        assert_eq!(
            (started["capturing"].clone(), started["stopped"].clone()),
            (json!(true), Value::Null)
        );
        let on = trades_in("started", 5);
        assert_eq!(on["writing"], true);
        assert_eq!(on["trades"][4][0], t0 + 4_000);
        // The minute bars are as they were.
        assert_eq!(minutes("m1")["total"], 0);
        assert_eq!(
            get(&app, "/api/crypto/symbols")["pairs"][0]["held"]["last"],
            last_bar
        );

        let stopped = put(true);
        assert_eq!(
            (stopped["capturing"].clone(), stopped["stopped"].clone()),
            (json!(false), json!("STOPPED"))
        );
        assert!(stopped["stopped_at"].is_i64());
        // Stopped: no trade is answered as new, and what was written is still read as bars.
        let after = trades_in("stopped", 0);
        assert_eq!(after["writing"], false);
        assert_eq!(seconds()["t"].as_array().unwrap().len(), 5);
        assert_eq!(
            get(&app, "/api/crypto/ticks/held/BTC_JPY")["held"]["last"],
            t0 + 4_000
        );

        // Started again: the tail of the newest file is read at the first read (as at the first
        // start), and a trade written after it follows from its place.
        let resumed = put(false);
        assert_eq!(
            (resumed["capturing"].clone(), resumed["stopped"].clone()),
            (json!(true), Value::Null)
        );
        let again = trades_in("resumed", 5);
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(folder.join(format!("{day}.ndjson")))
                .unwrap();
            writeln!(
                f,
                "[{}, 5, null, \"SELL\", \"150005\", \"0.2\"]",
                t0 + 9_000
            )
            .unwrap();
        }
        let place = format!(
            "/api/crypto/ticks/recent/BTC_JPY/{}/{}",
            again["next"]["day"].as_str().unwrap(),
            again["next"]["at"]
        );
        let next = get(&app, &place);
        assert_eq!(next["trades"], json!([[t0 + 9_000, "SELL", 150005.0, 0.2]]));
        // Nothing new: no trade, the same place, not cut (the idle answer).
        let place = format!(
            "/api/crypto/ticks/recent/BTC_JPY/{}/{}",
            next["next"]["day"].as_str().unwrap(),
            next["next"]["at"]
        );
        let idle = get(&app, &place);
        assert_eq!(
            (
                idle["trades"].clone(),
                idle["cut"].clone(),
                idle["next"].clone()
            ),
            (json!([]), json!(false), next["next"].clone())
        );
    }

    /// `GET /api/crypto/symbols` says, for each symbol, whether its minute bars are being taken in
    /// (the fetch of crypto-follow), so that a screen whose last minute bar is old can say why in
    /// one answer.
    #[test]
    fn the_symbols_say_whether_the_minute_bars_are_taken_in() {
        let (app, dir) = app(None);
        let file = dir.path().join("crypto-follow");
        let follow = crate::fx_follow::Follow::parse_of(
            &crate::fx_follow::CRYPTO,
            "gmo-coin BTC_JPY\nevery 5\n",
        )
        .unwrap();
        let settings =
            crate::fx_follow::Settings::of(&crate::fx_follow::CRYPTO, file, Some(follow));
        settings.noted(
            &json!({"pair": "BTC_JPY", "status": 200, "rows": 3, "done": true,
            "through": "2026-12-27T00:00:00Z", "event": "crypto_follow"}),
        );
        // A round of a symbol that is not followed (kept from before it was taken off the file).
        settings.noted(&json!({"pair": "ETH_JPY", "status": 400, "code": "AUTH_REQUIRED"}));
        let app = app.with_crypto_follow(settings);
        let r = app.handle(&request(
            "127.0.0.1",
            "GET",
            "/api/crypto/symbols",
            "127.0.0.1:8000",
            None,
        ));
        let read: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(r.status, 200, "{read}");
        let btc = &read["pairs"][0]["follow"];
        assert_eq!(
            (
                btc["on"].clone(),
                btc["provider"].clone(),
                btc["every"].clone()
            ),
            (json!(true), json!("gmo-coin"), json!(5))
        );
        assert_eq!(btc["last"]["rows"], 3);
        assert_eq!(btc["last"]["through"], "2026-12-27T00:00:00Z");
        // Not followed: off, with nothing of a round that is not its own now.
        let eth = &read["pairs"][1]["follow"];
        assert_eq!(
            (
                eth["on"].clone(),
                eth["provider"].clone(),
                eth["every"].clone(),
                eth["last"].clone()
            ),
            (json!(false), Value::Null, Value::Null, Value::Null)
        );
    }

    /// What the screen does is done by every request that came through this machine: its own
    /// screen, and public-origin (a proxy on it) whoever the proxy says sent it. The orders
    /// pressed for by hand, the mark that lets a binding's calls be ordered for and the rates
    /// written down are not kept to this machine's own screen (the user, 2026-12-19). A LAN
    /// peer and a page of another site are refused as before, and the remote entry has no
    /// door to the orders.
    #[test]
    fn what_the_screen_does_is_done_through_public_origin_and_not_from_the_lan() {
        let (mut app, _dir) = app(Some("192.168.1.0/24\n"));
        app.public = Some("mac.example.ts.net".into());
        let public = "mac.example.ts.net";
        let page = Some("https://mac.example.ts.net");
        let local = "127.0.0.1:8000";
        let asked = |peer: &str, host: &str, origin: Option<&str>, method: &str, path: &str| {
            let mut r = request(peer, method, path, host, origin);
            r.forwarded = host == public;
            r.body = match path {
                "/api/fx/watch/USD_JPY/s1/auto" => {
                    json!({"human_confirmed": true, "auto": {"account": "a1", "size": "100"}})
                }
                _ => json!({"human_confirmed": true, "stop": true}),
            }
            .to_string()
            .into_bytes();
            r
        };
        for (method, path, lan_too) in [
            ("POST", "/api/fx/orders", false),
            ("GET", "/api/fx/orders?account=a1", false),
            ("GET", "/api/fx/orders?account=a1&ledger_only=1", false),
            ("GET", "/api/fx/positions?account=a1", false),
            ("GET", "/api/fx/auto?account=a1", false),
            ("GET", "/api/fx/auto/outcomes?account=a1", false),
            // Whether the ledgers are there, and making one again: this machine's screen only.
            ("GET", "/api/fx/ledger?account=a1", false),
            ("POST", "/api/fx/ledger/restart", false),
            ("POST", "/api/fx/ledger/checked", false),
            ("POST", "/api/fx/orders/checked", false),
            ("PUT", "/api/fx/watch/USD_JPY/s1/auto", false),
            ("PUT", "/api/fx/ticks/capture", false),
            ("GET", "/api/fx/ticks/capture", false),
            ("GET", "/api/fx/ticks/drift/USD_JPY/0/1000", false),
            ("PUT", "/api/crypto/ticks/capture", false),
            ("GET", "/api/crypto/ticks/capture", false),
            ("GET", "/api/crypto/ticks/held/BTC_JPY", false),
            ("GET", "/api/crypto/ticks/bars/BTC_JPY/1/0/1000", false),
            // The latest trades (prices): not to a LAN peer, as the crypto bars of seconds.
            ("GET", "/api/crypto/ticks/recent/BTC_JPY", false),
            // The minutes made of the recorded trades after the last bar taken in: this machine's screens only, as the trades are.
            ("GET", "/api/crypto/live/BTC_JPY", false),
            ("GET", "/api/crypto/live/BTC_JPY/1000", false),
            ("GET", "/api/crypto/stream?symbols=BTC_JPY", false),
            // The bars of seconds are shown where the minute bars are: to a LAN peer too.
            ("GET", "/api/fx/ticks/held/USD_JPY", true),
            ("GET", "/api/fx/ticks/bars/USD_JPY/1/0/1000", true),
        ] {
            // At this machine's own screen the door is reached (and answers for what is
            // missing); through public-origin the answer is the same one.
            let here = app.handle(&asked("127.0.0.1", local, None, method, path));
            assert!(![403, 405].contains(&here.status), "{method} {path}");
            // The doors of the orders are there: an answer of "no such API" is a door that the dispatch does not reach.
            if path.starts_with("/api/fx/")
                && !path.contains("/ticks/")
                && !path.contains("/watch/")
            {
                let said: Value = serde_json::from_slice(&here.body).unwrap_or_default();
                assert_ne!(said["error"]["message"], "no such API", "{method} {path}");
            }
            let there = app.handle(&asked("127.0.0.1", public, page, method, path));
            // The time an answer took (the bars of seconds carry it) and the time the made minutes are as of (the live route) are
            // their own each time.
            let said = |body: &[u8]| match serde_json::from_slice::<Value>(body) {
                Ok(Value::Object(mut fields)) => {
                    fields.remove("elapsed_ms");
                    // The minutes made of the recorded trades carry the time they were made at.
                    fields.remove("as_of");
                    Value::Object(fields).to_string().into_bytes()
                }
                _ => body.to_vec(),
            };
            assert_eq!(
                (there.status, said(&there.body)),
                (here.status, said(&here.body)),
                "{method} {path}"
            );
            // The screen opened at this machine and asking through the other name, too.
            let mixed = app.handle(&asked("127.0.0.1", local, page, method, path));
            assert_eq!(mixed.status, here.status, "{method} {path}");
            let lan = asked("192.168.1.20", "192.168.1.5:8000", None, method, path);
            if lan_too {
                assert_eq!(app.handle(&lan).status, here.status, "{method} {path}");
            } else {
                assert_eq!(
                    code(&app, &lan),
                    (403, "LAN_LOCAL_ONLY".to_owned()),
                    "{method} {path}"
                );
            }
            let elsewhere = Some("https://evil.example");
            let other_site = asked("127.0.0.1", public, elsewhere, method, path);
            assert_eq!(
                code(&app, &other_site),
                (403, "FORBIDDEN_ORIGIN".to_owned()),
                "{method} {path}"
            );
            let name = path.split('?').next().unwrap_or(path);
            let segments: Vec<&str> = name.trim_start_matches("/api/").split('/').collect();
            if [["fx", "orders"], ["fx", "positions"], ["fx", "ledger"]]
                .contains(&[segments[0], segments[1]])
            {
                assert!(!crate::remote::allows(method, &segments), "{path}");
            }
        }
    }

    /// The trading units are read and told at the screen (docs/spec/data.md §4.25), through
    /// the proxy too; not by a LAN peer.
    #[test]
    fn a_trading_unit_is_told_at_the_screen_and_not_by_a_lan_peer() {
        let (app, _dir) = app(Some("192.168.1.0/24"));
        let tell = |peer: &str, host: &str, forwarded: bool| Request {
            body: json!({"rows": [{"code": "1570", "shares": 1}]})
                .to_string()
                .into_bytes(),
            forwarded,
            ..request(peer, "POST", "/api/lot-sizes", host, None)
        };
        assert_eq!(
            app.handle(&tell("192.168.1.7", "192.168.1.2:8000", false))
                .status,
            403
        );
        assert_eq!(
            app.handle(&tell("127.0.0.1", "127.0.0.1:8000", true))
                .status,
            200
        );
        let lan = request(
            "192.168.1.7",
            "GET",
            "/api/lot-sizes",
            "192.168.1.2:8000",
            None,
        );
        assert_eq!(app.handle(&lan).status, 403);
        assert_eq!(
            app.handle(&tell("127.0.0.1", "127.0.0.1:8000", false))
                .status,
            200
        );
        let read = app.handle(&request(
            "127.0.0.1",
            "GET",
            "/api/lot-sizes",
            "127.0.0.1:8000",
            None,
        ));
        let kept: Value = serde_json::from_slice(&read.body).unwrap();
        assert_eq!(
            kept["rows"],
            json!([{"code": "1570", "from": "1970-01-01", "shares": 1}])
        );
    }

    fn app_without_lan() -> (App, tempfile::TempDir) {
        app(None)
    }

    #[test]
    fn public_origin_is_one_exact_https_origin() {
        assert_eq!(
            public_authority("https://mac.example.ts.net\n").as_deref(),
            Ok("mac.example.ts.net")
        );
        assert_eq!(
            public_authority("https://mac.example:8443").as_deref(),
            Ok("mac.example:8443")
        );
        for refused in [
            "",
            "mac.example",
            "http://mac.example",
            "https://",
            "https://Mac.example",
            "https://mac.example/",
            "https://mac.example:443",
            "https://mac.example:",
            "https://*.ts.net",
            "https://user@mac.example",
            "https://localhost",
            "https://127.0.0.1:8000",
            "https://a.example https://b.example",
        ] {
            assert!(public_authority(refused).is_err(), "{refused:?}");
        }
    }

    /// Data copied from another machine is sealed with a key this machine does not have. A
    /// fetch a person confirms moves it aside (nothing is deleted) and starts a Data Plane
    /// with a key of this machine; data that opens is left where it is.
    #[test]
    fn a_fetch_confirmed_over_data_this_machine_cannot_open_sets_it_aside() {
        use qrp_data::sealed::{FileKeys, install};
        let (app, dir) = app(None);
        let plane = DataPlane::new(&app.data_root);
        install(Arc::new(FileKeys::new(&dir.path().join("keys-there"))));
        plane.seal(true).unwrap();
        let id_there = fs::read_to_string(app.data_root.join("data-plane/key-id")).unwrap();
        // This machine: a key store without that key.
        install(Arc::new(FileKeys::new(&dir.path().join("keys-here"))));
        let confirm = |id: &str| -> Value {
            app.state().plans.push(Plan {
                id: id.into(),
                source: Source::Boj,
                from: Date::parse("2024-01-04").unwrap(),
                to: Date::parse("2024-01-05").unwrap(),
                daily: false,
            });
            let answer = app
                .confirm(id, &json!({"human_confirmed": true}))
                .unwrap_or_else(|response| response);
            assert_eq!(answer.status, 202);
            serde_json::from_slice(&answer.body).unwrap()
        };
        let first = confirm("p1");
        let name = first["set_aside"].as_str().unwrap();
        assert!(name.starts_with("data-plane.unreadable-"), "{name}");
        assert_eq!(
            fs::read_to_string(app.data_root.join(name).join("key-id")).unwrap(),
            id_there
        );
        let id_here = fs::read_to_string(app.data_root.join("data-plane/key-id")).unwrap();
        assert_ne!(id_here, id_there);
        assert!(plane.open_view().is_ok());
        // Now it opens: the next fetch moves nothing.
        let second = confirm("p2");
        assert_eq!(second["set_aside"], Value::Null);
        assert_eq!(
            fs::read_to_string(app.data_root.join("data-plane/key-id")).unwrap(),
            id_here
        );
    }

    /// The folder cannot be moved (on Windows: another program has a file of it open; here:
    /// the data root takes no change): the answer says so, nothing is queued, and the plan
    /// stays, so the same press works afterwards.
    #[cfg(unix)]
    #[test]
    fn data_that_cannot_be_set_aside_keeps_the_plan() {
        use qrp_data::sealed::{FileKeys, install};
        use std::os::unix::fs::PermissionsExt;
        let (app, dir) = app(None);
        let plane = DataPlane::new(&app.data_root);
        install(Arc::new(FileKeys::new(&dir.path().join("keys-there"))));
        plane.seal(true).unwrap();
        install(Arc::new(FileKeys::new(&dir.path().join("keys-here"))));
        app.state().plans.push(Plan {
            id: "p1".into(),
            source: Source::Boj,
            from: Date::parse("2024-01-04").unwrap(),
            to: Date::parse("2024-01-05").unwrap(),
            daily: false,
        });
        let mode = |mode: u32| {
            fs::set_permissions(&app.data_root, fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o555);
        let refused = fs::rename(
            app.data_root.join("data-plane"),
            app.data_root.join("data-plane.probe"),
        )
        .is_err();
        if !refused {
            // A user that permissions do not hold (root): this machine cannot show the case.
            fs::rename(
                app.data_root.join("data-plane.probe"),
                app.data_root.join("data-plane"),
            )
            .unwrap();
            mode(0o755);
            return;
        }
        let confirm = || {
            app.confirm("p1", &json!({"human_confirmed": true}))
                .unwrap_or_else(|response| response)
        };
        let answer = confirm();
        mode(0o755);
        assert_eq!(answer.status, 409);
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(body["error"]["code"], "DATA_NOT_SET_ASIDE", "{body}");
        assert!(app.data_root.join("data-plane/key-id").is_file());
        assert_eq!(app.queue().counts().unwrap().queued, 0);
        // The same plan, once the folder can be moved.
        let answer = confirm();
        assert_eq!(answer.status, 202);
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        assert!(body["set_aside"].is_string(), "{body}");
    }
    /// (a tree without the GMO connectors): a pair followed from a provider that is not
    /// placed (no `plugins/<name>/provider.json` next to the binary) is fetched by a round that
    /// answers 404 `PROVIDER_NOT_FOUND`, writes its line, and keeps no trial waiting.
    #[test]
    fn a_followed_pair_of_a_provider_that_is_not_placed_ends_its_round_and_keeps_no_trial_waiting()
    {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        crate::consent::tests::agree_all(&data_root);
        let follow = crate::fx_follow::Follow::parse("gmo-fx USD_JPY").unwrap();
        let settings =
            crate::fx_follow::Settings::new(dir.path().join("fx-follow"), Some(follow.clone()));
        let app = App::new(
            "t".into(),
            data_root,
            dir.path().join("web"),
            Arc::new(Providers::from_env().unwrap()),
            None,
            None,
            Arc::new(features::Previews::new(
                qrp_data::schedule::Scheduler::for_host(),
            )),
            PORT,
            Arc::new(crate::notify::Notifier::from_env().unwrap()),
        )
        .with_follow(settings.clone());
        let lines = std::sync::Mutex::new(Vec::new());
        crate::fx_follow::round(
            &crate::fx_follow::FX,
            &follow,
            &|provider, pair| app.follow(&crate::fx_follow::FX, provider, pair),
            &|line| {
                settings.noted(&line);
                lines.lock().unwrap().push(line)
            },
            &|_| {},
        );
        let lines = lines.into_inner().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["status"], 404, "{lines:?}");
        assert_eq!(lines[0]["code"], "PROVIDER_NOT_FOUND", "{lines:?}");
        let asked = Request {
            body: json!({"query": {"kind": "fx_trial", "from": "2026-12-01", "to": "2026-12-10",
                "slippage_bps": 0, "strategy": {"definition": {"script":
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close >= lag(m.close, 1))\nmax_bars(2)"}}}})
            .to_string()
            .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
        };
        let answer = app.handle(&asked);
        // The trial is not kept waiting (503 FX_HISTORY_STARTING) and reads no bar: the period is empty.
        assert_eq!(
            answer.status,
            200,
            "{}",
            String::from_utf8_lossy(&answer.body)
        );
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(body["bars_in_period"], 0, "{body}");
    }

    /// a trial over a demo pair whose history is still being taken in for the first
    /// time was answered (200) over the old bars that were in, the end of its period missing.
    /// It is asked to wait, for that pair alone, and only until the taking in has ended.
    /// A real pair of `fx-follow` whose history is being taken in: the bars come
    /// oldest first, so a trial whose period ends after what has come is asked to wait, and one
    /// that ends within it is not. A pair whose fetch ended in any way, one that is not
    /// followed, and a plan are never kept waiting.
    #[test]
    fn a_trial_over_a_followed_pair_that_is_catching_up_waits_for_the_end_of_its_period() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        crate::consent::tests::agree_all(&data_root);
        let settings = crate::fx_follow::Settings::new(
            dir.path().join("fx-follow"),
            Some(crate::fx_follow::Follow::parse("gmo-fx USD_JPY").unwrap()),
        );
        let app = App::new(
            "t".into(),
            data_root,
            dir.path().join("web"),
            Arc::new(Providers::from_env().unwrap()),
            None,
            None,
            Arc::new(features::Previews::new(
                qrp_data::schedule::Scheduler::for_host(),
            )),
            PORT,
            Arc::new(crate::notify::Notifier::from_env().unwrap()),
        )
        .with_follow(settings.clone());
        let ask = |query: Value, explain: bool| {
            let mut body = json!({"query": query});
            if explain {
                body["explain"] = json!(true);
            }
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
            };
            let answer = app.handle(&asked);
            let body: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
            (
                answer.status,
                body["error"]["code"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                answer.retry_after,
                body["error"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        };
        let trial = |asset: &str, to: &str| {
            json!({"kind": "fx_trial", "asset": asset, "frame": "m15",
                "from": "2026-12-01", "to": to})
        };
        let waits = |answer: &(u16, String, Option<u32>, String)| {
            answer.0 == 503 && answer.1 == "FX_HISTORY_STARTING"
        };
        let line = |status: u64, done: bool, through: &str| {
            json!({"event": "fx_follow", "provider": "gmo-fx", "pair": "USD_JPY",
                "status": status, "done": done, "through": through})
        };
        // Followed, and no round has said anything: nothing is known to be on its way.
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), false)));
        // Batches answer that more is to come: the bars to 12-05 are in.
        settings.noted(&line(200, false, "2026-12-05T00:00:00Z"));
        let short = ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), false);
        assert!(waits(&short), "{short:?}");
        assert_eq!(short.2, Some(30));
        assert!(short.3.contains("2026-12-05T00:00:00Z"), "{}", short.3);
        // A period that ends within what is in is all there; so is a plan, and another pair.
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-05"), false)));
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), true)));
        assert!(!waits(&ask(trial("gmo.fx.eurjpy.m1", "2026-12-10"), false)));
        // An fx_trial_vary, an fx_trial_pairs and an fx_search read the same bars: asked the same.
        let mut vary = trial("gmo.fx.usdjpy.m1", "2026-12-10");
        vary["kind"] = json!("fx_trial_vary");
        assert!(waits(&ask(vary, false)));
        let mut search = trial("gmo.fx.usdjpy.m1", "2026-12-10");
        search["kind"] = json!("fx_search");
        assert!(waits(&ask(search.clone(), false)));
        search["to"] = json!("2026-12-05");
        assert!(!waits(&ask(search, false)));
        let mut pairs = trial("gmo.fx.usdjpy.m1", "2026-12-10");
        pairs["kind"] = json!("fx_trial_pairs");
        pairs["assets"] = json!(["gmo.fx.eurjpy.m1", "gmo.fx.usdjpy.m1"]);
        pairs.as_object_mut().unwrap().remove("asset");
        assert!(waits(&ask(pairs.clone(), false)));
        // `"explain": false` plans nothing (the tool of MCP writes it beside every
        // query it runs): every kind waits as without it, and a sweep begun on the pair waits too.
        let post = |path: &str, body: Value| {
            let asked = Request {
                body: body.to_string().into_bytes(),
                ..request("127.0.0.1", "POST", path, "127.0.0.1:8000", None)
            };
            let answer = app.handle(&asked);
            let body: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
            answer.status == 503 && body["error"]["code"] == "FX_HISTORY_STARTING"
        };
        let mut swept = trial("gmo.fx.usdjpy.m1", "2026-12-10");
        swept["kind"] = json!("fx_trial_vary");
        let mut searched = trial("gmo.fx.usdjpy.m1", "2026-12-10");
        searched["kind"] = json!("fx_search");
        for query in [
            trial("gmo.fx.usdjpy.m1", "2026-12-10"),
            swept.clone(),
            searched,
            pairs,
        ] {
            let body = json!({"query": query, "explain": false});
            assert!(post("/api/qql/run", body), "{query}");
        }
        assert!(post(
            "/api/qql/sweeps",
            json!({"query": swept, "explain": false})
        ));
        assert!(post("/api/qql/sweeps", json!({"query": swept})));
        // A plan (`explain: true`) reads no bar, and a period within what is in is all there.
        assert!(!post(
            "/api/qql/run",
            json!({"query": trial("gmo.fx.usdjpy.m1", "2026-12-10"), "explain": true})
        ));
        assert!(!post(
            "/api/qql/run",
            json!({"query": trial("gmo.fx.usdjpy.m1", "2026-12-05"), "explain": false})
        ));
        // The fetch is through, or failed, or stopped: nothing is waited for.
        settings.noted(&line(200, true, "2026-12-05T00:00:00Z"));
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), false)));
        settings.noted(&line(502, false, "2026-12-05T00:00:00Z"));
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), false)));
        // A pair the screen has just added: its first batch has not answered, so any period.
        let put = json!({"human_confirmed": true, "every": 15,
            "pairs": [{"provider": "gmo-fx", "pair": "USD_JPY"}, {"provider": "gmo-fx", "pair": "EUR_JPY"}]});
        assert!(settings.put(&put, &|_| {}).is_ok());
        assert!(waits(&ask(trial("gmo.fx.eurjpy.m1", "2026-12-02"), false)));
        assert!(!waits(&ask(trial("gmo.fx.usdjpy.m1", "2026-12-10"), false)));
    }

    /// The crypto symbols of `crypto-follow` are asked the same (their bars are taken in the
    /// same way, oldest first).
    #[test]
    fn a_trial_over_a_crypto_symbol_that_is_catching_up_waits_for_the_end_of_its_period() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        crate::consent::tests::agree_all(&data_root);
        let settings = crate::fx_follow::Settings::of(
            &crate::fx_follow::CRYPTO,
            dir.path().join("crypto-follow"),
            Some(
                crate::fx_follow::Follow::parse_of(&crate::fx_follow::CRYPTO, "gmo-coin BTC_JPY")
                    .unwrap(),
            ),
        );
        let app = App::new(
            "t".into(),
            data_root,
            dir.path().join("web"),
            Arc::new(Providers::from_env().unwrap()),
            None,
            None,
            Arc::new(features::Previews::new(
                qrp_data::schedule::Scheduler::for_host(),
            )),
            PORT,
            Arc::new(crate::notify::Notifier::from_env().unwrap()),
        )
        .with_crypto_follow(settings.clone());
        let ask = |to: &str| {
            let query = json!({"kind": "fx_trial", "asset": "gmo.crypto.btcjpy.m1",
                "frame": "m15", "from": "2026-12-01", "to": to});
            let asked = Request {
                body: json!({"query": query}).to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
            };
            let answer = app.handle(&asked);
            let body: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
            answer.status == 503 && body["error"]["code"] == "FX_HISTORY_STARTING"
        };
        assert!(!ask("2026-12-10"));
        settings.noted(&json!({"event": "crypto_follow", "provider": "gmo-coin",
            "pair": "BTC_JPY", "status": 200, "done": false, "through": "2026-12-05T00:00:00Z"}));
        assert!(ask("2026-12-10"));
        assert!(!ask("2026-12-05"));
        // `"explain": false` plans nothing: it waits the same.
        let query = json!({"kind": "fx_trial", "asset": "gmo.crypto.btcjpy.m1",
            "frame": "m15", "from": "2026-12-01", "to": "2026-12-10"});
        let written = Request {
            body: json!({"query": query, "explain": false})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
        };
        assert_eq!(app.handle(&written).status, 503);
    }

    #[test]
    fn a_trial_over_a_pair_whose_history_is_being_taken_in_is_asked_to_wait() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(data_root.join("demo")).unwrap();
        fs::write(data_root.join("demo").join("ACTIVE"), "x").unwrap();
        crate::consent::tests::agree_all(&data_root);
        let app = App::new(
            "t".into(),
            data_root,
            dir.path().join("web"),
            Arc::new(Providers::from_env().unwrap()),
            None,
            None,
            Arc::new(features::Previews::new(
                qrp_data::schedule::Scheduler::for_host(),
            )),
            PORT,
            Arc::new(crate::notify::Notifier::from_env().unwrap()),
        );
        let demo = app.demo_synth().expect("the demo's rates are open");
        let ask = |query: Value| {
            let asked = Request {
                body: json!({"query": query}).to_string().into_bytes(),
                ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
            };
            let answer = app.handle(&asked);
            let body: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
            (
                answer.status,
                body["error"]["code"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                answer.retry_after,
            )
        };
        let trial = |asset: &str| {
            json!({"kind": "fx_trial", "asset": asset, "frame": "m15",
                "from": "2026-12-01", "to": "2026-12-02"})
        };
        let waiting = (503, "FX_HISTORY_STARTING".to_owned(), Some(2));
        // The history of the demo's pairs is on its way (the provider of a test build never
        // comes, and the first taking in fails only after half a minute).
        assert_eq!(ask(trial("gmo.fx.usdjpy.m1")), waiting);
        assert_eq!(ask(trial("gmo.fx.eurjpy.m1")), waiting);
        // `"explain": false` plans nothing: the tool of MCP writes it, and the wait
        // is the same.
        let written = Request {
            body: json!({"query": trial("gmo.fx.usdjpy.m1"), "explain": false})
                .to_string()
                .into_bytes(),
            ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
        };
        assert_eq!(app.handle(&written).status, 503);
        let vary = json!({"kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2026-12-01", "to": "2026-12-02", "let": {"x": "m.close"}});
        assert_eq!(ask(vary), waiting);
        let by_script = json!({"kind": "fx_trial", "from": "2026-12-01", "to": "2026-12-02",
            "slippage_bps": 0.3,
            "strategy": {"definition": {"script": "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\n\nfast = ema(m.close, 12, start=first)\nslow = ema(m.close, 26, start=first)\n\nentry(fast > slow)\nexit(fast < slow)\nstop_loss(0.002)\ntake_profit(0.004)\nmax_bars(48)\n"}}});
        assert_eq!(ask(by_script), waiting);
        // A pair the demo does not make is not kept waiting, and a plan reads no bar.
        let other = ask(trial("gmo.fx.gbpjpy.m1"));
        assert_ne!(other.1, "FX_HISTORY_STARTING", "{other:?}");
        let mut plan = json!({"query": trial("gmo.fx.usdjpy.m1"), "explain": true});
        plan["query"]["kind"] = json!("fx_trial");
        let planned = Request {
            body: plan.to_string().into_bytes(),
            ..request("127.0.0.1", "POST", "/api/qql/run", "127.0.0.1:8000", None)
        };
        let answer = app.handle(&planned);
        assert_ne!(
            answer.status,
            503,
            "{}",
            String::from_utf8_lossy(&answer.body)
        );
        // One pair's taking in has ended: that pair is read, the other still waits.
        demo.done(Some("USD_JPY"));
        let read = ask(trial("gmo.fx.usdjpy.m1"));
        assert_ne!(read.1, "FX_HISTORY_STARTING", "{read:?}");
        assert_eq!(ask(trial("gmo.fx.eurjpy.m1")), waiting);
        // Ended in any way (a failed one too): nothing waits for ever.
        demo.done(None);
        assert_ne!(ask(trial("gmo.fx.eurjpy.m1")).1, "FX_HISTORY_STARTING");
        assert!(!demo.is_taking_in("EUR_USD"));
    }
}
