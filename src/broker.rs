// SPDX-License-Identifier: Apache-2.0
//! Kuksa Databroker client (VAL v2 gRPC).
//!
//! Runs in a background thread with its own current-thread tokio runtime
//! and keeps a [`BrokerState`] up to date:
//!
//! * `GetServerInfo`  → Databroker name + version
//! * `ListMetadata`   → signal/actuator counts from the metadata catalog
//! * `Subscribe`      → counts every datapoint notification for all
//!   signals, which yields the real "VSS Updates/Second" as observed by
//!   this client (the initial burst right after (re)connect is skipped).
//!
//! The render loop in `main.rs` only reads the shared state — no gRPC
//! code on the hot path.

use std::collections::HashMap;
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tonic::transport::Channel;
use tonic::Request;

// Generated from proto/kuksa/val/v2/*.proto (build.rs).  Wrapped in a
// module so the proto's `Error` message does not collide with
// `std::error::Error`.
#[allow(clippy::result_large_err, clippy::doc_overindented_list_items)] // generated code
pub mod proto {
    tonic::include_proto!("kuksa.val.v2");
}

use proto::val_client::ValClient;
use proto::{
    signal_id, value, DataType, Datapoint, EntryType, GetServerInfoRequest, GetValueRequest,
    ListMetadataRequest, SignalId, SubscribeRequest,
};

/// VSS signal where the signal provider publishes its own version.
const PROVIDER_VERSION_PATH: &str = "Vehicle.Constants.System.SignalProvider.Version";

/// Signals whose latest value is kept for the system page.  All of them
/// arrive through the existing subscription; the watch list keeps the
/// per-message filtering cheap.
const WATCH: [&str; 10] = [
    "Vehicle.ControlUnit.Central.Health.Resources.Utilization.CPU",
    "Vehicle.ControlUnit.Central.Health.Resources.Utilization.GPU",
    "Vehicle.ControlUnit.Central.Health.Resources.Utilization.Memory",
    "Vehicle.ControlUnit.Central.Health.Resources.Storage.FreePercent",
    "Vehicle.Constants.System.Power.Mode",
    "Vehicle.ControlUnit.Central.Health.Resources.Power",
    "Vehicle.Powertrain.TractionBattery.CurrentVoltage",
    "Vehicle.Powertrain.TractionBattery.CurrentCurrent",
    "Vehicle.Connectivity.DefaultIPv4Address",
    "Vehicle.Connectivity.Network.IsAvailable",
];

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
    provider_version: Mutex<Option<String>>,
    signals: AtomicUsize,
    actors: AtomicUsize,
    connected: AtomicBool,
    /// Cumulative datapoint notifications since (re)connect.
    updates: AtomicU64,
    /// Latest value of every WATCH signal (display strings).
    values: Mutex<HashMap<String, String>>,
}

/// Immutable snapshot of the broker state for one rendered frame.
pub struct State {
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub provider_version: Option<String>,
    pub signals: usize,
    pub actors: usize,
    pub connected: bool,
    pub updates: u64,
    /// Latest WATCH-signal values (see [`State::value`]).
    pub values: HashMap<String, String>,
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
                provider_version: Mutex::new(None),
                signals: AtomicUsize::new(0),
                actors: AtomicUsize::new(0),
                connected: AtomicBool::new(false),
                updates: AtomicU64::new(0),
                values: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn set_server(&self, name: &str, version: &str) {
        *self.inner.server_name.lock().unwrap() = Some(name.to_string());
        *self.inner.server_version.lock().unwrap() = Some(version.to_string());
    }

