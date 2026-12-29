//! Providers of accounts and market data (docs/spec/provider.md): `/api/providers*`.
//!
//! The screen lists what is placed (`provider.json` under `plugins/` next to the binary and
//! `<data root>/providers/<dir>/`), approves one by its fingerprint, saves the connection
//! target and checks the connection. The start command is never written from here: only the
//! user places the file. A provider that is not approved, or whose file changed since the
//! approval, is not started. Reading an account is `accounts`/`read` (not wired yet).
//! These calls are for the machine itself: the LAN and the remote entry do not list them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use qrp_provider::history::Storable;
use qrp_provider::manifest::{InstallStep, Loaded, Transport};
use qrp_provider::time::{format_rfc3339_utc, now_unix, parse_rfc3339_utc};
use qrp_provider::{CallError, CheckReport, Config, Manager, Manifest, Options, Session, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::Response;
use crate::provider_history::{self, Failed, Failure, Request};
use crate::provider_install;

type Answer = Result<Response, Response>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Bundled,
    User,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Origin::Bundled => "bundled",
            Origin::User => "user",
        }
    }
}

/// What the user decided, kept per provider name (`<data root>/providers/<name>/state.json`).
/// Deleting the file returns the provider to "not approved".
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    approved: Option<Approved>,
    #[serde(default)]
    values: BTreeMap<String, String>,
    /// The last `install` (provider.md §10.1): the declaration it was done for and what each step did.
    #[serde(default)]
    install: Option<InstallRecord>,
    /// Per dataset, symbol and granularity ([`provider_history::Request::key`]): how far the
    /// fetches of its history came, and the user's confirmation of the terms' conditions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    history: BTreeMap<String, HistoryState>,
    /// Per dataset of `spec.data` and its version ([`crate::provider_data::key`]): how far
    /// the fetches came, and the user's confirmation of the terms' conditions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    data: BTreeMap<String, DataState>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct DataState {
    /// The provider's `next_cursor` of the last answer (provider.md §4.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    /// The last period received (days or microseconds), for a provider without a cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period_through: Option<i64>,
    /// Whether a fetch once reached the end of what the provider had (data.md §4.23: the
    /// rows of the fetches after it are the ordinary ones).
    #[serde(default)]
    caught_up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terms_confirmed: Option<TermsConfirmed>,
}

impl DataState {
    /// How far the fetches came, as the fetch takes it.
    fn progress(&self) -> crate::provider_data::Progress {
        crate::provider_data::Progress {
            cursor: self.cursor.clone(),
            period_through: self.period_through,
            caught_up: self.caught_up,
        }
    }

    /// Keeps how far the fetches came (what [`DataState::progress`] gives back).
    fn keep(&mut self, progress: crate::provider_data::Progress) {
        self.cursor = progress.cursor;
        self.period_through = progress.period_through;
        self.caught_up = progress.caught_up;
    }
}

