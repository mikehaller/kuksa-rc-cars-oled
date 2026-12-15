// SPDX-License-Identifier: Apache-2.0
//! Kuksa Databroker client (VAL v2 gRPC).
//!
//! Runs in a background thread with its own current-thread tokio runtime
//! and keeps a [`BrokerState`] up to date:
//!
//! * `GetServerInfo`  → Databroker name + version
//! * `ListMetadata`   → signal/actuator counts from the metadata catalog
//! * `Subscribe`      → the signals the pages actually display: only the
//!   paths referenced by the page templates, unless a page uses the
//!   `${rate}` builtin — then every catalog signal is subscribed so the
//!   "VSS Updates/Second" counter sees the real update load (the initial
//!   burst right after (re)connect is skipped).
//!
//! The render loop in `main.rs` only reads the shared state — no gRPC
//! code on the hot path.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tonic::transport::Channel;
use tonic::Request;

// VAL v2 gRPC client types from the official kuksa-rust-sdk, which
// generates them from the upstream protos — no vendored copies here.
use kuksa_rust_sdk::v2_proto as proto;
use proto::val_client::ValClient;

use crate::{log_info, log_warn};
use proto::{
    value, DataType, Datapoint, EntryType, GetServerInfoRequest, ListMetadataRequest,
    SubscribeRequest,
};

/// Re-fetch server info + metadata this often while subscribed.
const REFRESH: Duration = Duration::from_secs(30);
/// Reconnect delay after a connection error.
const RETRY: Duration = Duration::from_secs(1);
/// Messages buffered by the Databroker for this slow subscriber.
const BUFFER_SIZE: u32 = 8;
/// Metadata root branch.
const METADATA_ROOT: &str = "Vehicle";

/// Shared view of the broker state for the render loop.
#[derive(Clone)]
pub struct BrokerState {
    inner: Arc<Inner>,
}

struct Inner {
    server_name: Mutex<Option<String>>,
    server_version: Mutex<Option<String>>,
    signals: AtomicUsize,
    actors: AtomicUsize,
    connected: AtomicBool,
    /// Cumulative datapoint notifications since (re)connect.
    updates: AtomicU64,
    /// Whether the update rate is needed (`${rate}` on a page): then
    /// every catalog signal is subscribed; otherwise only the watched
    /// paths are (much less traffic for a display client).
    rate_counting: AtomicBool,
    /// Failed connection attempts since the last successful connect
    /// (startup status line and reconnect page).
    retries: AtomicU64,
    /// Unix seconds of the most recent disconnect (0 = connected or
    /// never connected); drives the reconnect page's "down for" timer.
    disconnect_unix: AtomicU64,
    /// Whether a connection was ever established (the reconnect page
    /// only appears after the first successful connect).
    ever_connected: AtomicBool,
    /// Latest value of every watched signal (display strings).  Only
    /// the few watched signals live here, so snapshots copy a small map
    /// (the large catalog/units maps are shared via `Arc` instead).
    values: Mutex<HashMap<String, String>>,
    /// Signals whose latest value is kept (derived from the page
    /// templates); everything else is only counted for the rate.
    watch: Mutex<HashSet<String>>,
    /// All paths of the metadata catalog (for `!ERR` detection).
    catalog: Mutex<Arc<HashSet<String>>>,
    /// Unit of every catalog path (for `${path[unit]}`).
    units: Mutex<Arc<HashMap<String, String>>>,
}

/// Unix seconds right now (0 on clock errors).
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Immutable snapshot of the broker state for one rendered frame.
pub struct State {
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub signals: usize,
    pub actors: usize,
    pub connected: bool,
    pub updates: u64,
    /// Failed connection attempts since the last successful connect.
    pub retries: u64,
    /// Unix seconds of the most recent disconnect (0 = connected).
    pub disconnect_unix: u64,
    /// Whether a connection was ever established.
    pub ever_connected: bool,
    /// Latest watched-signal values (see [`State::value`]).
    pub values: HashMap<String, String>,
    /// All paths of the metadata catalog.  Shared with the broker state
    /// (`Arc`), so snapshots only bump a refcount.
    pub catalog: Arc<HashSet<String>>,
    /// Unit of every catalog path.
    pub units: Arc<HashMap<String, String>>,
}

impl Default for BrokerState {
    fn default() -> Self {
        Self::new()
    }
}

