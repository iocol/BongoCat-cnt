//! Bundled OpenMoji-indexed Unicode emoji catalog extracted from `BongoCat-cnt v1.1.5`.
//!
//! Stores 3,333 codepoint sequences (~56 KB) and 2,027 Chinese tooltip names (~43 KB)
//! lazily parsed once via `OnceLock`, keeping startup and idle memory minimal.

use std::collections::HashMap;
use std::sync::OnceLock;

const CODEPOINTS_TXT: &str = include_str!("../data/emoji_codepoints.txt");
const NAMES_ZH_JSON: &str = include_str!("../data/emoji_names_zh.json");

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum EmojiCategory {
    #[default]
    Smileys,
    People,
    Animals,
    Food,
    Activities,
    Objects,
    Symbols,
    Flags,
    Other,
}

impl EmojiCategory {
    pub const ALL: [Self; 9] = [
        Self::Smileys,
        Self::People,
        Self::Animals,
        Self::Food,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
        Self::Other,
    ];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Smileys => "表情",
            Self::People => "人物手势",
            Self::Animals => "动物自然",
            Self::Food => "食物饮品",
            Self::Activities => "活动运动",
            Self::Objects => "物品",
            Self::Symbols => "符号",
            Self::Flags => "旗帜",
            Self::Other => "其他",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            Self::Smileys => "Smileys",
            Self::People => "People",
            Self::Animals => "Animals",
            Self::Food => "Food",
            Self::Activities => "Activities",
            Self::Objects => "Objects",
            Self::Symbols => "Symbols",
            Self::Flags => "Flags",
            Self::Other => "Other",
        }
    }
}

#[derive(Clone, Debug)]
pub struct EmojiEntry {
    pub emoji: String,
    pub category: EmojiCategory,
}

pub struct EmojiCatalog {
    pub entries: Vec<EmojiEntry>,
    by_category: HashMap<EmojiCategory, Vec<String>>,
    names_zh: HashMap<String, String>,
}

impl EmojiCatalog {
    pub fn by_category(&self, category: EmojiCategory) -> &[String] {
        self.by_category
            .get(&category)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn name_zh(&self, emoji: &str) -> Option<&str> {
        if let Some(name) = self.names_zh.get(emoji) {
            return Some(name.as_str());
        }
        if emoji.contains('\u{fe0f}') {
            let stripped: String = emoji.chars().filter(|&c| c != '\u{fe0f}').collect();
            return self.names_zh.get(&stripped).map(String::as_str);
        }
        None
    }

    pub fn total_count(&self) -> usize {
        self.entries.len()
    }
}

pub fn catalog() -> &'static EmojiCatalog {
    static CATALOG: OnceLock<EmojiCatalog> = OnceLock::new();
    CATALOG.get_or_init(build_catalog)
}

pub fn emoji_zh_name(emoji: &str) -> Option<&'static str> {
    catalog().name_zh(emoji)
}

fn build_catalog() -> EmojiCatalog {
    let mut entries = Vec::new();
    let mut by_category: HashMap<EmojiCategory, Vec<String>> = HashMap::new();
    for line in CODEPOINTS_TXT.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((emoji, first_cp)) = decode_codepoint_seq(trimmed) else {
            continue;
        };
        let category = classify_codepoint(first_cp);
        by_category.entry(category).or_default().push(emoji.clone());
        entries.push(EmojiEntry { emoji, category });
    }
    let names_zh: HashMap<String, String> =
        serde_json::from_str(NAMES_ZH_JSON).unwrap_or_default();
    EmojiCatalog {
        entries,
        by_category,
        names_zh,
    }
}

fn decode_codepoint_seq(seq: &str) -> Option<(String, u32)> {
    let mut out = String::new();
    let mut first = None;
    for part in seq.split(['-', '_']) {
        if part.is_empty() {
            continue;
        }
        let cp = u32::from_str_radix(part, 16).ok()?;
        let ch = char::from_u32(cp)?;
        if first.is_none() {
            first = Some(cp);
        }
        out.push(ch);
    }
    Some((out, first?))
}

fn in_ranges(cp: u32, ranges: &[(u32, u32)]) -> bool {
    ranges.iter().any(|&(lo, hi)| cp >= lo && cp <= hi)
}