/// What a dataset's progress becomes when the Service stops and starts again: written the way
/// the hub writes `state.json`, and read back the way it reads it (for the tests of the
/// intake that go through a restart).
#[cfg(test)]
pub(crate) fn progress_after_a_restart(
    progress: &crate::provider_data::Progress,
) -> crate::provider_data::Progress {
    let mut saved = Saved::default();
    saved
        .data
        .entry("dataset/v1".to_owned())
        .or_default()
        .keep(progress.clone());
    let bytes = serde_json::to_vec_pretty(&saved).unwrap();
    let back: Saved = serde_json::from_slice(&bytes).unwrap();
    back.data
        .get("dataset/v1")
        .map(DataState::progress)
        .unwrap_or_default()
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct HistoryState {
    /// The instant the fetches reached: the next one begins here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    through: Option<String>,
    /// The conditions of `terms.storable` the user confirmed, and when (provider.md §9: QRP
    /// keeps the record and does not judge the conditions met by itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terms_confirmed: Option<TermsConfirmed>,
}

#[derive(Clone, Serialize, Deserialize)]
struct TermsConfirmed {
    at: String,
    conditions: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct InstallRecord {
    /// The fingerprint of the declaration file the steps were run for.
    declaration: String,
    at: String,
    steps: Vec<StepResult>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StepResult {
    kind: String,
    ok: bool,
    detail: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Approved {
    fingerprint: String,
    at: String,
    /// The declaration's fingerprint without its version ([`qrp_provider::manifest::scope`]) and
    /// the version, as approved. Absent in an approval written before they were kept (it is
    /// not carried over: the next approval by hand keeps them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// Set when the approval was carried over to a new version ([`Hub::carried_over`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carried: Option<Carried>,
}

/// An approval carried over from the version before: which, and when.
#[derive(Clone, Serialize, Deserialize)]
struct Carried {
    from_version: Option<String>,
    from_fingerprint: String,
    at: String,
}

struct Entry {
    origin: Origin,
    dir: PathBuf,
    loaded: Loaded,
    manager: Arc<Manager>,
    saved: Saved,
    /// The values of the declared secrets (`kind: secret`): kept apart from `saved`, in a file
    /// only the user can read (`providers/<name>/secrets.json`), and given only in `hello`.
    secrets: BTreeMap<String, String>,
    /// The secrets file is kept, and wrapped with a key this machine does not hold (a data
    /// root brought from another machine): the secrets are to be entered again.
    secrets_locked: bool,
    /// The secrets file is kept, and others than the user can read it (a file put there by
    /// hand, such as a backup copied back: on Windows it inherits the folder's permissions):
    /// it is not used, and the secrets are to be entered again.
    secrets_not_private: bool,
    last_check: Option<Value>,
    /// The last `spec` seen while connected (kept in memory for the screen after a disconnect).
    last_spec: Option<Value>,
}

pub struct Hub {
    data_root: PathBuf,
    bundled: PathBuf,
    options: Options,
    config: Config,
    /// The interpreter a `venv` step makes its environment with.
    python: Option<std::ffi::OsString>,
    state: Mutex<BTreeMap<String, Entry>>,
    issues: Mutex<Vec<Value>>,
    /// The Service's queue of heavy work: the currency signals judge new bars on it. Without
    /// it (a hub of its own, in tests) no signal looks at the bars.
    previews: Option<Arc<crate::features::Previews>>,
    /// The bars made from the live rates (fx_live.rs): listens to the providers whose currency
    /// history the person confirmed the terms of.
    live: Option<Arc<crate::fx_live::FxLive>>,
    /// The crypto trades written down (crypto_ticks.rs): listens to the providers whose crypto
    /// history the person confirmed the terms of, and not their currency history's.
    crypto: Option<Arc<crate::crypto_ticks::CryptoTicks>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn bad(status: u16, code: &str, message: &str) -> Response {
    Response::error(status, code, message)
}

impl Hub {
    /// Scans the places and starts every provider the user has approved (its file unchanged).
    pub fn open(data_root: &Path, bundled: &Path, client_version: &str) -> Hub {
        Self::with_config(data_root, bundled, client_version, Config::default())
    }

    pub fn with_config(
        data_root: &Path,
        bundled: &Path,
        client_version: &str,
        config: Config,
    ) -> Hub {
        let hub = Hub {
            data_root: data_root.to_path_buf(),
            bundled: bundled.to_path_buf(),
            options: Options {
                client_version: client_version.to_owned(),
                ..Options::default()
            },
            config,
            python: None,
            state: Mutex::new(BTreeMap::new()),
            issues: Mutex::new(Vec::new()),
            previews: None,
            live: None,
            crypto: None,
        };
        hub.rescan();
        hub
    }

    /// Gives the hub its receivers of live notifications (the currency rates', the crypto
    /// trades'), both at once: it then listens to each provider whose currency, else crypto,
    /// history's terms the person confirmed (now and as they are found). One listener a
    /// provider, the currency rates' first; given in one place, so that no provider is
    /// listened to twice (a second `listen` would subscribe again).
    pub fn with_receivers(
        mut self,
        live: Option<Arc<crate::fx_live::FxLive>>,
        crypto: Option<Arc<crate::crypto_ticks::CryptoTicks>>,
    ) -> Hub {
        self.live = live;
        self.crypto = crypto;
        // `listen` is called after the lock is let go: nothing waits on the hub's state for it.
        let listeners: Vec<(Arc<Manager>, Arc<dyn qrp_provider::Listener>)> = lock(&self.state)
            .iter()
            .filter_map(|(name, entry)| {
                let listener = self.listener_for(name, entry)?;
                Some((Arc::clone(&entry.manager), listener))
            })
            .collect();
        for (manager, listener) in listeners {
            manager.listen(listener);
        }
        self
    }

    /// Whether the person confirmed the terms of a history of `market` (`FX`, `CRYPTO`) of
    /// the provider: its live notifications are listened to from then on.
    fn confirmed(entry: &Entry, market: &str) -> bool {
        Self::confirmed_in(&entry.saved.history, market)
    }

    fn confirmed_in(history: &BTreeMap<String, HistoryState>, market: &str) -> bool {
        history.iter().any(|(key, state)| {
            key.strip_prefix(market)
                .is_some_and(|rest| rest.starts_with('/'))
                && state.terms_confirmed.is_some()
        })
    }

    /// The market whose receiver listens to a provider: the currency rates' when their terms
    /// are confirmed, else the crypto trades' when theirs are, else none.
    fn listened_market(&self, entry: &Entry) -> Option<&'static str> {
        if self.live.is_some() && Self::confirmed(entry, "FX") {
            Some("FX")
        } else if self.crypto.is_some() && Self::confirmed(entry, "CRYPTO") {
            Some("CRYPTO")
        } else {
            None
        }
    }

    fn listener_for(&self, name: &str, entry: &Entry) -> Option<Arc<dyn qrp_provider::Listener>> {
        match self.listened_market(entry)? {
            "FX" => self
                .live
                .as_ref()
                .map(|live| live.listener(name, crate::fx_synthetic::is_place(&self.data_root))),
            _ => self.crypto.as_ref().map(|crypto| crypto.listener(name)),
        }
    }

    /// Only for a provider found just now: its manager has no session yet, so `listen` asks
    /// nothing of it (the subscribe comes when it connects, on the manager's own thread). A
    /// provider already known keeps its listener, so a rescan subscribes nothing again.
    fn listen_if_confirmed(&self, name: &str, entry: &Entry) {
        if let Some(listener) = self.listener_for(name, entry) {
            entry.manager.listen(listener);
        }
    }

    /// Gives the hub the Service's queue of heavy work (for the currency signals).
    pub fn with_previews(mut self, previews: Arc<crate::features::Previews>) -> Hub {
        self.previews = Some(previews);
        self
    }

    fn state_path(&self, name: &str) -> PathBuf {
        self.data_root
            .join("providers")
            .join(name)
            .join("state.json")
    }

    fn secrets_path(&self, name: &str) -> PathBuf {
        self.data_root
            .join("providers")
            .join(name)
            .join("secrets.json")
    }

    /// The saved secrets, when the file is the user's own (a file others can read is not used).
    fn read_secrets(&self, name: &str) -> BTreeMap<String, String> {
        // Secrets wrapped on another machine are to be entered again, as missing ones are.
        crate::secret_file::read(&self.secrets_path(name))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write_secrets(
        &self,
        name: &str,
        secrets: &BTreeMap<String, String>,
    ) -> Result<(), Response> {
        let path = self.secrets_path(name);
        let write = || -> std::io::Result<()> {
            if secrets.is_empty() {
                return match fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                };
            }
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            let bytes = serde_json::to_vec(secrets).map_err(std::io::Error::other)?;
            crate::secret_file::write(&path, &bytes)
                .map_err(|e| std::io::Error::other(e.to_string()))
        };
        write().map_err(|e| {
            bad(
                500,
                "PROVIDER_STORE_UNAVAILABLE",
                &format!("{}: {e}", path.display()),
            )
        })
    }

    fn read_saved(&self, name: &str) -> Saved {
        qrp_data::fsys::read_replaced(&self.state_path(name))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write_saved(&self, name: &str, saved: &Saved) -> Result<(), Response> {
        let path = self.state_path(name);
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            let bytes = serde_json::to_vec_pretty(saved).map_err(std::io::Error::other)?;
            crate::home::replace_file(&path, &bytes, 0o666)
                .map_err(|e| std::io::Error::other(e.to_string()))
        };
        write().map_err(|e| {
            bad(
                500,
                "PROVIDER_STORE_UNAVAILABLE",
                &format!("{}: {e}", path.display()),
            )
        })
    }

    /// Looks for `provider.json` again (starts and connects nothing new except what is
    /// approved). Returns the names found for the first time.
    ///
    /// The files a person placed are read before the bundled ones, so a bundled declaration
    /// with the same name is reported in `issues` and never takes the place of the one placed
    /// by hand: an update of the release does not silently swap a provider that runs.
    pub fn rescan(&self) -> Vec<String> {
        let mut found: Vec<(Origin, PathBuf, Loaded)> = Vec::new();
        let mut issues = Vec::new();
        for (origin, root) in [
            (Origin::User, self.data_root.join("providers")),
            (Origin::Bundled, self.bundled.clone()),
        ] {
            let mut dirs: Vec<PathBuf> = fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("provider.json").is_file())
                .collect();
            dirs.sort();
            for dir in dirs {
                let file = dir.join("provider.json");
                match Manifest::load(&file) {
                    Ok(loaded)
                        if found
                            .iter()
                            .any(|(_, _, l)| l.manifest.name == loaded.manifest.name) =>
                    {
                        let message = if origin == Origin::Bundled {
                            format!(
                                "the name {:?} is already used by a provider.json placed under the data root; that one is used, not this bundled one",
                                loaded.manifest.name
                            )
                        } else {
                            format!(
                                "the name {:?} is already used by another provider.json",
                                loaded.manifest.name
                            )
                        };
                        issues
                            .push(json!({"path": file.display().to_string(), "message": message}));
                    }
                    Ok(loaded) => found.push((origin, dir, loaded)),
                    Err(e) => {
                        issues.push(json!({"path": file.display().to_string(), "message": e.0}))
                    }
                }
            }
        }
        *lock(&self.issues) = issues;
        let mut entries = lock(&self.state);
        entries.retain(|name, entry| {
            found.iter().any(|(_, dir, l)| {
                l.manifest.name == *name
                    && l.fingerprint == entry.loaded.fingerprint
                    && *dir == entry.dir
            })
        });
        let mut new_names = Vec::new();
        for (origin, dir, loaded) in found {
            let name = loaded.manifest.name.clone();
            if entries.contains_key(&name) {
                continue;
            }
            let known_before = self.state_path(&name).exists();
            let saved = self.carried_over(&name, origin, &loaded, self.read_saved(&name));
            let secrets = self.read_secrets(&name);
            let secrets_locked = crate::secret_file::locked(&self.secrets_path(&name));
            let secrets_not_private =
                crate::private::is_private(&self.secrets_path(&name)).is_ok_and(|own| !own);
            let manager = Arc::new(Manager::new(
                loaded.manifest.clone(),
                Options {
                    stage: self.stage_of(&name),
                    beside_qrp: origin == Origin::Bundled,
                    ..self.options.clone()
                },
                Config {
                    place: Some(self.data_root.join("providers").join(&name)),
                    ..self.config.clone()
                },
            ));
            let entry = Entry {
                origin,
                dir,
                loaded,
                manager,
                saved,
                secrets,
                secrets_locked,
                secrets_not_private,
                last_check: None,
                last_spec: None,
            };
            self.listen_if_confirmed(&name, &entry);
            self.start_if_ready(&entry);
            if !known_before {
                new_names.push(name.clone());
            }
            entries.insert(name, entry);
        }
        new_names
    }

    /// The approval of a bundled provider goes over to its new version when nothing but the
    /// version changed in the declaration (the user 2026-12-01): what
    /// the provider is allowed (how it is started, what it is given, what is installed for
    /// it) is what was approved, and the program itself came with the release the person
    /// installed. Said in one line of the log, and kept in the state. A provider the user
    /// placed, a declaration that differs in anything else, and an approval from before the
    /// scope was kept stay `CHANGED` until approved by hand.
    fn carried_over(&self, name: &str, origin: Origin, loaded: &Loaded, saved: Saved) -> Saved {
        let Some(approved) = &saved.approved else {
            return saved;
        };
        if origin != Origin::Bundled
            || approved.fingerprint == loaded.fingerprint
            || approved.scope.as_deref() != Some(loaded.scope.as_str())
        {
            return saved;
        }
        let mut carried = saved.clone();
        carried.approved = Some(Approved {
            fingerprint: loaded.fingerprint.clone(),
            at: approved.at.clone(),
            scope: approved.scope.clone(),
            version: Some(loaded.manifest.version.clone()),
            carried: Some(Carried {
                from_version: approved.version.clone(),
                from_fingerprint: approved.fingerprint.clone(),
                at: format_rfc3339_utc(now_unix()),
            }),
        });
        // What was installed for the declaration is what this one asks for too.
        if let Some(record) = &mut carried.install
            && record.declaration == approved.fingerprint
        {
            record.declaration = loaded.fingerprint.clone();
        }
        if self.write_saved(name, &carried).is_err() {
            return saved;
        }
        eprintln!(
            "{}",
            json!({"event": "provider_approval_carried", "provider": name,
                "from_version": approved.version, "version": loaded.manifest.version,
                "approved_at": approved.at})
        );
        carried
    }

    fn approval(entry: &Entry) -> &'static str {
        match &entry.saved.approved {
            None => "UNAPPROVED",
            Some(a) if a.fingerprint == entry.loaded.fingerprint => "APPROVED",
            Some(_) => "CHANGED",
        }
    }

    fn missing_params(entry: &Entry) -> Vec<String> {
        entry
            .loaded
            .manifest
            .params
            .iter()
            .filter(|p| {
                p.required()
                    && !entry.saved.values.contains_key(&p.name)
                    && !entry.secrets.contains_key(&p.name)
            })
            .map(|p| p.name.clone())
            .collect()
    }

    /// Whether the declared `install` was done for the declaration that is approved now, and every
    /// step was fine. `None` when the provider declares no `install`.
    fn prepared(entry: &Entry) -> Option<bool> {
        if entry.loaded.manifest.install.is_empty() {
            return None;
        }
        Some(match &entry.saved.install {
            Some(record) => {
                record.declaration == entry.loaded.fingerprint
                    && Self::approval(entry) == "APPROVED"
                    && record.steps.iter().all(|step| step.ok)
            }
            None => false,
        })
    }

    /// A provider whose declaration says its values are invented (`synthetic`) is connected to
    /// only under a showcase's data root (the mark `SHOWCASE`) or in the place of the install's
    /// demo (the hub of demo_synth.rs): what it streams is written down as live bars, and must
    /// never stand beside a real market's.
    fn may_connect(&self, entry: &Entry) -> bool {
        !entry.loaded.manifest.synthetic || crate::demo::synthetic_place(&self.data_root)
    }

    /// Takes the bundled synthetic provider `name` as approved and starts it, in the place of
    /// the install's demo alone (the user 2026-12-16: it needs no approval by hand there). A
    /// provider that is not synthetic, not bundled, or found by a hub of any other data root
    /// is left as it is: false.
    pub(crate) fn adopt_synthetic(&self, name: &str) -> bool {
        if !(crate::demo::is_place(&self.data_root)
            || crate::fx_synthetic::is_place(&self.data_root))
        {
            return false;
        }
        let mut entries = lock(&self.state);
        let Some(entry) = entries.get_mut(name) else {
            return false;
        };
        if entry.origin != Origin::Bundled || !entry.loaded.manifest.synthetic {
            return false;
        }
        if Self::approval(entry) != "APPROVED" {
            let mut saved = entry.saved.clone();
            saved.approved = Some(Approved {
                fingerprint: entry.loaded.fingerprint.clone(),
                at: format_rfc3339_utc(now_unix()),
                scope: Some(entry.loaded.scope.clone()),
                version: Some(entry.loaded.manifest.version.clone()),
                carried: None,
            });
            if self.write_saved(name, &saved).is_err() {
                return false;
            }
            entry.saved = saved;
        }
        self.start_if_ready(entry);
        true
    }

    /// Starts the connection of an approved provider whose required settings are all given (and
    /// whose declared `install` was done).
    fn start_if_ready(&self, entry: &Entry) {
        if self.may_connect(entry)
            && Self::approval(entry) == "APPROVED"
            && Self::missing_params(entry).is_empty()
            && Self::prepared(entry) != Some(false)
        {
            entry.manager.start(Self::start_values(entry));
        }
    }

    /// The settings a connection is made with: the saved values and the saved secrets.
    fn start_values(entry: &Entry) -> BTreeMap<String, String> {
        let mut values = entry.saved.values.clone();
        values.extend(entry.secrets.clone());
        values
    }

    fn item(&self, entry: &mut Entry, name: &str) -> Value {
        let connectable = self.may_connect(entry);
        let manifest = &entry.loaded.manifest;
        let approval = Self::approval(entry);
        let status = entry.manager.status();
        if let Some(session) = entry.manager.session() {
            entry.last_spec = Some(session.spec());
        }
        let launch = match &manifest.transport {
            Transport::Stdio => json!({"mode": "spawn", "command": manifest.command_template()}),
            Transport::Uds { path } => json!({"mode": "attach",
                "endpoint": {"kind": "uds", "path": path.display().to_string()}}),
        };
        let missing = Self::missing_params(entry);
        let time = |unix: i64| format_rfc3339_utc(unix);
        let prepared = Self::prepared(entry);
        let connection = if approval == "APPROVED" && missing.is_empty() && prepared != Some(false)
        {
            let mut c = json!({"state": status.state.as_str(), "since": time(status.since)});
            let o = c.as_object_mut().expect("object");
            if let Some(at) = status.last_rx_at {
                o.insert("last_rx_at".into(), json!(time(at)));
            }
            if let Some(reason) = &status.reason {
                o.insert(
                    "reason".into(),
                    json!({"code": reason.code, "message": reason.message}),
                );
                o.insert("needs_human".into(), json!(status.needs_human));
                o.insert("retryable".into(), json!(status.retryable));
            }
            if let Some(v) = status.protocol {
                o.insert("protocol".into(), json!(v.to_string()));
            }
            if let Some(i) = &status.instance {
                o.insert(
                    "instance".into(),
                    json!({"id": i.id, "started_at": i.started_at}),
                );
            }
            if let Some(skew) = status.clock_skew_s {
                o.insert("clock_skew_s".into(), json!(skew));
            }
            if !status.layers.is_empty() {
                let layers: BTreeMap<String, Value> = status
                    .layers
                    .iter()
                    .map(|(k, l)| {
                        (
                            k.to_string(),
                            json!({"up": l.up, "since": l.since, "reason": l.reason,
                        "planned": l.planned, "needs_human": l.needs_human}),
                        )
                    })
                    .collect();
                o.insert("layers".into(), json!(layers));
            }
            c
        } else {
            // Not approved, changed, or waiting for a required setting: nothing is started.
            let mut c = json!({"state": State::Disabled.as_str(), "since": time(status.since)});
            if approval == "APPROVED" && !missing.is_empty() {
                c["reason"] = json!({"code": "PARAM_REQUIRED",
                    "message": format!("接続先の設定が足りません: {}", missing.join(", "))});
            } else if approval == "APPROVED" {
                c["reason"] = json!({"code": "NOT_PREPARED",
                    "message": "準備(install)が済んでいません"});
            }
            c
        };
        let spec = entry.last_spec.as_ref().map(|spec| {
            json!({
                "capabilities": spec["features"].as_object().map(|m| m.keys().collect::<Vec<_>>()).unwrap_or_default(),
                "markets": spec["markets"].as_object().map(|m| m.keys().collect::<Vec<_>>()).unwrap_or_default(),
                "connection": spec.get("connection").cloned().unwrap_or(Value::Null),
                "terms": spec.get("terms").cloned().unwrap_or(Value::Null),
                "limits": spec.get("limits").cloned().unwrap_or(Value::Null),
            })
        });
        let params: Vec<Value> = manifest
            .params
            .iter()
            .map(|p| {
                let mut v = json!({"name": p.name, "label": p.label(), "kind": p.kind(),
                    "required": p.required(), "default": p.default});
                if p.optional {
                    v["optional"] = json!(true);
                }
                if !p.choices.is_empty() {
                    v["choices"] = json!(p.choices);
                }
                v
            })
            .collect();
        json!({
            "name": name,
            "origin": entry.origin.as_str(),
            "version": manifest.version,
            "protocol": {"min": manifest.protocol.min.to_string(), "max": manifest.protocol.max.to_string()},
            "approval": approval,
            "fingerprint": entry.loaded.fingerprint,
            "approved_fingerprint": entry.saved.approved.as_ref().map(|a| a.fingerprint.clone()),
            // The approval came over from the version before (null when approved by hand).
            "approval_carried": entry.saved.approved.as_ref().and_then(|a| a.carried.as_ref())
                .map(|c| json!({"from_version": c.from_version, "at": c.at})),
            "launch": launch,
            "prepared": prepared,
            "install": entry.saved.install,
            // 承認画面に出す準備と起動の中身(宣言がなければ null)。
            "plan": manifest.plan(),
            "needs": manifest.needs,
            // What the declaration says it talks to (null: it does not say). Not enforced.
            "hosts": manifest.hosts,
            // The declaration says its values are invented; `connectable` is false outside a
            // showcase's data root.
            "synthetic": manifest.synthetic,
            "connectable": connectable,
            "spec": spec,
            // QRP has not verified any provider on a real account.
            "verified_on_real_account": false,
            "params": params,
            "values": entry.saved.values,
            // Which secrets are saved (never their values).
            "secrets": manifest.secret_names().into_iter()
                .map(|n| (n.to_string(), json!(entry.secrets.contains_key(n))))
                .collect::<serde_json::Map<String, Value>>(),
            // The secrets are kept, and wrapped with a key this machine does not hold (a data
            // root brought from another machine): they are to be entered again.
            "secrets_locked": entry.secrets_locked,
            // The secrets are kept in a file others than the user can read, which is not
            // used: they are to be entered again (the file is then written the user's own).
            "secrets_not_private": entry.secrets_not_private,
            "missing_params": missing,
            "connection": connection,
            "last_check": entry.last_check,
        })
    }

    fn list(&self) -> Value {
        let mut entries = lock(&self.state);
        let providers: Vec<Value> = entries
            .iter_mut()
            .map(|(name, entry)| self.item(entry, name))
            .collect();
        json!({"providers": providers, "issues": *lock(&self.issues)})
    }

    fn one(&self, name: &str) -> Answer {
        let mut entries = lock(&self.state);
        let entry = entries
            .get_mut(name)
            .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
        Ok(Response::json(200, &self.item(entry, name)))
    }

    fn approve(&self, name: &str, body: &Value) -> Answer {
        if body["human_confirmed"] != Value::Bool(true) {
            return Err(bad(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です",
            ));
        }
        {
            let mut entries = lock(&self.state);
            let entry = entries
                .get_mut(name)
                .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
            if body["fingerprint"].as_str() != Some(entry.loaded.fingerprint.as_str()) {
                return Err(bad(
                    409,
                    "PROVIDER_FINGERPRINT_STALE",
                    "承認の画面を開いてから、provider.json が変わりました。もう一度読んでください",
                ));
            }
            let mut saved = entry.saved.clone();
            saved.approved = Some(Approved {
                fingerprint: entry.loaded.fingerprint.clone(),
                at: format_rfc3339_utc(now_unix()),
                scope: Some(entry.loaded.scope.clone()),
                version: Some(entry.loaded.manifest.version.clone()),
                carried: None,
            });
            self.write_saved(name, &saved)?;
            entry.saved = saved;
            self.start_if_ready(entry);
        }
        self.one(name)
    }

    fn settings(&self, name: &str, body: &Value) -> Answer {
        let mut entries = lock(&self.state);
        let entry = entries
            .get_mut(name)
            .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
        if Self::approval(entry) != "APPROVED" {
            return Err(bad(
                409,
                "PROVIDER_NOT_APPROVED",
                "承認してから接続先を保存してください",
            ));
        }
        let invalid = |param: &str, message: &str| {
            Response::json(
                400,
                &json!({"error": {"code": "PROVIDER_PARAM_INVALID", "message": message,
                    "details": {"param": param, "message": message}}}),
            )
        };
        let given = body["values"]
            .as_object()
            .ok_or_else(|| bad(400, "INVALID_BODY", "values must be an object"))?;
        let params = &entry.loaded.manifest.params;
        if let Some(unknown) = given.keys().find(|k| !params.iter().any(|p| &p.name == *k)) {
            return Err(invalid(unknown, "宣言にない項目です"));
        }
        let mut values = BTreeMap::new();
        let mut secrets = entry.secrets.clone();
        for param in params {
            if param.is_secret() {
                // Left out: kept as saved. null: removed. A text: saved (never sent back).
                match given.get(&param.name) {
                    None => {}
                    Some(Value::Null) => {
                        secrets.remove(&param.name);
                    }
                    Some(Value::String(s)) if !s.trim().is_empty() => {
                        let text = s.trim();
                        param.check(text).map_err(|m| invalid(&param.name, &m))?;
                        secrets.insert(param.name.clone(), text.to_owned());
                    }
                    Some(_) => return Err(invalid(&param.name, "文字列で渡してください")),
                }
                if param.required() && !secrets.contains_key(&param.name) {
                    return Err(invalid(&param.name, "値が必要です"));
                }
                continue;
            }
            let text = match given.get(&param.name) {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.trim().to_owned()),
                Some(Value::Number(n)) => Some(n.to_string()),
                Some(_) => return Err(invalid(&param.name, "文字列で渡してください")),
            }
            .filter(|s| !s.is_empty());
            match text {
                Some(text) => {
                    param.check(&text).map_err(|m| invalid(&param.name, &m))?;
                    values.insert(param.name.clone(), text);
                }
                None if param.required() => return Err(invalid(&param.name, "値が必要です")),
                None => {}
            }
        }
        if secrets != entry.secrets {
            self.write_secrets(name, &secrets)?;
            entry.secrets = secrets;
            entry.secrets_locked = false;
            entry.secrets_not_private = false;
        }
        let mut saved = entry.saved.clone();
        saved.values = values;
        self.write_saved(name, &saved)?;
        entry.saved = saved;
        // A saved target takes effect now: the connection is made again with it.
        self.start_if_ready(entry);
        Ok(Response::json(200, &self.item(entry, name)))
    }

    /// The connection of a provider that is approved and READY, for a read.
    fn ready_session(&self, name: &str) -> Result<Arc<Session>, Response> {
        let entries = lock(&self.state);
        let entry = entries
            .get(name)
            .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
        if Self::approval(entry) != "APPROVED" {
            return Err(bad(
                409,
                "PROVIDER_NOT_APPROVED",
                "承認してから読んでください",
            ));
        }
        entry.manager.session().ok_or_else(|| {
            let status = entry.manager.status();
            Response::json(
                409,
                &json!({"error": {"code": "PROVIDER_NOT_READY",
                    "message": "このプロバイダーは今、接続中ではありません",
                    "details": {"state": status.state.as_str()}}}),
            )
        })
    }

    /// [`Hub::ready_session`] for a call that reads or orders on an account: refused with the
    /// reason `NO_ACCOUNT_CONNECTION` when the provider's spec has no feature of an account
    /// at all (a connection for the market data alone, which needs no key), so that the screen
    /// and the tools say why, and nothing is asked of a connection that cannot answer. A
    /// provider that has some of them is not judged here: what it lacks is its own answer.
    fn account_session(&self, name: &str) -> Result<Arc<Session>, Response> {
        let session = self.ready_session(name)?;
        if has_account_features(&session.spec()) {
            Ok(session)
        } else {
            Err(no_account_connection(name))
        }
    }

    /// Takes up what the accounts bound to `name` now allow: after an account is bound or
    /// its stage changed, the provider's connection says hello again with the stage they
    /// give ([`Manager::restage`]; a provider that is not started says it when it is).
    /// Before 2026-12-18 the stage was fixed when the Service started, and the first order of
    /// an account just bound at stage 2 was refused (`READ_ONLY_STAGE`) until a restart.
    pub(crate) fn restage(&self, name: &str) {
        let stage = self.stage_of(name);
        if let Some(entry) = lock(&self.state).get(name) {
            entry.manager.restage(stage);
        }
    }

    /// The stage a provider's connection says hello with: the furthest any QRP account bound
    /// to it may go (1, reading, when none orders).
    fn stage_of(&self, name: &str) -> u8 {
        qrp_strategy::live::AccountStore::new(&self.data_root)
            .list()
            .unwrap_or_default()
            .iter()
            .filter_map(|account| match account {
                qrp_strategy::live::Account::Bound(a) if a.provider == name => Some(a.stage),
                _ => None,
            })
            .fold(self.options.stage, u8::max)
    }

    /// What the provider declares (its `spec`), while it is connected.
    pub(crate) fn spec_of(&self, name: &str) -> Result<Value, Response> {
        Ok(self.ready_session(name)?.spec())
    }

    /// One call to a connected provider; the outer error is "not connected".
    pub(crate) fn call(
        &self,
        name: &str,
        method: &str,
        params: &Value,
    ) -> Result<Result<Value, CallError>, Response> {
        let session = if is_account_method(method) {
            self.account_session(name)?
        } else {
            self.ready_session(name)?
        };
        Ok(session.call(method, params))
    }

    /// The account rules a provider declares in its spec (`account_rules`, provider.md §3.5):
    /// `None` when `name` is no provider, why not when it is not approved, was never
    /// connected, or declares something that cannot be read. A provider that declares none
    /// answers empty rules. Reads the spec already held (the connected session's, or the last
    /// one seen); nothing is asked of the provider.
    pub fn account_rules(
        &self,
        name: &str,
    ) -> Option<Result<qrp_strategy::providers::AccountRules, String>> {
        let state = lock(&self.state);
        let entry = state.get(name)?;
        if Self::approval(entry) != "APPROVED" {
            return Some(Err(format!(
                "プロバイダー {name} は承認されていないので、口座の決まり（account_rules）を取れません"
            )));
        }
        let spec = entry
            .manager
            .session()
            .map(|session| session.spec())
            .or_else(|| entry.last_spec.clone());
        let Some(spec) = spec else {
            return Some(Err(format!(
                "プロバイダー {name} はまだつながったことがないので、口座の決まり（account_rules）を取れません"
            )));
        };
        Some(match spec.get("account_rules") {
            None | Some(Value::Null) => Ok(Default::default()),
            Some(rules) => serde_json::from_value(rules.clone()).map_err(|_| {
                format!(
                    "プロバイダー {name} の宣言 account_rules が読めません（provider.md §3.5 の形と違います）"
                )
            }),
        })
    }

    /// `market.snapshot` of the currency pairs (the latest BID and ASK), from the first approved,
    /// connected provider that grants it for the market `FX`: its name and answer. Nothing is
    /// stored. 404 `FX_QUOTES_UNAVAILABLE` when no provider grants it.
    pub fn fx_quotes(&self) -> Result<(String, Value), Response> {
        let sessions: Vec<(String, Arc<Session>)> = lock(&self.state)
            .iter()
            .filter(|(_, entry)| Self::approval(entry) == "APPROVED")
            .filter_map(|(name, entry)| entry.manager.session().map(|s| (name.clone(), s)))
            .collect();
        let Some((name, session)) = sessions.into_iter().find(|(_, session)| {
            session.spec()["markets"]["FX"]["market.snapshot"]["access"] == "GRANTED"
        }) else {
            return Err(bad(
                404,
                "FX_QUOTES_UNAVAILABLE",
                "為替の今のレート(market.snapshot)を返すプロバイダーが、承認・接続されていません",
            ));
        };
        let answer = session
            .call("market.snapshot", &json!({}))
            .map_err(call_failed)?;
        Ok((name, answer))
    }

    /// `accounts.list`: the accounts the provider can see (the fields the spec names), or `None`
    /// when the provider does not list them (only its default account can be read).
    pub fn listing(&self, name: &str) -> Result<Option<(Vec<Value>, Value)>, Response> {
        let session = self.account_session(name)?;
        if session.spec()["features"].get("accounts.list").is_none() {
            return Ok(None);
        }
        let answer = session
            .call("accounts.list", &json!({}))
            .map_err(call_failed)?;
        let rows: Vec<Value> = answer["accounts"]
            .as_array()
            .map(|rows| rows.iter().map(|row| pick(row, ACCOUNT_FIELDS)).collect())
            .unwrap_or_default();
        let as_of = answer
            .get("as_of")
            .cloned()
            .unwrap_or_else(|| json!(format_rfc3339_utc(now_unix())));
        Ok(Some((rows, as_of)))
    }

    /// `accounts.list` for the screen. Reads and stores nothing.
    fn accounts(&self, name: &str, body: &Value) -> Answer {
        confirmed(body)?;
        Ok(match self.listing(name)? {
            None => Response::json(
                200,
                &json!({"supported": false, "accounts": [], "as_of": format_rfc3339_utc(now_unix())}),
            ),
            Some((rows, as_of)) => Response::json(
                200,
                &json!({"supported": true, "accounts": rows, "as_of": as_of}),
            ),
        })
    }

    /// `account.balance` and `account.positions` of one account and currency. Reads and stores nothing.
    pub fn read(&self, name: &str, body: &Value) -> Answer {
        confirmed(body)?;
        let session = self.account_session(name)?;
        let mut params = json!({});
        if let Some(account) = body.get("account").filter(|a| !a.is_null()) {
            let account = account
                .as_str()
                .filter(|a| !a.is_empty() && a.len() <= 200)
                .ok_or_else(|| bad(400, "INVALID_BODY", "account must be a string"))?;
            params["account"] = json!(account);
        }
        let currency = match body.get("currency") {
            None | Some(Value::Null) => None,
            Some(Value::String(c)) if c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()) => {
                Some(c.as_str())
            }
            Some(_) => {
                return Err(bad(
                    400,
                    "INVALID_BODY",
                    "currency must be an ISO 4217 code",
                ));
            }
        };
        let balance = session
            .call("account.balance", &params)
            .map_err(call_failed)?;
        let positions = session
            .call("account.positions", &params)
            .map_err(call_failed)?;
        let entries: Vec<&Value> = balance["balances"]
            .as_array()
            .map(|b| b.iter().collect())
            .unwrap_or_default();
        let entry = entries
            .iter()
            .find(|e| currency.is_none_or(|c| e["currency"].as_str() == Some(c)))
            .copied();
        let rows: Vec<Value> = positions["positions"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter(|row| currency.is_none_or(|c| row["currency"].as_str() == Some(c)))
                    .map(|row| pick(row, POSITION_FIELDS))
                    .collect()
            })
            .unwrap_or_default();
        let mut out = serde_json::Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value.filter(|v| !v.is_null()) {
                out.insert(key.to_owned(), value);
            }
        };
        put(
            "currency",
            entry
                .and_then(|e| e["currency"].as_str())
                .or(currency)
                .map(|c| json!(c)),
        );
        put("balance", entry.map(|e| pick(e, BALANCE_FIELDS)));
        put(
            "positions_unavailable",
            positions.get("unavailable").cloned(),
        );
        put("as_of", balance.get("as_of").cloned());
        put("positions_as_of", positions.get("as_of").cloned());
        put("method", balance.get("method").cloned());
        out.insert("positions".into(), Value::Array(rows));
        Ok(Response::json(200, &Value::Object(out)))
    }

    /// The history a provider declares (provider.md §3.3). Without `id`: the datasets, each
    /// with the relation it goes to or why it is not used. With `market`, `id` and `symbol`:
    /// the plan of the period (read only). With `fetch: true` and `human_confirmed: true`:
    /// one batch of the fetch into the Data Plane; the caller repeats it until `done`.
    pub(crate) fn history(&self, name: &str, body: &Value) -> Answer {
        self.history_as(name, body, false)
    }

    /// [`Hub::history`]; `following` for the fetch of every minute (fx_follow.rs), whose new
    /// bars the pair's signals look at before the other work (fx_watch.rs).
    pub(crate) fn history_as(&self, name: &str, body: &Value, following: bool) -> Answer {
        let session = self.ready_session(name)?;
        let spec = session.spec();
        if body.get("id").is_none() {
            return Ok(Response::json(200, &provider_history::listing(&spec)));
        }
        let refuse =
            |(status, code, message): provider_history::Refusal| bad(status, code, &message);
        let request = Request::read(body).map_err(refuse)?;
        let key = request.key();
        let state = lock(&self.state)
            .get(name)
            .and_then(|entry| entry.saved.history.get(&key).cloned())
            .unwrap_or_default();
        let cursor = state.through.as_deref().and_then(parse_rfc3339_utc);
        let now = now_unix();
        let resolved = provider_history::resolve(
            &spec,
            &request,
            cursor,
            now,
            crate::fx_synthetic::is_place(&self.data_root),
        )
        .map_err(refuse)?;
        let plane = qrp_data::DataPlane::new(&self.data_root);
        let data = |error: String| bad(500, "DATA_PLANE_UNAVAILABLE", &error);
        let confirmed_before = match (&resolved.dataset.storable, &state.terms_confirmed) {
            (Storable::Conditional(conditions), Some(record)) => &record.conditions == conditions,
            _ => false,
        };
        if body["fetch"] != Value::Bool(true) {
            let view = plane.open_view().map_err(|e| data(e.to_string()))?;
            let mut plan = resolved.plan(&view, request.symbol);
            plan["terms_confirmed"] = json!(confirmed_before);
            return Ok(Response::json(200, &plan));
        }
        confirmed(body)?;
        let confirmation = terms(&resolved.dataset.storable, confirmed_before, body, now)?;
        let fetched = std::time::Instant::now();
        let log = |line: Value| {
            if crate::fx_watch::known_pair(request.symbol).is_some() {
                crate::fx_view::fx_log(&self.data_root, line);
            } else {
                eprintln!("{line}");
            }
        };
        let batch = match provider_history::fetch(&session, &plane, &resolved, request.symbol, now)
        {
            Ok(batch) => batch,
            Err(Failed { at, why }) => {
                let response = match why {
                    Failure::Call(error) => call_failed(error),
                    Failure::BadAnswer(what) => bad(502, "PROVIDER_BAD_ANSWER", &what),
                    Failure::Data(error) => data(error),
                };
                // A failed batch leaves a line too (the code and the message of the answer,
                // no values): else a fetch that stops shows only its last good batch.
                let body: Value = serde_json::from_slice(&response.body).unwrap_or_default();
                log(json!({
                    "event": "provider_history", "provider": name,
                    "dataset": resolved.dataset.id, "symbol": request.symbol,
                    "elapsed_ms": fetched.elapsed().as_millis() as u64,
                    "from": format_rfc3339_utc(resolved.from), "failed_at": format_rfc3339_utc(at),
                    "failed": body["error"]["code"], "message": body["error"]["message"],
                    "status": response.status,
                }));
                return Err(response);
            }
        };
        // One line per batch: what was asked and what came in (counts and times, no values).
        // `behind_ms`: from the last minute stored (the batch's `through`) to now.
        let line = json!({
            "event": "provider_history", "provider": name, "dataset": resolved.dataset.id,
            "symbol": request.symbol, "elapsed_ms": fetched.elapsed().as_millis() as u64,
            "calls": batch.answer["calls"], "rows": batch.answer["rows"],
            "ask_below_bid": batch.answer["ask_below_bid"], "view": batch.answer["view"],
            "through": batch.answer["through"], "done": batch.answer["done"],
            "waiting_final": batch.answer["waiting_final"],
            "behind_ms": (now - batch.through) * 1000,
        });
        log(line);
        // The first real data of a person who fetches no Japanese equities: the screens stop
        // reading the synthetic demo (runtime.md §1.6).
        if batch.answer["view"].is_number() {
            crate::demo::finish_after_fx_bars(
                &self.data_root,
                crate::fetch::credential(&self.data_root).is_ok(),
            );
        }
        // New currency bars: the pair's signals, when on, look at them (on their own thread,
        // so that the fetch's answer does not wait). Nothing is ordered.
        if batch.answer["view"].is_number()
            && let Some(pair) = crate::fx_watch::known_pair(request.symbol)
            && let Some(previews) = self.previews.clone()
        {
            let data_root = self.data_root.clone();
            std::thread::spawn(move || {
                // The view just published is opened for the signals before any of them
                // looks, whether or not this pair has one.
                crate::fx_watch::view_published(&data_root);
                crate::fx_watch::bars_arrived(&data_root, &previews, pair, following)
            });
        }
        // New crypto bars: the symbol's signals, when on, look at them in the same way.
        if batch.answer["view"].is_number()
            && let Some(symbol) = crate::crypto_watch::known_symbol(request.symbol)
            && let Some(previews) = self.previews.clone()
        {
            let data_root = self.data_root.clone();
            std::thread::spawn(move || {
                crate::crypto_watch::bars_arrived(&data_root, &previews, symbol)
            });
        }
        let mut entries = lock(&self.state);
        let mut listen = None;
        if let Some(entry) = entries.get_mut(name) {
            let listened = self.listened_market(entry).is_some();
            let state = entry.saved.history.entry(key).or_default();
            // A period asked by hand behind the cursor (a re-fetch) does not move it back.
            if request.from.is_none() || cursor.is_none_or(|reached| batch.through > reached) {
                state.through = Some(format_rfc3339_utc(batch.through));
            }
            if confirmation.is_some() {
                state.terms_confirmed = confirmation;
            }
            self.write_saved(name, &entry.saved)?;
            // The first currency history whose terms were confirmed: the live rates are
            // listened to from now (as they are from the Service's start once confirmed),
            // without a restart.
            if !listened
                && let (Some(market), Some(listener)) =
                    (self.listened_market(entry), self.listener_for(name, entry))
            {
                listen = Some((Arc::clone(&entry.manager), listener, market));
            }
        }
        drop(entries);
        // After the lock is let go, as in `with_receivers`. The manager is connected (it has just
        // fetched), so its `ready` subscribes on a thread of its own.
        match listen {
            Some((manager, listener, "FX")) => {
                manager.listen(listener);
                let line = json!({
                    "event": "fx_live_listen",
                    "provider": name,
                    "because": "terms_confirmed",
                });
                crate::fx_view::fx_log(&self.data_root, line);
            }
            Some((manager, listener, _)) => {
                manager.listen(listener);
                eprintln!("crypto ticks: {name}: listened to (terms_confirmed)");
            }
            None => {}
        }
        Ok(Response::json(200, &batch.answer))
    }

    /// The data a provider declares outside the markets (provider.md §3.4, §4.8). Without
    /// `id`: the datasets, each with the declared relation it becomes or why it is not used.
    /// With `id`: the plan (read only). With `fetch: true` and `human_confirmed: true`: one
    /// batch of `data.read` into the Data Plane; the caller repeats it until `done`. With
    /// `period_from` or `period_to`: that period is read again (the saved progress stays).
    pub(crate) fn data(&self, name: &str, body: &Value) -> Answer {
        use crate::provider_data;
        let session = self.ready_session(name)?;
        let spec = session.spec();
        if body.get("id").is_none() {
            return Ok(Response::json(200, &provider_data::listing(name, &spec)));
        }
        let refuse =
            |(status, code, message): provider_history::Refusal| bad(status, code, &message);
        let request = provider_data::Request::read(body).map_err(refuse)?;
        let resolved = provider_data::resolve(name, &spec, &request).map_err(refuse)?;
        let key = provider_data::key(&resolved.dataset);
        let state = lock(&self.state)
            .get(name)
            .and_then(|entry| entry.saved.data.get(&key).cloned())
            .unwrap_or_default();
        let progress = state.progress();
        let plane = qrp_data::DataPlane::new(&self.data_root);
        let data = |error: String| bad(500, "DATA_PLANE_UNAVAILABLE", &error);
        let confirmed_before = match (&resolved.dataset.storable, &state.terms_confirmed) {
            (Storable::Conditional(conditions), Some(record)) => &record.conditions == conditions,
            _ => false,
        };
        let sealing_off = resolved.declaration.sealed && !plane.sealed();
        if body["fetch"] != Value::Bool(true) {
            let view = plane.open_view().map_err(|e| data(e.to_string()))?;
            let mut plan = resolved.plan(&view, &progress);
            plan["terms_confirmed"] = json!(confirmed_before);
            plan["sealing_off"] = json!(sealing_off);
            return Ok(Response::json(200, &plan));
        }
        confirmed(body)?;
        let confirmation = terms(
            &resolved.dataset.storable,
            confirmed_before,
            body,
            now_unix(),
        )?;
        if sealing_off {
            // Before the provider is asked: nothing would be stored.
            return Err(bad(
                409,
                "SEALING_OFF",
                "このデータは暗号化して保存すると宣言されています。Data Plane の暗号化をオンにしてから取り込んでください",
            ));
        }
        let fetched_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros() as i64);
        let fetched = std::time::Instant::now();
        let batch = provider_data::fetch(&session, &plane, &resolved, &progress, fetched_at)
            .map_err(|failure| match failure {
                provider_data::Failure::Call(error) => call_failed(error),
                provider_data::Failure::BadAnswer(what) => bad(502, "PROVIDER_BAD_ANSWER", &what),
                provider_data::Failure::Refused(code) => bad(
                    409,
                    code,
                    "Data Plane がこの宣言か行を受け付けませんでした(何も入れていません)",
                ),
                provider_data::Failure::Data(error) => data(error),
            })?;
        // One line per batch: what was asked and what came in (counts and times, no values).
        eprintln!(
            "{}",
            json!({
                "event": "provider_data", "provider": name, "dataset": resolved.dataset.id,
                "relation": batch.answer["relation"],
                "elapsed_ms": fetched.elapsed().as_millis() as u64,
                "calls": batch.answer["calls"], "received": batch.answer["received"],
                "rows": batch.answer["rows"], "same": batch.answer["same"],
                "held": batch.answer["held"], "ordinary": batch.answer["ordinary"],
                "view": batch.answer["view"], "done": batch.answer["done"],
            })
        );
        let mut entries = lock(&self.state);
        if let Some(entry) = entries.get_mut(name)
            && (batch.progress.is_some() || confirmation.is_some())
        {
            let state = entry.saved.data.entry(key).or_default();
            if let Some(progress) = batch.progress {
                state.keep(progress);
            }
            if confirmation.is_some() {
                state.terms_confirmed = confirmation;
            }
            self.write_saved(name, &entry.saved)?;
        }
        drop(entries);
        Ok(Response::json(200, &batch.answer))
    }

    fn check(&self, name: &str) -> Answer {
        let manager = {
            let entries = lock(&self.state);
            let entry = entries
                .get(name)
                .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
            if Self::approval(entry) != "APPROVED" {
                return Err(bad(
                    409,
                    "PROVIDER_NOT_APPROVED",
                    "承認してから接続を確認してください",
                ));
            }
            if let Some(first) = Self::missing_params(entry).first() {
                return Err(Response::json(
                    400,
                    &json!({"error": {"code": "PROVIDER_PARAM_INVALID", "message": "接続先の設定が足りません",
                        "details": {"param": first, "message": "値が必要です"}}}),
                ));
            }
            Arc::clone(&entry.manager)
        };
        // The list is read every few seconds: the lock is not held while waiting for the provider.
        let report = manager.check();
        let mut entries = lock(&self.state);
        if let Some(entry) = entries.get_mut(name) {
            entry.last_check = Some(check_json(&report));
        }
        drop(entries);
        self.one(name)
    }

    /// `install` (provider.md §10.1): the declared steps, in order, for the approved declaration.
    /// A step that fails stops the rest, and is recorded.
    fn install(&self, name: &str, body: &Value) -> Answer {
        confirmed(body)?;
        let (manifest, from_dir, fingerprint, manager, values) = {
            let entries = lock(&self.state);
            let entry = entries
                .get(name)
                .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
            if Self::approval(entry) != "APPROVED" {
                return Err(bad(
                    409,
                    "PROVIDER_NOT_APPROVED",
                    "承認してから準備してください(承認の画面に出る取得する物と置く場所が、その許可です)",
                ));
            }
            (
                entry.loaded.manifest.clone(),
                entry.dir.clone(),
                entry.loaded.fingerprint.clone(),
                Arc::clone(&entry.manager),
                Self::start_values(entry),
            )
        };
        if manifest.install.is_empty() {
            return Err(bad(
                409,
                "PROVIDER_NO_INSTALL",
                "このプロバイダーは準備の手順(install)を宣言していません",
            ));
        }
        let place = self.data_root.join("providers").join(name);
        let app = place.join("app");
        let mut steps: Vec<StepResult> = Vec::new();
        for step in &manifest.install {
            let result = match step {
                InstallStep::Files { from, to } => {
                    match provider_install::copy_files(&from_dir.join(from), &app.join(to)) {
                        Ok(n) => (
                            true,
                            format!("{n} 個のファイルを {} へ置きました", app.display()),
                        ),
                        Err(e) => (false, e),
                    }
                }
                InstallStep::Check => {
                    let report = manager.check_started(values.clone());
                    let detail = report
                        .steps
                        .iter()
                        .map(|s| match &s.detail {
                            Some(d) => {
                                format!("{}: {}{d}", s.name, if s.ok { "" } else { "失敗 " })
                            }
                            None => format!("{}: {}", s.name, if s.ok { "ok" } else { "失敗" }),
                        })
                        .collect::<Vec<_>>()
                        .join(" / ");
                    (report.ok, detail)
                }
                InstallStep::Venv(spec) => {
                    match provider_install::make_venv(spec, &place, self.python.as_deref()) {
                        Ok(done) => (true, done),
                        Err(e) => (false, e),
                    }
                }
            };
            let kind = match step {
                InstallStep::Files { .. } => "files",
                InstallStep::Venv(_) => "venv",
                InstallStep::Check => "check",
            };
            let ok = result.0;
            steps.push(StepResult {
                kind: kind.to_owned(),
                ok,
                detail: result.1,
            });
            if !ok {
                break;
            }
        }
        {
            let mut entries = lock(&self.state);
            if let Some(entry) = entries.get_mut(name) {
                // A declaration that changed while the steps ran is not recorded as prepared.
                let mut saved = entry.saved.clone();
                saved.install = Some(InstallRecord {
                    declaration: fingerprint,
                    at: format_rfc3339_utc(now_unix()),
                    steps,
                });
                self.write_saved(name, &saved)?;
                entry.saved = saved;
                self.start_if_ready(entry);
            }
        }
        self.one(name)
    }

    /// `start`: connects an approved, prepared provider (a `launch` starts the provider when it is absent).
    fn start(&self, name: &str, body: &Value) -> Answer {
        confirmed(body)?;
        {
            let entries = lock(&self.state);
            let entry = entries
                .get(name)
                .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
            if Self::approval(entry) != "APPROVED" {
                return Err(bad(
                    409,
                    "PROVIDER_NOT_APPROVED",
                    "承認してから始めてください",
                ));
            }
            if let Some(first) = Self::missing_params(entry).first() {
                return Err(Response::json(
                    400,
                    &json!({"error": {"code": "PROVIDER_PARAM_INVALID", "message": "接続先の設定が足りません",
                        "details": {"param": first, "message": "値が必要です"}}}),
                ));
            }
            if Self::prepared(entry) == Some(false) {
                return Err(bad(
                    409,
                    "PROVIDER_NOT_PREPARED",
                    "準備(install)が済んでいません",
                ));
            }
            if !self.may_connect(entry) {
                return Err(bad(
                    409,
                    "PROVIDER_SYNTHETIC",
                    "合成の値を流すプロバイダーです。撮影用の合成データの data root でだけつなげます",
                ));
            }
            entry.manager.start(Self::start_values(entry));
        }
        self.one(name)
    }

    /// `stop`: closes the connection (a `shutdown` to the session) and does not connect again until
    /// `start`. A provider QRP started (`launch`, §10.1) is ended too, so that the next `start`
    /// launches the version placed now; one the user started themselves stays up.
    fn stop(&self, name: &str) -> Answer {
        {
            let entries = lock(&self.state);
            let entry = entries
                .get(name)
                .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
            entry.manager.stop();
        }
        self.one(name)
    }

    /// `doctor`: one line per item, each a fact found (`found`), not found (`missing`) or not
    /// known (`unknown`). Reads only; opens no connection of its own.
    fn doctor(&self, name: &str) -> Answer {
        let mut entries = lock(&self.state);
        let entry = entries
            .get_mut(name)
            .ok_or_else(|| bad(404, "PROVIDER_NOT_FOUND", "no such provider"))?;
        let status = entry.manager.status();
        if let Some(session) = entry.manager.session() {
            entry.last_spec = Some(session.spec());
        }
        let mut items: Vec<Value> = Vec::new();
        let mut add = |item: &str, result: &str, fact: String| {
            items.push(json!({"item": item, "result": result, "fact": fact}));
        };
        let approval = Self::approval(entry);
        match approval {
            "APPROVED" => add("承認", "found", "承認済みです".into()),
            "CHANGED" => add(
                "承認",
                "missing",
                "承認したあとに provider.json が変わりました".into(),
            ),
            _ => add("承認", "missing", "承認されていません".into()),
        }
        let missing = Self::missing_params(entry);
        if missing.is_empty() {
            add("接続先の設定", "found", "必要な項目がそろっています".into());
        } else {
            add(
                "接続先の設定",
                "missing",
                format!("足りない項目: {}", missing.join(", ")),
            );
        }
        if let Some(prepared) = Self::prepared(entry) {
            let fact = match (&entry.saved.install, prepared) {
                (_, true) => "準備済みです(承認した宣言のとおり)".to_owned(),
                (None, _) => "まだ準備していません".to_owned(),
                (Some(r), _) if r.declaration != entry.loaded.fingerprint => {
                    "準備したときの宣言と今の宣言が違います".to_owned()
                }
                (Some(r), _) => r
                    .steps
                    .iter()
                    .find(|s| !s.ok)
                    .map_or("承認が済んでいません".to_owned(), |s| {
                        format!("{} の手順が失敗しました: {}", s.kind, s.detail)
                    }),
            };
            add("準備", if prepared { "found" } else { "missing" }, fact);
        }
        if let Transport::Uds { path } = &entry.loaded.manifest.transport {
            if path.exists() {
                add(
                    "ソケット",
                    "found",
                    format!("{} があります", path.display()),
                );
            } else {
                add(
                    "ソケット",
                    "missing",
                    format!(
                        "{} がありません(プロバイダが起動していません)",
                        path.display()
                    ),
                );
            }
        }
        if approval == "APPROVED" && missing.is_empty() {
            let state = status.state.as_str();
            let reason = status
                .reason
                .as_ref()
                .map(|r| format!("({}: {})", r.code, r.message))
                .unwrap_or_default();
            if status.state == State::Ready {
                add("接続", "found", format!("{state}{reason}"));
            } else {
                add("接続", "missing", format!("{state}{reason}"));
            }
        } else {
            add(
                "接続",
                "unknown",
                "承認か設定がそろっていないので試していません".into(),
            );
        }
        match &entry.last_spec {
            Some(spec) => {
                let features = spec["features"].as_object().map_or(0, |m| m.len());
                add(
                    "宣言(spec)",
                    "found",
                    format!("つながったことがあり、機能は {features} 個宣言されています"),
                );
            }
            None => add(
                "宣言(spec)",
                "unknown",
                "まだつながっていないので分かりません".into(),
            ),
        }
        for (layer, l) in &status.layers {
            let fact = format!(
                "層{layer}: {}{}",
                if l.up {
                    "つながっています"
                } else {
                    "切れています"
                },
                l.reason
                    .as_ref()
                    .map(|r| format!("({r})"))
                    .unwrap_or_default()
            );
            add(
                "プロバイダが知らせた層",
                if l.up { "found" } else { "missing" },
                fact,
            );
        }
        Ok(Response::json(
            200,
            &json!({"name": name, "at": format_rfc3339_utc(now_unix()), "items": items}),
        ))
    }
}