impl BrokerState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                server_name: Mutex::new(None),
                server_version: Mutex::new(None),
                signals: AtomicUsize::new(0),
                actors: AtomicUsize::new(0),
                connected: AtomicBool::new(false),
                updates: AtomicU64::new(0),
                rate_counting: AtomicBool::new(false),
                retries: AtomicU64::new(0),
                disconnect_unix: AtomicU64::new(0),
                ever_connected: AtomicBool::new(false),
                values: Mutex::new(HashMap::new()),
                watch: Mutex::new(HashSet::new()),
                catalog: Mutex::new(Arc::new(HashSet::new())),
                units: Mutex::new(Arc::new(HashMap::new())),
            }),
        }
    }

    pub fn set_server(&self, name: &str, version: &str) {
        *self.inner.server_name.lock().unwrap() = Some(name.to_string());
        *self.inner.server_version.lock().unwrap() = Some(version.to_string());
    }

    pub fn set_counts(&self, signals: usize, actors: usize) {
        self.inner.signals.store(signals, Ordering::Relaxed);
        self.inner.actors.store(actors, Ordering::Relaxed);
    }

    pub fn set_connected(&self, connected: bool) {
        self.inner.connected.store(connected, Ordering::Relaxed);
    }

    pub fn add_updates(&self, n: u64) {
        self.inner.updates.fetch_add(n, Ordering::Relaxed);
    }

    /// Enable full-catalog subscription + update-rate counting (only
    /// worth it while a page shows `${rate}`).
    pub fn set_rate_counting(&self, on: bool) {
        self.inner.rate_counting.store(on, Ordering::Relaxed);
    }

    /// Whether the update rate is being counted (see [`Self::set_rate_counting`]).
    pub fn rate_counting(&self) -> bool {
        self.inner.rate_counting.load(Ordering::Relaxed)
    }

    /// One more failed connection attempt (startup/reconnect status).
    pub fn add_retry(&self) {
        self.inner.retries.fetch_add(1, Ordering::Relaxed);
    }

    /// A connection was established: reset the retry counter and the
    /// disconnect timestamp, remember that we have been connected.
    pub fn note_connect(&self) {
        self.inner.ever_connected.store(true, Ordering::Relaxed);
        self.inner.retries.store(0, Ordering::Relaxed);
        self.inner.disconnect_unix.store(0, Ordering::Relaxed);
    }

    /// The connection dropped: stamp the disconnect time (the reconnect
    /// page measures "down for" from it).
    pub fn note_disconnect(&self) {
        self.inner
            .disconnect_unix
            .store(unix_now(), Ordering::Relaxed);
    }

    pub fn record_value(&self, path: &str, value: String) {
        self.inner
            .values
            .lock()
            .unwrap()
            .insert(path.to_string(), value);
    }

    /// Set the signals whose latest value should be kept (the paths
    /// referenced by the page templates).
    pub fn set_watch(&self, paths: Vec<String>) {
        let mut watch = self.inner.watch.lock().unwrap();
        watch.clear();
        watch.extend(paths);
    }

    pub fn is_watched(&self, path: &str) -> bool {
        self.inner.watch.lock().unwrap().contains(path)
    }

    pub fn set_catalog(&self, paths: &[String]) {
        *self.inner.catalog.lock().unwrap() =
            Arc::new(paths.iter().cloned().collect::<HashSet<_>>());
    }

    pub fn set_units(&self, units: &[(String, String)]) {
        *self.inner.units.lock().unwrap() = Arc::new(
            units
                .iter()
                .map(|(path, unit)| (path.clone(), unit.clone()))
                .collect::<HashMap<_, _>>(),
        );
    }

    /// Consistent-enough snapshot for one rendered frame.
    pub fn snapshot(&self) -> State {
        State {
            server_name: self.inner.server_name.lock().unwrap().clone(),
            server_version: self.inner.server_version.lock().unwrap().clone(),
            signals: self.inner.signals.load(Ordering::Relaxed),
            actors: self.inner.actors.load(Ordering::Relaxed),
            connected: self.inner.connected.load(Ordering::Relaxed),
            updates: self.inner.updates.load(Ordering::Relaxed),
            retries: self.inner.retries.load(Ordering::Relaxed),
            disconnect_unix: self.inner.disconnect_unix.load(Ordering::Relaxed),
            ever_connected: self.inner.ever_connected.load(Ordering::Relaxed),
            values: self.inner.values.lock().unwrap().clone(),
            catalog: self.inner.catalog.lock().unwrap().clone(),
            units: self.inner.units.lock().unwrap().clone(),
        }
    }
}

