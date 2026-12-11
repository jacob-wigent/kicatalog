//! What KiCad has asked this server for, and what it got.
//!
//! KiCad gives no feedback of its own about the HTTP library: an unreachable server just makes
//! the library vanish from the chooser, and new categories need a KiCad restart. Recording
//! KiCad's requests lets the app say in plain words whether KiCad is connected, which
//! version it is, and whether it is working from an outdated category list.
//!
//! The same module keeps the last good response for each KiCad endpoint, so a failure while
//! building a response never reaches KiCad as an error (KiCad 10.0.8 can crash on a non-200
//! answer to its background poll).

use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

/// Requests kept for the log.
const KEEP: usize = 200;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone, Debug, Serialize)]
pub struct KicadRequest {
    /// Unix seconds.
    pub at: u64,
    pub path: String,
    pub user_agent: String,
    /// Whether the `Authorization: Token …` header matched the httplib file.
    pub token_ok: bool,
    /// Number of entries in the response (categories or parts), when it is a list.
    pub items: Option<usize>,
    /// Set when the response could not be built and the last good one was served instead.
    pub fallback: bool,
}

impl KicadRequest {
    pub fn from_kicad(&self) -> bool {
        self.user_agent.starts_with("KiCad/")
    }
}

#[derive(Default)]
struct Inner {
    requests: VecDeque<KicadRequest>,
    /// The category list KiCad last received, and when. KiCad only reads it when the library
    /// loads, so this is the list KiCad is working from.
    loaded_categories: Option<(u64, Value)>,
    last_good: HashMap<String, Value>,
}

pub struct Telemetry {
    started: u64,
    inner: Mutex<Inner>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Telemetry { started: now(), inner: Mutex::new(Inner::default()) }
    }
}

impl Telemetry {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic elsewhere must not stop the KiCad endpoints from answering.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Build a KiCad response with `build`. If it panics, serve the last good response for
    /// `key` (or `fallback`) instead, so KiCad always gets a 200. Returns the value and
    /// whether the fallback was used.
    pub fn respond(&self, key: &str, fallback: Value, build: impl FnOnce() -> Value) -> (Value, bool) {
        match catch_unwind(AssertUnwindSafe(build)) {
            Ok(v) => {
                self.inner().last_good.insert(key.to_string(), v.clone());
                (v, false)
            }
            Err(_) => {
                tracing::error!("building the KiCad response for {key} failed; serving the last good one");
                (self.inner().last_good.get(key).cloned().unwrap_or(fallback), true)
            }
        }
    }

    /// Log a request. Only requests that identify as KiCad (`KiCad/<version>` user agent,
    /// as observed in Milestone 0) count towards the connection state; others, such as a
    /// browser or curl, are only logged.
    pub fn record(&self, req: KicadRequest, categories: Option<&Value>) {
        let mut inner = self.inner();
        if let Some(c) = categories.filter(|_| req.from_kicad()) {
            inner.loaded_categories = Some((req.at, c.clone()));
        }
        inner.requests.push_back(req);
        while inner.requests.len() > KEEP {
            inner.requests.pop_front();
        }
    }

