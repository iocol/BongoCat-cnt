//! Persistent customizable emoji palette matching `BongoCat-cnt v1.1.5`.
//!
//! Stored atomically at `%APPDATA%\com.ayangweb.BongoCat\emojis.json` (max 96
//! emojis, deduplicated). Default list matches v1.1.5's `Px` palette.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::paths::CntPaths;

pub const DEFAULT_EMOJIS: [&str; 12] = [
    "🐱", "❤️", "👍", "😂", "🎉", "😍", "🔥", "💪", "🎮", "🐟", "✨", "🥰",
];
pub const MAX_EMOJIS: usize = 96;

#[derive(Clone)]
pub struct EmojiStore {
    items: Arc<Mutex<Vec<String>>>,
    path: PathBuf,
}

impl EmojiStore {
    pub fn initialize(paths: &CntPaths) -> Self {
        let loaded = load_emojis(&paths.emojis_json);
        Self {
            items: Arc::new(Mutex::new(loaded)),
            path: paths.emojis_json.clone(),
        }
    }

    pub fn list(&self) -> Vec<String> {
        self.items
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| default_list())
    }

    pub fn add(&self, raw: &str) -> Result<Vec<String>, String> {
        let emoji = validate_palette_emoji(raw)?;
        let snapshot = {
            let mut guard = self.items.lock().map_err(|_| "表情列表锁异常".to_owned())?;
            if guard.contains(&emoji) {
                return Err("该表情已在列表中".into());
            }
            if guard.len() >= MAX_EMOJIS {
                return Err(format!("最多保存 {MAX_EMOJIS} 个常用表情"));
            }
            guard.push(emoji);
            guard.clone()
        };
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    pub fn remove(&self, index: usize) -> Result<Vec<String>, String> {
        let snapshot = {
            let mut guard = self.items.lock().map_err(|_| "表情列表锁异常".to_owned())?;
            if index >= guard.len() {
                return Ok(guard.clone());
            }
            guard.remove(index);
            if guard.is_empty() {
                *guard = default_list();
            }
            guard.clone()
        };
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    pub fn move_by(&self, index: usize, delta: isize) -> Result<Vec<String>, String> {
        let snapshot = {
            let mut guard = self.items.lock().map_err(|_| "表情列表锁异常".to_owned())?;
            let len = guard.len() as isize;
            let target = index as isize + delta;
            if index >= guard.len() || target < 0 || target >= len {
                return Ok(guard.clone());
            }
            guard.swap(index, target as usize);
            guard.clone()
        };
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    pub fn move_to(&self, from: usize, to: usize) -> Result<Vec<String>, String> {
        let snapshot = {
            let mut guard = self.items.lock().map_err(|_| "表情列表锁异常".to_owned())?;
            if from >= guard.len() || to >= guard.len() || from == to {
                return Ok(guard.clone());
            }
            let item = guard.remove(from);
            guard.insert(to, item);
            guard.clone()
        };
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    pub fn remove_many(&self, indices: &[usize]) -> Result<Vec<String>, String> {
        if indices.is_empty() {
            return Ok(self.list());
        }
        let mut sorted = indices.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        sorted.reverse();
        let snapshot = {
            let mut guard = self.items.lock().map_err(|_| "表情列表锁异常".to_owned())?;
            for idx in sorted {
                if idx < guard.len() {
                    guard.remove(idx);
                }
            }
            if guard.is_empty() {
                *guard = default_list();
            }
            guard.clone()
        };
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    pub fn reset_default(&self) -> Result<Vec<String>, String> {
        let snapshot = default_list();
        if let Ok(mut guard) = self.items.lock() {
            *guard = snapshot.clone();
        }
        save_emojis(&self.path, &snapshot)?;
        Ok(snapshot)
    }
}

fn default_list() -> Vec<String> {
    DEFAULT_EMOJIS.iter().map(|s| (*s).to_owned()).collect()
}

fn validate_palette_emoji(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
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

fn load_emojis(path: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return default_list();
    };
    let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) else {
        return default_list();
    };
    let mut result = Vec::new();
    for item in parsed {
        if let Ok(clean) = validate_palette_emoji(&item)
            && !result.contains(&clean)
            && result.len() < MAX_EMOJIS
        {
            result.push(clean);
        }
    }
    if result.is_empty() {
        default_list()
    } else {
        result
    }
}

fn save_emojis(path: &Path, items: &[String]) -> Result<(), String> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建表情目录失败: {e}"))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    let encoded = serde_json::to_vec_pretty(items)
        .map_err(|e| format!("序列化表情列表失败: {e}"))?;
    fs::write(&tmp, encoded).map_err(|e| format!("写入表情临时文件失败: {e}"))?;
    if fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存表情列表失败: {e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_store_persists_dedups_reorders_and_resets() {
        let dir = std::env::temp_dir().join(format!("bongo-emojis-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = CntPaths::from_data_dir(dir.clone()).unwrap();

        let store = EmojiStore::initialize(&paths);
        assert_eq!(store.list().len(), DEFAULT_EMOJIS.len());
        assert_eq!(store.list()[0], "🐱");

        let after_add = store.add("🚀").unwrap();
        assert_eq!(after_add.last().map(String::as_str), Some("🚀"));
        assert!(store.add("🚀").is_err());

        let last_idx = after_add.len() - 1;
        let after_move = store.move_by(last_idx, -1).unwrap();
        assert_eq!(after_move[last_idx - 1], "🚀");

        let reopened = EmojiStore::initialize(&paths);
        assert!(reopened.list().contains(&"🚀".to_owned()));

        let after_remove = reopened.remove(last_idx - 1).unwrap();
        assert!(!after_remove.contains(&"🚀".to_owned()));

        let reset = reopened.reset_default().unwrap();
        assert_eq!(reset.len(), DEFAULT_EMOJIS.len());

        let _ = fs::remove_dir_all(&dir);
    }
}
