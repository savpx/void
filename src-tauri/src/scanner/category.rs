//! Fixed category registry for the scanner.
//!
//! The list is a whitelist: only these ten categories are ever scanned or
//! cleaned. See `SPEC.md` section 9 for the approved values.

use serde::{Deserialize, Serialize};

/// Risk shown next to a category in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Safe,
    Caution,
}

/// Static description of one cleaning category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryDef {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub risk: Risk,
    pub default_selected: bool,
}

/// The ten categories from `SPEC.md` section 9, in display order.
pub const CATEGORIES: [CategoryDef; 10] = [
    CategoryDef {
        id: "user_temp",
        name: "Temporary files",
        description: "Temporary files of the current user",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "wer_reports",
        name: "Error reports",
        description: "Windows Error Reporting queue",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "crash_dumps",
        name: "Crash dumps",
        description: "Application crash dumps",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "chrome_cache",
        name: "Chrome cache",
        description: "Chrome web cache",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "edge_cache",
        name: "Edge cache",
        description: "Edge web cache",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "firefox_cache",
        name: "Firefox cache",
        description: "Firefox web cache",
        risk: Risk::Safe,
        default_selected: true,
    },
    CategoryDef {
        id: "app_caches",
        name: "Chat app caches",
        description: "Chat app caches",
        risk: Risk::Caution,
        default_selected: false,
    },
    CategoryDef {
        id: "package_caches",
        name: "Package caches",
        description: "Developer package caches",
        risk: Risk::Caution,
        default_selected: false,
    },
    CategoryDef {
        id: "recycle_bin",
        name: "Recycle Bin",
        description: "Empties the Recycle Bin",
        risk: Risk::Caution,
        default_selected: false,
    },
    CategoryDef {
        id: "thumbnails",
        name: "Thumbnail cache",
        description: "Thumbnail cache, often locked by Explorer",
        risk: Risk::Caution,
        default_selected: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_matches_the_spec() {
        let expected = [
            ("user_temp", Risk::Safe, true),
            ("wer_reports", Risk::Safe, true),
            ("crash_dumps", Risk::Safe, true),
            ("chrome_cache", Risk::Safe, true),
            ("edge_cache", Risk::Safe, true),
            ("firefox_cache", Risk::Safe, true),
            ("app_caches", Risk::Caution, false),
            ("package_caches", Risk::Caution, false),
            ("recycle_bin", Risk::Caution, false),
            ("thumbnails", Risk::Caution, false),
        ];

        assert_eq!(CATEGORIES.len(), expected.len());
        for (category, (id, risk, default_selected)) in CATEGORIES.iter().zip(expected) {
            assert_eq!(category.id, id);
            assert_eq!(category.risk, risk);
            assert_eq!(category.default_selected, default_selected);
            assert!(!category.name.is_empty());
            assert!(!category.description.is_empty());
        }
    }
}
