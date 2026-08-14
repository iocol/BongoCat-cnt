use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Runtime, command};
use tungstenite::{Message, connect as ws_connect, stream::MaybeTlsStream};

// ─── Data structures ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuddyConfig {
    pub server_url: String,
    pub room_id: String,
    pub room_secret: String,
    pub nickname: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

// ─── Internal state ──────────────────────────────────────────────────────────────

struct InnerState {
    config: Option<BuddyConfig>,
    client_id: Option<String>,
    nickname: String,
    peers: HashMap<String, PeerInfo>,
    own_stats: TodayStats,
}

pub struct BuddyState {
    inner: Arc<Mutex<InnerState>>,
    stop_flag: Arc<AtomicBool>,
    connected_flag: Arc<AtomicBool>,
    stats_tx: Mutex<std::sync::mpsc::Sender<TodayStats>>,
}

impl BuddyState {
    pub fn new() -> Self {
        let (tx, _rx) = std::sync::mpsc::channel();
        Self {
            inner: Arc::new(Mutex::new(InnerState {
                config: None,
                client_id: None,
                nickname: String::new(),
                peers: HashMap::new(),
                own_stats: TodayStats { key_presses: 0, mouse_clicks: 0, active_sec: 0 },
            })),
            stop_flag: Arc::new(AtomicBool::new(false)),
            connected_flag: Arc::new(AtomicBool::new(false)),
            stats_tx: Mutex::new(tx),
        }
    }
}

// ─── Constants ───────────────────────────────────────────────────────────────────

const ONLINE_TIMEOUT_SECS: u64 = 15;

// ─── Helper: current unix timestamp in seconds ──────────────────────────────────

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ─── Helper: generate a stable client ID for this session ───────────────────────

fn generate_client_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (nanos >> 96) as u32,
        ((nanos >> 80) & 0xFFFF) as u16,
        ((nanos >> 64) & 0x0FFF) as u16,
        ((nanos >> 48) & 0xFFFF) as u16 | 0x8000,
        nanos & 0xFFFFFFFFFFFF_u128,
    )
}

// ─── Helper: convert server URL to WebSocket URL ────────────────────────────────

fn to_ws_url(server_url: &str, room_id: &str, room_secret: &str, nickname: &str, client_id: &str) -> String {
    let base = server_url
        .replace("https://", "wss://")
        .replace("http://", "ws://");
    let base = if !base.starts_with("ws://") && !base.starts_with("wss://") {
        format!("ws://{}", base)
    } else {
        base
    };
    let base = base.trim_end_matches('/');
    format!(
        "{}/ws?roomId={}&roomSecret={}&nickname={}&clientId={}",
        base,
        urlencoding::encode(room_id),
        urlencoding::encode(room_secret),
        urlencoding::encode(nickname),
        urlencoding::encode(client_id),
    )
}

// ─── Helper: build status snapshot ───────────────────────────────────────────────

fn make_status(inner: &InnerState) -> BuddyStatus {
    // Filter out self, then deduplicate by nickname (keep the one with most recent activity)
    let mut best_by_nick: std::collections::HashMap<String, PeerInfo> = std::collections::HashMap::new();
    for p in inner.peers.values() {
        // Skip self
        if inner.client_id.as_deref() == Some(&p.client_id) {
            continue;
        }
        let entry = best_by_nick.entry(p.nickname.clone()).or_insert(p.clone());
        // Keep the peer with more recent activity (prefer non-zero stats)
        let p_active = p.today.key_presses + p.today.mouse_clicks + p.today.active_sec;
        let e_active = entry.today.key_presses + entry.today.mouse_clicks + entry.today.active_sec;
        if p_active > e_active || (p_active == e_active && p.last_seen_at > entry.last_seen_at) {
            *entry = p.clone();
        }
    }
    let mut peers: Vec<PeerInfo> = best_by_nick.into_values().collect();
    peers.sort_by(|a, b| {
        b.last_seen_at
            .cmp(&a.last_seen_at)
            .then_with(|| a.first_seen_at.cmp(&b.first_seen_at))
    });
    BuddyStatus {
        connected: inner.client_id.is_some(),
        client_id: inner.client_id.clone(),
        nickname: inner.nickname.clone(),
        peers,
    }
}

