//! Fixed category registry for the scanner.
//!
//! The list is a whitelist: only these ten categories are ever scanned or
//! cleaned. See `SPEC.md` section 9 for the approved values.
//!
//! `permanent_safe` marks categories whose files regenerate themselves, so the
//! cleaner may delete them permanently instead of moving them to the Recycle
//! Bin. It never marks a category that can hold unsaved work.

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
    /// Files here regenerate themselves, so they may be deleted permanently
    /// when `permanent_delete_regenerable` is on.
    pub permanent_safe: bool,
}

/// The ten categories from `SPEC.md` section 9, in display order.
pub const CATEGORIES: [CategoryDef; 10] = [
    CategoryDef {
        id: "user_temp",
        name: "Temporary files",
        description: "Temporary files of the current user",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: false,
    },
    CategoryDef {
        id: "wer_reports",
        name: "Error reports",
        description: "Windows Error Reporting queue",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: true,
    },
    CategoryDef {
        id: "crash_dumps",
        name: "Crash dumps",
        description: "Application crash dumps",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: true,
    },
    CategoryDef {
        id: "chrome_cache",
        name: "Chrome cache",
        description: "Chrome web cache",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: true,
    },
    CategoryDef {
        id: "edge_cache",
        name: "Edge cache",
        description: "Edge web cache",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: true,
    },
    CategoryDef {
        id: "firefox_cache",
        name: "Firefox web cache",
        description: "Firefox web cache",
        risk: Risk::Safe,
        default_selected: true,
        permanent_safe: true,
    },
    CategoryDef {
        id: "app_caches",
        name: "Chat app caches",
        description: "Chat app caches",
        risk: Risk::Caution,
        default_selected: false,
        permanent_safe: true,
    },
    CategoryDef {
        id: "package_caches",
        name: "Package caches",
        description: "Developer package caches",
        risk: Risk::Caution,
        default_selected: false,
        permanent_safe: true,
    },
    CategoryDef {
        id: "recycle_bin",
        name: "Recycle Bin",
        description: "Empties the Recycle Bin",
        risk: Risk::Caution,
        default_selected: false,
        permanent_safe: false,
    },
    CategoryDef {
        id: "thumbnails",
        name: "Thumbnail cache",
        description: "Thumbnail cache, often locked by Explorer",
        risk: Risk::Caution,
        default_selected: false,
        permanent_safe: true,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_matches_the_spec() {
        let expected = [
            ("user_temp", Risk::Safe, true, false),
            ("wer_reports", Risk::Safe, true, true),
            ("crash_dumps", Risk::Safe, true, true),
            ("chrome_cache", Risk::Safe, true, true),
            ("edge_cache", Risk::Safe, true, true),
            ("firefox_cache", Risk::Safe, true, true),
            ("app_caches", Risk::Caution, false, true),
            ("package_caches", Risk::Caution, false, true),
            ("recycle_bin", Risk::Caution, false, false),
            ("thumbnails", Risk::Caution, false, true),
        ];

        assert_eq!(CATEGORIES.len(), expected.len());
        for (category, (id, risk, default_selected, permanent_safe)) in
            CATEGORIES.iter().zip(expected)
        {
            assert_eq!(category.id, id);
            assert_eq!(category.risk, risk);
            assert_eq!(category.default_selected, default_selected);
            assert_eq!(category.permanent_safe, permanent_safe);
            assert!(!category.name.is_empty());
            assert!(!category.description.is_empty());
        }
    }

    /// The permanent path is only ever used for regenerable data. A category
    /// that can hold unsaved work, and the Recycle Bin itself, must stay
    /// excluded.
    #[test]
    fn only_regenerable_categories_are_permanent_safe() {
        let permanent: Vec<&str> = CATEGORIES
            .iter()
            .filter(|category| category.permanent_safe)
            .map(|category| category.id)
            .collect();

        assert_eq!(
            permanent,
            vec![
                "wer_reports",
                "crash_dumps",
                "chrome_cache",
                "edge_cache",
                "firefox_cache",
                "app_caches",
                "package_caches",
                "thumbnails",
            ]
        );
        assert!(
            !CATEGORIES
                .iter()
                .any(|category| category.id == "user_temp" && category.permanent_safe)
        );
        assert!(
            !CATEGORIES
                .iter()
                .any(|category| category.id == "recycle_bin" && category.permanent_safe)
        );
    }
}
