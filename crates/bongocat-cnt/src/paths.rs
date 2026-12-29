use std::fs;
use std::path::PathBuf;

/// Preserves 100% compatibility with BongoCat-cnt v1.x / v2.0.0 user data.
pub const LEGACY_APP_IDENTIFIER: &str = "com.ayangweb.BongoCat";

#[derive(Debug, Clone)]
pub struct CntPaths {
    /// `%APPDATA%\com.ayangweb.BongoCat`
    pub data_dir: PathBuf,
    /// `%APPDATA%\com.ayangweb.BongoCat\tauri-plugin-pinia`
    pub legacy_store_dir: PathBuf,
    /// `%APPDATA%\com.ayangweb.BongoCat\stats.sqlite3`
    pub stats_db: PathBuf,
    /// `%APPDATA%\com.ayangweb.BongoCat\tauri-plugin-pinia\stats.json`
    pub legacy_stats_json: PathBuf,
    /// `%APPDATA%\com.ayangweb.BongoCat\stats-migration-backup`
    pub stats_backup_dir: PathBuf,
    /// `%APPDATA%\com.ayangweb.BongoCat\emojis.json`
    pub emojis_json: PathBuf,
}

impl CntPaths {
    pub fn resolve() -> Result<Self, String> {
        let base = dirs_fallback()?;
        Self::from_data_dir(base.join(LEGACY_APP_IDENTIFIER))
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Result<Self, String> {
        let legacy_store_dir = data_dir.join("tauri-plugin-pinia");
        let stats_db = data_dir.join("stats.sqlite3");
        let legacy_stats_json = legacy_store_dir.join("stats.json");
        let stats_backup_dir = data_dir.join("stats-migration-backup");
        let emojis_json = data_dir.join("emojis.json");

        fs::create_dir_all(&data_dir).map_err(|error| format!("create data dir: {error}"))?;
        Ok(Self {
            data_dir,
            legacy_store_dir,
            stats_db,
            legacy_stats_json,
            stats_backup_dir,
            emojis_json,
        })
    }
}

fn dirs_fallback() -> Result<PathBuf, String> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Ok(PathBuf::from(appdata));
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join("Library").join("Application Support"));
    }
    Err("unable to resolve application data directory".to_string())
}
