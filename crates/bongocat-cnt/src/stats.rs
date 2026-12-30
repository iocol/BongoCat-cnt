use chrono::{DateTime, Local, NaiveDate, TimeZone};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use crate::events::{CntEvent, CntEventSink};
use crate::paths::CntPaths;

pub const STATS_CHANGED_EVENT: &str = "stats:changed";

const WRITE_BATCH_INTERVAL: Duration = Duration::from_secs(2);
const ACTIVITY_WINDOW: Duration = Duration::from_secs(5);
const STICK_DEAD_ZONE: f32 = 0.05;

pub const MIN_PILL_SCALE_PERCENT: u16 = 50;
pub const MAX_PILL_SCALE_PERCENT: u16 = 180;
pub const DEFAULT_PILL_SCALE_PERCENT: u16 = 100;

fn default_follow_pet_scale() -> bool {
    true
}

fn default_scale_percent() -> u16 {
    DEFAULT_PILL_SCALE_PERCENT
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StatsDisplay {
    pub visible: bool,
    pub position: String,
    #[serde(default = "default_follow_pet_scale")]
    pub follow_pet_scale: bool,
    #[serde(default = "default_scale_percent")]
    pub scale_percent: u16,
}

impl Default for StatsDisplay {
    fn default() -> Self {
        Self {
            visible: true,
            position: "bottom-left".into(),
            follow_pet_scale: true,
            scale_percent: DEFAULT_PILL_SCALE_PERCENT,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DailyRecord {
    pub key_presses: u64,
    pub mouse_clicks: u64,
    pub active_seconds: u64,
    pub gamepad_presses: u64,
    pub gamepad_stick_seconds: u64,
}

impl DailyRecord {
    fn has_activity(&self) -> bool {
        self.key_presses > 0
            || self.mouse_clicks > 0
            || self.active_seconds > 0
            || self.gamepad_presses > 0
            || self.gamepad_stick_seconds > 0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StatsSnapshot {
    pub display: StatsDisplay,
    pub today_date: String,
    pub today_active_seconds: u64,
    pub today_key_presses: u64,
    pub today_mouse_clicks: u64,
    pub today_gamepad_presses: u64,
    pub today_gamepad_stick_seconds: u64,
    pub last_key_presses: u64,
    pub last_mouse_clicks: u64,
    pub last_gamepad_presses: u64,
    pub daily_records: BTreeMap<String, DailyRecord>,
}

impl StatsSnapshot {
    fn empty(today: String) -> Self {
        let mut daily_records = BTreeMap::new();
        daily_records.insert(today.clone(), DailyRecord::default());
        Self {
            display: StatsDisplay::default(),
            today_date: today,
            today_active_seconds: 0,
            today_key_presses: 0,
            today_mouse_clicks: 0,
            today_gamepad_presses: 0,
            today_gamepad_stick_seconds: 0,
            last_key_presses: 0,
            last_mouse_clicks: 0,
            last_gamepad_presses: 0,
            daily_records,
        }
    }

    fn current_record(&self) -> DailyRecord {
        DailyRecord {
            key_presses: self.today_key_presses,
            mouse_clicks: self.today_mouse_clicks,
            active_seconds: self.today_active_seconds,
            gamepad_presses: self.today_gamepad_presses,
            gamepad_stick_seconds: self.today_gamepad_stick_seconds,
        }
    }

    fn set_current_record(&mut self, record: DailyRecord) {
        self.today_key_presses = record.key_presses;
        self.today_mouse_clicks = record.mouse_clicks;
        self.today_active_seconds = record.active_seconds;
        self.today_gamepad_presses = record.gamepad_presses;
        self.today_gamepad_stick_seconds = record.gamepad_stick_seconds;
    }

    fn refresh_last_record(&mut self) {
        let latest = self
            .daily_records
            .range(..self.today_date.clone())
            .rev()
            .find_map(|(_, record)| record.has_activity().then(|| record.clone()));
        if let Some(record) = latest {
            self.last_key_presses = record.key_presses;
            self.last_mouse_clicks = record.mouse_clicks;
            self.last_gamepad_presses = record.gamepad_presses;
        }
    }
}


/// Lightweight summary (~120 bytes) pushed on stats changes without serializing `daily_records`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StatsSummary {
    pub display: StatsDisplay,
    pub today_date: String,
    pub today_active_seconds: u64,
    pub today_key_presses: u64,
    pub today_mouse_clicks: u64,
    pub today_gamepad_presses: u64,
    pub today_gamepad_stick_seconds: u64,
    pub last_key_presses: u64,
    pub last_mouse_clicks: u64,
    pub last_gamepad_presses: u64,
}

impl StatsSnapshot {
    pub fn summary(&self) -> StatsSummary {
        StatsSummary {
            display: self.display.clone(),
            today_date: self.today_date.clone(),
            today_active_seconds: self.today_active_seconds,
            today_key_presses: self.today_key_presses,
            today_mouse_clicks: self.today_mouse_clicks,
            today_gamepad_presses: self.today_gamepad_presses,
            today_gamepad_stick_seconds: self.today_gamepad_stick_seconds,
            last_key_presses: self.last_key_presses,
            last_mouse_clicks: self.last_mouse_clicks,
            last_gamepad_presses: self.last_gamepad_presses,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyStats {
    #[serde(default)]
    display: Option<StatsDisplay>,
    #[serde(default)]
    today_date: String,
    #[serde(default)]
    today_active_seconds: u64,
    #[serde(default)]
    today_key_presses: u64,
    #[serde(default)]
    today_mouse_clicks: u64,
    #[serde(default)]
    today_gamepad_presses: u64,
    #[serde(default)]
    today_gamepad_stick_seconds: u64,
    #[serde(default)]
    last_key_presses: u64,
    #[serde(default)]
    last_mouse_clicks: u64,
    #[serde(default)]
    last_gamepad_presses: u64,
    #[serde(default)]
    daily_records: BTreeMap<String, DailyRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationManifest {
    imported_at: String,
    source: String,
    source_sha256: String,
    source_bytes: u64,
    backup: String,
    status: String,
    validation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

struct StatsStore {
    connection: Connection,
}

impl StatsStore {
    fn open(path: &Path) -> Result<Self, String> {
        let connection = Connection::open(path).map_err(db_error)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(db_error)?;
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(db_error)?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(db_error)?;
        connection
            .pragma_update(None, "cache_size", -512)
            .map_err(db_error)?;
        connection
            .pragma_update(None, "temp_store", "MEMORY")
            .map_err(db_error)?;
        let store = Self { connection };
        store.create_schema().map_err(db_error)?;
        Ok(store)
    }

    fn open_candidate(path: &Path) -> Result<Self, String> {
        let connection = Connection::open(path).map_err(db_error)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(db_error)?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(db_error)?;
        connection
            .pragma_update(None, "cache_size", -512)
            .map_err(db_error)?;
        connection
            .pragma_update(None, "temp_store", "MEMORY")
            .map_err(db_error)?;
        let store = Self { connection };
        store.create_schema().map_err(db_error)?;
        Ok(store)
    }

    fn create_schema(&self) -> rusqlite::Result<()> {
        self.connection.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS schema_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS daily_stats (
                date TEXT PRIMARY KEY,
                key_presses INTEGER NOT NULL CHECK (key_presses >= 0),
                mouse_clicks INTEGER NOT NULL CHECK (mouse_clicks >= 0),
                active_seconds INTEGER NOT NULL CHECK (active_seconds >= 0),
                gamepad_presses INTEGER NOT NULL CHECK (gamepad_presses >= 0),
                gamepad_stick_seconds INTEGER NOT NULL CHECK (gamepad_stick_seconds >= 0)
            );
            CREATE TABLE IF NOT EXISTS app_state (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )
    }

    fn meta(&self, key: &str) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                "SELECT value FROM schema_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.connection
            .execute(
                "INSERT INTO schema_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(db_error)?;
        Ok(())
    }

    fn integrity_ok(&self) -> Result<bool, String> {
        let result: String = self
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(db_error)?;
        Ok(result.eq_ignore_ascii_case("ok"))
    }

    fn load_snapshot(&self) -> Result<StatsSnapshot, String> {
        let today_fallback = local_day();
        let today_date = self
            .connection
            .query_row(
                "SELECT value FROM app_state WHERE key = 'today_date'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_error)?
            .filter(|date| validate_day(date).is_ok())
            .unwrap_or(today_fallback);

        let mut snapshot = StatsSnapshot::empty(today_date.clone());
        snapshot.display = self.load_display()?;
        snapshot.last_key_presses = self.load_u64("last_key_presses")?;
        snapshot.last_mouse_clicks = self.load_u64("last_mouse_clicks")?;
        snapshot.last_gamepad_presses = self.load_u64("last_gamepad_presses")?;

        let mut statement = self
            .connection
            .prepare(
                "SELECT date, key_presses, mouse_clicks, active_seconds,
                        gamepad_presses, gamepad_stick_seconds
                 FROM daily_stats ORDER BY date",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    DailyRecord {
                        key_presses: row.get(1)?,
                        mouse_clicks: row.get(2)?,
                        active_seconds: row.get(3)?,
                        gamepad_presses: row.get(4)?,
                        gamepad_stick_seconds: row.get(5)?,
                    },
                ))
            })
            .map_err(db_error)?;

        let mut records = BTreeMap::new();
        for row in rows {
            let (date, record) = row.map_err(db_error)?;
            validate_day(&date)?;
            records.insert(date, record);
        }
        if let Some(record) = records.get(&today_date).cloned() {
            snapshot.set_current_record(record);
        } else {
            records.insert(today_date.clone(), DailyRecord::default());
        }
        snapshot.daily_records = records;
        snapshot.refresh_last_record();
        Ok(snapshot)
    }

    fn load_display(&self) -> Result<StatsDisplay, String> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM app_state WHERE key = 'display'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        let Some(value) = value else {
            return Ok(StatsDisplay::default());
        };
        let mut display: StatsDisplay =
            serde_json::from_str(&value).map_err(|error| format!("invalid stats display: {error}"))?;
        display.scale_percent = display
            .scale_percent
            .clamp(MIN_PILL_SCALE_PERCENT, MAX_PILL_SCALE_PERCENT);
        if valid_position(&display.position) {
            Ok(display)
        } else {
            Ok(StatsDisplay::default())
        }
    }

    fn load_u64(&self, key: &str) -> Result<u64, String> {
        self.connection
            .query_row(
                "SELECT value FROM app_state WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_error)?
            .map(|value| {
                value
                    .parse::<u64>()
                    .map_err(|error| format!("invalid {key}: {error}"))
            })
            .transpose()
            .map(|value| value.unwrap_or(0))
    }

    fn save(
        &mut self,
        snapshot: &StatsSnapshot,
        dirty_dates: &BTreeSet<String>,
        state_dirty: bool,
        reset_all: bool,
    ) -> Result<(), String> {
        let transaction = self.connection.transaction().map_err(db_error)?;
        if reset_all {
            transaction
                .execute("DELETE FROM daily_stats", [])
                .map_err(db_error)?;
        }

        {
            let mut statement = transaction
                .prepare(
                    "INSERT INTO daily_stats
                     (date, key_presses, mouse_clicks, active_seconds, gamepad_presses, gamepad_stick_seconds)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(date) DO UPDATE SET
                        key_presses = excluded.key_presses,
                        mouse_clicks = excluded.mouse_clicks,
                        active_seconds = excluded.active_seconds,
                        gamepad_presses = excluded.gamepad_presses,
                        gamepad_stick_seconds = excluded.gamepad_stick_seconds",
                )
                .map_err(db_error)?;
            let dates: Box<dyn Iterator<Item = &String>> = if reset_all {
                Box::new(snapshot.daily_records.keys())
            } else {
                Box::new(dirty_dates.iter())
            };
            for date in dates {
                let Some(record) = snapshot.daily_records.get(date) else {
                    continue;
                };
                statement
                    .execute(params![
                        date,
                        to_i64(record.key_presses)?,
                        to_i64(record.mouse_clicks)?,
                        to_i64(record.active_seconds)?,
                        to_i64(record.gamepad_presses)?,
                        to_i64(record.gamepad_stick_seconds)?,
                    ])
                    .map_err(db_error)?;
            }
        }

        if state_dirty || reset_all {
            let values = [
                ("today_date", snapshot.today_date.clone()),
                ("last_key_presses", snapshot.last_key_presses.to_string()),
                ("last_mouse_clicks", snapshot.last_mouse_clicks.to_string()),
                ("last_gamepad_presses", snapshot.last_gamepad_presses.to_string()),
                (
                    "display",
                    serde_json::to_string(&snapshot.display)
                        .map_err(|error| format!("encode display: {error}"))?,
                ),
            ];
            for (key, value) in values {
                transaction
                    .execute(
                        "INSERT INTO app_state (key, value) VALUES (?1, ?2)
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                        params![key, value],
                    )
                    .map_err(db_error)?;
            }
        }

        transaction.commit().map_err(db_error)
    }
}

#[derive(Debug, Clone, Copy)]
enum StatsInput {
    KeyPress,
    MouseClick,
    GamepadButton,
}

struct StatsCore {
    store: StatsStore,
    snapshot: StatsSnapshot,
    dirty_dates: BTreeSet<String>,
    state_dirty: bool,
    reset_all: bool,
    last_activity: Option<Instant>,
    last_stick_activity: Option<Instant>,
    stick_values: HashMap<String, f32>,
    revision: u64,
    last_flush: Instant,
}

impl StatsCore {
    fn open(
        db_path: &Path,
        legacy_path: &Path,
        backup_dir: &Path,
    ) -> Result<Self, String> {
        let (store, snapshot) = open_or_migrate(db_path, legacy_path, backup_dir)?;
        let now = Instant::now();
        let mut core = Self {
            store,
            snapshot,
            dirty_dates: BTreeSet::new(),
            state_dirty: false,
            reset_all: false,
            last_activity: None,
            last_stick_activity: None,
            stick_values: HashMap::new(),
            revision: 1,
            last_flush: now,
        };
        core.ensure_day(&local_day(), now);
        Ok(core)
    }

    fn open_quarantine(
        db_path: &Path,
        backup_dir: &Path,
        migration_error: &str,
    ) -> Result<Self, String> {
        let legacy_path = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("tauri-plugin-pinia")
            .join("stats.json");
        mark_migration_failed(backup_dir, &legacy_path, migration_error);

        if db_path.exists() {
            let preserved = db_path.with_extension(format!(
                "recovery-{}-{}.sqlite3",
                std::process::id(),
                timestamp()
            ));
            fs::rename(db_path, &preserved).map_err(fs_error)?;
            for suffix in ["-wal", "-shm"] {
                let sidecar = PathBuf::from(format!("{}{suffix}", db_path.display()));
                if sidecar.exists() {
                    let preserved_sidecar = PathBuf::from(format!("{}{suffix}", preserved.display()));
                    let _ = fs::rename(sidecar, preserved_sidecar);
                }
            }
        }

        let mut store = StatsStore::open(db_path)?;
        let snapshot = StatsSnapshot::empty(local_day());
        let dates: BTreeSet<String> = snapshot.daily_records.keys().cloned().collect();
        store.save(&snapshot, &dates, true, true)?;
        store.set_meta("legacy_migration", "failed-safe")?;
        store.set_meta("migration_error", migration_error)?;
        store.set_meta("schema_version", "1")?;
        let now = Instant::now();
        Ok(Self {
            store,
            snapshot,
            dirty_dates: BTreeSet::new(),
            state_dirty: false,
            reset_all: false,
            last_activity: None,
            last_stick_activity: None,
            stick_values: HashMap::new(),
            revision: 1,
            last_flush: now,
        })
    }

    fn ensure_day(&mut self, date: &str, _now: Instant) {
        let date = validate_day(date)
            .map(|_| date.to_string())
            .unwrap_or_else(|_| local_day());
        if self.snapshot.today_date == date {
            return;
        }

        if !self.snapshot.today_date.is_empty() {
            let previous = self.snapshot.current_record();
            self.snapshot
                .daily_records
                .insert(self.snapshot.today_date.clone(), previous);
            self.dirty_dates.insert(self.snapshot.today_date.clone());
        }

        let record = self
            .snapshot
            .daily_records
            .get(&date)
            .cloned()
            .unwrap_or_default();
        self.snapshot.set_current_record(record.clone());
        self.snapshot.daily_records.insert(date.to_string(), record);
        self.snapshot.today_date = date.to_string();
        self.snapshot.refresh_last_record();
        self.dirty_dates.insert(date.to_string());
        self.state_dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    fn record(&mut self, input: StatsInput, date: &str, now: Instant) {
        self.ensure_day(date, now);
        match input {
            StatsInput::KeyPress => self.snapshot.today_key_presses += 1,
            StatsInput::MouseClick => self.snapshot.today_mouse_clicks += 1,
            StatsInput::GamepadButton => self.snapshot.today_gamepad_presses += 1,
        }
        self.last_activity = Some(now);
        self.mark_today_changed();
    }

    fn record_axis(&mut self, name: &str, value: f32, date: &str, now: Instant) {
        if !is_stick_axis(name) {
            return;
        }
        self.ensure_day(date, now);
        self.stick_values.insert(name.to_string(), value);
        if self.stick_values.values().any(|value| value.abs() > STICK_DEAD_ZONE) {
            self.last_stick_activity = Some(now);
            self.last_activity = Some(now);
        } else {
            self.last_stick_activity = None;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn tick(&mut self, date: &str, now: Instant, force_flush: bool) -> Result<(), String> {
        self.ensure_day(date, now);
        let mut changed = false;

        if self
            .last_activity
            .is_some_and(|last| now.saturating_duration_since(last) < ACTIVITY_WINDOW)
        {
            self.snapshot.today_active_seconds += 1;
            changed = true;
        }
        if self
            .last_stick_activity
            .is_some_and(|last| now.saturating_duration_since(last) < ACTIVITY_WINDOW)
        {
            self.snapshot.today_gamepad_stick_seconds += 1;
            changed = true;
        }
        if changed {
            self.mark_today_changed();
        }

        if force_flush
            || (self.has_pending_changes()
                && now.duration_since(self.last_flush) >= WRITE_BATCH_INTERVAL)
        {
            self.flush()?;
        }
        Ok(())
    }

    fn mark_today_changed(&mut self) {
        let today = self.snapshot.today_date.clone();
        self.snapshot
            .daily_records
            .insert(today.clone(), self.snapshot.current_record());
        self.dirty_dates.insert(today);
        self.state_dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    fn has_pending_changes(&self) -> bool {
        self.reset_all || self.state_dirty || !self.dirty_dates.is_empty()
    }

    fn flush(&mut self) -> Result<(), String> {
        if !self.has_pending_changes() {
            return Ok(());
        }
        let today = self.snapshot.today_date.clone();
        self.snapshot
            .daily_records
            .insert(today.clone(), self.snapshot.current_record());
        self.dirty_dates.insert(today);
        self.store.save(
            &self.snapshot,
            &self.dirty_dates,
            self.state_dirty,
            self.reset_all,
        )?;
        self.dirty_dates.clear();
        self.state_dirty = false;
        self.reset_all = false;
        self.last_flush = Instant::now();
        Ok(())
    }

    fn reset(&mut self, now: Instant) -> Result<(), String> {
        let today = local_day();
        self.snapshot = StatsSnapshot::empty(today);
        self.dirty_dates.clear();
        self.reset_all = true;
        self.state_dirty = true;
        self.last_activity = None;
        self.last_stick_activity = None;
        self.stick_values.clear();
        self.revision = self.revision.wrapping_add(1);
        self.flush()?;
        self.last_flush = now;
        Ok(())
    }

    fn set_display(&mut self, mut display: StatsDisplay) -> Result<(), String> {
        if !valid_position(&display.position) {
            return Err("invalid stats display position".into());
        }
        display.scale_percent = display
            .scale_percent
            .clamp(MIN_PILL_SCALE_PERCENT, MAX_PILL_SCALE_PERCENT);
        if self.snapshot.display == display {
            return Ok(());
        }
        self.snapshot.display = display;
        self.state_dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.flush()
    }

    fn import_json(&mut self, raw: &str, backup_dir: &Path) -> Result<(), String> {
        let legacy: LegacyStats =
            serde_json::from_str(raw).map_err(|error| format!("parse stats backup: {error}"))?;
        let now = Instant::now();
        let today = local_day();
        let mut imported = build_legacy_snapshot(&legacy, &today)?;

        fs::create_dir_all(backup_dir).map_err(fs_error)?;
        let pre_backup = backup_dir.join(format!("pre-import-{}.json", timestamp()));
        let current_encoded = serde_json::to_vec_pretty(&self.snapshot)
            .map_err(|error| format!("encode pre-import backup: {error}"))?;
        fs::write(&pre_backup, current_encoded).map_err(fs_error)?;

        let existing_today = self.snapshot.today_date.clone();
        self.snapshot = imported;
        if self.snapshot.today_date != today {
            // Preserve the imported day record and roll forward to the local calendar day.
            self.dirty_dates
                .extend(self.snapshot.daily_records.keys().cloned());
            self.ensure_day(&today, now);
        } else if !existing_today.is_empty() {
            self.snapshot.refresh_last_record();
        }
        self.dirty_dates
            .extend(self.snapshot.daily_records.keys().cloned());
        self.reset_all = true;
        self.state_dirty = true;
        self.last_activity = None;
        self.last_stick_activity = None;
        self.stick_values.clear();
        self.revision = self.revision.wrapping_add(1);
        self.flush()?;
        self.last_flush = now;
        imported = self.snapshot.clone();
        let _ = imported;
        Ok(())
    }
}

#[derive(Clone)]
pub struct StatsState {
    core: Arc<Mutex<StatsCore>>,
    backup_dir: PathBuf,
}

impl StatsState {
    pub fn initialize(paths: &CntPaths, sink: CntEventSink) -> Result<Self, String> {
        let core = match StatsCore::open(&paths.stats_db, &paths.legacy_stats_json, &paths.stats_backup_dir) {
            Ok(core) => core,
            Err(error) => {
                StatsCore::open_quarantine(&paths.stats_db, &paths.stats_backup_dir, &error)?
            }
        };
        let state = Self {
            core: Arc::new(Mutex::new(core)),
            backup_dir: paths.stats_backup_dir.clone(),
        };
        spawn_stats_worker(sink, state.clone());
        Ok(state)
    }

    fn record(&self, input: StatsInput) {
        let now = Instant::now();
        if let Ok(mut core) = self.core.lock() {
            core.record(input, &local_day(), now);
        }
    }

    fn record_axis(&self, name: &str, value: f32) {
        let now = Instant::now();
        if let Ok(mut core) = self.core.lock() {
            core.record_axis(name, value, &local_day(), now);
        }
    }

    pub fn snapshot(&self) -> Result<StatsSnapshot, String> {
        self.core
            .lock()
            .map(|core| core.snapshot.clone())
            .map_err(|_| "stats state lock poisoned".to_string())
    }

    pub fn flush(&self) -> Result<(), String> {
        self.core
            .lock()
            .map_err(|_| "stats state lock poisoned".to_string())?
            .flush()
    }

    pub fn summary(&self) -> Result<StatsSummary, String> {
        self.core
            .lock()
            .map(|c| c.snapshot.summary())
            .map_err(|_| "stats state lock poisoned".to_string())
    }

    pub fn reset(&self) -> Result<StatsSnapshot, String> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| "stats state lock poisoned".to_string())?;
        core.reset(Instant::now())?;
        Ok(core.snapshot.clone())
    }

    pub fn set_display(&self, display: StatsDisplay) -> Result<StatsSnapshot, String> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| "stats state lock poisoned".to_string())?;
        core.set_display(display)?;
        Ok(core.snapshot.clone())
    }

    pub fn right_click_resize_enabled(&self) -> bool {
        self.core
            .lock()
            .ok()
            .and_then(|core| core.store.meta("right_click_resize_enabled").ok().flatten())
            .is_none_or(|value| value != "false")
    }

    pub fn set_right_click_resize_enabled(&self, enabled: bool) -> Result<(), String> {
        let core = self
            .core
            .lock()
            .map_err(|_| "stats state lock poisoned".to_string())?;
        core.store
            .set_meta("right_click_resize_enabled", if enabled { "true" } else { "false" })
    }

    pub fn export_json(&self) -> Result<String, String> {
        let snapshot = self.snapshot()?;
        serde_json::to_string_pretty(&snapshot)
            .map_err(|error| format!("encode stats snapshot: {error}"))
    }

    pub fn import_json(&self, raw: &str) -> Result<StatsSnapshot, String> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| "stats state lock poisoned".to_string())?;
        core.import_json(raw, &self.backup_dir)?;
        Ok(core.snapshot.clone())
    }

    pub fn latest_importable_backup(&self, data_dir: &Path) -> Option<PathBuf> {
        let mut exports: Vec<PathBuf> = fs::read_dir(data_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("stats-export-") && name.ends_with(".json"))
            })
            .collect();
        exports.sort();
        if let Some(latest) = exports.pop() {
            return Some(latest);
        }
        let legacy_backup = self.backup_dir.join("stats.json");
        legacy_backup.is_file().then_some(legacy_backup)
    }

    pub fn record_key_press(&self) {
        self.record(StatsInput::KeyPress);
    }

    pub fn record_mouse_click(&self) {
        self.record(StatsInput::MouseClick);
    }

    pub fn record_gamepad_press(&self) {
        self.record(StatsInput::GamepadButton);
    }

    pub fn record_gamepad_axis(&self, name: &str, value: f32) {
        self.record_axis(name, value);
    }

    pub fn today_for_buddy(&self) -> Result<crate::buddy::TodayStats, String> {
        let snapshot = self.snapshot()?;
        Ok(crate::buddy::TodayStats {
            key_presses: snapshot.today_key_presses,
            mouse_clicks: snapshot.today_mouse_clicks,
            active_sec: snapshot.today_active_seconds,
        })
    }
}

fn spawn_stats_worker(sink: CntEventSink, state: StatsState) {
    thread::Builder::new()
        .name("bongocat-stats-worker".into())
        .spawn(move || {
            let mut last_tick = Instant::now();
            let mut emitted_revision = 0_u64;

            loop {
                thread::sleep(Duration::from_millis(1000));
                let now = Instant::now();
                let should_tick = now.duration_since(last_tick) >= Duration::from_secs(1);
                if should_tick {
                    last_tick = now;
                    if let Ok(mut core) = state.core.lock()
                        && let Err(_error) = core.tick(&local_day(), now, false)
                    {
                    }
                }

                let payload = state.core.lock().ok().and_then(|core| {
                    let revision = core.revision;
                    (revision != emitted_revision).then(|| {
                        emitted_revision = revision;
                        core.snapshot.summary()
                    })
                });
                if let Some(summary) = payload {
                    sink(CntEvent::StatsToday(summary));
                }
            }
        })
        .ok();
}

fn open_or_migrate(
    db_path: &Path,
    legacy_path: &Path,
    backup_dir: &Path,
) -> Result<(StatsStore, StatsSnapshot), String> {
    if db_path.exists() {
        let store = StatsStore::open(db_path)?;
        if !store.integrity_ok()? {
            return Err("stats database integrity check failed".into());
        }
        match store.meta("legacy_migration")?.as_deref() {
            Some("complete") => {
                if let Err(_error) = mark_migration_complete(backup_dir) {
                }
                let snapshot = store.load_snapshot()?;
                return Ok((store, snapshot));
            }
            Some("failed-safe") => {
                let snapshot = store.load_snapshot()?;
                return Ok((store, snapshot));
            }
            _ => {}
        }
        drop(store);

        let failed = db_path.with_extension(format!("incomplete-{}.sqlite3", timestamp()));
        fs::rename(db_path, &failed).map_err(fs_error)?;
    }

    let today = local_day();
    let legacy = if legacy_path.exists() {
        Some(load_and_backup_legacy(legacy_path, backup_dir)?)
    } else {
        None
    };
    let snapshot = if let Some(legacy) = legacy.as_ref() {
        build_legacy_snapshot(legacy, &today)?
    } else {
        StatsSnapshot::empty(today)
    };

    let candidate = db_path.with_extension(format!(
        "migration-{}-{}.sqlite3",
        std::process::id(),
        timestamp()
    ));
    if candidate.exists() {
        let _ = fs::remove_file(&candidate);
    }

    {
        let mut store = StatsStore::open_candidate(&candidate)?;
        let all_dates: BTreeSet<String> = snapshot.daily_records.keys().cloned().collect();
        store.save(&snapshot, &all_dates, true, true)?;
        if !store.integrity_ok()? {
            return Err("stats migration integrity check failed".into());
        }

        let imported = store.load_snapshot()?;
        if !same_stats_data(&snapshot, &imported) {
            return Err("stats migration verification failed".into());
        }
        store.set_meta("legacy_migration", "verified")?;
        store.set_meta("schema_version", "1")?;
        store.set_meta("migrated_at", &now_rfc3339())?;
    }

    if db_path.exists() {
        let failed = db_path.with_extension(format!("replaced-{}.sqlite3", timestamp()));
        fs::rename(db_path, &failed).map_err(fs_error)?;
    }
    fs::rename(&candidate, db_path).map_err(fs_error)?;

    let store = StatsStore::open(db_path)?;
    store.set_meta("legacy_migration", "complete")?;
    if let Err(_error) = mark_migration_complete(backup_dir) {
        // The verified database is now authoritative. A manifest write failure must
        // not cause recovery to quarantine that valid database.
    }
    let imported = store.load_snapshot()?;
    Ok((store, imported))
}

fn load_and_backup_legacy(
    legacy_path: &Path,
    backup_dir: &Path,
) -> Result<LegacyStats, String> {
    let raw = fs::read(legacy_path).map_err(fs_error)?;
    let checksum = hex(&Sha256::digest(&raw));

    fs::create_dir_all(backup_dir).map_err(fs_error)?;
    let backup_path = preserve_backup_copy(backup_dir, &raw, &checksum)?;
    let legacy_backup = legacy_path.with_extension("json.bak");
    if legacy_backup.exists() {
        let target = backup_dir.join("stats.json.bak");
        if !target.exists() {
            fs::copy(&legacy_backup, &target).map_err(fs_error)?;
        }
    }

    let manifest = MigrationManifest {
        imported_at: now_rfc3339(),
        source: legacy_path.to_string_lossy().into_owned(),
        source_sha256: checksum,
        source_bytes: raw.len() as u64,
        backup: backup_path.to_string_lossy().into_owned(),
        status: "backup-created".into(),
        validation: "waiting for temporary database verification".into(),
        error: None,
    };
    write_manifest(backup_dir, &manifest)?;

    let stats: LegacyStats = serde_json::from_slice(&raw)
        .map_err(|error| format!("parse legacy stats after backup: {error}"))?;
    Ok(stats)
}

fn preserve_backup_copy(
    backup_dir: &Path,
    raw: &[u8],
    checksum: &str,
) -> Result<PathBuf, String> {
    let primary = backup_dir.join("stats.json");
    if !primary.exists() {
        fs::write(&primary, raw).map_err(fs_error)?;
        return Ok(primary);
    }

    let existing = fs::read(&primary).map_err(fs_error)?;
    if existing == raw {
        return Ok(primary);
    }

    let suffix = checksum.get(..16).unwrap_or(checksum);
    let alternate = backup_dir.join(format!("stats-{suffix}.json"));
    if !alternate.exists() {
        fs::write(&alternate, raw).map_err(fs_error)?;
    }
    Ok(alternate)
}

fn write_manifest(backup_dir: &Path, manifest: &MigrationManifest) -> Result<(), String> {
    fs::create_dir_all(backup_dir).map_err(fs_error)?;
    let manifest_path = backup_dir.join("manifest.json");
    let temporary = backup_dir.join(format!("manifest-{}.tmp", timestamp()));
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(manifest)
            .map_err(|error| format!("encode migration manifest: {error}"))?,
    )
    .map_err(fs_error)?;
    if manifest_path.exists() {
        fs::remove_file(&manifest_path).map_err(fs_error)?;
    }
    fs::rename(&temporary, &manifest_path).map_err(fs_error)
}

fn mark_migration_failed(backup_dir: &Path, legacy_path: &Path, error: &str) {
    let result = (|| -> Result<(), String> {
        fs::create_dir_all(backup_dir).map_err(fs_error)?;
        let (raw, checksum, backup_path) = if legacy_path.exists() {
            let raw = fs::read(legacy_path).map_err(fs_error)?;
            let checksum = hex(&Sha256::digest(&raw));
            let backup_path = preserve_backup_copy(backup_dir, &raw, &checksum)?;
            (Some(raw), Some(checksum), Some(backup_path))
        } else {
            (None, None, None)
        };
        let manifest = MigrationManifest {
            imported_at: now_rfc3339(),
            source: legacy_path.to_string_lossy().into_owned(),
            source_sha256: checksum.unwrap_or_default(),
            source_bytes: raw.as_ref().map_or(0, |bytes| bytes.len() as u64),
            backup: backup_path
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            status: "failed-safe".into(),
            validation: "migration stopped before the official database was replaced".into(),
            error: Some(error.to_string()),
        };
        write_manifest(backup_dir, &manifest)
    })();
    if let Err(_manifest_error) = result {
    }
}

fn mark_migration_complete(backup_dir: &Path) -> Result<(), String> {
    let manifest_path = backup_dir.join("manifest.json");
    if !manifest_path.exists() {
        return Ok(());
    }
    let raw = fs::read(&manifest_path).map_err(fs_error)?;
    let mut manifest: MigrationManifest =
        serde_json::from_slice(&raw).map_err(|error| format!("parse migration manifest: {error}"))?;
    if manifest.status == "complete" {
        return Ok(());
    }
    manifest.status = "complete".into();
    manifest.validation =
        "all daily counts matched the temporary SQLite database after round trip".into();
    manifest.error = None;
    write_manifest(backup_dir, &manifest)
}

fn build_legacy_snapshot(
    legacy: &LegacyStats,
    fallback_day: &str,
) -> Result<StatsSnapshot, String> {
    let today = if legacy.today_date.is_empty() {
        fallback_day.to_string()
    } else {
        validate_day(&legacy.today_date)?;
        legacy.today_date.clone()
    };
    let mut snapshot = StatsSnapshot::empty(today.clone());
    snapshot.display = legacy.display.clone().unwrap_or_default();
    if !valid_position(&snapshot.display.position) {
        snapshot.display.position = StatsDisplay::default().position;
    }
    snapshot.last_key_presses = legacy.last_key_presses;
    snapshot.last_mouse_clicks = legacy.last_mouse_clicks;
    snapshot.last_gamepad_presses = legacy.last_gamepad_presses;

    let mut records = BTreeMap::new();
    for (date, record) in &legacy.daily_records {
        validate_day(date)?;
        records.insert(date.clone(), record.clone());
    }
    let current = DailyRecord {
        key_presses: legacy.today_key_presses,
        mouse_clicks: legacy.today_mouse_clicks,
        active_seconds: legacy.today_active_seconds,
        gamepad_presses: legacy.today_gamepad_presses,
        gamepad_stick_seconds: legacy.today_gamepad_stick_seconds,
    };
    records.insert(today.clone(), current.clone());
    snapshot.set_current_record(current);
    snapshot.daily_records = records;
    snapshot.refresh_last_record();
    Ok(snapshot)
}

fn same_stats_data(left: &StatsSnapshot, right: &StatsSnapshot) -> bool {
    left.display == right.display
        && left.today_date == right.today_date
        && left.today_active_seconds == right.today_active_seconds
        && left.today_key_presses == right.today_key_presses
        && left.today_mouse_clicks == right.today_mouse_clicks
        && left.today_gamepad_presses == right.today_gamepad_presses
        && left.today_gamepad_stick_seconds == right.today_gamepad_stick_seconds
        && left.last_key_presses == right.last_key_presses
        && left.last_mouse_clicks == right.last_mouse_clicks
        && left.last_gamepad_presses == right.last_gamepad_presses
        && left.daily_records == right.daily_records
}

fn validate_day(value: &str) -> Result<(), String> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map(|_| ())
        .map_err(|_| format!("invalid stats date: {value}"))
}

fn local_day() -> String {
    day_label(&Local::now())
}

fn day_label<T: TimeZone>(value: &DateTime<T>) -> String {
    value.naive_local().date().format("%Y-%m-%d").to_string()
}

fn valid_position(position: &str) -> bool {
    matches!(
        position,
        "top-left" | "top-right" | "bottom-left" | "bottom-right"
    )
}

fn is_stick_axis(name: &str) -> bool {
    matches!(
        name,
        "LeftStickX" | "LeftStickY" | "RightStickX" | "RightStickY"
    )
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn now_rfc3339() -> String {
    Local::now().to_rfc3339()
}

fn to_i64(value: u64) -> Result<i64, String> {
    i64::try_from(value).map_err(|_| "stats counter exceeds SQLite range".to_string())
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

fn db_error(error: rusqlite::Error) -> String {
    format!("stats database error: {error}")
}

fn fs_error(error: std::io::Error) -> String {
    format!("stats file error: {error}")
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "bongo-cat-stats-{}-{}-{}",
            name,
            std::process::id(),
            sequence
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn open_core(name: &str, legacy: Option<&str>) -> StatsCore {
        open_core_with_paths(name, legacy).0
    }

    fn open_core_with_paths(name: &str, legacy: Option<&str>) -> (StatsCore, PathBuf) {
        let dir = temp_dir(name);
        let legacy_path = dir.join("stats.json");
        if let Some(legacy) = legacy {
            fs::write(&legacy_path, legacy).unwrap();
        }
        let core = StatsCore::open(
            &dir.join("stats.sqlite3"),
            &legacy_path,
            &dir.join("backup"),
        )
        .unwrap();
        (core, dir)
    }

    #[test]
    fn migrates_legacy_records_and_creates_checksum_manifest() {
        let today = local_day();
        let legacy = format!(
            r#"{{
          "display":{{"visible":true,"position":"bottom-right"}},
          "todayDate":"{today}",
          "todayActiveSeconds":321,
          "todayKeyPresses":123,
          "todayMouseClicks":45,
          "todayGamepadPresses":6,
          "todayGamepadStickSeconds":7,
          "lastKeyPresses":9,
          "lastMouseClicks":8,
          "lastGamepadPresses":2,
          "dailyRecords":{{
            "2026-12-27":{{"keyPresses":11,"mouseClicks":12,"activeSeconds":13,"gamepadPresses":14,"gamepadStickSeconds":15}},
            "{today}":{{"keyPresses":1,"mouseClicks":1,"activeSeconds":1,"gamepadPresses":1,"gamepadStickSeconds":1}}
          }}
        }}"#
        );
        let (core, dir) = open_core_with_paths("migration", Some(&legacy));
        assert_eq!(core.snapshot.today_key_presses, 123);
        assert_eq!(core.snapshot.today_mouse_clicks, 45);
        assert_eq!(core.snapshot.daily_records["2026-12-27"].gamepad_stick_seconds, 15);
        assert_eq!(core.snapshot.daily_records[&today].key_presses, 123);
        assert_eq!(core.snapshot.display.position, "bottom-right");

        drop(core);
        let manifest_path = dir.join("backup").join("manifest.json");
        let mut interrupted_manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        interrupted_manifest["status"] = "backup-created".into();
        fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&interrupted_manifest).unwrap(),
        )
        .unwrap();
        let reopened = StatsCore::open(
            &dir.join("stats.sqlite3"),
            &dir.join("stats.json"),
            &dir.join("backup"),
        )
        .unwrap();
        assert_eq!(reopened.snapshot.today_key_presses, 123);
        drop(reopened);

        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(&manifest_path).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["sourceSha256"].as_str().unwrap().len(), 64);
        assert_eq!(manifest["status"], "complete");
        assert_eq!(
            fs::read(dir.join("backup").join("stats.json")).unwrap(),
            fs::read(dir.join("stats.json")).unwrap()
        );
    }

    #[test]
    fn restores_last_record_from_latest_non_empty_history() {
        let today = Local::now().date_naive();
        let yesterday = today.pred_opt().unwrap();
        let two_days_ago = yesterday.pred_opt().unwrap();
        let legacy = serde_json::json!({
          "display":{"visible":true,"position":"bottom-left"},
          "todayDate": today.to_string(),
          "todayActiveSeconds": 3,
          "todayKeyPresses": 4,
          "todayMouseClicks": 5,
          "todayGamepadPresses": 0,
          "todayGamepadStickSeconds": 0,
          "lastKeyPresses": 0,
          "lastMouseClicks": 0,
          "lastGamepadPresses": 0,
          "dailyRecords": {
            two_days_ago.to_string(): {
              "keyPresses": 101,
              "mouseClicks": 102,
              "activeSeconds": 103,
              "gamepadPresses": 104,
              "gamepadStickSeconds": 105
            },
            yesterday.to_string(): {
              "keyPresses": 0,
              "mouseClicks": 0,
              "activeSeconds": 0,
              "gamepadPresses": 0,
              "gamepadStickSeconds": 0
            },
            today.to_string(): {
              "keyPresses": 4,
              "mouseClicks": 5,
              "activeSeconds": 3,
              "gamepadPresses": 0,
              "gamepadStickSeconds": 0
            }
          }
        })
        .to_string();
        let (core, dir) = open_core_with_paths("last-record-migration", Some(&legacy));
        assert_eq!(core.snapshot.last_key_presses, 101);
        assert_eq!(core.snapshot.last_mouse_clicks, 102);
        assert_eq!(core.snapshot.last_gamepad_presses, 104);
        drop(core);

        {
            let connection = Connection::open(dir.join("stats.sqlite3")).unwrap();
            connection
                .execute(
                    "UPDATE app_state SET value = '0'
                     WHERE key IN ('last_key_presses', 'last_mouse_clicks', 'last_gamepad_presses')",
                    [],
                )
                .unwrap();
        }

        let reopened = StatsCore::open(
            &dir.join("stats.sqlite3"),
            &dir.join("stats.json"),
            &dir.join("backup"),
        )
        .unwrap();
        assert_eq!(reopened.snapshot.last_key_presses, 101);
        assert_eq!(reopened.snapshot.last_mouse_clicks, 102);
        assert_eq!(reopened.snapshot.last_gamepad_presses, 104);
    }

    #[test]
    fn invalid_legacy_data_is_backed_up_before_quarantine() {
        let dir = temp_dir("invalid");
        let legacy = r#"{
          "todayDate":"not-a-date",
          "dailyRecords":{}
        }"#;
        let legacy_path = dir.join("stats.json");
        fs::write(&legacy_path, legacy).unwrap();
        let result = StatsCore::open(
            &dir.join("stats.sqlite3"),
            &legacy_path,
            &dir.join("backup"),
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read(dir.join("backup").join("stats.json")).unwrap(),
            legacy.as_bytes()
        );

        let quarantined = StatsCore::open_quarantine(
            &dir.join("stats.sqlite3"),
            &dir.join("backup"),
            "invalid legacy date",
        )
        .unwrap();
        assert_eq!(quarantined.snapshot.today_key_presses, 0);
        assert_eq!(
            quarantined.store.meta("legacy_migration").unwrap().as_deref(),
            Some("failed-safe")
        );
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(dir.join("backup").join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["status"], "failed-safe");
        assert!(manifest["error"].as_str().is_some());
    }

    #[test]
    fn malformed_json_is_preserved_before_parsing() {
        let dir = temp_dir("malformed");
        let legacy_path = dir.join("stats.json");
        fs::write(&legacy_path, b"{not json").unwrap();
        let result = StatsCore::open(
            &dir.join("stats.sqlite3"),
            &legacy_path,
            &dir.join("backup"),
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read(dir.join("backup").join("stats.json")).unwrap(),
            b"{not json"
        );
    }

    #[test]
    fn batches_and_reloads_without_losing_counts() {
        let dir = temp_dir("persistence");
        let db = dir.join("stats.sqlite3");
        let legacy = dir.join("stats.json");
        let backup = dir.join("backup");
        let now = Instant::now();
        let today = local_day();
        {
            let mut core = StatsCore::open(&db, &legacy, &backup).unwrap();
            for _ in 0..5 {
                core.record(StatsInput::KeyPress, &today, now);
            }
            core.record(StatsInput::MouseClick, &today, now);
            core.record(StatsInput::GamepadButton, &today, now);
            core.flush().unwrap();
        }
        let reopened = StatsCore::open(&db, &legacy, &backup).unwrap();
        assert_eq!(reopened.snapshot.today_key_presses, 5);
        assert_eq!(reopened.snapshot.today_mouse_clicks, 1);
        assert_eq!(reopened.snapshot.today_gamepad_presses, 1);
    }

    #[test]
    fn rolls_day_and_preserves_previous_totals() {
        let mut core = open_core("rollover", None);
        let now = Instant::now();
        core.ensure_day("2026-12-28", now);
        core.record(StatsInput::KeyPress, "2026-12-28", now);
        core.record(StatsInput::MouseClick, "2026-12-28", now);
        core.ensure_day("2026-12-29", now);
        assert_eq!(core.snapshot.today_date, "2026-12-29");
        assert_eq!(core.snapshot.today_key_presses, 0);
        assert_eq!(core.snapshot.last_key_presses, 1);
        assert_eq!(core.snapshot.last_mouse_clicks, 1);
        assert_eq!(core.snapshot.daily_records["2026-12-28"].key_presses, 1);

        core.ensure_day("2026-12-30", now);
        assert_eq!(core.snapshot.today_date, "2026-12-30");
        assert_eq!(core.snapshot.last_key_presses, 1);
        assert_eq!(core.snapshot.last_mouse_clicks, 1);
    }

    #[test]
    fn accumulates_active_and_stick_seconds_on_tick() {
        let mut core = open_core("activity", None);
        let now = Instant::now();
        core.ensure_day("2026-12-28", now);
        core.record(StatsInput::KeyPress, "2026-12-28", now);
        core.record_axis("LeftStickX", 0.8, "2026-12-28", now);
        core.tick("2026-12-28", now + Duration::from_secs(1), false)
            .unwrap();
        assert_eq!(core.snapshot.today_active_seconds, 1);
        assert_eq!(core.snapshot.today_gamepad_stick_seconds, 1);
        core.record_axis("LeftStickX", 0.0, "2026-12-28", now + Duration::from_secs(2));
        core.tick("2026-12-28", now + Duration::from_secs(2), false)
            .unwrap();
        assert_eq!(core.snapshot.today_gamepad_stick_seconds, 1);
    }

    #[test]
    fn reset_and_display_settings_survive_reopen() {
        let dir = temp_dir("reset-display");
        let db = dir.join("stats.sqlite3");
        let legacy = dir.join("stats.json");
        let backup = dir.join("backup");
        let now = Instant::now();
        {
            let mut core = StatsCore::open(&db, &legacy, &backup).unwrap();
            core.record(StatsInput::KeyPress, "2026-12-28", now);
            core.record(StatsInput::MouseClick, "2026-12-28", now);
            core.reset(now).unwrap();
            core.set_display(StatsDisplay {
                visible: false,
                position: "top-right".into(),
                follow_pet_scale: false,
                scale_percent: 135,
            })
            .unwrap();
        }
        let reopened = StatsCore::open(&db, &legacy, &backup).unwrap();
        assert_eq!(reopened.snapshot.today_key_presses, 0);
        assert_eq!(reopened.snapshot.today_mouse_clicks, 0);
        assert!(!reopened.snapshot.display.visible);
        assert_eq!(reopened.snapshot.display.position, "top-right");
        assert!(!reopened.snapshot.display.follow_pet_scale);
        assert_eq!(reopened.snapshot.display.scale_percent, 135);
    }

    #[test]
    fn legacy_display_json_defaults_and_scale_clamps() {
        let legacy: StatsDisplay =
            serde_json::from_str(r#"{"visible":true,"position":"bottom-left"}"#).unwrap();
        assert!(legacy.follow_pet_scale);
        assert_eq!(legacy.scale_percent, DEFAULT_PILL_SCALE_PERCENT);

        let mut core = open_core("display-clamp", None);
        core.set_display(StatsDisplay {
            visible: true,
            position: "bottom-left".into(),
            follow_pet_scale: true,
            scale_percent: 10,
        })
        .unwrap();
        assert_eq!(core.snapshot.display.scale_percent, MIN_PILL_SCALE_PERCENT);

        core.set_display(StatsDisplay {
            visible: true,
            position: "bottom-left".into(),
            follow_pet_scale: false,
            scale_percent: 999,
        })
        .unwrap();
        assert_eq!(core.snapshot.display.scale_percent, MAX_PILL_SCALE_PERCENT);
    }

    #[test]
    fn day_rollovers_use_local_calendar_labels_across_dst_boundaries() {
        let mut core = open_core("calendar", None);
        let now = Instant::now();
        core.ensure_day("2026-03-08", now);
        core.record(StatsInput::KeyPress, "2026-03-08", now);
        core.ensure_day("2026-03-09", now);
        core.record(StatsInput::KeyPress, "2026-03-09", now);
        core.ensure_day("2026-11-01", now);
        core.record(StatsInput::KeyPress, "2026-11-01", now);
        core.ensure_day("2026-11-02", now);

        assert_eq!(core.snapshot.daily_records["2026-03-08"].key_presses, 1);
        assert_eq!(core.snapshot.daily_records["2026-03-09"].key_presses, 1);
        assert_eq!(core.snapshot.daily_records["2026-11-01"].key_presses, 1);
        assert_eq!(core.snapshot.today_date, "2026-11-02");
        assert_eq!(core.snapshot.last_key_presses, 1);
    }

    #[test]
    fn same_instant_uses_the_active_timezone_and_dst_offset_for_its_date() {
        use chrono::{FixedOffset, TimeZone, Utc};

        let instant = Utc
            .with_ymd_and_hms(2026, 3, 9, 7, 30, 0)
            .single()
            .unwrap();
        let utc_plus_nine = instant.with_timezone(&FixedOffset::east_opt(9 * 3600).unwrap());
        let pacific_standard = instant.with_timezone(&FixedOffset::west_opt(8 * 3600).unwrap());
        let pacific_daylight = instant.with_timezone(&FixedOffset::west_opt(7 * 3600).unwrap());

        assert_eq!(day_label(&utc_plus_nine), "2026-03-09");
        assert_eq!(day_label(&pacific_standard), "2026-03-08");
        assert_eq!(day_label(&pacific_daylight), "2026-03-09");
    }

    #[test]
    fn import_json_backs_up_current_data_restores_and_rejects_malformed() {
        let dir = temp_dir("import-json");
        let db = dir.join("stats.sqlite3");
        let legacy = dir.join("stats.json");
        let backup = dir.join("backup");
        let today = local_day();
        let now = Instant::now();

        let mut core = StatsCore::open(&db, &legacy, &backup).unwrap();
        core.record(StatsInput::KeyPress, &today, now);
        core.flush().unwrap();

        assert!(core.import_json("{not valid json", &backup).is_err());
        assert_eq!(core.snapshot.today_key_presses, 1);

        let restore_payload = serde_json::json!({
            "display": {"visible": false, "position": "top-left"},
            "todayDate": "2026-12-01",
            "todayKeyPresses": 42,
            "todayMouseClicks": 17,
            "todayActiveSeconds": 99,
            "todayGamepadPresses": 5,
            "todayGamepadStickSeconds": 12,
            "lastKeyPresses": 0,
            "lastMouseClicks": 0,
            "lastGamepadPresses": 0,
            "dailyRecords": {
                "2026-12-01": {
                    "keyPresses": 42,
                    "mouseClicks": 17,
                    "activeSeconds": 99,
                    "gamepadPresses": 5,
                    "gamepadStickSeconds": 12
                }
            }
        })
        .to_string();

        core.import_json(&restore_payload, &backup).unwrap();
        assert_eq!(core.snapshot.daily_records["2026-12-01"].key_presses, 42);
        assert_eq!(core.snapshot.display.position, "top-left");
        assert!(!core.snapshot.display.visible);

        let has_pre_backup = fs::read_dir(&backup)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("pre-import-") && n.ends_with(".json"))
            });
        assert!(has_pre_backup);
        drop(core);

        let reopened = StatsCore::open(&db, &legacy, &backup).unwrap();
        assert_eq!(reopened.snapshot.daily_records["2026-12-01"].key_presses, 42);
        assert_eq!(reopened.snapshot.daily_records["2026-12-01"].mouse_clicks, 17);
        assert!(!reopened.snapshot.display.visible);
    }

    #[test]
    fn right_click_resize_preference_persists_across_reopen() {
        let dir = temp_dir("resize-pref");
        let paths = CntPaths::from_data_dir(dir).unwrap();
        let state = StatsState::initialize(&paths, crate::events::noop_sink()).unwrap();
        assert!(state.right_click_resize_enabled());
        state.set_right_click_resize_enabled(false).unwrap();
        assert!(!state.right_click_resize_enabled());
        drop(state);

        let reopened = StatsState::initialize(&paths, crate::events::noop_sink()).unwrap();
        assert!(!reopened.right_click_resize_enabled());
        reopened.set_right_click_resize_enabled(true).unwrap();
        assert!(reopened.right_click_resize_enabled());
    }

}