impl State {
    /// Latest display value of a watched signal, if known.
    pub fn value(&self, path: &str) -> Option<&str> {
        self.values.get(path).map(|s| s.as_str())
    }

    /// True when `path` exists in the metadata catalog.
    pub fn has_path(&self, path: &str) -> bool {
        self.catalog.contains(path)
    }

    /// Unit of `path` from the catalog, if known.
    pub fn unit(&self, path: &str) -> Option<&str> {
        self.units.get(path).map(|s| s.as_str())
    }
}

/// Spawn the background client thread.  Returns immediately; the thread
/// reconnects forever until the process exits.
pub fn spawn(state: BrokerState, endpoint: String, token: Option<String>) {
    std::thread::Builder::new()
        .name("kuksa-broker".to_string())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(client_loop(state, endpoint, token));
        })
        .expect("spawn kuksa-broker thread");
}

async fn client_loop(state: BrokerState, endpoint: String, token: Option<String>) {
    loop {
        if let Err(e) = run_once(&state, &endpoint, token.as_deref()).await {
            state.add_retry();
            // Connection lost / failed: log the reason and the retry at
            // info level so the lifecycle is visible in the log.
            log_info!("databroker: {} — reconnecting in {}s", e, RETRY.as_secs());
        }
        tokio::time::sleep(RETRY).await;
    }
}

type BoxErr = Box<dyn Error + Send + Sync>;

/// One connection attempt: server info, metadata, then the update
/// subscription.  Returns on error or when the subscription closes; the
/// caller reconnects.
async fn run_once(state: &BrokerState, endpoint: &str, token: Option<&str>) -> Result<(), BoxErr> {
    let channel = Channel::from_shared(endpoint.to_string())?
        .connect()
        .await?;
    let mut client = ValClient::new(channel);

    // Server info (name + version).
    let (name, version) = fetch_server_info(&mut client, token).await?;
    state.set_server(&name, &version);

    // Metadata catalog: count signals and actuators, collect paths
    // and units (templates can address both).
    let (signals, actors, paths, units) = fetch_metadata(&mut client, token).await?;
    state.set_counts(signals, actors);
    state.set_catalog(&paths);
    state.set_units(&units);
    state.set_connected(true);
    state.note_connect();

    if paths.is_empty() {
        return Err("no signals in metadata catalog".into());
    }

    // Connection established: log the endpoint (protocol, host, port)
    // plus what the Databroker reports about itself via GetServerInfo.
    log_info!(
        "databroker: connected to {} — server: {} {} (kuksa VAL v2)",
        endpoint,
        name,
        version
    );

    // Subscribe only to what the display needs: with `${rate}` in use,
    // every catalog signal (the update counter needs the full load);
    // otherwise just the paths the page templates reference.  This keeps
    // the traffic (and the client's resource use) proportional to what
    // is actually shown.
    let subscribe_paths: Vec<String> = if state.rate_counting() {
        paths
    } else {
        paths.into_iter().filter(|p| state.is_watched(p)).collect()
    };
    if subscribe_paths.is_empty() {
        // Nothing to display from the databroker: an empty subscription
        // would be rejected, so keep the connection state fresh with
        // periodic server-info checks instead.
        loop {
            tokio::time::sleep(REFRESH).await;
            if let Err(e) = fetch_server_info(&mut client, token).await {
                state.set_connected(false);
                state.note_disconnect();
                return Err(e);
            }
        }
    }
    let mut req = Request::new(SubscribeRequest {
        signal_paths: subscribe_paths,
        buffer_size: BUFFER_SIZE,
        filter: None,
    });
    attach_token(&mut req, token);
    let mut stream = client.subscribe(req).await?.into_inner();

    // The Databroker sends the current value of every entry right after
    // subscribing; skip that first burst so the rate shows real updates.
    let mut skip = true;
    loop {
        tokio::select! {
            msg = stream.message() => {
                match msg {
                    Ok(Some(resp)) => {
                        // Record watched values (also during the initial
                        // burst — that is when static signals arrive).
                        for (path, dp) in &resp.entries {
                            if state.is_watched(path) {
                                if let Some(s) = datapoint_to_string(dp) {
                                    state.record_value(path, s);
                                }
                            }
                        }
                        if skip {
                            skip = false;
                            continue;
                        }
                        state.add_updates(resp.entries.len() as u64);
                    }
                    Ok(None) => {
                        state.set_connected(false);
                        state.note_disconnect();
                        return Err("subscription closed by broker".into());
                    }
                    Err(e) => {
                        state.set_connected(false);
                        state.note_disconnect();
                        return Err(Box::new(e) as BoxErr);
                    }
                }
            }
            _ = tokio::time::sleep(REFRESH) => {
                // Periodic refresh of server info + catalog counts.
                if let Ok((name, version)) = fetch_server_info(&mut client, token).await {
                    state.set_server(&name, &version);
                }
                match fetch_metadata(&mut client, token).await {
                    Ok((signals, actors, paths, units)) => {
                        state.set_counts(signals, actors);
                        state.set_catalog(&paths);
                        state.set_units(&units);
                    }
                    Err(e) => log_warn!("databroker: metadata refresh failed: {}", e),
                }
            }
        }
    }
}