fn classify_codepoint(cp: u32) -> EmojiCategory {
    const SMILEYS: &[(u32, u32)] = &[
        (128512, 128591),
        (129312, 129535),
        (129760, 129768),
    ];
    const PEOPLE: &[(u32, u32)] = &[
        (129296, 129311),
        (129328, 129343),
        (128064, 128135),
        (128100, 128111),
        (129456, 129460),
        (129472, 129474),
        (129731, 129733),
        (129776, 129784),
    ];
    const ANIMALS: &[(u32, u32)] = &[
        (128000, 128063),
        (129408, 129455),
        (129712, 129727),
        (127792, 127807),
        (127808, 127823),
        (127872, 127887),
    ];
    const FOOD: &[(u32, u32)] = &[
        (127813, 127871),
        (129360, 129391),
        (129744, 129759),
        (9749, 9749),
        (127861, 127867),
        (129709, 129711),
    ];
    const ACTIVITIES: &[(u32, u32)] = &[
        (127904, 127999),
        (127894, 127903),
        (9917, 9918),
        (129354, 129359),
        (129488, 129503),
    ];
    const OBJECTS: &[(u32, u32)] = &[
        (128160, 128255),
        (128256, 128511),
        (128640, 128767),
        (129504, 129535),
        (129648, 129711),
        (127888, 127891),
        (128136, 128142),
        (128144, 128159),
        (128143, 128143),
        (129728, 129743),
        (129769, 129775),
        (8986, 8987),
        (9000, 9000),
        (9167, 9167),
        (9992, 9993),
    ];
    const SYMBOLS: &[(u32, u32)] = &[
        (9984, 10175),
        (11008, 11263),
        (9728, 9983),
        (126976, 127023),
        (127136, 127231),
        (127744, 127791),
        (8592, 8703),
        (11013, 11015),
        (128271, 128287),
        (128420, 128511),
        (128992, 129003),
        (129280, 129311),
        (129760, 129768),
        (8505, 8505),
        (8252, 8265),
        (8482, 8482),
        (8480, 8480),
        (8471, 8471),
        (12336, 12349),
        (12951, 12953),
        (169, 174),
        (8419, 8419),
        (9193, 9203),
        (9208, 9210),
        (9632, 9664),
        (9410, 9410),
        (10548, 10549),
        (127245, 127247),
        (127279, 127279),
        (127344, 127386),
        (127341, 127343),
        (127489, 127569),
        (127584, 127589),
        (129008, 129008),
        (9211, 9214),
        (9673, 9726),
        (35, 35),
        (42, 42),
        (48, 57),
        (8860, 8860),
    ];
    const FLAGS: &[(u32, u32)] = &[
        (127462, 127487),
        (127987, 127988),
        (127884, 127884),
        (127937, 127937),
        (128681, 128681),
    ];

    if in_ranges(cp, FLAGS) {
        EmojiCategory::Flags
    } else if in_ranges(cp, SMILEYS) {
        EmojiCategory::Smileys
    } else if in_ranges(cp, PEOPLE) {
        EmojiCategory::People
    } else if in_ranges(cp, ANIMALS) {
        EmojiCategory::Animals
    } else if in_ranges(cp, FOOD) {
        EmojiCategory::Food
    } else if in_ranges(cp, ACTIVITIES) {
        EmojiCategory::Activities
    } else if in_ranges(cp, OBJECTS) {
        EmojiCategory::Objects
    } else if in_ranges(cp, SYMBOLS) {
        EmojiCategory::Symbols
    } else {
        EmojiCategory::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalog_loads_thousands_of_emojis_and_zh_names() {
        let cat = catalog();
        assert!(cat.total_count() > 3000, "unexpected count: {}", cat.total_count());
        assert!(!cat.by_category(EmojiCategory::Smileys).is_empty());
        assert!(!cat.by_category(EmojiCategory::People).is_empty());
        assert!(!cat.by_category(EmojiCategory::Animals).is_empty());
        assert!(!cat.by_category(EmojiCategory::Flags).is_empty());
        assert!(emoji_zh_name("🎉").is_some());
        assert!(emoji_zh_name("🐱").is_some());
    }
}