// ─── Tauri commands ──────────────────────────────────────────────────────────────

#[command]
pub async fn start_buddy<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
    config: BuddyConfig,
) -> Result<(), String> {
    if config.server_url.is_empty()
        || config.room_id.is_empty()
        || config.room_secret.is_empty()
        || config.nickname.is_empty()
    {
        return Err("All config fields are required".into());
    }

    // Stop any existing connection
    state.stop_flag.store(true, Ordering::SeqCst);

    // Save existing client_id before clearing state, so reconnect reuses the same identity
    let local_client_id = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.client_id.clone().unwrap_or_else(generate_client_id)
    };

    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.config = Some(config.clone());
        inner.nickname = config.nickname.clone();
        inner.client_id = Some(local_client_id.clone());
        inner.peers.clear();
    }

    state.stop_flag.store(false, Ordering::SeqCst);

    // Spawn background relay worker
    let inner = state.inner.clone();
    let stop_flag = state.stop_flag.clone();
    let connected_flag = state.connected_flag.clone();
    // Create fresh channel each time so reconnect works
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut tx_lock = state.stats_tx.lock().map_err(|e| e.to_string())?;
        *tx_lock = tx;
    }
    let ws_url = to_ws_url(&config.server_url, &config.room_id, &config.room_secret, &config.nickname, &local_client_id);

    thread::spawn(move || {
        relay_worker(app_handle, inner, stop_flag, connected_flag, rx, ws_url);
    });

    Ok(())
}

#[command]
pub async fn stop_buddy<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
) -> Result<(), String> {
    state.stop_flag.store(true, Ordering::SeqCst);

    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.config = None;
        inner.client_id = None;
        inner.nickname = String::new();
        inner.own_stats = TodayStats { key_presses: 0, mouse_clicks: 0, active_sec: 0 };
    }

    state.connected_flag.store(false, Ordering::SeqCst);

    let status = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        make_status(&inner)
    };
    let _ = app_handle.emit("buddy:status-changed", status);

    Ok(())
}

#[command]
pub async fn push_stats(
    state: tauri::State<'_, BuddyState>,
    stats: TodayStats,
) -> Result<(), String> {
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.own_stats = stats.clone();
    }
    // Non-blocking send; if channel full, old stats are overwritten by next push
    let _ = state.stats_tx.lock().map_err(|e| e.to_string())?.send(stats);
    Ok(())
}

#[command]
pub async fn get_buddy_status(
    state: tauri::State<'_, BuddyState>,
) -> Result<BuddyStatus, String> {
    let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
    let now = now_secs();
    for peer in inner.peers.values_mut() {
        if now.saturating_sub(peer.last_seen_at) > ONLINE_TIMEOUT_SECS {
            peer.online = false;
        }
    }
    {
        let status = make_status(&inner);
        Ok(status)
    }
}

#[command]
pub async fn remove_buddy_peer<R: Runtime>(
    app_handle: AppHandle<R>,
    state: tauri::State<'_, BuddyState>,
    client_id: String,
) -> Result<(), String> {
    let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
    inner.peers.remove(&client_id);
    let status = make_status(&inner);
    let _ = app_handle.emit("buddy:peers-updated", status.peers.clone());
    Ok(())
}

// ─── Background relay worker ─────────────────────────────────────────────────────