/// What the screen is given of an account, a balance and a position: the fields the spec names.
/// A provider's extra fields stay behind (they are not shown as facts of the account).
const ACCOUNT_FIELDS: &[&str] = &[
    "account",
    "label",
    "env",
    "currencies",
    "base_currency",
    "trade_access",
    "kind",
    "sub_accounts",
    "identified",
    "account_settings",
    "unavailable",
];
const BALANCE_FIELDS: &[&str] = &["cash", "buying_power", "net_liquidation", "unavailable"];
const POSITION_FIELDS: &[&str] = &[
    "instrument",
    "quantity",
    "avg_price",
    "market_value",
    "currency",
    "kind",
];

/// The listed fields of an object that the provider gave (a missing field stays missing).
fn pick(row: &Value, fields: &[&str]) -> Value {
    let mut out = serde_json::Map::new();
    for field in fields {
        if let Some(value) = row.get(*field).filter(|v| !v.is_null()) {
            out.insert((*field).to_owned(), value.clone());
        }
    }
    Value::Object(out)
}

/// The user's confirmation of the conditions under which a dataset may be stored
/// (provider.md §9): nothing to confirm (`None`), a new confirmation to record, or the
/// refusal that says what is missing. QRP keeps the record and does not judge the conditions
/// met by itself.
fn terms(
    storable: &Storable,
    confirmed_before: bool,
    body: &Value,
    now: i64,
) -> Result<Option<TermsConfirmed>, Response> {
    match storable {
        Storable::Yes => Ok(None),
        Storable::Conditional(_) if confirmed_before => Ok(None),
        Storable::Conditional(conditions) => {
            if body["terms_confirmed"] != Value::Bool(true) {
                return Err(Response::json(
                    409,
                    &json!({"error": {"code": "TERMS_CONFIRMATION_REQUIRED",
                        "message": "保存の条件を確かめてから terms_confirmed: true を付けてください",
                        "details": {"conditions": conditions}}}),
                ));
            }
            Ok(Some(TermsConfirmed {
                at: format_rfc3339_utc(now),
                conditions: conditions.clone(),
            }))
        }
        Storable::No(value) => Err(bad(
            409,
            "TERMS_NOT_STORABLE",
            &format!("このデータの保存(terms.storable)は {value} と宣言されています"),
        )),
    }
}