    /// The connection summary, given the categories the server would serve now and the
    /// names of running KiCad processes.
    pub fn report(&self, current_categories: &Value, kicad_running: Vec<String>, poll_seconds: u32) -> Report {
        let inner = self.inner();
        let now = now();
        let last = inner.requests.iter().rev().find(|r| r.from_kicad()).cloned();
        let categories_loaded_at = inner.loaded_categories.as_ref().map(|(t, _)| *t);
        let restart_needed =
            inner.loaded_categories.as_ref().is_some_and(|(_, loaded)| loaded != current_categories);
        let kicad_version = inner
            .requests
            .iter()
            .rev()
            .find_map(|r| r.user_agent.strip_prefix("KiCad/").map(|v| v.split_whitespace().next().unwrap_or(v).to_string()));
        let bad_token = last.as_ref().is_some_and(|r| !r.token_ok);
        let state = connection_state(ConnectionInput {
            now,
            poll_seconds,
            kicad_running: !kicad_running.is_empty(),
            last_request_at: last.as_ref().map(|r| r.at),
            categories_loaded: categories_loaded_at.is_some(),
            restart_needed,
            bad_token,
        });
        Report {
            state,
            message: state.message().to_string(),
            server_started: self.started,
            now,
            kicad_running,
            kicad_version,
            last_request_at: last.map(|r| r.at),
            categories_loaded_at,
            restart_needed,
            requests: inner.requests.iter().rev().take(50).cloned().collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    /// KiCad loaded the library from this server and is polling it.
    Connected,
    /// KiCad loaded an older category list; it only re-reads categories at startup.
    RestartNeeded,
    /// Requests arrive with the wrong token: the httplib file is not the one this server wrote.
    BadToken,
    /// KiCad is running but has not loaded the library from this server (yet).
    NotLoaded,
    /// KiCad loaded the library earlier but has stopped polling (schematic editor closed).
    Idle,
    /// No KiCad process is running.
    KicadNotRunning,
}

impl ConnectionState {
    pub fn message(self) -> &'static str {
        match self {
            ConnectionState::Connected => "Connected to KiCad",
            ConnectionState::RestartNeeded => {
                "KiCad needs a restart to see the current part categories (it reads them only at startup)"
            }
            ConnectionState::BadToken => {
                "KiCad is using a different httplib file; run KiCad setup and restart KiCad"
            }
            ConnectionState::NotLoaded => {
                "KiCad is running but hasn't loaded the parts library from KiCatalog. If the schematic \
                 editor is open, close and reopen it; if this persists, check KiCad setup"
            }
            ConnectionState::Idle => "KiCad isn't polling right now (no schematic editor open)",
            ConnectionState::KicadNotRunning => "KiCad isn't running",
        }
    }
}

pub struct ConnectionInput {
    pub now: u64,
    pub poll_seconds: u32,
    pub kicad_running: bool,
    pub last_request_at: Option<u64>,
    pub categories_loaded: bool,
    pub restart_needed: bool,
    pub bad_token: bool,
}

pub fn connection_state(i: ConnectionInput) -> ConnectionState {
    if i.bad_token {
        return ConnectionState::BadToken;
    }
    if i.restart_needed {
        return ConnectionState::RestartNeeded;
    }
    if !i.kicad_running {
        return ConnectionState::KicadNotRunning;
    }
    if !i.categories_loaded {
        return ConnectionState::NotLoaded;
    }
    // KiCad polls every `poll_seconds`; allow for a missed poll or two.
    let recent = i.last_request_at.is_some_and(|t| i.now.saturating_sub(t) <= 3 * i.poll_seconds as u64);
    if recent { ConnectionState::Connected } else { ConnectionState::Idle }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub state: ConnectionState,
    pub message: String,
    pub server_started: u64,
    pub now: u64,
    pub kicad_running: Vec<String>,
    pub kicad_version: Option<String>,
    pub last_request_at: Option<u64>,
    pub categories_loaded_at: Option<u64>,
    pub restart_needed: bool,
    /// Most recent first.
    pub requests: Vec<KicadRequest>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn input() -> ConnectionInput {
        ConnectionInput {
            now: 1_000,
            poll_seconds: 30,
            kicad_running: true,
            last_request_at: Some(990),
            categories_loaded: true,
            restart_needed: false,
            bad_token: false,
        }
    }

    #[test]
    fn states() {
        assert_eq!(connection_state(input()), ConnectionState::Connected);
        assert_eq!(connection_state(ConnectionInput { last_request_at: Some(800), ..input() }), ConnectionState::Idle);
        assert_eq!(connection_state(ConnectionInput { categories_loaded: false, ..input() }), ConnectionState::NotLoaded);
        assert_eq!(connection_state(ConnectionInput { kicad_running: false, ..input() }), ConnectionState::KicadNotRunning);
        assert_eq!(
            connection_state(ConnectionInput { restart_needed: true, kicad_running: false, ..input() }),
            ConnectionState::RestartNeeded
        );
        assert_eq!(connection_state(ConnectionInput { bad_token: true, ..input() }), ConnectionState::BadToken);
    }

    #[test]
    fn panics_serve_the_last_good_response() {
        let t = Telemetry::default();
        let (v, fell_back) = t.respond("categories", json!([]), || json!([{ "id": "resistor" }]));
        assert!(!fell_back);
        assert_eq!(v, json!([{ "id": "resistor" }]));
        let (v, fell_back) = t.respond("categories", json!([]), || panic!("index broke"));
        assert!(fell_back);
        assert_eq!(v, json!([{ "id": "resistor" }]), "last good response");
        let (v, fell_back) = t.respond("never-served", json!([]), || panic!("index broke"));
        assert!(fell_back);
        assert_eq!(v, json!([]), "fallback when nothing was served before");
    }

    #[test]
    fn changed_categories_mean_a_restart() {
        let t = Telemetry::default();
        let loaded = json!([{ "id": "resistor", "name": "Resistors" }]);
        let req = |path: &str| KicadRequest {
            at: now(),
            path: path.into(),
            user_agent: "KiCad/10.0.8 (Windows)".into(),
            token_ok: true,
            items: Some(1),
            fallback: false,
        };
        t.record(req("categories.json"), Some(&loaded));
        t.record(req("parts/category/resistor.json"), None);
        // A browser or curl request without the token is logged but changes nothing.
        let other = KicadRequest { user_agent: "curl/8".into(), token_ok: false, ..req("categories.json") };
        t.record(other, Some(&json!([])));
        let r = t.report(&loaded, vec!["kicad.exe".into()], 30);
        assert_eq!(r.state, ConnectionState::Connected);
        assert_eq!(r.kicad_version.as_deref(), Some("10.0.8"));
        let now_serving = json!([{ "id": "resistor", "name": "Resistors" }, { "id": "ic", "name": "ICs" }]);
        let r = t.report(&now_serving, vec!["kicad.exe".into()], 30);
        assert_eq!(r.state, ConnectionState::RestartNeeded);
        assert_eq!(r.requests[0].user_agent, "curl/8", "most recent first, all clients logged");
        assert_eq!(r.requests[1].path, "parts/category/resistor.json");
    }
}