/// Result of a one-shot broker connection (no subscription).
pub struct CatalogInfo {
    pub server_name: String,
    pub server_version: String,
    /// All signal paths from the metadata catalog.
    pub paths: Vec<String>,
}

/// One-shot connection: server info + catalog paths, no subscription.
/// Used by the `signals` and `check` commands.  `Err` message on failure
/// or timeout.
pub fn fetch_catalog(
    endpoint: &str,
    token: Option<&str>,
    timeout: Duration,
) -> Result<CatalogInfo, String> {
    let endpoint = endpoint.to_string();
    let token = token.map(|s| s.to_string());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        tokio::time::timeout(timeout, fetch_catalog_async(&endpoint, token.as_deref()))
            .await
            .map_err(|_| format!("connection to {} timed out", endpoint))?
            .map_err(|e| e.to_string())
    })
}

async fn fetch_catalog_async(endpoint: &str, token: Option<&str>) -> Result<CatalogInfo, BoxErr> {
    let channel = Channel::from_shared(endpoint.to_string())?
        .connect()
        .await?;
    let mut client = ValClient::new(channel);
    let (name, version) = fetch_server_info(&mut client, token).await?;
    let (_signals, _actors, paths, _units) = fetch_metadata(&mut client, token).await?;
    Ok(CatalogInfo {
        server_name: name,
        server_version: version,
        paths,
    })
}

/// `GetServerInfo` → (name, version).
async fn fetch_server_info(
    client: &mut ValClient<Channel>,
    token: Option<&str>,
) -> Result<(String, String), BoxErr> {
    let mut req = Request::new(GetServerInfoRequest {});
    attach_token(&mut req, token);
    let info = client.get_server_info(req).await?.into_inner();
    Ok((info.name, info.version))
}

/// Display string for any scalar datapoint (floats compact: "23" not
/// "23.0", "12.6" stays).
fn datapoint_to_string(dp: &Datapoint) -> Option<String> {
    match dp.value.as_ref().and_then(|v| v.typed_value.as_ref()) {
        Some(value::TypedValue::String(s)) => Some(s.clone()),
        Some(value::TypedValue::Bool(b)) => Some(if *b { "true" } else { "false" }.to_string()),
        Some(value::TypedValue::Int32(i)) => Some(i.to_string()),
        Some(value::TypedValue::Int64(i)) => Some(i.to_string()),
        Some(value::TypedValue::Uint32(u)) => Some(u.to_string()),
        Some(value::TypedValue::Uint64(u)) => Some(u.to_string()),
        Some(value::TypedValue::Float(f)) => Some(compact_f64(*f as f64)),
        Some(value::TypedValue::Double(d)) => Some(compact_f64(*d)),
        _ => None,
    }
}

fn compact_f64(f: f64) -> String {
    let s = format!("{:.1}", f);
    if s.ends_with(".0") {
        s.trim_end_matches(".0").to_string()
    } else {
        s
    }
}