/// The read calls ask `human_confirmed: true`, as the other calls that touch an account do.
fn confirmed(body: &Value) -> Result<(), Response> {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    Ok(())
}

/// The methods of the provider protocol that read or order on an account (provider.md §3.2):
/// `accounts.*`, `account.*`, `orders.*` and `fills.*`.
fn is_account_method(method: &str) -> bool {
    ["accounts.", "account.", "orders.", "fills."]
        .iter()
        .any(|prefix| method.starts_with(prefix))
}

/// Whether a spec declares any feature of an account (see [`is_account_method`]).
fn has_account_features(spec: &Value) -> bool {
    spec["features"]
        .as_object()
        .is_some_and(|features| features.keys().any(|key| is_account_method(key)))
}

/// The refusal for an account or an order on a connection that has no feature of an account:
/// neither an empty list nor an answer of zero, and nothing is asked of the provider.
pub(crate) fn no_account_connection(name: &str) -> Response {
    Response::json(
        409,
        &json!({"error": {"code": "NO_ACCOUNT_CONNECTION",
            "message": format!("口座の接続がありません: プロバイダー {name} は口座・注文の機能を持たない接続（市場データだけ）です。口座・注文には、口座の機能を持つ接続を承認してください / No account connection: provider {name} has no account or order features (market data only)"),
            "retryable": false, "needs_human": true}}),
    )
}

/// Whether `response` is [`no_account_connection`].
pub(crate) fn is_no_account_connection(response: &Response) -> bool {
    serde_json::from_slice::<Value>(&response.body)
        .is_ok_and(|body| body["error"]["code"] == "NO_ACCOUNT_CONNECTION")
}

pub(crate) fn call_failed(error: CallError) -> Response {
    match error {
        CallError::Provider(e) => Response::json(
            502,
            &json!({"error": {"code": e.code, "message": e.message,
                "retryable": e.retryable, "needs_human": e.needs_human}}),
        ),
        CallError::Timeout => bad(
            504,
            "PROVIDER_TIMEOUT",
            "プロバイダーが時間内に答えませんでした",
        ),
        CallError::Closed(reason) => Response::json(
            503,
            &json!({"error": {"code": "PROVIDER_NOT_READY", "message": reason}}),
        ),
    }
}

fn check_json(report: &CheckReport) -> Value {
    let mut v = json!({
        "at": format_rfc3339_utc(report.at),
        "ok": report.ok,
        "steps": report.steps.iter().map(|s| json!({"name": s.name, "ok": s.ok, "ms": s.ms, "detail": s.detail})).collect::<Vec<_>>(),
    });
    if !report.stderr_head.is_empty() {
        v["stderr_head"] = json!(report.stderr_head);
    }
    v
}