fn relay_worker<R: Runtime>(
    app_handle: AppHandle<R>,
    inner: Arc<Mutex<InnerState>>,
    stop_flag: Arc<AtomicBool>,
    connected_flag: Arc<AtomicBool>,
    stats_rx: std::sync::mpsc::Receiver<TodayStats>,
    ws_url: String,
) {
    let mut reconnect_delay = Duration::from_secs(1);
    let max_delay = Duration::from_secs(30);

    loop {
        if stop_flag.load(Ordering::SeqCst) {
            break;
        }

        // Try to connect
        match ws_connect(&ws_url) {
            Ok((mut socket, _response)) => {
                // Set 2s read timeout so heartbeat can fire
                if let MaybeTlsStream::Plain(tcp) = socket.get_ref() {
                    tcp.set_read_timeout(Some(Duration::from_secs(2))).ok();
                }
                reconnect_delay = Duration::from_secs(1);
                connected_flag.store(true, Ordering::SeqCst);

                // Read welcome message
                match socket.read() {
                    Ok(Message::Text(text)) => {
                        if let Ok(welcome) = serde_json::from_str::<serde_json::Value>(&text) {
                            if welcome.get("type").and_then(|v| v.as_str()) == Some("welcome") {
                                if let Some(cid) = welcome.get("clientId").and_then(|v| v.as_str()) {
                                    if let Ok(mut s) = inner.lock() {
                                        s.client_id = Some(cid.to_string());
                                        s.peers.remove(cid);

                                    }
                                    let _ = app_handle.emit("buddy:client-id", cid.to_string());
                                }
                            }
                        }
                        let status = if let Ok(s) = inner.lock() {
                            make_status(&s)
                        } else {
                            continue;
                        };
                        let _ = app_handle.emit("buddy:status-changed", status);
                    }
                    _ => {
                        connected_flag.store(false, Ordering::SeqCst);
                        thread::sleep(reconnect_delay);
                        reconnect_delay = (reconnect_delay * 2).min(max_delay);
                        continue;
                    }
                }

                // Message loop
                let mut last_heartbeat = std::time::Instant::now();
                let heartbeat_interval = Duration::from_secs(10);

                loop {
                    if stop_flag.load(Ordering::SeqCst) {
                        let _ = socket.close(None);
                        return;
                    }

                    // Send heartbeat
                    if last_heartbeat.elapsed() >= heartbeat_interval {
                        if let Ok(s) = inner.lock() {
                            let hb = serde_json::json!({"type": "heartbeat", "clientId": s.client_id});
                            let _ = socket.send(Message::Text(hb.to_string().into()));
                        }
                        last_heartbeat = std::time::Instant::now();
                    }

                    // Send pending stats
                    while let Ok(stats) = stats_rx.try_recv() {
                        if let Ok(s) = inner.lock() {
                            let push = serde_json::json!({
                                "type": "push_stats",
                                "clientId": s.client_id,
                                "nickname": s.nickname,
                                "today": {
                                    "key_presses": stats.key_presses,
                                    "mouse_clicks": stats.mouse_clicks,
                                    "active_sec": stats.active_sec,
                                }
                            });
                            let _ = socket.send(Message::Text(push.to_string().into()));
                        }
                    }

                    // Read incoming messages (non-blocking with timeout)
                    match socket.read() {
                        Ok(Message::Text(text)) => {
                            handle_server_message(&app_handle, &inner, &text);
                        }
                        Ok(Message::Close(_)) => {
                            break;
                        }
                        Err(tungstenite::Error::Io(ref e))
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                || e.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            // No message available, continue loop
                        }
                        Err(_) => {
                            break;
                        }
                        _ => {}
                    }

                    thread::sleep(Duration::from_millis(50));
                }

                connected_flag.store(false, Ordering::SeqCst);
                let status = if let Ok(mut s) = inner.lock() {
                    s.client_id = None;
                    make_status(&s)
                } else {
                    continue;
                };
                let _ = app_handle.emit("buddy:status-changed", status);
            }
            Err(_e) => {

                connected_flag.store(false, Ordering::SeqCst);
                thread::sleep(reconnect_delay);
                reconnect_delay = (reconnect_delay * 2).min(max_delay);
            }
        }
    }
}

// ─── Handle incoming server messages ─────────────────────────────────────────────