    pub fn set_provider_version(&self, version: &str) {
        *self.inner.provider_version.lock().unwrap() = Some(version.to_string());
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

    pub fn record_value(&self, path: &str, value: String) {
        self.inner
            .values
            .lock()
            .unwrap()
            .insert(path.to_string(), value);
    }

    /// Consistent-enough snapshot for one rendered frame.
    pub fn snapshot(&self) -> State {
        State {
            server_name: self.inner.server_name.lock().unwrap().clone(),
            server_version: self.inner.server_version.lock().unwrap().clone(),
            provider_version: self.inner.provider_version.lock().unwrap().clone(),
            signals: self.inner.signals.load(Ordering::Relaxed),
            actors: self.inner.actors.load(Ordering::Relaxed),
            connected: self.inner.connected.load(Ordering::Relaxed),
            updates: self.inner.updates.load(Ordering::Relaxed),
            values: self.inner.values.lock().unwrap().clone(),
        }
    }
}

impl State {
    /// Latest display value of a WATCH signal, if known.
    pub fn value(&self, path: &str) -> Option<&str> {
        self.values.get(path).map(|s| s.as_str())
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
            eprintln!("kuksa-broker: {} — reconnecting in {}s", e, RETRY.as_secs());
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

    // Metadata catalog: count signals and actuators, collect paths.
    let (signals, actors, paths) = fetch_metadata(&mut client, token).await?;
    state.set_counts(signals, actors);
    state.set_connected(true);

    // Provider version: read once via Get (the subscription keeps it fresh
    // if the provider republishes).
    if paths.iter().any(|p| p == PROVIDER_VERSION_PATH) {
        if let Ok(v) = fetch_signal_string(&mut client, PROVIDER_VERSION_PATH, token).await {
            state.set_provider_version(&v);
        }
    }

    if paths.is_empty() {
        return Err("no signals in metadata catalog".into());
    }

    // Subscribe to every signal; count datapoint notifications.
    let mut req = Request::new(SubscribeRequest {
        signal_paths: paths,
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
                        // Keep the provider version fresh even during the
                        // initial burst (that response carries it too).
                        if let Some(v) = resp.entries.get(PROVIDER_VERSION_PATH) {
                            if let Some(s) = datapoint_string(v) {
                                state.set_provider_version(&s);
                            }
                        }
                        // Record watch-list values (also during the initial
                        // burst — that is when static signals arrive).
                        for (path, dp) in &resp.entries {
                            if WATCH.contains(&path.as_str()) {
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
                        return Err("subscription closed by broker".into());
                    }
                    Err(e) => {
                        state.set_connected(false);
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
                    Ok((signals, actors, _)) => {
                        state.set_counts(signals, actors);
                    }
                    Err(e) => eprintln!("kuksa-broker: metadata refresh failed: {}", e),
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
    let (_signals, _actors, paths) = fetch_metadata(&mut client, token).await?;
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

/// `GetValue` for one signal path → its string value (if any).
async fn fetch_signal_string(
    client: &mut ValClient<Channel>,
    path: &str,
    token: Option<&str>,
) -> Result<String, BoxErr> {
    let mut req = Request::new(GetValueRequest {
        signal_id: Some(SignalId {
            signal: Some(signal_id::Signal::Path(path.to_string())),
        }),
    });
    attach_token(&mut req, token);
    let resp = client.get_value(req).await?.into_inner();
    match resp.data_point.and_then(|dp| datapoint_string(&dp)) {
        Some(s) => Ok(s),
        None => Err(format!("no string value for {}", path).into()),
    }
}

/// String payload of a Datapoint, if present.
fn datapoint_string(dp: &Datapoint) -> Option<String> {
    match dp.value.as_ref().and_then(|v| v.typed_value.as_ref()) {
        Some(value::TypedValue::String(s)) => Some(s.clone()),
        _ => None,
    }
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
) -> Result<(usize, usize, Vec<String>), BoxErr> {
    let mut req = Request::new(ListMetadataRequest {
        root: METADATA_ROOT.to_string(),
        filter: String::new(),
    });
    attach_token(&mut req, token);
    let resp = client.list_metadata(req).await?.into_inner();

    let mut signals = 0usize;
    let mut actors = 0usize;
    let mut paths = Vec::new();
    for m in resp.metadata {
        if m.data_type == DataType::Unspecified.into() {
            continue; // branch node
        }
        signals += 1;
        if m.entry_type == EntryType::Actuator.into() {
            actors += 1;
        }
        paths.push(m.path);
    }
    Ok((signals, actors, paths))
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
    fn datapoint_string_only_strings() {
        assert_eq!(
            datapoint_string(&dp(TypedValue::Int32(1))),
            None,
            "datapoint_string is for string payloads only"
        );
        assert_eq!(
            datapoint_string(&dp(TypedValue::String("v".into()))).as_deref(),
            Some("v")
        );
    }

    #[test]
    fn state_snapshot_roundtrip() {
        let bs = BrokerState::new();
        bs.set_server("databroker", "0.7.2");
        bs.set_provider_version("0.1.0");
        bs.set_counts(10, 2);
        bs.set_connected(true);
        bs.add_updates(5);
        bs.record_value("Vehicle.X", "1".to_string());
        let s = bs.snapshot();
        assert_eq!(s.server_name.as_deref(), Some("databroker"));
        assert_eq!(s.server_version.as_deref(), Some("0.7.2"));
        assert_eq!(s.provider_version.as_deref(), Some("0.1.0"));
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

    fn dp_string(s: &str) -> Datapoint {
        Datapoint {
            timestamp: None,
            value: Some(proto::Value {
                typed_value: Some(value::TypedValue::String(s.to_string())),
            }),
        }
    }

    struct MockVal;

    #[async_trait]
    impl Val for MockVal {
        type SubscribeStream = OnceStream<Result<proto::SubscribeResponse, tonic::Status>>;
        type SubscribeByIdStream = OnceStream<Result<proto::SubscribeByIdResponse, tonic::Status>>;
        type OpenProviderStreamStream =
            OnceStream<Result<proto::OpenProviderStreamResponse, tonic::Status>>;

        async fn get_value(
            &self,
            request: tonic::Request<proto::GetValueRequest>,
        ) -> Result<tonic::Response<proto::GetValueResponse>, tonic::Status> {
            let path = request
                .into_inner()
                .signal_id
                .and_then(|s| s.signal)
                .and_then(|sig| match sig {
                    proto::signal_id::Signal::Path(p) => Some(p),
                    _ => None,
                });
            let dp = if path.as_deref() == Some(PROVIDER_VERSION_PATH) {
                Some(dp_string("9.9.9"))
            } else {
                None
            };
            Ok(tonic::Response::new(proto::GetValueResponse {
                data_point: dp,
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
            _: tonic::Request<proto::SubscribeRequest>,
        ) -> Result<tonic::Response<Self::SubscribeStream>, tonic::Status> {
            let mut entries = std::collections::HashMap::new();
            // The provider version arrives through the subscription too.
            entries.insert(PROVIDER_VERSION_PATH.to_string(), dp_string("9.9.9"));
            // One watch-list value.
            entries.insert(
                WATCH[0].to_string(),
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
                    // Two signals (one actuator), one branch node (ignored),
                    // plus the provider-version signal.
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
                    meta(
                        PROVIDER_VERSION_PATH,
                        DataType::String as i32,
                        proto::EntryType::Sensor as i32,
                    ),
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

    #[tokio::test]
    async fn run_once_populates_state() {
        let port = ephemeral_port();
        let addr = format!("127.0.0.1:{}", port).parse().unwrap();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(ValServer::new(MockVal))
                .serve(addr)
                .await
        });

        // Wait until the server accepts connections.
        for _ in 0..50 {
            if std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let state = BrokerState::new();
        // The subscription stream ends right after the initial burst, so
        // run_once returns an error — the state is what we assert.
        let result = run_once(&state, &format!("http://127.0.0.1:{}", port), None).await;
        assert!(result.is_err(), "subscription closed -> expected error");

        let s = state.snapshot();
        assert_eq!(s.server_name.as_deref(), Some("mock-broker"));
        assert_eq!(s.server_version.as_deref(), Some("1.2.3"));
        assert_eq!(s.provider_version.as_deref(), Some("9.9.9"));
        // 3 typed entries, branch node ignored.
        assert_eq!(s.signals, 3);
        assert_eq!(s.actors, 1);
        // The subscription stream ended, so the client marked itself
        // disconnected again (and returned an error above).
        assert!(!s.connected);
        // Watch-list value recorded from the subscription burst.
        assert_eq!(s.value(WATCH[0]), Some("12.5"));

        server.abort();
    }
}
