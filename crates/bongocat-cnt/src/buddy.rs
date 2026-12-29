use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer, SigningKey};
use native_tls::TlsConnector;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use crate::events::{CntEvent, CntEventSink};
use tungstenite::{
    Message, WebSocket, client as ws_client, stream::MaybeTlsStream,
};
use url::Url;

use crate::paths::CntPaths;
use crate::stats::StatsState;

const OFFLINE_RETENTION_SECS: u64 = 1800;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const SOCKET_POLL_TIMEOUT: Duration = Duration::from_millis(100);
const SOCKET_ACTIVE_POLL_TIMEOUT: Duration = Duration::from_millis(25);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const SERVER_ACTIVITY_TIMEOUT: Duration = Duration::from_secs(30);
const STATS_PUSH_INTERVAL: Duration = Duration::from_secs(2);
const STATS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(12);
const REACTION_MIN_SEND_INTERVAL: Duration = Duration::from_millis(125);
const REACTION_COMBO_WINDOW: Duration = Duration::from_millis(2500);
const MAX_RHYTHM_ENTRIES: usize = 16;
const MAX_RECONNECT_DELAY_SECS: u64 = 30;
const MAX_PENDING_REACTIONS: usize = 32;
const MAX_OUTBOUND_COMMANDS: usize = 64;
const PROTOCOL_VERSION: u8 = 2;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuddyConfig {
    pub server_url: String,
    pub room_id: String,
    pub room_secret: String,
    pub nickname: String,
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

const fn default_combo() -> u16 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuddyReaction {
    pub from_client_id: String,
    pub from_nickname: String,
    pub emoji: String,
    pub received_at: u64,
    #[serde(default = "default_combo")]
    pub combo: u16,
    #[serde(default)]
    pub gap_ms: u16,
    #[serde(default)]
    pub rhythm_ms: Vec<u16>,
}

#[derive(Debug, Clone, Default)]
struct SenderComboTracker {
    last_target: String,
    last_emoji: String,
    combo: u16,
    last_tap: Option<Instant>,
}

impl SenderComboTracker {
    fn record_tap(&mut self, target: &str, emoji: &str, now: Instant) -> (u16, u16) {
        let same_streak = self.last_target == target
            && self.last_emoji == emoji
            && self
                .last_tap
                .is_some_and(|prev| now.saturating_duration_since(prev) <= REACTION_COMBO_WINDOW);
        if same_streak {
            let elapsed_ms = self
                .last_tap
                .map(|prev| now.saturating_duration_since(prev).as_millis())
                .unwrap_or(0)
                .clamp(60, 2500) as u16;
            self.combo = self.combo.saturating_add(1).min(999);
            self.last_tap = Some(now);
            (self.combo, elapsed_ms)
        } else {
            self.last_target = target.to_owned();
            self.last_emoji = emoji.to_owned();
            self.combo = 1;
            self.last_tap = Some(now);
            (1, 0)
        }
    }

    fn clear(&mut self) {
        self.last_target.clear();
        self.last_emoji.clear();
        self.combo = 0;
        self.last_tap = None;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelationshipSnapshot {
    pub friends: Vec<String>,
    pub incoming_invites: Vec<String>,
    pub outgoing_invites: Vec<String>,
    pub blocked: Vec<String>,
}

#[derive(Debug, Clone)]
enum OutboundCommand {
    Reaction {
        to_client_id: String,
        emoji: String,
        combo: u16,
        gap_ms: u16,
        rhythm_ms: Vec<u16>,
    },
    FriendRequest { device_id: String },
    FriendAccept { device_id: String },
    FriendRemove { device_id: String },
    BlockDevice { device_id: String },
    UnblockDevice { device_id: String },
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
    local_blocked: BTreeSet<String>,
    pending_reactions: VecDeque<BuddyReaction>,
    relationship: RelationshipSnapshot,
    outbound: VecDeque<OutboundCommand>,
    combo_tracker: SenderComboTracker,
    last_error: Option<String>,
}

struct WorkerControl {
    cancel: Arc<AtomicBool>,
}

pub struct BuddyState {
    inner: Arc<Mutex<InnerState>>,
    stats: StatsState,
    identity: DeviceIdentity,
    config_path: PathBuf,
    blocked_path: PathBuf,
    control: Mutex<WorkerControl>,
    generation: AtomicU64,
}

fn load_local_blocked(path: &Path) -> BTreeSet<String> {
    let Ok(Some(raw)) = read_file_with_previous(path) else {
        return BTreeSet::new();
    };
    serde_json::from_slice::<Vec<String>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn save_local_blocked(path: &Path, ids: &BTreeSet<String>) -> Result<(), String> {
    let list: Vec<&String> = ids.iter().collect();
    let encoded = serde_json::to_vec_pretty(&list)
        .map_err(|error| format!("encode local blocklist: {error}"))?;
    write_atomic_private(path, &encoded)
}

fn is_blocked_device(state: &InnerState, device_id: &str) -> bool {
    state.hidden_peers.contains(device_id)
        || state.local_blocked.contains(device_id)
        || state.relationship.blocked.iter().any(|id| id == device_id)
}

impl BuddyState {
    pub fn initialize(
        paths: &CntPaths,
        stats: StatsState,
        sink: CntEventSink,
    ) -> Result<Self, String> {
        let app_data = paths.data_dir.clone();
        fs::create_dir_all(&app_data)
            .map_err(|error| format!("create app data directory: {error}"))?;

        let identity = DeviceIdentity::load_or_create(&app_data.join("buddy-device.json"))?;
        let config_path = app_data.join("buddy-config.json");
        let blocked_path = app_data.join("buddy-blocked.json");
        let local_blocked = load_local_blocked(&blocked_path);
        let initial_hidden: HashSet<String> = local_blocked.iter().cloned().collect();
        let initial_rel = RelationshipSnapshot {
            blocked: local_blocked.iter().cloned().collect(),
            ..Default::default()
        };
        let legacy_path = paths.legacy_store_dir.join("buddy.json");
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
                hidden_peers: initial_hidden,
                local_blocked,
                pending_reactions: VecDeque::new(),
                relationship: initial_rel,
                outbound: VecDeque::new(),
                combo_tracker: SenderComboTracker::default(),
                last_error: None,
            })),
            stats,
            identity,
            config_path,
            blocked_path,
            control: Mutex::new(WorkerControl {
                cancel: Arc::new(AtomicBool::new(false)),
            }),
            generation: AtomicU64::new(0),
        };

        if enabled
            && let Some(config) = config
            && validate_config(&config).is_ok()
        {
            let (generation, cancel) = state.prepare_worker();
            if let Ok(mut inner) = state.inner.lock() {
                inner.generation = generation;
            }
            state.spawn_worker(sink, config, generation, cancel);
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

    fn spawn_worker(
        &self,
        sink: CntEventSink,
        config: BuddyConfig,
        generation: u64,
        cancel: Arc<AtomicBool>,
    ) {
        let inner = self.inner.clone();
        let stats = self.stats.clone();
        let identity = self.identity.clone();
        thread::spawn(move || {
            relay_worker(
                sink,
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
            Ok(_) => {}
            Err(_error) => {}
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
    if let Err(_error) = write_atomic_private(native_path, &encoded) {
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

impl BuddyState {
    pub fn start_with_config(&self, sink: CntEventSink, mut config: BuddyConfig) -> Result<(), String> {
        config.server_url = config.server_url.trim().to_string();
        config.room_id = config.room_id.trim().to_string();
        config.nickname = config.nickname.trim().to_string();
        config = normalize_config(config);
        validate_config(&config)?;

        self.persist_config(Some(&config), true)?;
        let (generation, cancel) = self.prepare_worker();
        {
            let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
            inner.generation = generation;
            inner.config = Some(config.clone());
            inner.enabled = true;
            inner.connected = false;
            inner.client_id = None;
            inner.nickname = config.nickname.clone();
            inner.peers.clear();
            inner.hidden_peers = inner.local_blocked.iter().cloned().collect();
            inner.pending_reactions.clear();
            inner.relationship = RelationshipSnapshot {
                blocked: inner.local_blocked.iter().cloned().collect(),
                ..Default::default()
            };
            inner.outbound.clear();
            inner.combo_tracker.clear();
            inner.last_error = None;
            sink(CntEvent::BuddyStatus(make_status(&inner)));
        }
        self.spawn_worker(sink, config, generation, cancel);
        Ok(())
    }

    pub fn stop(&self, sink: &CntEventSink) -> Result<(), String> {
        self.invalidate_worker();
        let (status, config) = {
            let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
            inner.enabled = false;
            inner.connected = false;
            inner.client_id = None;
            inner.outbound.clear();
            inner.combo_tracker.clear();
            inner.last_error = None;
            for peer in inner.peers.values_mut() {
                peer.online = false;
            }
            (make_status(&inner), inner.config.clone())
        };
        self.persist_config(config.as_ref(), false)?;
        sink(CntEvent::BuddyStatus(status));
        Ok(())
    }

    pub fn save_config(&self, config: BuddyConfig) -> Result<(), String> {
        let config = normalize_config(config);
        validate_draft_config(&config)?;
        let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常")?;
        self.persist_config(Some(&config), inner.enabled)?;
        inner.nickname = config.nickname.clone();
        inner.config = Some(config);
        Ok(())
    }

    pub fn get_config(&self) -> Result<BuddyConfig, String> {
        let inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        Ok(inner.config.clone().unwrap_or_default())
    }

    pub fn get_status(&self) -> Result<BuddyStatus, String> {
        let inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        Ok(make_status(&inner))
    }

    pub fn remove_peer(&self, sink: &CntEventSink, client_id: String) -> Result<(), String> {
        let peers = {
            let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
            inner.hidden_peers.insert(client_id.clone());
            inner.peers.remove(&client_id);
            make_status(&inner).peers
        };
        sink(CntEvent::BuddyPeers(peers));
        Ok(())
    }

    pub fn take_reactions(&self) -> Result<Vec<BuddyReaction>, String> {
        let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        Ok(inner.pending_reactions.drain(..).collect())
    }

    pub fn device_id(&self) -> &str {
        &self.identity.device_id
    }

    pub fn relationship(&self) -> RelationshipSnapshot {
        self.inner
            .lock()
            .map(|inner| inner.relationship.clone())
            .unwrap_or_default()
    }

    fn queue_command(&self, command: OutboundCommand) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        if !inner.connected {
            return Err("尚未连接到好友服务器".into());
        }
        if inner.outbound.len() >= MAX_OUTBOUND_COMMANDS {
            inner.outbound.pop_front();
        }
        inner.outbound.push_back(command);
        Ok(())
    }

    pub fn send_reaction(&self, to_client_id: String, emoji: String) -> Result<u16, String> {
        let target = validate_target_id(&to_client_id)?;
        let emoji = validate_emoji(&emoji)?;
        if target == self.identity.device_id {
            return Err("不能给自己发送表情".into());
        }
        let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
        if is_blocked_device(&inner, &target) {
            return Err("已屏蔽该设备，无法发送表情".into());
        }
        if !inner.connected {
            return Err("尚未连接到好友服务器".into());
        }
        let (combo, gap_ms) = inner
            .combo_tracker
            .record_tap(&target, &emoji, Instant::now());

        if let Some(OutboundCommand::Reaction {
            to_client_id: prev_target,
            emoji: prev_emoji,
            combo: prev_combo,
            gap_ms: prev_gap,
            rhythm_ms,
        }) = inner.outbound.back_mut()
            && *prev_target == target
            && *prev_emoji == emoji
        {
            *prev_combo = combo;
            *prev_gap = gap_ms;
            if rhythm_ms.len() < MAX_RHYTHM_ENTRIES {
                rhythm_ms.push(gap_ms);
            }
            return Ok(combo);
        }

        if inner.outbound.len() >= MAX_OUTBOUND_COMMANDS {
            inner.outbound.pop_front();
        }
        let initial_rhythm = if gap_ms > 0 {
            vec![gap_ms]
        } else {
            Vec::new()
        };
        inner.outbound.push_back(OutboundCommand::Reaction {
            to_client_id: target,
            emoji,
            combo,
            gap_ms,
            rhythm_ms: initial_rhythm,
        });
        Ok(combo)
    }

    pub fn request_friend(&self, device_id: String) -> Result<(), String> {
        let target = validate_target_id(&device_id)?;
        if target == self.identity.device_id {
            return Err("不能向自己发送好友邀请".into());
        }
        self.queue_command(OutboundCommand::FriendRequest { device_id: target })
    }

    pub fn accept_friend(&self, device_id: String) -> Result<(), String> {
        let target = validate_target_id(&device_id)?;
        self.queue_command(OutboundCommand::FriendAccept { device_id: target })
    }

    pub fn remove_friend(&self, device_id: String) -> Result<(), String> {
        let target = validate_target_id(&device_id)?;
        self.queue_command(OutboundCommand::FriendRemove { device_id: target })
    }

    pub fn block_device(&self, sink: &CntEventSink, device_id: String) -> Result<(), String> {
        let target = validate_target_id(&device_id)?;
        if target == self.identity.device_id {
            return Err("不能拉黑自己的设备".into());
        }
        let (peers, relationship, blocked_snapshot) = {
            let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
            inner.hidden_peers.insert(target.clone());
            inner.local_blocked.insert(target.clone());
            if !inner.relationship.blocked.contains(&target) {
                inner.relationship.blocked.push(target.clone());
            }
            inner.peers.remove(&target);
            inner
                .pending_reactions
                .retain(|reaction| reaction.from_client_id != target);
            inner.outbound.retain(|cmd| {
                !matches!(cmd, OutboundCommand::Reaction { to_client_id, .. } if to_client_id == &target)
            });
            if inner.connected {
                if inner.outbound.len() >= MAX_OUTBOUND_COMMANDS {
                    inner.outbound.pop_front();
                }
                inner
                    .outbound
                    .push_back(OutboundCommand::BlockDevice {
                        device_id: target.clone(),
                    });
            }
            (
                make_status(&inner).peers,
                inner.relationship.clone(),
                inner.local_blocked.clone(),
            )
        };
        let _ = save_local_blocked(&self.blocked_path, &blocked_snapshot);
        sink(CntEvent::BuddyPeers(peers));
        sink(CntEvent::BuddyRelationship(relationship));
        Ok(())
    }

    pub fn unblock_device(&self, device_id: String) -> Result<(), String> {
        let target = validate_target_id(&device_id)?;
        let blocked_snapshot = {
            let mut inner = self.inner.lock().map_err(|_| "好友状态锁异常".to_string())?;
            inner.hidden_peers.remove(&target);
            inner.local_blocked.remove(&target);
            inner.relationship.blocked.retain(|id| id != &target);
            if inner.connected {
                if inner.outbound.len() >= MAX_OUTBOUND_COMMANDS {
                    inner.outbound.pop_front();
                }
                inner
                    .outbound
                    .push_back(OutboundCommand::UnblockDevice { device_id: target });
            }
            inner.local_blocked.clone()
        };
        let _ = save_local_blocked(&self.blocked_path, &blocked_snapshot);
        Ok(())
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.last_error.clone())
    }

    pub fn is_connecting(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|inner| inner.enabled && !inner.connected)
    }
}

type BuddySocket = WebSocket<MaybeTlsStream<TcpStream>>;

fn relay_worker(
    sink: CntEventSink,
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
                publish_connected(&sink, &inner, generation, client_id);

                let result = run_connected_socket(
                    &sink,
                    &inner,
                    &stats,
                    &mut socket,
                    generation,
                    &cancel,
                );
                publish_disconnected(&sink, &inner, generation);
                if let Err(error) = result
                    && !cancel.load(Ordering::SeqCst)
                {
                    if let Ok(mut state) = inner.lock()
                        && state.generation == generation
                    {
                        state.last_error = Some(error.clone());
                    }
                    sink(CntEvent::BuddyError(error));
                }
            }
            Err(error) => {
                if !cancel.load(Ordering::SeqCst) {
                    if let Ok(mut state) = inner.lock()
                        && state.generation == generation
                    {
                        state.last_error = Some(error.clone());
                    }
                    sink(CntEvent::BuddyError(error));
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
        .send(Message::Text(authenticate.to_string()))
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

fn run_connected_socket(
    sink: &CntEventSink,
    inner: &Arc<Mutex<InnerState>>,
    stats: &StatsState,
    socket: &mut BuddySocket,
    generation: u64,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let mut last_heartbeat = Instant::now()
        .checked_sub(HEARTBEAT_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_server_activity = Instant::now();
    let mut last_stats_moment: Option<Instant> = None;
    let mut last_stats_sent: Option<Instant> = None;
    let mut last_stats: Option<TodayStats> = None;
    let mut last_reaction_sent: Option<Instant> = None;
    let mut active_timeout = false;

    while !cancel.load(Ordering::SeqCst) {
        if last_server_activity.elapsed() > SERVER_ACTIVITY_TIMEOUT {
            let _ = socket.close(None);
            return Err("好友服务器心跳超时，正在重连...".into());
        }

        if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            socket
                .send(Message::Text(
                    serde_json::json!({ "type": "heartbeat", "version": PROTOCOL_VERSION })
                        .to_string(),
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
            let keepalive_due = last_stats_sent
                .is_none_or(|sent| sent.elapsed() >= STATS_KEEPALIVE_INTERVAL);
            if last_stats.as_ref() != Some(&current) || keepalive_due {
                socket
                    .send(Message::Text(
                        serde_json::json!({
                            "type": "push_stats",
                            "version": PROTOCOL_VERSION,
                            "today": current,
                        })
                        .to_string(),
                    ))
                    .map_err(|error| format!("发送好友统计失败: {error}"))?;
                last_stats = Some(current);
                last_stats_sent = Some(Instant::now());
            }
            last_stats_moment = Some(Instant::now());
        }

        let can_send_reaction = last_reaction_sent
            .is_none_or(|sent| sent.elapsed() >= REACTION_MIN_SEND_INTERVAL);
        let (outbound_commands, has_pending_reaction) = inner
            .lock()
            .ok()
            .map(|mut state| {
                if state.generation != generation {
                    return (Vec::new(), false);
                }
                let mut ready = Vec::new();
                let mut deferred = VecDeque::new();
                let mut reaction_slot_used = !can_send_reaction;
                while let Some(cmd) = state.outbound.pop_front() {
                    if matches!(cmd, OutboundCommand::Reaction { .. }) {
                        if !reaction_slot_used {
                            ready.push(cmd);
                            reaction_slot_used = true;
                        } else {
                            deferred.push_back(cmd);
                        }
                    } else {
                        ready.push(cmd);
                    }
                }
                let pending_reaction = deferred
                    .iter()
                    .any(|cmd| matches!(cmd, OutboundCommand::Reaction { .. }));
                state.outbound = deferred;
                (ready, pending_reaction)
            })
            .unwrap_or_default();

        for command in outbound_commands {
            let payload = match command {
                OutboundCommand::Reaction {
                    to_client_id,
                    emoji,
                    combo,
                    gap_ms,
                    rhythm_ms,
                } => {
                    last_reaction_sent = Some(Instant::now());
                    serde_json::json!({
                        "type": "reaction",
                        "version": PROTOCOL_VERSION,
                        "to_client_id": to_client_id,
                        "emoji": emoji,
                        "combo": combo,
                        "gap_ms": gap_ms,
                        "rhythm_ms": rhythm_ms,
                    })
                }
                OutboundCommand::FriendRequest { device_id } => serde_json::json!({
                    "type": "friend_request",
                    "version": PROTOCOL_VERSION,
                    "deviceId": device_id,
                }),
                OutboundCommand::FriendAccept { device_id } => serde_json::json!({
                    "type": "friend_accept",
                    "version": PROTOCOL_VERSION,
                    "deviceId": device_id,
                }),
                OutboundCommand::FriendRemove { device_id } => serde_json::json!({
                    "type": "friend_remove",
                    "version": PROTOCOL_VERSION,
                    "deviceId": device_id,
                }),
                OutboundCommand::BlockDevice { device_id } => serde_json::json!({
                    "type": "block_device",
                    "version": PROTOCOL_VERSION,
                    "deviceId": device_id,
                }),
                OutboundCommand::UnblockDevice { device_id } => serde_json::json!({
                    "type": "unblock_device",
                    "version": PROTOCOL_VERSION,
                    "deviceId": device_id,
                }),
            };
            socket
                .send(Message::Text(payload.to_string()))
                .map_err(|error| format!("发送好友消息失败: {error}"))?;
        }

        let want_active_timeout = has_pending_reaction
            || last_reaction_sent
                .is_some_and(|sent| sent.elapsed() < Duration::from_secs(3));
        if want_active_timeout != active_timeout {
            let next_timeout = if want_active_timeout {
                SOCKET_ACTIVE_POLL_TIMEOUT
            } else {
                SOCKET_POLL_TIMEOUT
            };
            let _ = set_socket_timeouts(socket, next_timeout);
            active_timeout = want_active_timeout;
        }

        let mut received_message = false;
        match socket.read() {
            Ok(Message::Text(text)) => {
                received_message = true;
                last_server_activity = Instant::now();
                handle_server_message(sink, inner, generation, text.as_str());
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(Message::Ping(payload)) => {
                received_message = true;
                last_server_activity = Instant::now();
                socket
                    .send(Message::Pong(payload))
                    .map_err(|error| format!("回复好友服务器 Ping 失败: {error}"))?;
            }
            Ok(Message::Pong(_)) => {
                received_message = true;
                last_server_activity = Instant::now();
            }
            Ok(_) => {
                received_message = true;
                last_server_activity = Instant::now();
            }
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(format!("好友连接中断: {error}")),
        }
        if received_message {
            thread::sleep(Duration::from_millis(5));
        }
    }

    let _ = socket.close(None);
    Ok(())
}

fn publish_connected(
    sink: &CntEventSink,
    inner: &Arc<Mutex<InnerState>>,
    generation: u64,
    client_id: String,
) {
    let status = inner.lock().ok().and_then(|mut state| {
        if state.generation != generation {
            return None;
        }
        state.connected = true;
        state.last_error = None;
        state.peers.remove(&client_id);
        state.client_id = Some(client_id);
        Some(make_status(&state))
    });
    if let Some(status) = status {
        sink(CntEvent::BuddyStatus(status));
    }
}

fn publish_disconnected(
    sink: &CntEventSink,
    inner: &Arc<Mutex<InnerState>>,
    generation: u64,
) {
    let status = inner.lock().ok().and_then(|mut state| {
        if state.generation != generation {
            return None;
        }
        state.connected = false;
        state.client_id = None;
        state.outbound.clear();
        let now = now_secs();
        for peer in state.peers.values_mut() {
            if peer.online {
                peer.online = false;
                peer.last_seen_at = now;
            }
        }
        Some(make_status(&state))
    });
    if let Some(status) = status {
        sink(CntEvent::BuddyStatus(status));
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

fn handle_server_message(
    sink: &CntEventSink,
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
                let mut present_ids = HashSet::new();
                for entry in entries {
                    let Some(client_id) = entry
                        .get("deviceId")
                        .or_else(|| entry.get("clientId"))
                        .and_then(|value| value.as_str())
                    else {
                        continue;
                    };
                    if is_blocked_device(&state, client_id)
                        || state.client_id.as_deref() == Some(client_id)
                    {
                        continue;
                    }
                    present_ids.insert(client_id.to_string());
                    let nickname = entry
                        .get("nickname")
                        .and_then(|value| value.as_str())
                        .unwrap_or("anonymous")
                        .to_string();
                    let today = parse_today(entry.get("today"));
                    let peer = state
                        .peers
                        .entry(client_id.to_string())
                        .or_insert_with(|| PeerInfo {
                            nickname: nickname.clone(),
                            client_id: client_id.to_string(),
                            online: true,
                            today: today.clone(),
                            first_seen_at: now,
                            last_seen_at: now,
                        });
                    peer.nickname = nickname;
                    peer.online = true;
                    peer.today = today;
                    peer.last_seen_at = now;
                }
                for (client_id, peer) in state.peers.iter_mut() {
                    if !present_ids.contains(client_id) && peer.online {
                        peer.online = false;
                        peer.last_seen_at = now;
                    }
                }
                state.peers.retain(|_, peer| {
                    peer.online || now.saturating_sub(peer.last_seen_at) <= OFFLINE_RETENTION_SECS
                });
                Some(make_status(&state))
            });
            if let Some(status) = status {
                sink(CntEvent::BuddyPeers(status.peers.clone()));
                sink(CntEvent::BuddyStatus(status));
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
                if is_blocked_device(&state, client_id)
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
                sink(CntEvent::BuddyPeers(peers));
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
            let combo = message
                .get("combo")
                .and_then(|value| value.as_u64())
                .map(|v| v.clamp(1, 999) as u16)
                .unwrap_or(1);
            let gap_ms = message
                .get("gap_ms")
                .and_then(|value| value.as_u64())
                .map(|v| v.min(5000) as u16)
                .unwrap_or(0);
            let rhythm_ms = message
                .get("rhythm_ms")
                .and_then(|value| value.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_u64())
                        .take(MAX_RHYTHM_ENTRIES)
                        .map(|v| v.min(5000) as u16)
                        .collect()
                })
                .unwrap_or_default();
            let reaction = BuddyReaction {
                from_client_id: from_client_id.to_string(),
                from_nickname: from_nickname.to_string(),
                emoji: emoji.to_string(),
                received_at: now_secs(),
                combo,
                gap_ms,
                rhythm_ms,
            };
            let accepted = inner.lock().ok().is_some_and(|mut state| {
                if state.generation != generation {
                    return false;
                }
                if is_blocked_device(&state, from_client_id) {
                    return false;
                }
                if state.pending_reactions.len() >= MAX_PENDING_REACTIONS {
                    state.pending_reactions.pop_front();
                }
                state.pending_reactions.push_back(reaction.clone());
                true
            });
            if accepted {
                sink(CntEvent::BuddyReaction(reaction));
            }
        }
        Some("friends_update") => {
            let Some(rel) = message.get("relationship") else {
                return;
            };
            let parse_list = |key: &str| -> Vec<String> {
                rel.get(key)
                    .and_then(|value| value.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let mut snapshot = RelationshipSnapshot {
                friends: parse_list("friends"),
                incoming_invites: parse_list("incomingInvites"),
                outgoing_invites: parse_list("outgoingInvites"),
                blocked: parse_list("blocked"),
            };
            let result = inner.lock().ok().and_then(|mut state| {
                if state.generation != generation {
                    return None;
                }
                for id in &snapshot.blocked {
                    state.hidden_peers.insert(id.clone());
                }
                let local_ids: Vec<String> = state.local_blocked.iter().cloned().collect();
                for id in local_ids {
                    if !snapshot.blocked.contains(&id) {
                        snapshot.blocked.push(id.clone());
                    }
                    state.hidden_peers.insert(id);
                }
                state.relationship = snapshot.clone();
                let before_peers = state.peers.len();
                let blocked_set: HashSet<String> = snapshot
                    .blocked
                    .iter()
                    .chain(state.local_blocked.iter())
                    .cloned()
                    .collect();
                state.peers.retain(|id, _| !blocked_set.contains(id));
                state
                    .pending_reactions
                    .retain(|r| !blocked_set.contains(&r.from_client_id));
                let peers_changed = state.peers.len() != before_peers;
                let updated_peers = peers_changed.then(|| make_status(&state).peers);
                Some((snapshot, updated_peers))
            });
            if let Some((merged_snapshot, updated_peers)) = result {
                if let Some(peers) = updated_peers {
                    sink(CntEvent::BuddyPeers(peers));
                }
                sink(CntEvent::BuddyRelationship(merged_snapshot));
            }
        }
        Some("reaction_ack" | "relationship_ack") => {
            if let Ok(mut state) = inner.lock()
                && state.generation == generation
            {
                state.last_error = None;
            }
        }
        Some("error") => {
            let error = message
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("好友服务器返回错误");
            let accepted = inner.lock().ok().is_some_and(|mut state| {
                if state.generation != generation {
                    return false;
                }
                state.last_error = Some(error.to_owned());
                true
            });
            if accepted {
                sink(CntEvent::BuddyError(error.to_owned()));
            }
        }
        Some("heartbeat_ack" | "push_stats_ack") | None => {}
        _ => {}
    }
}

fn validate_emoji(emoji: &str) -> Result<String, String> {
    let trimmed = emoji.trim();
    if trimmed.is_empty() {
        return Err("表情不能为空".into());
    }
    if trimmed.len() > 64 || trimmed.chars().count() > 16 {
        return Err("表情内容过长".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("表情不能包含控制字符".into());
    }
    Ok(trimmed.to_owned())
}

fn validate_target_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err("目标设备编号不能为空".into());
    }
    if trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return Err("目标设备编号无效".into());
    }
    Ok(trimmed.to_owned())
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

    #[test]
    fn emoji_and_target_validation_matches_relay_rules() {
        assert_eq!(validate_emoji(" 👍 ").unwrap(), "👍");
        assert_eq!(validate_emoji("🐱").unwrap(), "🐱");
        assert!(validate_emoji("   ").is_err());
        assert!(validate_emoji("a\nb").is_err());
        assert!(validate_emoji(&"a".repeat(17)).is_err());

        assert_eq!(validate_target_id(" dev-123 ").unwrap(), "dev-123");
        assert!(validate_target_id("").is_err());
        assert!(validate_target_id("bad\x00id").is_err());
        assert!(validate_target_id(&"x".repeat(65)).is_err());
    }

    #[test]
    fn mock_relay_roundtrip_sends_reactions_relationships_and_surfaces_errors() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx_seen, rx_seen) = std::sync::mpsc::channel::<serde_json::Value>();
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();

        let server_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();

            ws.send(Message::Text(
                serde_json::json!({
                    "type": "challenge",
                    "version": 2,
                    "challenge": "test-challenge",
                })
                .to_string(),
            ))
            .unwrap();

            let auth: serde_json::Value =
                serde_json::from_str(&ws.read().unwrap().into_text().unwrap()).unwrap();
            let device_id = auth["deviceId"].as_str().unwrap().to_owned();

            ws.send(Message::Text(
                serde_json::json!({
                    "type": "welcome",
                    "version": 2,
                    "clientId": device_id,
                })
                .to_string(),
            ))
            .unwrap();

            ws.send(Message::Text(
                serde_json::json!({
                    "type": "friends_update",
                    "relationship": {
                        "friends": ["peer-a"],
                        "incomingInvites": ["peer-b"],
                        "outgoingInvites": [],
                        "blocked": [],
                    }
                })
                .to_string(),
            ))
            .unwrap();

            let mut handled = 0;
            while handled < 6 {
                let Ok(Message::Text(text)) = ws.read() else {
                    break;
                };
                let msg: serde_json::Value = serde_json::from_str(&text).unwrap();
                match msg["type"].as_str() {
                    Some("heartbeat") => {
                        ws.send(Message::Text(
                            serde_json::json!({"type": "heartbeat_ack"}).to_string(),
                        ))
                        .unwrap();
                    }
                    Some("push_stats") => {
                        ws.send(Message::Text(
                            serde_json::json!({"type": "push_stats_ack"}).to_string(),
                        ))
                        .unwrap();
                    }
                    Some("reaction") => {
                        let _ = tx_seen.send(msg);
                        ws.send(Message::Text(
                            serde_json::json!({"type": "reaction_ack"}).to_string(),
                        ))
                        .unwrap();
                        handled += 1;
                    }
                    Some("friend_request") => {
                        let _ = tx_seen.send(msg);
                        ws.send(Message::Text(
                            serde_json::json!({"type": "relationship_ack", "action": "friend_request"}).to_string(),
                        ))
                        .unwrap();
                        handled += 1;
                    }
                    Some("friend_accept") => {
                        let _ = tx_seen.send(msg);
                        ws.send(Message::Text(
                            serde_json::json!({"type": "friends_update", "relationship": {
                                "friends": ["peer-a", "peer-b"],
                                "incomingInvites": [],
                                "outgoingInvites": [],
                                "blocked": []
                            }}).to_string(),
                        ))
                        .unwrap();
                        handled += 1;
                    }
                    Some("friend_remove") => {
                        let _ = tx_seen.send(msg);
                        ws.send(Message::Text(
                            serde_json::json!({"type": "relationship_ack", "action": "friend_remove"}).to_string(),
                        ))
                        .unwrap();
                        handled += 1;
                    }
                    Some("block_device") => {
                        let _ = tx_seen.send(msg);
                        ws.send(Message::Text(
                            serde_json::json!({"type": "error", "code": "TEST_ERR", "message": "mock server error"}).to_string(),
                        ))
                        .unwrap();
                        handled += 1;
                    }
                    Some("unblock_device") => {
                        let _ = tx_seen.send(msg);
                        handled += 1;
                    }
                    _ => {}
                }
            }
            let _ = rx_done.recv_timeout(Duration::from_secs(3));
            let _ = ws.close(None);
        });

        let dir = std::env::temp_dir().join(format!(
            "bongo-buddy-roundtrip-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = CntPaths {
            data_dir: dir.clone(),
            stats_db: dir.join("stats.sqlite3"),
            stats_backup_dir: dir.join("backup"),
            legacy_store_dir: dir.join("legacy"),
            legacy_stats_json: dir.join("legacy").join("stats.json"),
            emojis_json: dir.join("emojis.json"),
        };
        let sink = crate::events::noop_sink();
        let stats = StatsState::initialize(&paths, sink.clone()).unwrap();
        let buddy = BuddyState::initialize(&paths, stats, sink.clone()).unwrap();

        buddy
            .start_with_config(
                sink.clone(),
                BuddyConfig {
                    server_url: format!("http://127.0.0.1:{port}"),
                    room_id: "r1".into(),
                    room_secret: "sec".into(),
                    nickname: "Tester".into(),
                },
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if buddy.get_status().unwrap().connected
                && !buddy.relationship().friends.is_empty()
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(buddy.get_status().unwrap().connected);
        assert_eq!(buddy.relationship().friends, vec!["peer-a"]);
        assert_eq!(buddy.relationship().incoming_invites, vec!["peer-b"]);

        let c1 = buddy.send_reaction("peer-a".into(), "🎉".into()).unwrap();
        let c2 = buddy.send_reaction("peer-a".into(), "🎉".into()).unwrap();
        assert_eq!(c1, 1);
        assert_eq!(c2, 2);
        buddy.request_friend("peer-c".into()).unwrap();
        buddy.accept_friend("peer-b".into()).unwrap();
        buddy.remove_friend("peer-a".into()).unwrap();
        buddy.block_device(&sink, "peer-c".into()).unwrap();
        buddy.unblock_device("peer-c".into()).unwrap();

        let mut received_types = Vec::new();
        let mut saw_combo = false;
        for _ in 0..6 {
            let msg = rx_seen.recv_timeout(Duration::from_secs(5)).unwrap();
            if msg["type"].as_str() == Some("reaction") {
                assert_eq!(msg["combo"].as_u64(), Some(2));
                assert!(msg["rhythm_ms"].as_array().is_some_and(|a| !a.is_empty()));
                saw_combo = true;
            }
            received_types.push(msg["type"].as_str().unwrap().to_owned());
        }
        assert!(saw_combo);
        assert!(received_types.contains(&"reaction".to_owned()));
        assert!(received_types.contains(&"friend_request".to_owned()));
        assert!(received_types.contains(&"friend_accept".to_owned()));
        assert!(received_types.contains(&"friend_remove".to_owned()));
        assert!(received_types.contains(&"block_device".to_owned()));
        assert!(received_types.contains(&"unblock_device".to_owned()));

        let err_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < err_deadline {
            if buddy.last_error().is_some()
                && buddy.relationship().friends.contains(&"peer-b".to_string())
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(buddy.last_error().as_deref(), Some("mock server error"));
        assert_eq!(buddy.relationship().friends, vec!["peer-a", "peer-b"]);

        let _ = tx_done.send(());
        buddy.shutdown();
        let _ = server_thread.join();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn peer_stays_online_without_stats_updates_until_removed_from_peers_update() {
        let dir = std::env::temp_dir().join(format!(
            "bongo-buddy-presence-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = CntPaths {
            data_dir: dir.clone(),
            stats_db: dir.join("stats.sqlite3"),
            stats_backup_dir: dir.join("backup"),
            legacy_store_dir: dir.join("legacy"),
            legacy_stats_json: dir.join("legacy").join("stats.json"),
            emojis_json: dir.join("emojis.json"),
        };
        let sink = crate::events::noop_sink();
        let stats = StatsState::initialize(&paths, sink.clone()).unwrap();
        let buddy = BuddyState::initialize(&paths, stats, sink.clone()).unwrap();

        let join_msg = serde_json::json!({
            "type": "peers_update",
            "peers": [{
                "deviceId": "peer-a-id",
                "nickname": "PeerA",
                "today": {"key_presses": 100, "mouse_clicks": 50, "active_sec": 300},
                "lastSeenAt": 1,
            }]
        })
        .to_string();
        handle_server_message(&sink, &buddy.inner, 0, &join_msg);

        // Simulate > 15s of idle time (and even clock skew): peer MUST stay online.
        if let Ok(mut inner) = buddy.inner.lock() {
            inner.peers.get_mut("peer-a-id").unwrap().last_seen_at = now_secs().saturating_sub(120);
        }
        let status = buddy.get_status().unwrap();
        assert_eq!(status.peers.len(), 1);
        assert!(status.peers[0].online);

        // Only an authoritative peers_update omitting the peer marks it offline.
        let leave_msg = serde_json::json!({
            "type": "peers_update",
            "peers": []
        })
        .to_string();
        handle_server_message(&sink, &buddy.inner, 0, &leave_msg);
        let status_after = buddy.get_status().unwrap();
        assert_eq!(status_after.peers.len(), 1);
        assert!(!status_after.peers[0].online);
        assert!(now_secs().saturating_sub(status_after.peers[0].last_seen_at) <= 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn block_device_enforces_and_persists_immediately() {
        let dir = std::env::temp_dir().join(format!(
            "bongo-buddy-block-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = CntPaths {
            data_dir: dir.clone(),
            stats_db: dir.join("stats.sqlite3"),
            stats_backup_dir: dir.join("backup"),
            legacy_store_dir: dir.join("legacy"),
            legacy_stats_json: dir.join("legacy").join("stats.json"),
            emojis_json: dir.join("emojis.json"),
        };
        let sink = crate::events::noop_sink();
        let stats = StatsState::initialize(&paths, sink.clone()).unwrap();
        let buddy = BuddyState::initialize(&paths, stats.clone(), sink.clone()).unwrap();

        let join_msg = serde_json::json!({
            "type": "peers_update",
            "peers": [{
                "deviceId": "peer-bad",
                "nickname": "Spammer",
                "today": {"key_presses": 10, "mouse_clicks": 5, "active_sec": 60},
                "lastSeenAt": 1,
            }]
        })
        .to_string();
        handle_server_message(&sink, &buddy.inner, 0, &join_msg);
        let react_msg = serde_json::json!({
            "type": "reaction",
            "from_client_id": "peer-bad",
            "from_nickname": "Spammer",
            "emoji": "😂",
        })
        .to_string();
        handle_server_message(&sink, &buddy.inner, 0, &react_msg);
        assert_eq!(buddy.get_status().unwrap().peers.len(), 1);

        buddy.block_device(&sink, "peer-bad".into()).unwrap();
        assert!(buddy.get_status().unwrap().peers.is_empty());
        assert!(buddy.relationship().blocked.contains(&"peer-bad".to_string()));
        assert!(buddy.take_reactions().unwrap().is_empty());
        assert!(buddy.send_reaction("peer-bad".into(), "👍".into()).is_err());

        // Inbound reaction from blocked peer must be silently dropped.
        handle_server_message(&sink, &buddy.inner, 0, &react_msg);
        assert!(buddy.take_reactions().unwrap().is_empty());

        // Even an older server friends_update omitting peer-bad cannot un-block it locally.
        let stale_rel = serde_json::json!({
            "type": "friends_update",
            "relationship": {
                "friends": [],
                "incomingInvites": [],
                "outgoingInvites": [],
                "blocked": [],
            }
        })
        .to_string();
        handle_server_message(&sink, &buddy.inner, 0, &stale_rel);
        assert!(buddy.relationship().blocked.contains(&"peer-bad".to_string()));

        // Persistence across restart.
        let buddy2 = BuddyState::initialize(&paths, stats, sink.clone()).unwrap();
        assert!(buddy2.relationship().blocked.contains(&"peer-bad".to_string()));
        assert!(buddy2.send_reaction("peer-bad".into(), "👍".into()).is_err());

        // Unblock clears local persistence and relationship list.
        buddy2.unblock_device("peer-bad".into()).unwrap();
        assert!(!buddy2.relationship().blocked.contains(&"peer-bad".to_string()));
        let persisted = load_local_blocked(&dir.join("buddy-blocked.json"));
        assert!(!persisted.contains("peer-bad"));

        let _ = fs::remove_dir_all(&dir);
    }
}
