use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer, SigningKey};
use native_tls::TlsConnector;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, Runtime, command};
use tungstenite::{
    Message, WebSocket, client as ws_client, stream::MaybeTlsStream,
};
use url::Url;

use super::stats::StatsState;

const BUDDY_STATUS_CHANGED: &str = "buddy:status-changed";
const BUDDY_PEERS_UPDATED: &str = "buddy:peers-updated";
const BUDDY_ERROR: &str = "buddy:error";
const BUDDY_REACTION: &str = "buddy:reaction";

const ONLINE_TIMEOUT_SECS: u64 = 15;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const SOCKET_POLL_TIMEOUT: Duration = Duration::from_millis(200);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const STATS_PUSH_INTERVAL: Duration = Duration::from_secs(2);
const MAX_RECONNECT_DELAY_SECS: u64 = 30;
const MAX_PENDING_REACTIONS: usize = 32;
const PROTOCOL_VERSION: u8 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuddyConfig {
    pub server_url: String,
    pub room_id: String,
    pub room_secret: String,
    pub nickname: String,
}

impl Default for BuddyConfig {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            room_id: String::new(),
            room_secret: String::new(),
            nickname: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodayStats {
    pub key_presses: u64,
    pub mouse_clicks: u64,
    pub active_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfo {
    pub nickname: String,
    pub client_id: String,
    pub online: bool,
    pub today: TodayStats,
    pub first_seen_at: u64,
    pub last_seen_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuddyStatus {
    pub connected: bool,
    pub client_id: Option<String>,
    pub nickname: String,
    pub peers: Vec<PeerInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuddyReaction {
    pub from_client_id: String,
    pub from_nickname: String,
    pub emoji: String,
    pub received_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedBuddyConfig {
    version: u8,
    enabled: bool,
    config: BuddyConfig,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedDeviceIdentity {
    version: u8,
    private_key: String,
}

#[derive(Clone)]
struct DeviceIdentity {
    device_id: String,
    public_key: String,
    signing_key: SigningKey,
}

impl DeviceIdentity {
    fn load_or_create(path: &Path) -> Result<Self, String> {
        if let Some(raw) = read_file_with_previous(path)? {
            let stored: PersistedDeviceIdentity = serde_json::from_slice(&raw)
                .map_err(|error| format!("parse buddy device identity: {error}"))?;
            if stored.version != 1 {
                return Err(format!(
                    "unsupported buddy device identity version {}",
                    stored.version
                ));
            }
            let private_key = URL_SAFE_NO_PAD
                .decode(stored.private_key.as_bytes())
                .map_err(|error| format!("decode buddy device identity: {error}"))?;
            let key_bytes: [u8; 32] = private_key
                .try_into()
                .map_err(|_| "buddy device identity has an invalid length".to_string())?;
            return Ok(Self::from_signing_key(SigningKey::from_bytes(&key_bytes)));
        }

        let signing_key = SigningKey::generate(&mut rand::rngs::OsRng);
        let identity = Self::from_signing_key(signing_key);
        let stored = PersistedDeviceIdentity {
            version: 1,
            private_key: URL_SAFE_NO_PAD.encode(identity.signing_key.to_bytes()),
        };
        let encoded = serde_json::to_vec_pretty(&stored)
            .map_err(|error| format!("encode buddy device identity: {error}"))?;
        write_atomic_private(path, &encoded)?;
        Ok(identity)
    }

    fn from_signing_key(signing_key: SigningKey) -> Self {
        let public_bytes = signing_key.verifying_key().to_bytes();
        let public_key = URL_SAFE_NO_PAD.encode(public_bytes);
        let device_id = hex(&Sha256::digest(public_bytes));
        Self {
            device_id,
            public_key,
            signing_key,
        }
    }
}

struct InnerState {
    generation: u64,
    config: Option<BuddyConfig>,
    enabled: bool,
    connected: bool,
    client_id: Option<String>,
    nickname: String,
    peers: HashMap<String, PeerInfo>,
    hidden_peers: HashSet<String>,
    pending_reactions: VecDeque<BuddyReaction>,
}

struct WorkerControl {
    cancel: Arc<AtomicBool>,
}

pub struct BuddyState {
    inner: Arc<Mutex<InnerState>>,
    stats: StatsState,
    identity: DeviceIdentity,
    config_path: PathBuf,
    control: Mutex<WorkerControl>,
    generation: AtomicU64,
}

impl BuddyState {
    pub fn initialize<R: Runtime>(
        app_handle: &AppHandle<R>,
        stats: StatsState,
    ) -> Result<Self, String> {
        let app_data = app_handle
            .path()
            .app_data_dir()
            .map_err(|error| format!("resolve app data directory: {error}"))?;
        fs::create_dir_all(&app_data)
            .map_err(|error| format!("create app data directory: {error}"))?;

        let identity = DeviceIdentity::load_or_create(&app_data.join("buddy-device.json"))?;
        let config_path = app_data.join("buddy-config.json");
        let legacy_path = app_data
            .join("tauri-plugin-pinia")
            .join("buddy.json");
        let persisted = load_persisted_config(&config_path, &legacy_path);
        let config = persisted.as_ref().map(|value| value.config.clone());
        let enabled = persisted.as_ref().is_some_and(|value| value.enabled);
        let nickname = config
            .as_ref()
            .map(|value| value.nickname.clone())
            .unwrap_or_default();

        let state = Self {
            inner: Arc::new(Mutex::new(InnerState {
                generation: 0,
                config: config.clone(),
                enabled,
                connected: false,
                client_id: None,
                nickname,
                peers: HashMap::new(),
                hidden_peers: HashSet::new(),
                pending_reactions: VecDeque::new(),
            })),
            stats,
            identity,
            config_path,
            control: Mutex::new(WorkerControl {
                cancel: Arc::new(AtomicBool::new(false)),
            }),
            generation: AtomicU64::new(0),
        };

        if enabled {
            if let Some(config) = config {
                if validate_config(&config).is_ok() {
                    let (generation, cancel) = state.prepare_worker();
                    if let Ok(mut inner) = state.inner.lock() {
                        inner.generation = generation;
                    }
                    state.spawn_worker(app_handle.clone(), config, generation, cancel);
                }
            }
        }

        Ok(state)
    }

    fn prepare_worker(&self) -> (u64, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut control) = self.control.lock() {
            control.cancel.store(true, Ordering::SeqCst);
            control.cancel = cancel.clone();
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        (generation, cancel)
    }

    fn spawn_worker<R: Runtime>(
        &self,
        app_handle: AppHandle<R>,
        config: BuddyConfig,
        generation: u64,
        cancel: Arc<AtomicBool>,
    ) {
        let inner = self.inner.clone();
        let stats = self.stats.clone();
        let identity = self.identity.clone();
        thread::spawn(move || {
            relay_worker(
                app_handle,
                inner,
                stats,
                identity,
                config,
                generation,
                cancel,
            );
        });
    }

    fn invalidate_worker(&self) -> u64 {
        if let Ok(control) = self.control.lock() {
            control.cancel.store(true, Ordering::SeqCst);
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut inner) = self.inner.lock() {
            inner.generation = generation;
        }
        generation
    }

    pub fn shutdown(&self) {
        self.invalidate_worker();
    }

    fn persist_config(&self, config: Option<&BuddyConfig>, enabled: bool) -> Result<(), String> {
        let stored = PersistedBuddyConfig {
            version: 1,
            enabled,
            config: config.cloned().unwrap_or_default(),
        };
        let encoded = serde_json::to_vec_pretty(&stored)
            .map_err(|error| format!("encode buddy config: {error}"))?;
        write_atomic_private(&self.config_path, &encoded)
    }
}

fn load_persisted_config(
    native_path: &Path,
    legacy_path: &Path,
) -> Option<PersistedBuddyConfig> {
    if let Ok(Some(raw)) = read_file_with_previous(native_path) {
        match serde_json::from_slice::<PersistedBuddyConfig>(&raw) {
            Ok(mut stored) if stored.version == 1 => {
                stored.config.server_url = stored.config.server_url.trim().to_string();
                stored.config.room_id = stored.config.room_id.trim().to_string();
                stored.config.nickname = stored.config.nickname.trim().to_string();
                return Some(stored);
            }
            Ok(_) => eprintln!("[buddy] unsupported native config version"),
            Err(error) => eprintln!("[buddy] ignored invalid native config: {error}"),
        }
    }

    let raw = fs::read(legacy_path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let string = |snake: &str, camel: &str| {
        value
            .get(snake)
            .or_else(|| value.get(camel))
            .and_then(|item| item.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let config = BuddyConfig {
        server_url: string("server_url", "serverUrl").trim().to_string(),
        room_id: string("room_id", "roomId").trim().to_string(),
        room_secret: string("room_secret", "roomSecret"),
        nickname: string("nickname", "nickname").trim().to_string(),
    };
    if validate_config(&config).is_err() {
        return None;
    }

    let stored = PersistedBuddyConfig {
        version: 1,
        enabled: true,
        config,
    };
    let encoded = serde_json::to_vec_pretty(&stored).ok()?;
    if let Err(error) = write_atomic_private(native_path, &encoded) {
        eprintln!("[buddy] could not persist migrated config: {error}");
    }
    Some(stored)
}

fn validate_config(config: &BuddyConfig) -> Result<(), String> {
    validate_config_shape(config)?;
    if config.server_url.trim().is_empty()
        || config.room_id.trim().is_empty()
        || config.room_secret.is_empty()
        || config.nickname.trim().is_empty()
    {
        return Err("好友连接的所有配置项均为必填".into());
    }
    if config.room_id.len() > 128 || config.room_secret.len() > 256 {
        return Err("房间配置过长".into());
    }
    if config.nickname.len() > 192 || config.nickname.chars().count() > 64 {
        return Err("昵称过长".into());
    }
    if config
        .room_id
        .chars()
        .chain(config.server_url.chars())
        .chain(config.room_secret.chars())
        .chain(config.nickname.chars())
        .any(char::is_control)
    {
        return Err("房间配置不能包含控制字符".into());
    }
    build_ws_endpoint(&config.server_url).map(|_| ())
}

fn normalize_config(mut config: BuddyConfig) -> BuddyConfig {
    config.server_url = config.server_url.trim().to_owned();
    config.room_id = config.room_id.trim().to_owned();
    config.nickname = config.nickname.trim().to_owned();
    config
}

fn validate_draft_config(config: &BuddyConfig) -> Result<(), String> {
    validate_config_shape(config)
}

fn validate_config_shape(config: &BuddyConfig) -> Result<(), String> {
    if config.server_url.len() > 2048 {
        return Err("服务器地址过长".into());
    }
    if config.room_id.len() > 128 || config.room_secret.len() > 256 {
        return Err("房间配置过长".into());
    }
    if config.nickname.len() > 192 || config.nickname.chars().count() > 64 {
        return Err("昵称过长".into());
    }
    if config
        .room_id
        .chars()
        .chain(config.room_secret.chars())
        .chain(config.nickname.chars())
        .any(char::is_control)
    {
        return Err("房间配置不能包含控制字符".into());
    }
    Ok(())
}

fn build_ws_endpoint(server_url: &str) -> Result<String, String> {
    let mut url = Url::parse(server_url.trim()).map_err(|error| format!("服务器地址无效: {error}"))?;
    let secure = match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => return Err("服务器地址必须使用 http、https、ws 或 wss".into()),
    };
    let host = url.host_str().ok_or_else(|| "服务器地址缺少主机名".to_string())?;
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if !secure && !loopback {
        return Err("非本机好友服务器必须使用 https 或 wss 加密连接".into());
    }
    url.set_username("").map_err(|_| "服务器地址不能包含用户名".to_string())?;
    url.set_password(None).map_err(|_| "服务器地址不能包含密码".to_string())?;
    url.set_query(None);
    url.set_fragment(None);
    let mut path = url.path().trim_end_matches('/').to_string();
    if !path.ends_with("/ws") {
        path.push_str("/ws");
    }
    url.set_path(&path);
    url.set_query(Some("v=2"));
    url.set_scheme(if secure { "wss" } else { "ws" })
        .map_err(|_| "无法生成 WebSocket 地址".to_string())?;
    Ok(url.to_string())
}

fn auth_canonical(
    challenge: &str,
    device_id: &str,
    public_key: &str,
    room_id: &str,
    room_secret: &str,
    nickname: &str,
) -> String {
    let room_proof = URL_SAFE_NO_PAD.encode(Sha256::digest(room_secret.as_bytes()));
    format!(
        "bongocat-relay-auth-v2\n{challenge}\n{device_id}\n{public_key}\n{room_id}\n{room_proof}\n{nickname}"
    )
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn make_status(inner: &InnerState) -> BuddyStatus {
    let mut peers: Vec<PeerInfo> = inner
        .peers
        .values()
        .filter(|peer| {
            !inner.hidden_peers.contains(&peer.client_id)
                && inner.client_id.as_deref() != Some(peer.client_id.as_str())
        })
        .cloned()
        .collect();
    peers.sort_by(|left, right| {
        right
            .online
            .cmp(&left.online)
            .then_with(|| right.last_seen_at.cmp(&left.last_seen_at))
            .then_with(|| left.first_seen_at.cmp(&right.first_seen_at))
            .then_with(|| left.client_id.cmp(&right.client_id))
    });
    BuddyStatus {
        connected: inner.connected,
        client_id: inner.client_id.clone(),
        nickname: inner.nickname.clone(),
        peers,
    }
}

#[command]
pub async fn start_buddy<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
    mut config: BuddyConfig,
) -> Result<(), String> {
    config.server_url = config.server_url.trim().to_string();
    config.room_id = config.room_id.trim().to_string();
    config.nickname = config.nickname.trim().to_string();
    config = normalize_config(config);
    validate_config(&config)?;

    state.persist_config(Some(&config), true)?;
    let (generation, cancel) = state.prepare_worker();
    {
        let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        inner.generation = generation;
        inner.config = Some(config.clone());
        inner.enabled = true;
        inner.connected = false;
        inner.client_id = None;
        inner.nickname = config.nickname.clone();
        inner.peers.clear();
        inner.hidden_peers.clear();
        inner.pending_reactions.clear();
        let status = make_status(&inner);
        let _ = app_handle.emit(BUDDY_STATUS_CHANGED, status);
    }
    state.spawn_worker(app_handle, config, generation, cancel);
    Ok(())
}

#[command]
pub async fn stop_buddy<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
) -> Result<(), String> {
    state.invalidate_worker();

    let (status, config) = {
        let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        inner.enabled = false;
        inner.connected = false;
        inner.client_id = None;
        for peer in inner.peers.values_mut() {
            peer.online = false;
        }
        (make_status(&inner), inner.config.clone())
    };
    state.persist_config(config.as_ref(), false)?;
    let _ = app_handle.emit(BUDDY_STATUS_CHANGED, status);
    Ok(())
}

#[command]
pub async fn save_buddy_config(
    state: tauri::State<'_, BuddyState>,
    config: BuddyConfig,
) -> Result<(), String> {
    let config = normalize_config(config);
    validate_draft_config(&config)?;

    let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常")?;
    state.persist_config(Some(&config), inner.enabled)?;
    inner.nickname = config.nickname.clone();
    inner.config = Some(config);
    Ok(())
}

#[command]
pub async fn get_buddy_config(
    state: tauri::State<'_, BuddyState>,
) -> Result<BuddyConfig, String> {
    let inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
    Ok(inner.config.clone().unwrap_or_default())
}

#[command]
pub async fn get_buddy_status(
    state: tauri::State<'_, BuddyState>,
) -> Result<BuddyStatus, String> {
    let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
    let now = now_secs();
    for peer in inner.peers.values_mut() {
        if now.saturating_sub(peer.last_seen_at) > ONLINE_TIMEOUT_SECS {
            peer.online = false;
        }
    }
    Ok(make_status(&inner))
}

#[command]
pub async fn remove_buddy_peer<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
    client_id: String,
) -> Result<(), String> {
    let peers = {
        let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        inner.hidden_peers.insert(client_id.clone());
        inner.peers.remove(&client_id);
        make_status(&inner).peers
    };
    let _ = app_handle.emit(BUDDY_PEERS_UPDATED, peers);
    Ok(())
}

#[command]
pub async fn take_buddy_reactions(
    state: tauri::State<'_, BuddyState>,
) -> Result<Vec<BuddyReaction>, String> {
    let mut inner = state.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
    Ok(inner.pending_reactions.drain(..).collect())
}

type BuddySocket = WebSocket<MaybeTlsStream<TcpStream>>;

fn relay_worker<R: Runtime>(
    app_handle: AppHandle<R>,
    inner: Arc<Mutex<InnerState>>,
    stats: StatsState,
    identity: DeviceIdentity,
    config: BuddyConfig,
    generation: u64,
    cancel: Arc<AtomicBool>,
) {
    let mut reconnect_delay = Duration::from_secs(1);

    while !cancel.load(Ordering::SeqCst) {
        let connection = connect_authenticated(&identity, &config);
        match connection {
            Ok((mut socket, client_id)) => {
                reconnect_delay = Duration::from_secs(1);
                publish_connected(&app_handle, &inner, generation, client_id);

                let result = run_connected_socket(
                    &app_handle,
                    &inner,
                    &stats,
                    &mut socket,
                    generation,
                    &cancel,
                );
                publish_disconnected(&app_handle, &inner, generation);
                if let Err(error) = result {
                    if !cancel.load(Ordering::SeqCst) {
                        let _ = app_handle.emit(BUDDY_ERROR, error);
                    }
                }
            }
            Err(error) => {
                if !cancel.load(Ordering::SeqCst) {
                    let _ = app_handle.emit(BUDDY_ERROR, error);
                }
            }
        }

        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let jitter_bound = (reconnect_delay.as_millis() / 2).max(1) as u64;
        let jitter = rand::thread_rng().gen_range(0..=jitter_bound);
        let total = reconnect_delay + Duration::from_millis(jitter);
        interruptible_sleep(total, &cancel);
        reconnect_delay =
            (reconnect_delay * 2).min(Duration::from_secs(MAX_RECONNECT_DELAY_SECS));
    }
}

fn connect_authenticated(
    identity: &DeviceIdentity,
    config: &BuddyConfig,
) -> Result<(BuddySocket, String), String> {
    let endpoint = build_ws_endpoint(&config.server_url)?;
    let mut socket = connect_socket(&endpoint)?;
    set_socket_timeouts(&socket, AUTH_TIMEOUT)?;

    let challenge_message = read_json_message(&mut socket, "认证挑战")?;
    if challenge_message.get("type").and_then(|value| value.as_str()) != Some("challenge") {
        return Err("好友服务器未返回认证挑战".into());
    }
    if challenge_message
        .get("version")
        .and_then(|value| value.as_u64())
        != Some(PROTOCOL_VERSION as u64)
    {
        return Err("好友服务器协议版本不兼容".into());
    }
    let challenge = challenge_message
        .get("challenge")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .ok_or_else(|| "好友服务器返回了无效认证挑战".to_string())?;

    let canonical = auth_canonical(
        challenge,
        &identity.device_id,
        &identity.public_key,
        &config.room_id,
        &config.room_secret,
        &config.nickname,
    );
    let signature = URL_SAFE_NO_PAD.encode(identity.signing_key.sign(canonical.as_bytes()).to_bytes());
    let authenticate = serde_json::json!({
        "type": "authenticate",
        "version": PROTOCOL_VERSION,
        "deviceId": identity.device_id,
        "publicKey": identity.public_key,
        "roomId": config.room_id,
        "roomSecret": config.room_secret,
        "nickname": config.nickname,
        "signature": signature,
    });
    socket
        .send(Message::Text(authenticate.to_string().into()))
        .map_err(|error| format!("发送好友身份认证失败: {error}"))?;

    let welcome_message = read_json_message(&mut socket, "连接确认")?;
    match welcome_message.get("type").and_then(|value| value.as_str()) {
        Some("welcome") => {
            let client_id = welcome_message
                .get("clientId")
                .and_then(|value| value.as_str())
                .filter(|value| *value == identity.device_id)
                .ok_or_else(|| "好友服务器确认的设备身份不一致".to_string())?;
            set_socket_timeouts(&socket, SOCKET_POLL_TIMEOUT)?;
            Ok((socket, client_id.to_string()))
        }
        Some("error") => {
            let message = welcome_message
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("好友服务器拒绝连接");
            Err(message.to_string())
        }
        _ => Err("好友服务器返回了无效连接确认".into()),
    }
}

fn connect_socket(endpoint: &str) -> Result<BuddySocket, String> {
    let parsed = Url::parse(endpoint).map_err(|error| format!("解析服务器地址失败: {error}"))?;
    let secure = parsed.scheme() == "wss";
    let host = parsed
        .host_str()
        .ok_or_else(|| "服务器地址缺少主机名".to_string())?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "服务器地址缺少端口".to_string())?;
    let addresses: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|error| format!("解析服务器地址失败: {error}"))?
        .collect();
    if addresses.is_empty() {
        return Err("服务器地址没有可用 IP".into());
    }

    let mut last_error = None;
    let mut tcp = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        format!(
            "连接好友服务器超时: {}",
            last_error.unwrap_or(std::io::Error::other("unknown connection error"))
        )
    })?;
    let _ = tcp.set_nodelay(true);

    let transport = if secure {
        let connector = TlsConnector::new().map_err(|error| format!("初始化 TLS 失败: {error}"))?;
        let tls = connector
            .connect(host, tcp)
            .map_err(|error| format!("好友服务器 TLS 握手失败: {error}"))?;
        MaybeTlsStream::NativeTls(tls)
    } else {
        MaybeTlsStream::Plain(tcp)
    };

    ws_client(endpoint, transport)
        .map(|(socket, _)| socket)
        .map_err(|error| format!("WebSocket 握手失败: {error}"))
}

fn set_socket_timeouts(socket: &BuddySocket, timeout: Duration) -> Result<(), String> {
    let set = |stream: &TcpStream| -> Result<(), String> {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|error| format!("设置读取超时失败: {error}"))?;
        stream
            .set_write_timeout(Some(Duration::from_secs(8)))
            .map_err(|error| format!("设置写入超时失败: {error}"))
    };
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => set(stream),
        MaybeTlsStream::NativeTls(stream) => set(stream.get_ref()),
        _ => Ok(()),
    }
}