/// `ListMetadata` → (signal count, actuator count, signal paths).
///
/// Branch nodes carry no data type and are not counted; every entry with
/// a data type is a signal (actuators included).
async fn fetch_metadata(
    client: &mut ValClient<Channel>,
    token: Option<&str>,
) -> Result<(usize, usize, Vec<String>, Vec<(String, String)>), BoxErr> {
    let mut req = Request::new(ListMetadataRequest {
        root: METADATA_ROOT.to_string(),
        filter: String::new(),
    });
    attach_token(&mut req, token);
    let resp = client.list_metadata(req).await?.into_inner();

    let mut signals = 0usize;
    let mut actors = 0usize;
    let mut paths = Vec::new();
    let mut units = Vec::new();
    for m in resp.metadata {
        if m.data_type == DataType::Unspecified.into() {
            continue; // branch node
        }
        signals += 1;
        if m.entry_type == EntryType::Actuator.into() {
            actors += 1;
        }
        if !m.unit.is_empty() {
            units.push((m.path.clone(), m.unit.clone()));
        }
        paths.push(m.path);
    }
    Ok((signals, actors, paths, units))
}

/// Attach the optional JWT auth token (Kuksa convention: `auth-token`
/// metadata header).  No-op when no token is configured.
fn attach_token<T: prost::Message>(req: &mut Request<T>, token: Option<&str>) {
    let Some(token) = token else {
        return;
    };
    let Ok(value) = token.parse() else {
        eprintln!("kuksa-broker: invalid auth-token value");
        return;
    };
    req.metadata_mut().insert("auth-token", value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::value::TypedValue;
    use proto::{Datapoint, Value};

    fn dp(typed: TypedValue) -> Datapoint {
        Datapoint {
            timestamp: None,
            value: Some(Value {
                typed_value: Some(typed),
            }),
        }
    }

    #[test]
    fn datapoint_string_variants() {
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::String("x".into()))).as_deref(),
            Some("x")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Bool(true))).as_deref(),
            Some("true")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Bool(false))).as_deref(),
            Some("false")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Int32(-7))).as_deref(),
            Some("-7")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Uint64(42))).as_deref(),
            Some("42")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Float(1.5))).as_deref(),
            Some("1.5")
        );
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::Double(23.0))).as_deref(),
            Some("23")
        );
        // Unsupported variant yields None.
        assert_eq!(
            datapoint_to_string(&dp(TypedValue::StringArray(Default::default()))),
            None
        );
        // Missing value yields None.
        assert_eq!(
            datapoint_to_string(&Datapoint {
                timestamp: None,
                value: None,
            }),
            None
        );
    }

    #[test]
    fn compact_f64_formats() {
        assert_eq!(compact_f64(23.0), "23");
        assert_eq!(compact_f64(12.6), "12.6");
        assert_eq!(compact_f64(-0.4), "-0.4");
    }

    #[test]
    fn state_snapshot_roundtrip() {
        let bs = BrokerState::new();
        bs.set_server("databroker", "0.7.2");
        bs.set_counts(10, 2);
        bs.set_connected(true);
        bs.add_updates(5);
        bs.record_value("Vehicle.X", "1".to_string());
        let s = bs.snapshot();
        assert_eq!(s.server_name.as_deref(), Some("databroker"));
        assert_eq!(s.server_version.as_deref(), Some("0.7.2"));
        assert_eq!((s.signals, s.actors), (10, 2));
        assert!(s.connected);
        assert_eq!(s.updates, 5);
        assert_eq!(s.value("Vehicle.X"), Some("1"));
        assert_eq!(s.value("Vehicle.Missing"), None);
    }

    #[test]
    fn attach_token_inserts_header() {
        let mut req = Request::new(GetServerInfoRequest {});
        attach_token(&mut req, Some("mytoken"));
        assert_eq!(
            req.metadata()
                .get("auth-token")
                .map(|v| v.to_str().unwrap()),
            Some("mytoken")
        );
        // No token: header untouched.
        let mut req = Request::new(GetServerInfoRequest {});
        attach_token(&mut req, None);
        assert!(req.metadata().get("auth-token").is_none());
    }

    #[test]
    fn attach_token_invalid_value_is_ignored() {
        let mut req = Request::new(GetServerInfoRequest {});
        // Invalid header value: must not panic, header stays empty.
        attach_token(&mut req, Some("in valid\n"));
        assert!(req.metadata().get("auth-token").is_none());
    }
}

#[cfg(test)]
mod server_tests {
    use super::*;
    use proto::val_server::{Val, ValServer};
    use tonic::codegen::async_trait;
    use tonic::codegen::tokio_stream::Stream;

    /// A stream that yields exactly one item and then ends.
    struct OnceStream<I>(Option<I>);