fn handle_server_message<R: Runtime>(
    app_handle: &AppHandle<R>,
    inner: &Arc<Mutex<InnerState>>,
    text: &str,
) {
    let msg: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return,
    };

    let msg_type = match msg.get("type").and_then(|v| v.as_str()) {
        Some(t) => t,
        None => return,
    };

    match msg_type {
        "peers_update" => {
            if let Some(peers_arr) = msg.get("peers").and_then(|v| v.as_array()) {
                if let Ok(mut s) = inner.lock() {
                    let now = now_secs();
                    // Mark all existing peers offline first
                    for peer in s.peers.values_mut() {
                        peer.online = false;
                    }
                    // Update peers from server
                    for peer_val in peers_arr {
                        let cid = match peer_val.get("clientId").and_then(|v| v.as_str()) {
                            Some(c) => c.to_string(),
                            None => continue,
                        };
                        // Skip self
                        if s.client_id.as_deref() == Some(cid.as_str()) {
                            continue;
                        }
                        let nick = peer_val
                            .get("nickname")
                            .and_then(|v| v.as_str())
                            .unwrap_or("anonymous")
                            .to_string();
                        let today_val = peer_val.get("today");
                        let stats = TodayStats {
                            key_presses: today_val
                                .and_then(|t| t.get("key_presses"))
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                            mouse_clicks: today_val
                                .and_then(|t| t.get("mouse_clicks"))
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                            active_sec: today_val
                                .and_then(|t| t.get("active_sec"))
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                        };
                        let last_seen = peer_val
                            .get("lastSeenAt")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(now);

                        let entry = s.peers.entry(cid.clone()).or_insert_with(|| PeerInfo {
                            nickname: nick.clone(),
                            client_id: cid,
                            online: true,
                            today: stats.clone(),
                            first_seen_at: now,
                            last_seen_at: last_seen,
                        });
                        entry.nickname = nick;
                        entry.online = true;
                        // Do NOT overwrite today stats from peers_update;
                        // real stats arrive via peer_stats messages.
                        // Only update stats if the peer was newly inserted (first_seen_at == now).
                        if entry.first_seen_at == now {
                            entry.today = stats;
                        }
                        entry.last_seen_at = last_seen;
                    }
                    // Remove peers that haven't been seen for too long
                    s.peers.retain(|_, peer| {
                        now.saturating_sub(peer.last_seen_at) <= ONLINE_TIMEOUT_SECS * 10
                    });

                    let status = make_status(&s);
                    let _ = app_handle.emit("buddy:peers-updated", status.peers.clone());
                    let _ = app_handle.emit("buddy:status-changed", status);
                }
            }
        }
        "peer_stats" => {
            if let (Some(cid), Some(nick), Some(today_val)) = (
                msg.get("clientId").and_then(|v| v.as_str()),
                msg.get("nickname").and_then(|v| v.as_str()),
                msg.get("today"),
            ) {
                let stats = TodayStats {
                    key_presses: today_val
                        .get("key_presses")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    mouse_clicks: today_val
                        .get("mouse_clicks")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    active_sec: today_val
                        .get("active_sec")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                };
                if let Ok(mut s) = inner.lock() {
                    if s.client_id.as_deref() == Some(cid) {
                        return;
                    }
                    let now = now_secs();
                    let entry = s.peers.entry(cid.to_string()).or_insert_with(|| PeerInfo {
                        nickname: nick.to_string(),
                        client_id: cid.to_string(),
                        online: true,
                        today: stats.clone(),
                        first_seen_at: now,
                        last_seen_at: now,
                    });
                    entry.nickname = nick.to_string();
                    entry.online = true;
                    entry.today = stats;
                    entry.last_seen_at = now;

                    let status = make_status(&s);
                    let _ = app_handle.emit("buddy:peers-updated", status.peers.clone());
                }
            }
        }
        "heartbeat_ack" | "push_stats_ack" => {
            // Connection confirmed alive
        }
        "error" => {
            let err_msg = msg
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("server error");
            let _ = app_handle.emit("buddy:error", err_msg.to_string());
        }
        _ => {}
    }
}