fn read_json_message(
    socket: &mut BuddySocket,
    stage: &str,
) -> Result<serde_json::Value, String> {
    match socket.read() {
        Ok(Message::Text(text)) => serde_json::from_str(text.as_str())
            .map_err(|error| format!("{stage}消息不是有效 JSON: {error}")),
        Ok(Message::Close(frame)) => Err(format!(
            "{stage}前服务器关闭连接: {}",
            frame.map_or_else(|| "无原因".to_string(), |value| value.reason.to_string())
        )),
        Ok(_) => Err(format!("{stage}消息类型无效")),
        Err(error) => Err(format!("读取{stage}失败: {error}")),
    }
}

fn run_connected_socket<R: Runtime>(
    app_handle: &AppHandle<R>,
    inner: &Arc<Mutex<InnerState>>,
    stats: &StatsState,
    socket: &mut BuddySocket,
    generation: u64,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let mut last_heartbeat = Instant::now()
        .checked_sub(HEARTBEAT_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_stats_moment: Option<Instant> = None;
    let mut last_stats: Option<TodayStats> = None;

    while !cancel.load(Ordering::SeqCst) {
        if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            socket
                .send(Message::Text(
                    serde_json::json!({ "type": "heartbeat", "version": PROTOCOL_VERSION })
                        .to_string()
                        .into(),
                ))
                .map_err(|error| format!("发送好友心跳失败: {error}"))?;
            last_heartbeat = Instant::now();
        }

        let should_send_stats = last_stats_moment
            .is_none_or(|sent| sent.elapsed() >= STATS_PUSH_INTERVAL);
        if should_send_stats {
            let current = stats
                .today_for_buddy()
                .map_err(|error| format!("读取好友统计失败: {error}"))?;
            if last_stats.as_ref() != Some(&current) {
                socket
                    .send(Message::Text(
                        serde_json::json!({
                            "type": "push_stats",
                            "version": PROTOCOL_VERSION,
                            "today": current,
                        })
                        .to_string()
                        .into(),
                    ))
                    .map_err(|error| format!("发送好友统计失败: {error}"))?;
                last_stats = Some(current);
            }
            last_stats_moment = Some(Instant::now());
        }

        match socket.read() {
            Ok(Message::Text(text)) => {
                handle_server_message(app_handle, inner, generation, text.as_str());
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(Message::Ping(payload)) => {
                socket
                    .send(Message::Pong(payload))
                    .map_err(|error| format!("回复好友服务器 Ping 失败: {error}"))?;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(format!("好友连接中断: {error}")),
        }
        thread::sleep(Duration::from_millis(20));
    }

    let _ = socket.close(None);
    Ok(())
}

fn publish_connected<R: Runtime>(
    app_handle: &AppHandle<R>,
    inner: &Arc<Mutex<InnerState>>,
    generation: u64,
    client_id: String,
) {
    let status = inner.lock().ok().and_then(|mut state| {
        if state.generation != generation {
            return None;
        }
        state.connected = true;
        state.peers.remove(&client_id);
        state.client_id = Some(client_id);
        Some(make_status(&state))
    });
    if let Some(status) = status {
        let _ = app_handle.emit(BUDDY_STATUS_CHANGED, status);
    }
}

fn publish_disconnected<R: Runtime>(
    app_handle: &AppHandle<R>,
    inner: &Arc<Mutex<InnerState>>,
    generation: u64,
) {
    let status = inner.lock().ok().and_then(|mut state| {
        if state.generation != generation {
            return None;
        }
        state.connected = false;
        state.client_id = None;
        for peer in state.peers.values_mut() {
            peer.online = false;
        }
        Some(make_status(&state))
    });
    if let Some(status) = status {
        let _ = app_handle.emit(BUDDY_STATUS_CHANGED, status);
    }
}

fn interruptible_sleep(duration: Duration, cancel: &Arc<AtomicBool>) {
    let deadline = Instant::now() + duration;
    while !cancel.load(Ordering::SeqCst) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

fn handle_server_message<R: Runtime>(
    app_handle: &AppHandle<R>,
    inner: &Arc<Mutex<InnerState>>,
    generation: u64,
    text: &str,
) {
    let message: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return,
    };
    let message_type = message.get("type").and_then(|value| value.as_str());

    match message_type {
        Some("peers_update") => {
            let Some(entries) = message.get("peers").and_then(|value| value.as_array()) else {
                return;
            };
            let status = inner.lock().ok().and_then(|mut state| {
                if state.generation != generation {
                    return None;
                }
                let now = now_secs();
                for peer in state.peers.values_mut() {
                    peer.online = false;
                }
                for entry in entries {
                    let Some(client_id) = entry
                        .get("deviceId")
                        .or_else(|| entry.get("clientId"))
                        .and_then(|value| value.as_str())
                    else {
                        continue;
                    };
                    if state.hidden_peers.contains(client_id)
                        || state.client_id.as_deref() == Some(client_id)
                    {
                        continue;
                    }
                    let nickname = entry
                        .get("nickname")
                        .and_then(|value| value.as_str())
                        .unwrap_or("anonymous")
                        .to_string();
                    let today = parse_today(entry.get("today"));
                    let last_seen = entry
                        .get("lastSeenAt")
                        .and_then(|value| value.as_u64())
                        .unwrap_or(now);
                    let peer = state
                        .peers
                        .entry(client_id.to_string())
                        .or_insert_with(|| PeerInfo {
                            nickname: nickname.clone(),
                            client_id: client_id.to_string(),
                            online: true,
                            today: today.clone(),
                            first_seen_at: now,
                            last_seen_at: last_seen,
                        });
                    peer.nickname = nickname;
                    peer.online = true;
                    peer.today = today;
                    peer.last_seen_at = last_seen;
                }
                state.peers.retain(|_, peer| {
                    now.saturating_sub(peer.last_seen_at) <= ONLINE_TIMEOUT_SECS * 20
                });
                Some(make_status(&state))
            });
            if let Some(status) = status {
                let _ = app_handle.emit(BUDDY_PEERS_UPDATED, status.peers.clone());
                let _ = app_handle.emit(BUDDY_STATUS_CHANGED, status);
            }
        }
        Some("peer_stats") => {
            let Some(client_id) = message
                .get("deviceId")
                .or_else(|| message.get("clientId"))
                .and_then(|value| value.as_str())
            else {
                return;
            };
            let nickname = message
                .get("nickname")
                .and_then(|value| value.as_str())
                .unwrap_or("anonymous");
            let today = parse_today(message.get("today"));
            if let Ok(mut state) = inner.lock() {
                if state.generation != generation {
                    return;
                }
                if state.hidden_peers.contains(client_id)
                    || state.client_id.as_deref() == Some(client_id)
                {
                    return;
                }
                let now = now_secs();
                let peer = state
                    .peers
                    .entry(client_id.to_string())
                    .or_insert_with(|| PeerInfo {
                        nickname: nickname.to_string(),
                        client_id: client_id.to_string(),
                        online: true,
                        today: today.clone(),
                        first_seen_at: now,
                        last_seen_at: now,
                    });
                peer.nickname = nickname.to_string();
                peer.today = today;
                peer.online = true;
                peer.last_seen_at = now;
                let peers = make_status(&state).peers;
                let _ = app_handle.emit(BUDDY_PEERS_UPDATED, peers);
            }
        }
        Some("reaction") => {
            let Some(from_client_id) = message
                .get("from_client_id")
                .and_then(|value| value.as_str())
            else {
                return;
            };
            let from_nickname = message
                .get("from_nickname")
                .and_then(|value| value.as_str())
                .unwrap_or("anonymous");
            let emoji = message
                .get("emoji")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            if emoji.is_empty() || emoji.chars().count() > 16 {
                return;
            }
            let reaction = BuddyReaction {
                from_client_id: from_client_id.to_string(),
                from_nickname: from_nickname.to_string(),
                emoji: emoji.to_string(),
                received_at: now_secs(),
            };
            let accepted = inner.lock().ok().is_some_and(|mut state| {
                if state.generation != generation {
                    return false;
                }
                if state.hidden_peers.contains(from_client_id) {
                    return false;
                }
                if state.pending_reactions.len() >= MAX_PENDING_REACTIONS {
                    state.pending_reactions.pop_front();
                }
                state.pending_reactions.push_back(reaction.clone());
                true
            });
            if accepted {
                let _ = app_handle.emit(BUDDY_REACTION, reaction);
            }
        }
        Some("error") => {
            let error = message
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("好友服务器返回错误");
            if inner
                .lock()
                .ok()
                .is_some_and(|state| state.generation == generation)
            {
                let _ = app_handle.emit(BUDDY_ERROR, error.to_owned());
            }
        }
        Some("heartbeat_ack" | "push_stats_ack" | "friends_update") | None => {}
        _ => {}
    }
}

fn parse_today(value: Option<&serde_json::Value>) -> TodayStats {
    let value = value.unwrap_or(&serde_json::Value::Null);
    TodayStats {
        key_presses: value
            .get("key_presses")
            .and_then(|item| item.as_u64())
            .unwrap_or(0),
        mouse_clicks: value
            .get("mouse_clicks")
            .and_then(|item| item.as_u64())
            .unwrap_or(0),
        active_sec: value
            .get("active_sec")
            .and_then(|item| item.as_u64())
            .unwrap_or(0),
    }
}

fn read_file_with_previous(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let previous = previous_path(path);
            match fs::read(&previous) {
                Ok(raw) => {
                    let _ = fs::rename(&previous, path);
                    Ok(Some(raw))
                }
                Err(previous_error) if previous_error.kind() == std::io::ErrorKind::NotFound => {
                    Ok(None)
                }
                Err(previous_error) => Err(format!(
                    "读取备份文件 {} 失败: {previous_error}",
                    previous.display()
                )),
            }
        }
        Err(error) => Err(format!("读取文件 {} 失败: {error}", path.display())),
    }
}