pub fn route(hub: &Hub, method: &str, segments: &[&str], body: &Value) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => Ok(Response::json(200, &hub.list())),
        ("POST", ["rescan"]) => {
            let new = hub.rescan();
            let mut list = hub.list();
            list["found_new"] = json!(new);
            Ok(Response::json(200, &list))
        }
        ("POST", [name, "approve"]) => hub.approve(name, body),
        ("POST", [name, "settings"]) => hub.settings(name, body),
        ("POST", [name, "check"]) => hub.check(name),
        ("POST", [name, "install"]) => hub.install(name, body),
        ("POST", [name, "start"]) => hub.start(name, body),
        ("POST", [name, "stop"]) => hub.stop(name),
        ("POST", [name, "doctor"]) => hub.doctor(name),
        ("POST", [name, "accounts"]) => hub.accounts(name, body),
        ("POST", [name, "read"]) => hub.read(name, body),
        ("POST", [name, "history"]) => hub.history(name, body),
        ("POST", [name, "data"]) => hub.data(name, body),
        _ => return None,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A provider written in `sh`: answers every request, `hello` and `spec` with the facts.
    const SCRIPT: &str = r#"while IFS= read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$l" in
    *'"method":"hello"'*'"secrets":{"key":"s3cret"}'*) printf '{"id":%s,"result":{"protocol":"0.1","provider":{"name":"fake","version":"%s"},"epoch":"e1","instance":{"id":"i-key","started_at":"2026-11-20T00:00:00Z"}}}\n' "$id" "$2";;
    *'"method":"hello"'*) printf '{"id":%s,"result":{"protocol":"0.1","provider":{"name":"fake","version":"%s"},"epoch":"e1","instance":{"id":"i-1","started_at":"2026-11-20T00:00:00Z"}}}\n' "$id" "$2";;
    *'"method":"spec"'*) printf '{"id":%s,"result":{"provider":{"name":"fake","version":"1"},"protocol":{"min":"0.1","max":"0.1"},"kind":"external","execution":"API","features":{"account.balance":{},"accounts.list":{}},"markets":{"US":{},"CRYPTO":{"market.history":{"access":"GRANTED","rate_limit":"1000/s","terms":{"storable":"YES"},"datasets":[{"id":"crypto.m1","shape":"bar","class":"CRYPTO","symbols":["BTC_JPY","BTC"],"granularity":{"MIN1":{"from":"2024-02-01","max_span_s":86400}},"sides":["TRADE"],"fields":["volume"]}]}},"FX":{"market.history":{"access":"GRANTED","rate_limit":"1000/s","terms":{"storable":{"value":"CONDITIONAL","conditions":["own trading"]}},"datasets":[{"id":"fx.m1","shape":"bar","class":"FX","granularity":{"MIN1":{"from":"2024-02-01","max_span_s":86400}},"sides":["BID","ASK"]},{"id":"fx.d1","shape":"bar","granularity":{"DAY":{}},"sides":["BID","ASK"]},{"id":"free","shape":"bar","granularity":{"MIN1":{}},"sides":["BID","ASK"],"terms":{"storable":"UNKNOWN"}}]}}},"data":{"access":"GRANTED","rate_limit":"1000/s","terms":{"storable":{"value":"CONDITIONAL","conditions":["own research"]}},"datasets":[{"id":"alt.d1","shape":"series","entity":{"kind":"instrument","scheme":"JP_CODE"},"period":{"kind":"date","zone":"Asia/Tokyo","frequency":"P1D"},"fields":[{"name":"visits","type":"decimal","unit":"count"}],"publication":{"stamped":true},"storage":{"sealed":false}},{"id":"alt.sealed","shape":"series","entity":{"kind":"market"},"period":{"kind":"time"},"fields":[{"name":"level","type":"decimal"}],"terms":{"storable":"YES"},"storage":{"sealed":true}},{"id":"alt.table","shape":"x-table"}]},"account_rules":{"margin":{"margin_rate":0.31,"interest_rate":0.025,"term_months":6},"as_of":"2026-12-01"},"connection":{"always_on":true}}}\n' "$id";;
    *'"method":"data.read"'*'"cursor":"c1"'*) printf '{"id":%s,"result":{"rows":[{"entity":"6758","period":"2024-02-01","fields":{"visits":"7.5"},"published_at":"2024-02-02T06:00:00Z"}],"next_cursor":"c2","complete":true}}\n' "$id";;
    *'"method":"data.read"'*'"cursor":"c2"'*) printf '{"id":%s,"result":{"rows":[{"entity":"7203","period":"2024-02-02","fields":{"visits":"12"},"published_at":"2024-02-05T06:00:00Z"}],"next_cursor":"c2","complete":true}}\n' "$id";;
    *'"method":"data.read"'*'"period_from":"2024-02-01"'*) printf '{"id":%s,"result":{"rows":[{"entity":"7203","period":"2024-02-01","fields":{"visits":"10"},"published_at":"2024-02-02T06:00:00Z"},{"entity":"9984","period":"2024-02-01","fields":{"visits":"3"}}]}}\n' "$id";;
    *'"method":"data.read"'*'"period_from"'*) printf '{"id":%s,"result":{"rows":[{"entity":"7203","period":"2024-01-01","fields":{"visits":"1"}}]}}\n' "$id";;
    *'"method":"data.read"'*) printf '{"id":%s,"result":{"rows":[{"entity":"7203","period":"2024-02-01","fields":{"visits":"10"},"published_at":"2024-02-02T06:00:00Z"},{"entity":"7203","period":"2024-02-02","fields":{"visits":"11"}}],"next_cursor":"c1","complete":false}}\n' "$id";;
    *'"method":"market.history"'*'"symbol":"GBP_USD"'*) f=$(printf '%s' "$l" | sed -n 's/.*"from":"\([^"]*\)".*/\1/p'); printf '{"id":%s,"result":{"rows":[{"t":"%s","bid":["1.2","1.3","1.1","1.25"]}]}}\n' "$id" "$f";;
    *'"method":"market.history"'*'"symbol":"BTC_JPY"'*) f=$(printf '%s' "$l" | sed -n 's/.*"from":"\([^"]*\)".*/\1/p'); printf '{"id":%s,"result":{"rows":[{"t":"%s","trade":["100","103","98","101"],"volume":"0.25"}]}}\n' "$id" "$f";;
    *'"method":"market.history"'*) f=$(printf '%s' "$l" | sed -n 's/.*"from":"\([^"]*\)".*/\1/p'); printf '{"id":%s,"result":{"rows":[{"t":"%s","bid":["146.1","146.2","146.0","146.15"],"ask":["146.102","146.202","146.002","146.152"]}]}}\n' "$id" "$f";;
    *'"method":"accounts.list"'*) printf '{"id":%s,"result":{"accounts":[{"account":"DU1","label":"paper","env":"PAPER","currencies":["USD","JPY"],"base_currency":"USD","identified":true,"secret_extra":"x"}],"as_of":"2026-11-20T01:00:00Z"}}\n' "$id";;
    *'"method":"account.balance"'*'"account":"ERR"'*) printf '{"id":%s,"error":{"code":"NOT_READY","message":"gateway","retryable":true,"needs_human":false}}\n' "$id";;
    *'"method":"account.balance"'*) printf '{"id":%s,"result":{"balances":[{"currency":"JPY","cash":"1","buying_power":"2"},{"currency":"USD","cash":"1000.5","buying_power":"900","unavailable":{"net_liquidation":"NOT_READY"},"extra":"x"}],"as_of":"2026-11-20T01:00:01Z","method":"auto"}}\n' "$id";;
    *'"method":"account.positions"'*) printf '{"id":%s,"result":{"positions":[{"instrument":{"market":"US","symbol":"AAPL"},"quantity":"3","avg_price":"190.1","currency":"USD"},{"instrument":{"market":"JP","symbol":"9831"},"quantity":"100","currency":"JPY"}],"as_of":"2026-11-20T01:00:02Z"}}\n' "$id";;
    *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$id"; exit 0;;
    *) printf '{"id":%s,"result":{}}\n' "$id";;
  esac
done"#;

    fn manifest_text(version: &str) -> String {
        json!({"name": "fake", "version": version, "protocol": {"min": "0.1", "max": "0.1"},
            "command": ["sh", "-c", SCRIPT, "fake", "{port}", version],
            "params": [{"name": "port", "kind": "port", "label": "ポート"}],
            "needs": ["IB Gateway"]})
        .to_string()
    }

    fn fast() -> Config {
        Config {
            ping_every: Duration::from_millis(50),
            // The default (5 s): no test here waits for a ping to time out, and a shorter one
            // drops the connection of a fake that is only slow on a loaded machine.
            backoff_min: Duration::from_millis(10),
            backoff_max: Duration::from_millis(50),
            tick: Duration::from_millis(10),
            ..Config::default()
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        hub: Hub,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("provider.json"), manifest_text("1")).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        Setup {
            _dir: dir,
            root,
            hub,
        }
    }

    fn call(hub: &Hub, method: &str, path: &str, body: Value) -> (u16, Value) {
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let answer = route(hub, method, &segments, &body).expect("routed");
        let response = answer.unwrap_or_else(|r| r);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    fn item(hub: &Hub) -> Value {
        let (status, body) = call(hub, "GET", "", Value::Null);
        assert_eq!(status, 200);
        body["providers"][0].clone()
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn approve(hub: &Hub) -> (u16, Value) {
        let fingerprint = item(hub)["fingerprint"].clone();
        call(
            hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        )
    }

    /// A connection for the market data alone (a declaration with no `params`, like the public
    /// GMO providers, 旧Issue 2171): the approval is all it takes to start; and an account or an
    /// order on it is refused with the reason `NO_ACCOUNT_CONNECTION`, never answered with an
    /// empty list or a zero (this provider's fake answers every other call with exactly those),
    /// nothing is asked of it, and the market data still comes.
    #[test]
    fn a_connection_with_no_params_starts_on_the_approval_and_has_no_account() {
        const MARKET_ONLY: &str = r#"while IFS= read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$l" in
    *'"method":"hello"'*) printf '{"id":%s,"result":{"protocol":"0.1","provider":{"name":"fake","version":"1"},"epoch":"e1","instance":{"id":"i-1","started_at":"2026-11-20T00:00:00Z"}}}\n' "$id";;
    *'"method":"spec"'*) printf '{"id":%s,"result":{"provider":{"name":"fake","version":"1"},"protocol":{"min":"0.1","max":"0.1"},"kind":"external","execution":"API","features":{"market.history":{},"market.snapshot":{}},"markets":{"FX":{"market.history":{"access":"GRANTED","rate_limit":"1/s","terms":{"storable":"YES"},"datasets":[{"id":"fx.m1","shape":"bar","class":"FX","granularity":{"MIN1":{"from":"2024-02-01","max_span_s":86400}},"sides":["BID","ASK"]}]}}}}}\n' "$id";;
    *'"method":"market.snapshot"'*) printf '{"id":%s,"result":{"quotes":[]}}\n' "$id";;
    *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$id"; exit 0;;
    *) printf '{"id":%s,"result":{"accounts":[],"balances":[],"positions":[],"orders":[],"fills":[]}}\n' "$id";;
  esac
done"#;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        fs::write(
            place.join("provider.json"),
            json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
                "command": ["sh", "-c", MARKET_ONLY, "fake"]})
            .to_string(),
        )
        .unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        // Before the approval nothing is started.
        assert_eq!(item(&hub)["connection"]["state"], "DISABLED");
        assert_eq!(item(&hub)["missing_params"], json!([]));
        // The approval alone starts it: no setting is asked, and no PARAM_REQUIRED.
        assert_eq!(approve(&hub).0, 200);
        until("READY", || item(&hub)["connection"]["state"] == "READY");
        assert!(item(&hub)["connection"].get("reason").is_none());

        for (path, body) in [
            ("fake/accounts", json!({"human_confirmed": true})),
            ("fake/read", json!({"human_confirmed": true})),
        ] {
            let (status, said) = call(&hub, "POST", path, body);
            assert_eq!(
                (status, said["error"]["code"].as_str()),
                (409, Some("NO_ACCOUNT_CONNECTION")),
                "{path}: {said}"
            );
            assert!(said.get("accounts").is_none() && said.get("positions").is_none());
            let message = said["error"]["message"].as_str().unwrap();
            assert!(message.contains("口座の接続がありません"), "{message}");
            assert!(message.contains("No account connection"), "{message}");
        }
        // The calls of the order and account paths (proposals, the currency orders) get the
        // same refusal, whatever the method, and the provider is not asked.
        for method in [
            "orders.place",
            "orders.cancel",
            "orders.amend",
            "orders.list",
            "fills.list",
            "account.balance",
            "account.positions",
            "accounts.list",
        ] {
            let refused = hub
                .call("fake", method, &json!({}))
                .err()
                .unwrap_or_else(|| panic!("{method} was asked of the connection"));
            assert!(is_no_account_connection(&refused), "{method}");
        }
        // The market data is not an account: it is asked as before.
        let answered = hub
            .call("fake", "market.snapshot", &json!({}))
            .ok()
            .expect("asked");
        assert_eq!(answered.unwrap()["quotes"], json!([]));

        // Binding an account to it is refused with the same reason, with or without a named
        // account (before, `listing` was `None` and an empty account was bound to a connection
        // that can never read it), and nothing is stored.
        let s = Setup {
            _dir: dir,
            root,
            hub,
        };
        for account in ["", "DU1"] {
            let (status, said) = account_call(
                &s,
                "POST",
                "",
                json!({"human_confirmed": true, "name": "market only", "provider": "fake",
                    "account": account, "currency": "JPY", "budget": "1000"}),
            );
            assert_eq!(
                (status, said["error"]["code"].as_str()),
                (409, Some("NO_ACCOUNT_CONNECTION")),
                "account {account:?}: {said}"
            );
        }
        let (_, listed) = account_call(&s, "GET", "", Value::Null);
        assert_eq!(listed["accounts"], json!([]), "nothing was bound");
    }

    /// The refusal is for a connection with no feature of an account at all: one that has some
    /// (the fake below has two) is asked as before, and answers for what it lacks itself.
    #[test]
    fn a_connection_with_some_account_features_is_asked_as_before() {
        let s = setup();
        approve(&s.hub);
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": 4002}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/accounts",
            json!({"human_confirmed": true}),
        );
        assert_eq!(
            (status, body["accounts"][0]["account"].as_str()),
            (200, Some("DU1"))
        );
        assert!(s.hub.call("fake", "orders.place", &json!({})).is_ok());
    }

    /// The account rules of a run are read from the spec an approved provider declared
    /// (provider.md §3.5): not before the approval, not before a first connection, and not
    /// for a name that is no provider.
    #[test]
    fn the_account_rules_are_those_the_approved_provider_declares() {
        let s = setup();
        assert!(s.hub.account_rules("nobody").is_none());
        assert!(
            matches!(s.hub.account_rules("fake"), Some(Err(_))),
            "not approved"
        );
        assert_eq!(approve(&s.hub).0, 200);
        assert!(
            matches!(s.hub.account_rules("fake"), Some(Err(_))),
            "never connected"
        );
        let (status, _) = call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": 4002}}),
        );
        assert_eq!(status, 200);
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let rules = s.hub.account_rules("fake").unwrap().unwrap();
        let margin = rules.margin.unwrap();
        assert_eq!(
            (margin.margin_rate, margin.interest_rate, margin.term_months),
            (Some(0.31), Some(0.025), Some(6))
        );
        assert_eq!(
            margin.maintenance_rate, None,
            "what is not declared is not made up"
        );
        assert_eq!(rules.as_of.as_deref(), Some("2026-12-01"));
    }

    /// A provider whose declaration says its values are invented is connected to only under a
    /// showcase's data root: elsewhere neither the approval nor `start` starts it.
    #[test]
    fn a_provider_of_invented_values_is_connected_to_only_under_a_showcase() {
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "command": ["sh", "-c", SCRIPT, "fake", "1", "1"], "synthetic": true})
        .to_string();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("provider.json"), text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        assert_eq!(approve(&hub).0, 200);
        let p = item(&hub);
        assert_eq!(
            (&p["synthetic"], &p["connectable"]),
            (&json!(true), &json!(false))
        );
        let start = || call(&hub, "POST", "fake/start", json!({"human_confirmed": true}));
        let (status, body) = start();
        assert_eq!(
            (status, &body["error"]["code"]),
            (409, &json!("PROVIDER_SYNTHETIC"))
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_ne!(item(&hub)["connection"]["state"], "READY");
        fs::write(root.join(qrp_data::showcase::MARK), "").unwrap();
        assert_eq!(item(&hub)["connectable"], true);
        assert_eq!(start().0, 200);
        until("READY", || item(&hub)["connection"]["state"] == "READY");
        // One that does not say so is connected to anywhere, as before.
        let s = setup();
        let p = item(&s.hub);
        assert_eq!(
            (&p["synthetic"], &p["connectable"]),
            (&json!(false), &json!(true))
        );
    }

    #[test]
    fn a_declared_install_and_launch_are_listed_for_the_approval_screen() {
        assert!(
            item(&setup().hub)["plan"].is_null(),
            "nothing declared, no plan"
        );
        let hash = "ab".repeat(32);
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "transport": {"kind": "uds", "path": "run/fake.sock"},
            "launch": {"command": ["{venv}/bin/python", "{app}/p.py"], "wait_s": 5},
            "install": [{"kind": "venv", "python": "3.11", "index": "https://pypi.org/simple",
                "requirements": [{"name": "a", "version": "1.0", "sha256": [hash], "size_bytes": 10}]}]})
        .to_string();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("provider.json"), text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        let p = item(&hub);
        assert_eq!(p["launch"]["mode"], "attach");
        assert_eq!(p["plan"]["auto_start"]["command"][1], "{app}/p.py");
        assert_eq!(p["plan"]["install"][0]["packages"][0]["sha256"][0], hash);
        assert_eq!(p["approval"], "UNAPPROVED");
    }

    /// A hub whose one provider (`fake`, an attach one that declares `install`) is placed with `install`
    /// and a `src/` directory of its own files.
    fn installable(install: Value) -> (tempfile::TempDir, PathBuf, Hub) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(place.join("src")).unwrap();
        fs::write(place.join("src/p.py"), "print(1)").unwrap();
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "transport": {"kind": "uds", "path": dir.path().join("p.sock")},
            "install": install})
        .to_string();
        fs::write(place.join("provider.json"), text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        (dir, root, hub)
    }

    #[test]
    fn an_install_places_the_files_after_the_approval_and_records_what_it_did() {
        let (_dir, root, hub) = installable(json!([{"kind": "files", "from": "src", "to": "."}]));
        let p = item(&hub);
        assert_eq!(p["prepared"], false);
        let (status, body) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("PROVIDER_NOT_APPROVED"))
        );
        assert!(
            !root.join("providers/fake/app").exists(),
            "nothing before the approval"
        );
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let (status, body) = call(&hub, "POST", "fake/install", json!({}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("HUMAN_CONFIRMATION_REQUIRED"))
        );
        let (status, p) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!(status, 200, "{p}");
        assert_eq!(p["prepared"], true);
        assert_eq!(p["install"]["steps"][0]["kind"], "files");
        assert_eq!(
            fs::read_to_string(root.join("providers/fake/app/p.py")).unwrap(),
            "print(1)"
        );
        let saved: Value =
            serde_json::from_slice(&fs::read(root.join("providers/fake/state.json")).unwrap())
                .unwrap();
        assert_eq!(saved["install"]["declaration"], fingerprint);
        // 同じ操作をやり直しても同じ結果。
        let (status, p) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!((status, p["prepared"].clone()), (200, json!(true)));
    }

    #[test]
    fn a_changed_declaration_is_not_prepared_any_more() {
        let (dir, root, hub) = installable(json!([{"kind": "files", "from": "src", "to": "."}]));
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        drop(hub);
        let path = root.join("providers/fake/provider.json");
        let text = fs::read_to_string(&path).unwrap().replace("\"1\"", "\"2\"");
        fs::write(&path, text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        let p = item(&hub);
        assert_eq!(
            (p["approval"].as_str(), p["prepared"].clone()),
            (Some("CHANGED"), json!(false))
        );
    }

    /// A `python3` for the tests: says it is Python `version`, makes an environment by putting
    /// itself in it, and writes each call and the list `pip` was given to `calls`; `pip` fails
    /// while a file `fail` is beside it.
    fn fake_python(dir: &Path, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("python3");
        let text = format!(
            r#"#!/bin/sh
here="{here}"
echo "$@" >> "$here/calls"
case "$1 $2" in
  "-c "*) echo {version} ;;
  "-m venv") mkdir -p "$3/bin" && : > "$3/pyvenv.cfg" && cp "$here/python3" "$3/bin/python" ;;
  "-m pip")
    for last; do :; done
    cat "$last" >> "$here/calls"
    if [ -e "$here/fail" ]; then echo "ERROR: boom" >&2; exit 1; fi ;;