    impl<I> Unpin for OnceStream<I> {}

    impl<I> Stream for OnceStream<I> {
        type Item = I;
        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<I>> {
            std::task::Poll::Ready(self.get_mut().0.take())
        }
    }

    struct MockVal {
        /// `signal_paths` of the SubscribeRequest, if the client
        /// subscribed at all (None = no subscription happened).
        subscribed: std::sync::Arc<std::sync::Mutex<Option<Vec<String>>>>,
    }

    #[async_trait]
    impl Val for MockVal {
        type SubscribeStream = OnceStream<Result<proto::SubscribeResponse, tonic::Status>>;
        type SubscribeByIdStream = OnceStream<Result<proto::SubscribeByIdResponse, tonic::Status>>;
        type OpenProviderStreamStream =
            OnceStream<Result<proto::OpenProviderStreamResponse, tonic::Status>>;

        async fn get_value(
            &self,
            _: tonic::Request<proto::GetValueRequest>,
        ) -> Result<tonic::Response<proto::GetValueResponse>, tonic::Status> {
            Ok(tonic::Response::new(proto::GetValueResponse {
                data_point: None,
            }))
        }

        async fn get_values(
            &self,
            _: tonic::Request<proto::GetValuesRequest>,
        ) -> Result<tonic::Response<proto::GetValuesResponse>, tonic::Status> {
            unimplemented!()
        }

        async fn subscribe(
            &self,
            req: tonic::Request<proto::SubscribeRequest>,
        ) -> Result<tonic::Response<Self::SubscribeStream>, tonic::Status> {
            *self.subscribed.lock().unwrap() = Some(req.into_inner().signal_paths);
            let mut entries = std::collections::HashMap::new();
            // One watched value.
            entries.insert(
                "Vehicle.A".to_string(),
                Datapoint {
                    timestamp: None,
                    value: Some(proto::Value {
                        typed_value: Some(value::TypedValue::Float(12.5)),
                    }),
                },
            );
            let stream: Self::SubscribeStream =
                OnceStream(Some(Ok(proto::SubscribeResponse { entries })));
            Ok(tonic::Response::new(stream))
        }

        async fn subscribe_by_id(
            &self,
            _: tonic::Request<proto::SubscribeByIdRequest>,
        ) -> Result<tonic::Response<Self::SubscribeByIdStream>, tonic::Status> {
            unimplemented!()
        }

        async fn actuate(
            &self,
            _: tonic::Request<proto::ActuateRequest>,
        ) -> Result<tonic::Response<proto::ActuateResponse>, tonic::Status> {
            unimplemented!()
        }

        async fn actuate_stream(
            &self,
            _: tonic::Request<tonic::Streaming<proto::ActuateRequest>>,
        ) -> Result<tonic::Response<proto::ActuateResponse>, tonic::Status> {
            unimplemented!()
        }

        async fn batch_actuate(
            &self,
            _: tonic::Request<proto::BatchActuateRequest>,
        ) -> Result<tonic::Response<proto::BatchActuateResponse>, tonic::Status> {
            unimplemented!()
        }

        async fn list_metadata(
            &self,
            _: tonic::Request<proto::ListMetadataRequest>,
        ) -> Result<tonic::Response<proto::ListMetadataResponse>, tonic::Status> {
            let meta = |path: &str, data_type: i32, entry_type: i32| proto::Metadata {
                path: path.to_string(),
                id: 0,
                data_type,
                entry_type,
                description: String::new(),
                comment: String::new(),
                deprecation: String::new(),
                unit: String::new(),
                allowed_values: None,
                min: None,
                max: None,
                min_sample_interval: None,
            };
            Ok(tonic::Response::new(proto::ListMetadataResponse {
                metadata: vec![
                    // Two signals (one actuator), one branch node (ignored).
                    meta(
                        "Vehicle.A",
                        DataType::Float as i32,
                        proto::EntryType::Sensor as i32,
                    ),
                    meta(
                        "Vehicle.B",
                        DataType::String as i32,
                        proto::EntryType::Actuator as i32,
                    ),
                    meta("Vehicle.Branch", DataType::Unspecified as i32, 0),
                ],
            }))
        }

        async fn publish_value(
            &self,
            _: tonic::Request<proto::PublishValueRequest>,
        ) -> Result<tonic::Response<proto::PublishValueResponse>, tonic::Status> {
            unimplemented!()
        }