fn write_atomic_private(path: &Path, contents: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败: {error}"))?;
    let temporary = path.with_extension(format!(
        "{}.tmp",
        std::process::id()
    ));
    let previous = previous_path(path);

    let write = || -> Result<(), String> {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("创建临时文件失败: {error}"))?;
        file.write_all(contents)
            .map_err(|error| format!("写入临时文件失败: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("同步临时文件失败: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = file
                .metadata()
                .map_err(|error| format!("读取文件权限失败: {error}"))?
                .permissions();
            permissions.set_mode(0o600);
            fs::set_permissions(&temporary, permissions)
                .map_err(|error| format!("设置文件权限失败: {error}"))?;
        }
        drop(file);

        if previous.exists() {
            fs::remove_file(&previous)
                .map_err(|error| format!("清理旧备份失败: {error}"))?;
        }
        if path.exists() {
            fs::rename(path, &previous)
                .map_err(|error| format!("备份旧配置失败: {error}"))?;
        }
        if let Err(error) = fs::rename(&temporary, path) {
            if previous.exists() {
                let _ = fs::rename(&previous, path);
            }
            return Err(format!("替换配置失败: {error}"));
        }
        if previous.exists() {
            let _ = fs::remove_file(&previous);
        }
        Ok(())
    };

    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn previous_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|value| value.to_os_string())
        .unwrap_or_default();
    name.push(".previous");
    path.with_file_name(name)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identity_is_stable_and_fingerprinted_from_public_key() {
        let directory = std::env::temp_dir().join(format!(
            "bongo-buddy-identity-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("device.json");
        let first = DeviceIdentity::load_or_create(&path).unwrap();
        let second = DeviceIdentity::load_or_create(&path).unwrap();
        assert_eq!(first.device_id, second.device_id);
        assert_eq!(first.public_key, second.public_key);
        assert_eq!(first.signing_key.to_bytes(), second.signing_key.to_bytes());
        let public_bytes = first.signing_key.verifying_key().to_bytes();
        assert_eq!(first.device_id, hex(&Sha256::digest(public_bytes)));
    }

    #[test]
    fn canonical_auth_payload_has_a_fixed_cross_language_shape() {
        let value = auth_canonical(
            "challenge-1",
            "device-1",
            "public-1",
            "room-1",
            "secret-1",
            "Bongo",
        );
        assert_eq!(
            value.lines().collect::<Vec<_>>(),
            vec![
                "bongocat-relay-auth-v2",
                "challenge-1",
                "device-1",
                "public-1",
                "room-1",
                "9-fDbkWOgOa2osZ9Cp7Am9cY2t17-o1r9uetUm5Gwvc",
                "Bongo",
            ]
        );
    }

    #[test]
    fn endpoint_never_contains_credentials_and_requires_tls_off_loopback() {
        let endpoint =
            build_ws_endpoint("http://127.0.0.1:3721").expect("loopback endpoint");
        assert_eq!(endpoint, "ws://127.0.0.1:3721/ws?v=2");
        let secure = build_ws_endpoint("https://relay.example.test/base?roomSecret=bad")
            .expect("secure endpoint");
        assert_eq!(secure, "wss://relay.example.test/base/ws?v=2");
        assert!(build_ws_endpoint("http://relay.example.test").is_err());
    }

    #[test]
    fn reconnect_delay_is_capped() {
        let mut delay = Duration::from_secs(1);
        for _ in 0..10 {
            delay =
                (delay * 2).min(Duration::from_secs(MAX_RECONNECT_DELAY_SECS));
        }
        assert_eq!(delay, Duration::from_secs(30));
    }

    #[test]
    fn native_buddy_config_wins_after_legacy_migration() {
        let directory = std::env::temp_dir().join(format!(
            "bongo-buddy-config-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        let legacy_directory = directory.join("tauri-plugin-pinia");
        fs::create_dir_all(&legacy_directory).unwrap();
        let legacy_path = legacy_directory.join("buddy.json");
        let native_path = directory.join("buddy-config.json");
        fs::write(
            &legacy_path,
            r#"{
              "serverUrl":"http://127.0.0.1:3721",
              "roomId":"legacy-room",
              "roomSecret":"legacy-code",
              "nickname":"Legacy"
            }"#,
        )
        .unwrap();

        let migrated = load_persisted_config(&native_path, &legacy_path).unwrap();
        assert_eq!(migrated.config.room_id, "legacy-room");
        assert!(native_path.exists());

        fs::write(
            &legacy_path,
            r#"{
              "serverUrl":"http://127.0.0.1:9999",
              "roomId":"stale-room",
              "roomSecret":"stale-code",
              "nickname":"Stale"
            }"#,
        )
        .unwrap();
        let loaded = load_persisted_config(&native_path, &legacy_path).unwrap();
        assert_eq!(loaded.config.room_id, "legacy-room");
        assert_eq!(loaded.config.nickname, "Legacy");
    }

    #[test]
    fn incomplete_drafts_are_saved_but_cannot_start_a_connection() {
        let draft = normalize_config(BuddyConfig {
            server_url: " http://127.0.0.1:3721 ".into(),
            room_id: " room ".into(),
            room_secret: String::new(),
            nickname: " Cat ".into(),
        });
        assert_eq!(draft.server_url, "http://127.0.0.1:3721");
        assert_eq!(draft.room_id, "room");
        assert_eq!(draft.nickname, "Cat");
        validate_draft_config(&draft).unwrap();
        assert!(validate_config(&draft).is_err());
    }
}