esac
"#,
            here = dir.display()
        );
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A `venv` step makes the provider's own environment with the fixed calls: the declared
    /// index only, no build step, every requirement with its hashes; a `source` one is
    /// built afterwards, inside the environment, from its one sdist.
    #[test]
    fn a_venv_step_makes_the_environment_with_the_fixed_calls() {
        let (dir, root, mut hub) = installable(json!([
            {"kind": "files", "from": "src", "to": "."},
            {"kind": "venv", "python": "3.12", "index": "https://pypi.org/simple",
             "requirements": [
                {"name": "a", "version": "1.2", "sha256": ["ab".repeat(32), "cd".repeat(32)]},
                {"name": "own", "version": "3", "sha256": ["ef".repeat(32)], "source": true}]}]));
        let place = root.join("providers/fake");
        hub.python = Some(fake_python(dir.path(), "3.13").into());
        let p = item(&hub);
        assert_eq!(p["plan"]["install"][1]["packages"][1]["source"], true);
        let fingerprint = p["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let install = || {
            call(
                &hub,
                "POST",
                "fake/install",
                json!({"human_confirmed": true}),
            )
        };
        // A failing pip: the step fails with what pip said, and the provider is not prepared.
        fs::write(dir.path().join("fail"), "").unwrap();
        let (status, p) = install();
        assert_eq!(status, 200, "{p}");
        assert_eq!(p["prepared"], false);
        let step = &p["install"]["steps"][1];
        assert_eq!(
            (step["kind"].as_str(), step["ok"].as_bool()),
            (Some("venv"), Some(false))
        );
        assert!(step["detail"].as_str().unwrap().contains("boom"), "{step}");
        fs::remove_file(dir.path().join("fail")).unwrap();
        fs::remove_file(dir.path().join("calls")).unwrap();
        let (status, p) = install();
        assert_eq!(status, 200, "{p}");
        assert_eq!(p["prepared"], true, "{p}");
        assert!(
            p["install"]["steps"][1]["detail"]
                .as_str()
                .unwrap()
                .contains("Python 3.13"),
            "{p}"
        );
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        let list = place.join("venv-requirements.txt");
        let built = place.join("venv-source-requirements.txt");
        let expected = format!(
            "-c import sys; print('%d.%d' % sys.version_info[:2])\n\
             -c import sys; print('%d.%d' % sys.version_info[:2])\n\
             -m pip install --isolated --disable-pip-version-check --no-input --no-deps \
             --only-binary=:all: --require-hashes --index-url https://pypi.org/simple -r {list}\n\
             a==1.2 --hash=sha256:{ab} --hash=sha256:{cd}\n\
             -m pip install --isolated --disable-pip-version-check --no-input --no-deps \
             --only-binary=:all: --require-hashes --no-build-isolation --no-binary own \
             --index-url https://pypi.org/simple -r {built}\n\
             own==3 --hash=sha256:{ef}\n",
            list = list.display(),
            built = built.display(),
            ab = "ab".repeat(32),
            cd = "cd".repeat(32),
            ef = "ef".repeat(32),
        );
        // The environment made by the first try is used again (its version checked, no second
        // `-m venv`).
        assert_eq!(calls, expected);
        assert!(place.join("venv/bin/python").exists());
    }

    /// An environment that is a link (the user's own environment) or not a venv is never
    /// installed into, whatever its Python: no pip call is made.
    #[test]
    fn a_venv_step_does_not_install_into_a_linked_or_foreign_environment() {
        let (dir, root, mut hub) = installable(json!([
            {"kind": "venv", "python": "3.12", "index": "https://pypi.org/simple",
             "requirements": [{"name": "a", "version": "1", "sha256": ["ab".repeat(32)]}]}]));
        hub.python = Some(fake_python(dir.path(), "3.13").into());
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let place = root.join("providers/fake");
        // The user's own environment, with an adequate Python in it.
        let own = dir.path().join("own");
        fs::create_dir_all(own.join("bin")).unwrap();
        fs::write(own.join("pyvenv.cfg"), "").unwrap();
        fs::copy(dir.path().join("python3"), own.join("bin/python")).unwrap();
        fs::create_dir_all(&place).unwrap();
        let install = || {
            let (status, p) = call(
                &hub,
                "POST",
                "fake/install",
                json!({"human_confirmed": true}),
            );
            assert_eq!(status, 200, "{p}");
            assert_eq!(p["prepared"], false);
            p["install"]["steps"][0]["detail"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        std::os::unix::fs::symlink(&own, place.join("venv")).unwrap();
        assert!(install().contains("シンボリックリンク"));
        fs::remove_file(place.join("venv")).unwrap();
        // A directory that is not a venv.
        fs::create_dir_all(place.join("venv/bin")).unwrap();
        fs::copy(dir.path().join("python3"), place.join("venv/bin/python")).unwrap();
        assert!(install().contains("QuantsDig が作った環境ではありません"));
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        assert!(!calls.contains("pip"), "{calls}");
        assert!(!own.join("venv-requirements.txt").exists());
    }

    /// An interpreter older than the declared version makes nothing.
    #[test]
    fn a_venv_step_needs_the_declared_python_or_a_later_one() {
        let (dir, root, mut hub) = installable(json!([
            {"kind": "venv", "python": "3.12", "index": "https://pypi.org/simple",
             "requirements": [{"name": "a", "version": "1", "sha256": ["ab".repeat(32)]}]}]));
        hub.python = Some(fake_python(dir.path(), "3.11").into());
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let (status, p) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!(status, 200, "{p}");
        assert_eq!(p["prepared"], false);
        let detail = p["install"]["steps"][0]["detail"].as_str().unwrap();
        assert!(
            detail.contains("Python 3.11") && detail.contains("3.12 以上"),
            "{detail}"
        );
        assert!(!root.join("providers/fake/venv").exists());
    }

    #[test]
    fn the_check_of_an_install_starts_the_declared_launch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(place.join("src")).unwrap();
        fs::write(place.join("src/p.py"), "print(1)").unwrap();
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "transport": {"kind": "uds", "path": dir.path().join("p.sock")},
            "launch": {"command": ["sh", "-c", "echo x >> started; exit 3"], "wait_s": 5},
            "install": [{"kind": "files", "from": "src", "to": "."}, {"kind": "check"}]})
        .to_string();
        fs::write(place.join("provider.json"), text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let (status, p) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!(status, 200, "{p}");
        assert!(place.join("started").exists(), "the launch ran: {p}");
        assert_eq!(p["prepared"], false);
        let steps = p["install"]["steps"].as_array().unwrap();
        assert_eq!(
            (steps[0]["kind"].as_str(), steps[0]["ok"].as_bool()),
            (Some("files"), Some(true))
        );
        assert_eq!(
            (steps[1]["kind"].as_str(), steps[1]["ok"].as_bool()),
            (Some("check"), Some(false))
        );
        assert!(
            steps[1]["detail"].as_str().unwrap().contains("LAUNCH"),
            "{}",
            steps[1]
        );
    }

    #[test]
    fn start_waits_for_the_preparation_and_stop_does_not_kill_the_provider() {
        let (_dir, _root, hub) = installable(json!([{"kind": "files", "from": "src", "to": "."}]));
        let fingerprint = item(&hub)["fingerprint"].clone();
        call(
            &hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint, "human_confirmed": true}),
        );
        let (status, body) = call(&hub, "POST", "fake/start", json!({"human_confirmed": true}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("PROVIDER_NOT_PREPARED"))
        );
        let (_, installed) = call(
            &hub,
            "POST",
            "fake/install",
            json!({"human_confirmed": true}),
        );
        assert_eq!(installed["prepared"], true, "{installed}");
        let (status, body) = call(&hub, "POST", "fake/start", json!({"human_confirmed": true}));
        assert_eq!(status, 200, "{body}");
        let (status, _) = call(&hub, "POST", "fake/stop", Value::Null);
        assert_eq!(status, 200);
        until("STOPPED", || item(&hub)["connection"]["state"] == "STOPPED");
    }

    #[test]
    fn the_doctor_lists_one_fact_per_item() {
        let (_dir, _root, hub) = installable(json!([{"kind": "files", "from": "src", "to": "."}]));
        let (status, d) = call(&hub, "POST", "fake/doctor", Value::Null);
        assert_eq!(status, 200);
        let line = |name: &str| {
            d["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["item"] == name)
                .unwrap_or_else(|| panic!("{name} in {d}"))
                .clone()
        };
        assert_eq!(line("承認")["result"], "missing");
        assert_eq!(line("準備")["result"], "missing");
        assert_eq!(line("ソケット")["result"], "missing");
        assert_eq!(line("接続")["result"], "unknown");
        assert_eq!(line("宣言(spec)")["result"], "unknown");
        let (status, body) = call(&hub, "POST", "nope/doctor", Value::Null);
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (404, Some("PROVIDER_NOT_FOUND"))
        );
    }

    #[test]
    fn a_placed_provider_is_listed_with_its_command_and_is_not_started() {
        let s = setup();
        let p = item(&s.hub);
        assert_eq!(
            (
                p["name"].as_str(),
                p["origin"].as_str(),
                p["approval"].as_str()
            ),
            (Some("fake"), Some("user"), Some("UNAPPROVED"))
        );
        assert_eq!(p["launch"]["mode"], "spawn");
        assert_eq!(p["launch"]["command"][0], "sh");
        assert_eq!(p["launch"]["command"][4], "{port}");
        assert_eq!(p["fingerprint"].as_str().unwrap().len(), 64);
        assert_eq!(p["connection"]["state"], "DISABLED");
        assert_eq!(p["params"][0]["label"], "ポート");
        assert_eq!(p["verified_on_real_account"], false);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            item(&s.hub)["connection"]["state"],
            "DISABLED",
            "an unapproved provider is never started"
        );
    }

    /// A bundled provider's approval goes over to a new version whose declaration differs in
    /// the version alone, and says so; a declaration that differs in anything else, one the
    /// user placed, and an approval from before the scope was kept wait for a person.
    #[test]
    fn a_bundled_providers_approval_goes_over_to_a_version_that_changes_nothing_else() {
        let text = |version: &str, needs: &str| {
            json!({"name": "fake", "version": version, "protocol": {"min": "0.1", "max": "0.1"},
                "command": ["sh", "-c", "exit 0"],
                "params": [{"name": "port", "kind": "port", "label": "ポート"}],
                "needs": [needs]})
            .to_string()
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let hub_of = |place: &Path, written: &str| {
            fs::create_dir_all(place).unwrap();
            fs::write(place.join("provider.json"), written).unwrap();
            Hub::with_config(&root, &dir.path().join("plugins"), "t", fast())
        };
        let state = root.join("providers").join("fake").join("state.json");
        let bundled = dir.path().join("plugins").join("fake");
        let hub = hub_of(&bundled, &text("1", "IB Gateway"));
        assert_eq!(item(&hub)["origin"], "bundled");
        assert_eq!(approve(&hub).0, 200);
        assert!(item(&hub)["approval_carried"].is_null());
        drop(hub);

        // The version alone, written with other spacing: approved still, and said so.
        let spaced = text("2", "IB Gateway").replace(",", ", ");
        let p = item(&hub_of(&bundled, &spaced));
        assert_eq!(
            (p["approval"].as_str(), p["version"].as_str()),
            (Some("APPROVED"), Some("2"))
        );
        assert_eq!(p["approval_carried"]["from_version"], "1");
        assert_eq!(p["approved_fingerprint"], p["fingerprint"]);
        // Read again: the same, from the state kept.
        let p = item(&hub_of(&bundled, &spaced));
        assert_eq!(p["approval"], "APPROVED");
        assert_eq!(p["approval_carried"]["from_version"], "1");

        // Anything else differs: a person looks.
        let p = item(&hub_of(&bundled, &text("3", "another program")));
        assert_eq!(p["approval"], "CHANGED");

        // An approval from before the scope was kept is not carried over.
        let hub = hub_of(&bundled, &text("3", "IB Gateway"));
        assert_eq!(item(&hub)["approval"], "APPROVED", "carried from 2");
        drop(hub);
        let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        saved["approved"].as_object_mut().unwrap().remove("scope");
        fs::write(&state, saved.to_string()).unwrap();
        let p = item(&hub_of(&bundled, &text("4", "IB Gateway")));
        assert_eq!(p["approval"], "CHANGED");

        // One the user placed: every byte counts, as before.
        fs::remove_dir_all(&bundled).unwrap();
        fs::remove_file(&state).unwrap();
        let placed = root.join("providers").join("fake");
        let hub = hub_of(&placed, &text("1", "IB Gateway"));
        assert_eq!(item(&hub)["origin"], "user");
        assert_eq!(approve(&hub).0, 200);
        drop(hub);
        let p = item(&hub_of(&placed, &text("2", "IB Gateway")));
        assert_eq!(p["approval"], "CHANGED");
    }

    #[test]
    fn approval_needs_the_confirmation_and_the_fingerprint_shown() {
        let s = setup();
        let fingerprint = item(&s.hub)["fingerprint"].clone();
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": fingerprint}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("HUMAN_CONFIRMATION_REQUIRED"))
        );
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": "0".repeat(64), "human_confirmed": true}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("PROVIDER_FINGERPRINT_STALE"))
        );
        assert_eq!(item(&s.hub)["approval"], "UNAPPROVED");
        let (status, body) = approve(&s.hub);
        assert_eq!((status, body["approval"].as_str()), (200, Some("APPROVED")));
        // 承認しても、必須の接続先がなければ始めない(理由つき)。
        assert_eq!(body["connection"]["state"], "DISABLED");
        assert_eq!(body["connection"]["reason"]["code"], "PARAM_REQUIRED");
        assert_eq!(body["missing_params"][0], "port");
        let saved: Value =
            serde_json::from_slice(&fs::read(s.root.join("providers/fake/state.json")).unwrap())
                .unwrap();
        assert_eq!(saved["approved"]["fingerprint"], body["fingerprint"]);
    }

    #[test]
    fn settings_are_checked_then_saved_and_the_connection_starts() {
        let s = setup();
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("PROVIDER_NOT_APPROVED"))
        );
        approve(&s.hub);
        for (values, param) in [
            (json!({"port": "99999"}), "port"),
            (json!({"port": "4002", "evil": "x"}), "evil"),
            (json!({}), "port"),
        ] {
            let (status, body) = call(&s.hub, "POST", "fake/settings", json!({"values": values}));
            assert_eq!(
                (
                    status,
                    body["error"]["code"].as_str(),
                    body["error"]["details"]["param"].as_str()
                ),
                (400, Some("PROVIDER_PARAM_INVALID"), Some(param))
            );
        }
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": 4002}}),
        );
        assert_eq!(
            (status, body["values"]["port"].as_str()),
            (200, Some("4002"))
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let p = item(&s.hub);
        assert_eq!(p["connection"]["instance"]["id"], "i-1");
        assert_eq!(p["spec"]["capabilities"][0], "account.balance");
        assert_eq!(p["spec"]["markets"], json!(["CRYPTO", "FX", "US"]));
        assert!(
            p["connection"]["last_rx_at"]
                .as_str()
                .unwrap()
                .ends_with('Z')
        );
    }

    /// A secret (`kind: secret`) is saved apart, readable only by the user, never shown or put
    /// in state.json or the command, and reaches the provider in `hello` only.
    #[test]
    fn a_secret_is_kept_apart_and_given_only_in_hello() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "command": ["sh", "-c", SCRIPT, "fake", "{port}", "1"],
            "params": [{"name": "port", "kind": "port", "default": "4002"},
                       {"name": "key", "kind": "secret", "label": "API キー"}],
            "needs": ["x"]})
        .to_string();
        fs::write(place.join("provider.json"), &text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        approve(&hub);
        let p = item(&hub);
        assert_eq!(p["missing_params"], json!(["key"]));
        assert_eq!(p["secrets"], json!({"key": false}));
        let (status, body) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": "a b"}}),
        );
        assert_eq!(
            (status, body["error"]["details"]["param"].as_str()),
            (400, Some("key"))
        );
        let (status, body) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": "s3cret"}}),
        );
        assert_eq!(status, 200);
        assert_eq!(body["secrets"], json!({"key": true}));
        // Never shown (the fake's own script, in `launch.command`, names the test value).
        assert_eq!(body["values"], json!({}));
        let secrets = place.join("secrets.json");
        assert!(crate::private::is_private(&secrets).unwrap());
        assert!(
            !fs::read_to_string(place.join("state.json"))
                .unwrap()
                .contains("s3cret")
        );
        // The fake answers hello with i-key only when the secret came in it.
        until("READY with the key", || {
            item(&hub)["connection"]["instance"]["id"] == "i-key"
        });
        // Left out: kept. Another setting saved alone keeps the secret.
        let (status, body) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4003"}}),
        );
        assert_eq!((status, &body["secrets"]), (200, &json!({"key": true})));
        // A new hub reads the saved secret back.
        drop(hub);
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        assert_eq!(item(&hub)["secrets"], json!({"key": true}));
        until("READY again", || {
            item(&hub)["connection"]["instance"]["id"] == "i-key"
        });
        // A secrets file others can read is not used.
        drop(hub);
        crate::private::write_plain(&secrets, br#"{"key":"s3cret"}"#);
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        assert_eq!(item(&hub)["secrets"], json!({"key": false}));
        // The screen is told why, apart from a secret never entered; entering it again
        // writes the file the user's own.
        assert_eq!(item(&hub)["secrets_not_private"], json!(true));
        assert_eq!(item(&hub)["secrets_locked"], json!(false));
        // null removes it.
        call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": "s3cret"}}),
        );
        let (status, body) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": null}}),
        );
        assert_eq!(
            (status, body["error"]["details"]["param"].as_str()),
            (400, Some("key"))
        );
        assert!(secrets.exists());
        assert_eq!(item(&hub)["secrets_not_private"], json!(false));
        assert!(crate::private::is_private(&secrets).unwrap());
    }

    /// An optional secret does not hold the connection back: the provider starts without it, the key can be
    /// added later (it reaches the provider in `hello`), and removing it is allowed.
    #[test]
    fn an_optional_secret_is_not_waited_for_and_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
            "command": ["sh", "-c", SCRIPT, "fake", "{port}", "1"],
            "params": [{"name": "port", "kind": "port", "default": "4002"},
                       {"name": "key", "kind": "secret", "optional": true, "label": "API キー"}],
            "needs": ["x"]})
        .to_string();
        fs::write(place.join("provider.json"), &text).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        approve(&hub);
        let p = item(&hub);
        assert_eq!(p["missing_params"], json!([]));
        assert_eq!(p["secrets"], json!({"key": false}));
        let key = p["params"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "key")
            .unwrap()
            .clone();
        assert_eq!(
            (&key["required"], &key["optional"]),
            (&json!(false), &json!(true))
        );
        // It starts without the key (the fake says i-key only when the secret came in hello).
        until("READY without the key", || {
            let c = &item(&hub)["connection"];
            c["state"] == "READY" && c["instance"]["id"] != "i-key"
        });
        // Saved later: the connection is made again with it.
        let (status, _) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": "s3cret"}}),
        );
        assert_eq!(status, 200);
        until("READY with the key", || {
            item(&hub)["connection"]["instance"]["id"] == "i-key"
        });
        // A declaration that changes (here its needs) asks for one approval again, and the key
        // saved under the same name is still there: no key is entered again.
        drop(hub);
        let changed = text.replace(r#""needs":["x"]"#, r#""needs":["x","y"]"#);
        assert_ne!(changed, text);
        fs::write(place.join("provider.json"), &changed).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast());
        let p = item(&hub);
        assert_eq!(
            (p["approval"].as_str(), &p["secrets"]),
            (Some("CHANGED"), &json!({"key": true}))
        );
        assert_eq!(approve(&hub).0, 200);
        until("READY with the saved key after one approval", || {
            item(&hub)["connection"]["instance"]["id"] == "i-key"
        });
        // Removing an optional one is allowed.
        let (status, body) = call(
            &hub,
            "POST",
            "fake/settings",
            json!({"values": {"key": null}}),
        );
        assert_eq!((status, &body["secrets"]), (200, &json!({"key": false})));
    }

    #[test]
    fn a_connection_check_reports_the_steps_and_keeps_the_last_one() {
        let s = setup();
        approve(&s.hub);
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let (status, body) = call(&s.hub, "POST", "fake/check", Value::Null);
        assert_eq!(status, 200);
        let check = &body["last_check"];
        assert_eq!(check["ok"], true);
        let names: Vec<&str> = check["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["ping", "spec"]);
        assert_eq!(item(&s.hub)["last_check"]["ok"], true);
    }

    #[test]
    fn a_changed_file_is_not_trusted_until_it_is_approved_again() {
        let s = setup();
        approve(&s.hub);
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let old = item(&s.hub)["fingerprint"].clone();
        fs::write(
            s.root.join("providers/fake/provider.json"),
            manifest_text("2"),
        )
        .unwrap();
        let body = call(&s.hub, "POST", "rescan", Value::Null).1;
        assert_eq!(body["found_new"], json!([]));
        let p = &body["providers"][0];
        assert_eq!(
            (p["approval"].as_str(), p["connection"]["state"].as_str()),
            (Some("CHANGED"), Some("DISABLED"))
        );
        assert_eq!(p["approved_fingerprint"], old);
        assert_ne!(p["fingerprint"], old);
        // 古い指紋では承認できない。
        let (status, _) = call(
            &s.hub,
            "POST",
            "fake/approve",
            json!({"fingerprint": old, "human_confirmed": true}),
        );
        assert_eq!(status, 409);
        let (status, body) = approve(&s.hub);
        assert_eq!((status, body["approval"].as_str()), (200, Some("APPROVED")));
        until("READY again", || {
            item(&s.hub)["connection"]["state"] == "READY"
        });
    }

    #[test]
    fn an_approved_provider_comes_back_after_a_restart() {
        let s = setup();
        approve(&s.hub);
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        let again = Hub::with_config(&s.root, &s.root.join("none"), "t", fast());
        until("READY after the restart", || {
            item(&again)["connection"]["state"] == "READY"
        });
        assert_eq!(item(&again)["approval"], "APPROVED");
    }

    #[test]
    fn a_broken_file_and_a_repeated_name_are_reported_not_hidden() {
        let s = setup();
        let broken = s.root.join("providers/broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("provider.json"), r#"{"name": "BAD"}"#).unwrap();
        let again = s.root.join("providers/zzz-copy");
        fs::create_dir_all(&again).unwrap();
        fs::write(again.join("provider.json"), manifest_text("1")).unwrap();
        let (_, body) = call(&s.hub, "POST", "rescan", Value::Null);
        assert_eq!(body["providers"].as_array().unwrap().len(), 1);
        let issues = body["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(
            issues
                .iter()
                .any(|i| i["path"].as_str().unwrap().contains("broken"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i["message"].as_str().unwrap().contains("already used"))
        );
    }

    #[test]
    fn a_placed_provider_keeps_its_name_over_a_bundled_one() {
        let s = setup();
        let bundled = s.root.parent().unwrap().join("plugins/fake");
        fs::create_dir_all(&bundled).unwrap();
        fs::write(bundled.join("provider.json"), manifest_text("2")).unwrap();
        let (_, body) = call(&s.hub, "POST", "rescan", Value::Null);
        let providers = body["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0]["origin"], "user", "{providers:?}");
        let issues = body["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0]["path"].as_str().unwrap().contains("plugins"));
        assert!(
            issues[0]["message"]
                .as_str()
                .unwrap()
                .contains("placed under the data root")
        );
    }

    fn ready(s: &Setup) {
        approve(&s.hub);
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
    }

    #[test]
    fn accounts_and_balances_are_read_only_after_the_confirmation_and_stored_nowhere() {
        let s = setup();
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/accounts",
            json!({"human_confirmed": true}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("PROVIDER_NOT_APPROVED"))
        );
        approve(&s.hub);
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/accounts",
            json!({"human_confirmed": true}),
        );
        assert_eq!(
            (
                status,
                body["error"]["code"].as_str(),
                body["error"]["details"]["state"].as_str()
            ),
            (409, Some("PROVIDER_NOT_READY"), Some("DISABLED"))
        );
        call(
            &s.hub,
            "POST",
            "fake/settings",
            json!({"values": {"port": "4002"}}),
        );
        until("READY", || item(&s.hub)["connection"]["state"] == "READY");
        for path in ["fake/accounts", "fake/read"] {
            let (status, body) = call(&s.hub, "POST", path, json!({}));
            assert_eq!(
                (status, body["error"]["code"].as_str()),
                (400, Some("HUMAN_CONFIRMATION_REQUIRED")),
                "{path}"
            );
        }
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/accounts",
            json!({"human_confirmed": true}),
        );
        assert_eq!(status, 200);
        assert_eq!(body["supported"], true);
        assert_eq!(body["accounts"][0]["account"], "DU1");
        assert_eq!(body["accounts"][0]["env"], "PAPER");
        assert!(
            body["accounts"][0].get("secret_extra").is_none(),
            "only the fields the spec names"
        );
        assert_eq!(body["as_of"], "2026-11-20T01:00:00Z");
        // 何も保存していない: 承認と接続先のほかに、口座の記録は作らない。
        let files: Vec<String> = fs::read_dir(s.root.join("providers/fake"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(!s.root.join("accounts").exists());
    }

    #[test]
    fn a_read_gives_the_one_currency_and_leaves_out_what_is_not_given() {
        let s = setup();
        ready(&s);
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/read",
            json!({"human_confirmed": true, "account": "DU1", "currency": "USD"}),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["currency"], "USD");
        assert_eq!(body["balance"]["cash"], "1000.5");
        assert_eq!(
            body["balance"]["unavailable"]["net_liquidation"],
            "NOT_READY"
        );
        assert!(
            body["balance"].get("extra").is_none()
                && body["balance"].get("net_liquidation").is_none()
        );
        assert_eq!(body["positions"].as_array().unwrap().len(), 1);
        assert_eq!(body["positions"][0]["instrument"]["symbol"], "AAPL");
        assert!(
            body["positions"][0].get("market_value").is_none(),
            "an absent field is absent, not null"
        );
        assert_eq!(
            (body["as_of"].as_str(), body["method"].as_str()),
            (Some("2026-11-20T01:00:01Z"), Some("auto"))
        );
        assert!(body.get("positions_unavailable").is_none());
        let (_, jpy) = call(
            &s.hub,
            "POST",
            "fake/read",
            json!({"human_confirmed": true, "currency": "JPY"}),
        );
        assert_eq!(
            (
                jpy["balance"]["cash"].as_str(),
                jpy["positions"][0]["instrument"]["symbol"].as_str()
            ),
            (Some("1"), Some("9831"))
        );
        for bad_body in [
            json!({"human_confirmed": true, "currency": "usd"}),
            json!({"human_confirmed": true, "account": 5}),
        ] {
            assert_eq!(call(&s.hub, "POST", "fake/read", bad_body).0, 400);
        }
    }

    #[test]
    fn a_provider_error_reaches_the_screen_with_what_the_provider_wrote() {
        let s = setup();
        ready(&s);
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/read",
            json!({"human_confirmed": true, "account": "ERR"}),
        );
        assert_eq!(
            (
                status,
                body["error"]["code"].as_str(),
                body["error"]["retryable"].as_bool(),
                body["error"]["needs_human"].as_bool()
            ),
            (502, Some("NOT_READY"), Some(true), Some(false))
        );
    }

    #[test]
    fn a_new_file_is_reported_once() {
        let s = setup();
        let dir = s.root.join("providers/second");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("provider.json"),
            manifest_text("1")
                .replace("\"fake\"", "\"second\"")
                .replace("fake\",\"{port}", "second\",\"{port}"),
        )
        .unwrap();
        let (_, first) = call(&s.hub, "POST", "rescan", Value::Null);
        let (_, second) = call(&s.hub, "POST", "rescan", Value::Null);
        assert_eq!(
            (first["found_new"].clone(), second["found_new"].clone()),
            (json!(["second"]), json!([]))
        );
    }

    fn account_call(s: &Setup, method: &str, path: &str, body: Value) -> (u16, Value) {
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let answer =
            crate::accounts::route(&s.root, &s.hub, method, &segments, &body).expect("routed");
        let response = answer.unwrap_or_else(|r| r);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    #[test]
    fn a_listed_account_is_bound_with_a_budget_and_read_without_asking_again() {
        let s = setup();
        ready(&s);
        let bind = |body: Value| account_call(&s, "POST", "", body);
        let ok = json!({"human_confirmed": true, "name": "ibkr …DU1 JPY", "provider": "fake",
            "account": "DU1", "currency": "JPY", "stage": 1, "budget": "1000000"});
        // Nothing is bound without the person's agreement, an unlisted account, or a currency it lacks.
        let mut body = ok.clone();
        body["human_confirmed"] = json!(false);
        assert_eq!(bind(body).0, 400);
        let mut body = ok.clone();
        body["account"] = json!("DU9");
        assert_eq!(bind(body).1["error"]["code"], "ACCOUNT_NOT_LISTED");
        let mut body = ok.clone();
        body["currency"] = json!("EUR");
        assert_eq!(bind(body).1["error"]["code"], "CURRENCY_NOT_LISTED");
        let mut body = ok.clone();
        body["stage"] = json!(5);
        assert_eq!(bind(body).1["error"]["code"], "STAGE_NOT_SUPPORTED");
        let mut body = ok.clone();
        body["provider"] = json!("nobody");
        assert_eq!(bind(body).0, 404);
        assert!(
            !s.root.join("accounts").exists(),
            "a refused bind saves nothing"
        );

        let (status, body) = bind(ok.clone());
        assert_eq!(status, 200, "{body}");
        let id = body["account"]["account_id"].as_str().unwrap().to_owned();
        assert_eq!(
            (
                body["account"]["env"].as_str(),
                body["account"]["label"].as_str(),
                body["account"]["budget"].as_str(),
                body["account"]["stage"].as_u64()
            ),
            (Some("PAPER"), Some("paper"), Some("1000000"), Some(1))
        );
        assert!(body["account"]["consent_at"].is_string());
        // The same real account and currency cannot be bound twice; another currency can.
        let (status, again) = bind(ok.clone());
        assert_eq!(
            (
                status,
                again["error"]["code"].as_str(),
                again["error"]["details"]["account_id"].as_str()
            ),
            (409, Some("ACCOUNT_ALREADY_BOUND"), Some(id.as_str()))
        );
        let mut usd = ok.clone();
        usd["currency"] = json!("USD");
        assert_eq!(bind(usd).0, 200);

        // The real figures are read through the record, with no confirmation, and stored nowhere.
        let (status, read) = account_call(&s, "POST", &format!("{id}/real"), json!({}));
        assert_eq!(status, 200, "{read}");
        assert_eq!(read["currency"], "JPY");
        assert_eq!(read["balance"]["buying_power"], "2");
        let stored = fs::read_to_string(s.root.join("accounts").join(&id).join("1.json")).unwrap();
        assert!(
            !stored.contains("buying_power") && !stored.contains("\"2\""),
            "{stored}"
        );

        // Name, stage and budget move on as new versions; the binding does not.
        let update = |body: Value| account_call(&s, "POST", &id, body);
        let (status, v2) =
            update(json!({"human_confirmed": true, "budget": "1500000", "name": "本口座"}));
        assert_eq!((status, v2["account"]["version"].as_u64()), (200, Some(2)));
        let (_, same) = update(json!({"human_confirmed": true, "budget": "1500000"}));
        assert_eq!(
            same["account"]["version"].as_u64(),
            Some(2),
            "no change, no new version"
        );
        // Whether positions of both sides may be held is the account's own setting, written
        // only when it is so.
        assert!(v2["account"].get("hedging").is_none());
        let (_, hedged) = update(json!({"human_confirmed": true, "hedging": true}));
        assert_eq!(
            (
                hedged["account"]["version"].as_u64(),
                &hedged["account"]["hedging"]
            ),
            (Some(3), &json!(true))
        );
        assert_eq!(
            update(json!({"human_confirmed": true, "hedging": "yes"})).0,
            400
        );
        // Whether an AI may send its orders is set with the person's confirmation, and
        // written only when it is so.
        assert!(hedged["account"].get("ai_trading").is_none());
        assert_eq!(
            update(json!({"ai_trading": true})).1["error"]["code"],
            "HUMAN_CONFIRMATION_REQUIRED"
        );
        assert_eq!(
            update(json!({"human_confirmed": true, "ai_trading": "yes"})).0,
            400
        );
        let (_, let_ais) = update(json!({"human_confirmed": true, "ai_trading": true}));
        assert_eq!(
            (
                let_ais["account"]["version"].as_u64(),
                &let_ais["account"]["ai_trading"],
                &let_ais["account"]["hedging"]
            ),
            (Some(4), &json!(true), &json!(true))
        );
        let (_, no_more) = update(json!({"human_confirmed": true, "ai_trading": false}));
        assert_eq!(no_more["account"]["version"].as_u64(), Some(5));
        assert!(no_more["account"].get("ai_trading").is_none());
        assert_eq!(
            update(json!({"human_confirmed": true, "currency": "USD"})).1["error"]["code"],
            "BINDING_IMMUTABLE"
        );
        // The provider's connection is told the furthest its accounts may go when an account
        // is saved, not at the next start of the Service.
        let told = || lock(&s.hub.state)["fake"].manager.stage();
        assert_eq!(told(), 1);
        let (status, raised) = update(json!({"human_confirmed": true, "stage": 3}));
        assert_eq!(
            (status, raised["account"]["stage"].as_u64()),
            (200, Some(3))
        );
        assert_eq!(told(), 3);
        let (_, cleared) = update(json!({"human_confirmed": true, "budget": null, "stage": 0}));
        assert_eq!(told(), 1);
        assert!(cleared["account"].get("budget").is_none());
        assert_eq!(cleared["account"]["stage"], 0);
        assert_eq!(
            account_call(&s, "POST", &format!("{id}/real"), json!({})).1["error"]["code"],
            "ACCOUNT_STAGE_ZERO"
        );
        assert_eq!(update(json!({"human_confirmed": true, "stage": 5})).0, 400);
        // The first version stays as it was written.
        let first = fs::read_to_string(s.root.join("accounts").join(&id).join("1.json")).unwrap();
        assert!(first.contains("1000000") && first.contains("consent_at"));
    }
    #[test]
    fn the_market_of_a_confirmed_history_is_its_key_s_first_part() {
        let confirmed = |keys: &[(&str, bool)], market: &str| {
            let history: BTreeMap<String, HistoryState> = keys
                .iter()
                .map(|(key, terms)| {
                    let state = HistoryState {
                        through: None,
                        terms_confirmed: terms.then(|| TermsConfirmed {
                            at: "2026-12-15T00:00:00Z".into(),
                            conditions: vec![],
                        }),
                    };
                    ((*key).to_owned(), state)
                })
                .collect();
            Hub::confirmed_in(&history, market)
        };
        let crypto = [("CRYPTO/crypto.m1/BTC_JPY/MIN1", true)];
        assert!(confirmed(&crypto, "CRYPTO"));
        assert!(!confirmed(&crypto, "FX"));
        assert!(confirmed(&[("FX/fx.m1/USD_JPY/MIN1", true)], "FX"));
        assert!(!confirmed(&[("FX/fx.m1/USD_JPY/MIN1", false)], "FX"));
        // A market whose name begins with another's is not it.
        assert!(!confirmed(&[("FXX/a/b/MIN1", true)], "FX"));
    }

    #[test]
    fn the_live_rates_are_listened_to_once_the_currency_terms_are_confirmed_without_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let place = root.join("providers").join("fake");
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("provider.json"), manifest_text("1")).unwrap();
        let hub = Hub::with_config(&root, &dir.path().join("plugins"), "t", fast())
            .with_receivers(Some(crate::fx_live::FxLive::new(&root)), None);
        let s = Setup {
            _dir: dir,
            root,
            hub,
        };
        ready(&s);
        let listens = || {
            let log = s.root.join("fx").join("log");
            fs::read_dir(&log)
                .into_iter()
                .flatten()
                .flatten()
                .map(|file| fs::read_to_string(file.path()).unwrap())
                .flat_map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
                .filter(|line| line.contains("\"fx_live_listen\""))
                .count()
        };
        let fetch = |to: &str, terms: bool| {
            call(
                &s.hub,
                "POST",
                "fake/history",
                json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY", "to": to,
                    "fetch": true, "human_confirmed": true, "terms_confirmed": terms}),
            )
        };
        // Approved, started and READY, but the terms are not confirmed: nothing is listened to.
        assert_eq!(fetch("2024-02-02T00:00:00Z", false).0, 409);
        assert_eq!(listens(), 0);
        // The fetch that confirms them begins the listening, once.
        assert_eq!(fetch("2024-02-02T00:00:00Z", true).0, 200);
        assert_eq!(listens(), 1);
        assert_eq!(fetch("2024-02-03T00:00:00Z", true).0, 200);
        assert_eq!(listens(), 1);
    }

    #[test]
    fn declared_data_is_listed_planned_and_fetched_into_a_declared_relation() {
        let s = setup();
        ready(&s);
        let (status, list) = call(&s.hub, "POST", "fake/data", json!({}));
        assert_eq!(status, 200);
        let rows = list["datasets"].as_array().unwrap();
        assert_eq!(rows[0]["relation"], "fake.alt.d1.v1");
        assert_eq!(rows[0]["entity"]["scheme"], "JP_CODE");
        assert_eq!(rows[0]["storable"]["conditions"], json!(["own research"]));
        assert_eq!(
            (rows[0]["sealed"].clone(), rows[1]["sealed"].clone()),
            (json!(false), json!(true))
        );
        assert_eq!(rows[2]["not_used"]["code"], "SHAPE_NOT_USED");

        let ask = |extra: Value| {
            let mut body = json!({"id": "alt.d1"});
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            call(&s.hub, "POST", "fake/data", body)
        };
        // The plan reads only.
        let (status, plan) = ask(json!({}));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(plan["relation"], "fake.alt.d1.v1");
        assert_eq!(
            (plan["stored_rows"].clone(), plan["continues"].clone()),
            (json!(0), json!(false))
        );
        assert_eq!(
            (plan["terms_confirmed"].clone(), plan["sealing_off"].clone()),
            (json!(false), json!(false))
        );
        assert!(!s.root.join("data-plane").exists());

        // A fetch needs the confirmation of the call and, once, of the terms' conditions.
        let (status, body) = ask(json!({"fetch": true}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("HUMAN_CONFIRMATION_REQUIRED"))
        );
        let (status, body) = ask(json!({"fetch": true, "human_confirmed": true}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("TERMS_CONFIRMATION_REQUIRED"))
        );
        // The first fetch follows the cursor to the end: the past. Its row without the
        // source's publication is stored and held.
        let before = now_unix() * 1_000_000;
        let (status, first) =
            ask(json!({"fetch": true, "human_confirmed": true, "terms_confirmed": true}));
        assert_eq!(status, 200, "{first}");
        assert_eq!(
            (
                first["calls"].clone(),
                first["rows"].clone(),
                first["held"].clone()
            ),
            (json!(2), json!(3), json!(1))
        );
        assert_eq!(
            (first["done"].clone(), first["ordinary"].clone()),
            (json!(true), json!(false))
        );
        let saved = || -> Value {
            serde_json::from_slice(&fs::read(s.root.join("providers/fake/state.json")).unwrap())
                .unwrap()
        };
        let state = saved()["data"]["alt.d1/v1"].clone();
        assert_eq!(
            (state["cursor"].clone(), state["caught_up"].clone()),
            (json!("c2"), json!(true))
        );
        assert_eq!(
            state["terms_confirmed"]["conditions"],
            json!(["own research"])
        );

        // The next fetch continues from the cursor, without the terms asked again: an
        // ordinary one. The value stated again is a new row, readable from when it was
        // received although the source says it published it long ago.
        let (status, second) = ask(json!({"fetch": true, "human_confirmed": true}));
        assert_eq!(status, 200, "{second}");
        assert_eq!(
            (
                second["calls"].clone(),
                second["rows"].clone(),
                second["ordinary"].clone()
            ),
            (json!(1), json!(1), json!(true))
        );
        // The same answer again adds nothing and publishes nothing.
        let (_, third) = ask(json!({"fetch": true, "human_confirmed": true}));
        assert_eq!(
            (
                third["rows"].clone(),
                third["same"].clone(),
                third["view"].clone()
            ),
            (json!(0), json!(1), Value::Null)
        );

        let plane = qrp_data::DataPlane::new(&s.root);
        let view = plane.open_view().unwrap();
        let declared = view.declared("fake.alt.d1.v1").unwrap();
        assert_eq!(declared.rows(), 4);
        let mut rows = Vec::new();
        for chunk in declared.entity("7203") {
            for i in 0..chunk.len() {
                rows.push((
                    chunk.period(i),
                    chunk.batch(i),
                    chunk.usable_from(i),
                    chunk.published_at(i),
                    chunk.decimals(0).get(i),
                ));
            }
        }
        rows.sort_by_key(|row| (row.0, row.1));
        let day = |text: &str| qrp_provider::data::day(text).unwrap();
        let at = |text: &str| qrp_provider::data::micros(text);
        let published = at("2024-02-02T06:00:00Z");
        // The past with the source's publication: readable from that instant.
        assert_eq!(
            rows[0],
            (day("2024-02-01"), 1, published, published, Some(10.0))
        );
        // The past without it: held.
        assert_eq!(rows[1], (day("2024-02-02"), 1, None, None, Some(11.0)));
        // Ordinary: not before it was here.
        let (period, batch, usable, stated, value) = rows[2];
        assert_eq!(
            (period, batch, stated, value),
            (day("2024-02-02"), 2, at("2024-02-05T06:00:00Z"), Some(12.0))
        );
        assert!(usable.is_some_and(|usable| usable >= before));
        drop(view);

        // A period read again by hand: the same values are not added, the new entity's row
        // is (the past: without the source's publication it is held), and the saved progress
        // stays where it was.
        let (status, again) = ask(json!({"fetch": true, "human_confirmed": true,
            "period_from": "2024-02-01", "period_to": "2024-02-02"}));
        assert_eq!(status, 200, "{again}");
        assert_eq!(
            (
                again["rows"].clone(),
                again["same"].clone(),
                again["held"].clone()
            ),
            (json!(1), json!(1), json!(1))
        );
        assert_eq!(again["ordinary"], false);
        assert_eq!(saved()["data"]["alt.d1/v1"]["cursor"], "c2");
        // A row outside the period asked: the provider's fault, nothing is stored.
        let (status, body) = ask(json!({"fetch": true, "human_confirmed": true,
            "period_from": "2024-03-01"}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (502, Some("PROVIDER_BAD_ANSWER"))
        );
        assert_eq!(
            plane
                .open_view()
                .unwrap()
                .declared("fake.alt.d1.v1")
                .unwrap()
                .rows(),
            5
        );

        // A dataset declared sealed is not fetched while the Data Plane's sealing is off, and
        // one that is not used is refused with the reason.
        let sealed = json!({"id": "alt.sealed", "fetch": true, "human_confirmed": true});
        let (status, body) = call(&s.hub, "POST", "fake/data", sealed);
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("SEALING_OFF"))
        );
        let (status, plan) = call(&s.hub, "POST", "fake/data", json!({"id": "alt.sealed"}));
        assert_eq!((status, plan["sealing_off"].clone()), (200, json!(true)));
        let (status, body) = call(&s.hub, "POST", "fake/data", json!({"id": "alt.table"}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("SHAPE_NOT_USED"))
        );
        let (status, body) = call(&s.hub, "POST", "fake/data", json!({"id": "none"}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (404, Some("DATASET_NOT_FOUND"))
        );
    }

    #[test]
    fn a_declared_history_is_listed_planned_and_fetched_into_the_data_plane_in_batches() {
        let s = setup();
        ready(&s);
        // The datasets as declared, each with where it goes or why it is not used.
        let (status, list) = call(&s.hub, "POST", "fake/history", json!({}));
        assert_eq!(status, 200);
        let rows = list["datasets"].as_array().unwrap();
        assert_eq!(rows[0]["relation"], "crypto_bar_m1");
        assert_eq!(rows[1]["relation"], "fx_bar_m1");
        assert_eq!(rows[1]["storable"]["conditions"], json!(["own trading"]));
        assert_eq!(rows[2]["not_used"]["code"], "GRANULARITY_NOT_USED");
        assert_eq!(rows[3]["storable"]["value"], "UNKNOWN");

        let ask = |extra: Value| {
            let mut body = json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY",
                "to": "2024-02-04T00:00:00Z"});
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            call(&s.hub, "POST", "fake/history", body)
        };
        // The plan reads only: three days are three calls.
        let (status, plan) = ask(json!({}));
        assert_eq!(status, 200);
        assert_eq!(plan["from"], "2024-02-01T00:00:00Z");
        assert_eq!(
            (plan["calls"].clone(), plan["stored_through"].clone()),
            (json!(3), Value::Null)
        );
        assert_eq!(plan["terms_confirmed"], false);
        assert!(!s.root.join("data-plane").exists());

        // A fetch needs the confirmation of the call and, once, of the terms' conditions.
        let (status, body) = ask(json!({"fetch": true}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (400, Some("HUMAN_CONFIRMATION_REQUIRED"))
        );
        let (status, body) = ask(json!({"fetch": true, "human_confirmed": true}));
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("TERMS_CONFIRMATION_REQUIRED"))
        );
        assert_eq!(
            body["error"]["details"]["conditions"],
            json!(["own trading"])
        );
        let (status, done) =
            ask(json!({"fetch": true, "human_confirmed": true, "terms_confirmed": true}));
        assert_eq!(status, 200, "{done}");
        assert_eq!(
            (done["calls"].clone(), done["rows"].clone()),
            (json!(3), json!(3))
        );
        assert_eq!(
            (done["done"].clone(), done["through"].clone()),
            (json!(true), json!("2024-02-04T00:00:00Z"))
        );
        let view = qrp_data::DataPlane::new(&s.root).open_view().unwrap();
        assert_eq!(view.fx_bar_m1_coverage().map(|(rows, _, _)| rows), Some(3));
        drop(view);

        // The next fetch begins where this one ended (no terms asked again), and the same
        // period again stores nothing new.
        let (status, plan) = call(
            &s.hub,
            "POST",
            "fake/history",
            json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY", "to": "2024-02-05T00:00:00Z"}),
        );
        assert_eq!(status, 200);
        assert_eq!(
            (plan["from"].clone(), plan["calls"].clone()),
            (json!("2024-02-04T00:00:00Z"), json!(1))
        );
        assert_eq!(plan["terms_confirmed"], true);
        assert_eq!(plan["stored_through"], "2024-02-03T00:00:00Z");
        let (status, again) =
            ask(json!({"fetch": true, "human_confirmed": true, "from": "2024-02-01T00:00:00Z"}));
        assert_eq!(status, 200);
        assert_eq!(
            (again["rows"].clone(), again["view"].clone()),
            (json!(3), Value::Null)
        );
        let saved: Value =
            serde_json::from_slice(&fs::read(s.root.join("providers/fake/state.json")).unwrap())
                .unwrap();
        let state = &saved["history"]["FX/fx.m1/USD_JPY/MIN1"];
        assert_eq!(state["through"], "2024-02-04T00:00:00Z");
        assert_eq!(
            state["terms_confirmed"]["conditions"],
            json!(["own trading"])
        );

        // What is not declared storable is not stored, and an answer that lacks a declared
        // side stores nothing.
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/history",
            json!({"market": "FX", "id": "free", "symbol": "USD_JPY", "from": "2024-02-01T00:00:00Z",
                "to": "2024-02-02T00:00:00Z", "fetch": true, "human_confirmed": true, "terms_confirmed": true}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("TERMS_NOT_STORABLE"))
        );
        let (status, body) = call(
            &s.hub,
            "POST",
            "fake/history",
            json!({"market": "FX", "id": "fx.m1", "symbol": "GBP_USD", "to": "2024-02-02T00:00:00Z",
                "fetch": true, "human_confirmed": true, "terms_confirmed": true}),
        );
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (502, Some("PROVIDER_BAD_ANSWER"))
        );
        let view = qrp_data::DataPlane::new(&s.root).open_view().unwrap();
        assert!(view.fx_bars_m1("GBP_USD", i64::MIN, i64::MAX).is_empty());
        drop(view);
        // The failed batch leaves its line too: the code, and the call it stopped at.
        let logged: Vec<Value> = fs::read_dir(s.root.join("fx/log"))
            .unwrap()
            .flat_map(|entry| {
                fs::read_to_string(entry.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect();
        let failed = logged
            .iter()
            .find(|line| line["symbol"] == "GBP_USD")
            .unwrap();
        assert_eq!(
            (&failed["failed"], &failed["status"], &failed["failed_at"]),
            (
                &json!("PROVIDER_BAD_ANSWER"),
                &json!(502),
                &json!("2024-02-01T00:00:00Z")
            )
        );

        // The 1-minute bars of a crypto asset (its trades and their volume) go to their own
        // relation the same way; the spot asset is not a symbol it holds.
        let crypto = |symbol: &str, fetch: bool| {
            call(
                &s.hub,
                "POST",
                "fake/history",
                json!({"market": "CRYPTO", "id": "crypto.m1", "symbol": symbol,
                    "to": "2024-02-03T00:00:00Z", "fetch": fetch, "human_confirmed": fetch}),
            )
        };
        let (status, plan) = crypto("BTC_JPY", false);
        assert_eq!(status, 200, "{plan}");
        assert_eq!(
            (plan["relation"].clone(), plan["calls"].clone()),
            (json!("crypto_bar_m1"), json!(2))
        );
        assert_eq!(plan["stored_through"], Value::Null);
        let (status, done) = crypto("BTC_JPY", true);
        assert_eq!(status, 200, "{done}");
        assert_eq!(
            (done["rows"].clone(), done["done"].clone()),
            (json!(2), json!(true))
        );
        let (status, body) = crypto("BTC", true);
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (409, Some("SYMBOL_NOT_HELD"))
        );
        let view = qrp_data::DataPlane::new(&s.root).open_view().unwrap();
        assert_eq!(
            view.crypto_bar_m1_coverage().map(|(rows, _, _)| rows),
            Some(2)
        );
        let chunks = view.crypto_bars_m1("BTC_JPY", i64::MIN, i64::MAX);
        let bars = qrp_data::CryptoBarColumns::new(&chunks[0]);
        assert_eq!(
            bars.prices.map(|column| column[0]),
            [100.0, 103.0, 98.0, 101.0]
        );
        assert_eq!(bars.volume, [0.25, 0.25]);
        drop(chunks);
        let (_, plan) = crypto("BTC_JPY", false);
        assert_eq!(plan["stored_through"], "2024-02-02T00:00:00Z");
    }
}