        async fn open_provider_stream(
            &self,
            _: tonic::Request<tonic::Streaming<proto::OpenProviderStreamRequest>>,
        ) -> Result<tonic::Response<Self::OpenProviderStreamStream>, tonic::Status> {
            unimplemented!()
        }

        async fn get_server_info(
            &self,
            _: tonic::Request<proto::GetServerInfoRequest>,
        ) -> Result<tonic::Response<proto::GetServerInfoResponse>, tonic::Status> {
            Ok(tonic::Response::new(proto::GetServerInfoResponse {
                name: "mock-broker".to_string(),
                version: "1.2.3".to_string(),
                commit_hash: String::new(),
            }))
        }
    }

    /// Bind an ephemeral port and return its number.
    fn ephemeral_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    /// Start MockVal on an ephemeral port; returns (port, capture).
    /// The capture receives the `signal_paths` of the SubscribeRequest.
    async fn spawn_mock_val() -> (u16, std::sync::Arc<std::sync::Mutex<Option<Vec<String>>>>) {
        let port = ephemeral_port();
        let addr = format!("127.0.0.1:{}", port).parse().unwrap();
        let subscribed = std::sync::Arc::new(std::sync::Mutex::new(None));
        let cap = std::sync::Arc::clone(&subscribed);
        tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(ValServer::new(MockVal { subscribed: cap }))
                .serve(addr)
                .await
        });
        // Wait until the server accepts connections (async sleep: the
        // test runtime must keep running the server task).
        for _ in 0..50 {
            if std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        (port, subscribed)
    }

    #[tokio::test]
    async fn run_once_populates_state() {
        let (port, subscribed) = spawn_mock_val().await;

        let state = BrokerState::new();
        // The subscription stream ends right after the initial burst, so
        // run_once returns an error — the state is what we assert.
        state.set_watch(vec!["Vehicle.A".to_string()]);
        let result = run_once(&state, &format!("http://127.0.0.1:{}", port), None).await;
        assert!(result.is_err(), "subscription closed -> expected error");
        // Only the displayed signal was subscribed — the catalog holds
        // two signals (Vehicle.A, Vehicle.B), Vehicle.B stays out.
        assert_eq!(
            subscribed.lock().unwrap().as_deref(),
            Some(&["Vehicle.A".to_string()][..])
        );

        let s = state.snapshot();
        assert_eq!(s.server_name.as_deref(), Some("mock-broker"));
        assert_eq!(s.server_version.as_deref(), Some("1.2.3"));
        // 2 typed entries, branch node ignored.
        assert_eq!(s.signals, 2);
        assert_eq!(s.actors, 1);
        // The subscription stream ended, so the client marked itself
        // disconnected again (and returned an error above).
        assert!(!s.connected);
        // Watched value recorded from the subscription burst; the catalog
        // and units are populated from ListMetadata.
        assert_eq!(s.value("Vehicle.A"), Some("12.5"));
        assert!(s.has_path("Vehicle.A"));
        assert!(!s.has_path("Vehicle.Branch"));
    }

    #[tokio::test]
    async fn subscription_covers_all_signals_when_rate_is_used() {
        // With `${rate}` in use the update counter needs the full load:
        // every catalog signal gets subscribed.
        let (port, subscribed) = spawn_mock_val().await;
        let state = BrokerState::new();
        state.set_watch(vec!["Vehicle.A".to_string()]);
        state.set_rate_counting(true);
        let _ = run_once(&state, &format!("http://127.0.0.1:{}", port), None).await;
        let mut paths = subscribed.lock().unwrap().clone().expect("subscribed");
        paths.sort();
        assert_eq!(
            paths,
            vec!["Vehicle.A".to_string(), "Vehicle.B".to_string()]
        );
    }

    #[tokio::test]
    async fn no_subscription_when_nothing_is_displayed() {
        // Nothing watched and no rate: no SubscribeRequest at all — the
        // client heartbeats instead (cancelled here via timeout).
        let (port, subscribed) = spawn_mock_val().await;
        let state = BrokerState::new();
        let result = tokio::time::timeout(
            Duration::from_millis(300),
            run_once(&state, &format!("http://127.0.0.1:{}", port), None),
        )
        .await;
        assert!(result.is_err(), "heartbeat loop -> expected timeout");
        assert!(subscribed.lock().unwrap().is_none(), "must not subscribe");
    }
}
