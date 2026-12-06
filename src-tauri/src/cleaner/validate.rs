//! Root validation for the cleaner.
//!
//! A category root is only cleaned when it exists, is not a reparse point,
//! canonicalizes and still lands inside the known-folder base that owns its
//! category, outside the scanner denylist and outside the app's own executable
//! and `%LOCALAPPDATA%\Void` directories. The clean itself only ever walks
//! validated roots.

use std::path::{Component, Path, PathBuf, Prefix};

use crate::scanner::fsops::{EntryKind, FILE_ATTRIBUTE_REPARSE_POINT, FileMeta, file_meta};
use crate::scanner::paths::KnownFolders;
use crate::scanner::scan::{Denylist, path_key};

/// Validates one resolved root immediately before it is cleaned.
pub(crate) trait RootGate: Send + Sync {
    fn validate(&self, category_id: &str, root: &Path) -> Result<PathBuf, String>;
}

/// Canonicalizes a file path immediately before it enters a shell batch.
pub(crate) trait PathGuard: Send + Sync {
    fn canonicalize(&self, path: &Path) -> Result<PathBuf, String>;
}

/// Production path guard. `std::fs::canonicalize` resolves intermediate
/// junctions, which is exactly what the batch re-check needs.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RealPathGuard;

impl PathGuard for RealPathGuard {
    fn canonicalize(&self, path: &Path) -> Result<PathBuf, String> {
        std::fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))
    }
}

/// Production gate backed by the real filesystem.
pub(crate) struct RealRootGate<'a> {
    known: &'a KnownFolders,
    deny: Denylist,
    excluded: Vec<PathBuf>,
}

impl<'a> RealRootGate<'a> {
    pub(crate) fn new(known: &'a KnownFolders, excluded: &[PathBuf]) -> Self {
        Self {
            known,
            deny: Denylist::new(known),
            excluded: excluded.to_vec(),
        }
    }
}

impl RootGate for RealRootGate<'_> {
    fn validate(&self, category_id: &str, root: &Path) -> Result<PathBuf, String> {
        let metadata = std::fs::symlink_metadata(root)
            .map_err(|error| format!("{}: {error}", root.display()))?;
        let meta = file_meta(&metadata);
        let canonical = if meta.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            None
        } else {
            std::fs::canonicalize(root).ok()
        };
        // The lexical base can be a junction (for example the runner's
        // `%TEMP%` -> `D:\a\_temp`). Compare canonical roots against canonical
        // bases; a base that cannot be resolved contributes nothing, and the
        // evaluation fails closed if no base resolves.
        let canonical_bases: Vec<PathBuf> = expected_bases(category_id, self.known)
            .iter()
            .filter_map(|base| std::fs::canonicalize(base).ok())
            .collect();

        evaluate_root(
            category_id,
            root,
            self.known,
            &self.deny,
            &self.excluded,
            Some(&meta),
            canonical.as_deref(),
            &canonical_bases,
        )
    }
}

/// Pure validation step. `meta` and `canonical` are `None` when the path is
/// missing or did not canonicalize, so tests can exercise every rejection
/// without creating reparse points on disk. `canonical_bases` are the resolved
/// allowed bases; the caller omits a base it could not resolve, and an empty
/// slice fails closed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_root(
    category_id: &str,
    root: &Path,
    known: &KnownFolders,
    deny: &Denylist,
    excluded: &[PathBuf],
    meta: Option<&FileMeta>,
    canonical: Option<&Path>,
    canonical_bases: &[PathBuf],
) -> Result<PathBuf, String> {
    if is_unc_or_device_namespace(root) {
        return Err(format!(
            "{}: UNC and device-namespace paths are not cleaned",
            root.display()
        ));
    }

    let meta = meta.ok_or_else(|| format!("{}: root is missing", root.display()))?;

    if meta.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!(
            "{}: reparse points are not cleaned",
            root.display()
        ));
    }

    let bases = expected_bases(category_id, known);
    if bases.is_empty() {
        return Err(format!("{category_id}: category has no cleanable roots"));
    }

    let allow_base_itself = category_id == "user_temp";
    if !bases
        .iter()
        .any(|base| is_within(base, root, allow_base_itself))
    {
        return Err(format!(
            "{}: outside the allowed base for {category_id}",
            root.display()
        ));
    }

    if deny.is_denied(root) {
        return Err(format!("{}: path is denylisted", root.display()));
    }

    if is_excluded(root, excluded) {
        return Err(format!(
            "{}: path belongs to the app itself",
            root.display()
        ));
    }

    if category_id != "thumbnails" && meta.kind != EntryKind::Directory {
        return Err(format!("{}: root is not a directory", root.display()));
    }

    let canonical =
        canonical.ok_or_else(|| format!("{}: root did not canonicalize", root.display()))?;

    if canonical_bases.is_empty() {
        return Err(format!(
            "{category_id}: the allowed base could not be canonicalized"
        ));
    }

    if !canonical_bases
        .iter()
        .any(|base| is_within(base, canonical, allow_base_itself))
    {
        return Err(format!(
            "{}: canonical path leaves the allowed base for {category_id}",
            canonical.display()
        ));
    }

    if deny.is_denied(canonical) {
        return Err(format!(
            "{}: canonical path is denylisted",
            canonical.display()
        ));
    }

    if is_excluded(canonical, excluded) {
        return Err(format!(
            "{}: canonical path belongs to the app itself",
            canonical.display()
        ));
    }

    Ok(canonical.to_path_buf())
}

/// True for UNC, `\\?\UNC\`, and device-namespace roots. A verbatim drive
/// root (`\\?\C:\...`) is allowed; a volume-GUID or `\\.\` path is not.
fn is_unc_or_device_namespace(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => matches!(
            prefix.kind(),
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..) | Prefix::Verbatim(..)
        ),
        _ => false,
    }
}

/// Known-folder bases a category is allowed to live under.
fn expected_bases(category_id: &str, known: &KnownFolders) -> Vec<PathBuf> {
    match category_id {
        "user_temp" => known.temp.iter().cloned().collect(),
        "wer_reports" | "crash_dumps" | "chrome_cache" | "edge_cache" | "firefox_cache"
        | "thumbnails" => known.local_app_data.iter().cloned().collect(),
        "app_caches" => [known.roaming_app_data.clone(), known.local_app_data.clone()]
            .into_iter()
            .flatten()
            .collect(),
        "package_caches" => [known.local_app_data.clone(), known.profile.clone()]
            .into_iter()
            .flatten()
            .collect(),
        _ => Vec::new(),
    }
}

/// Case-insensitive lexical containment using the scanner's normalisation.
/// `path` is either `base` itself (only when allowed) or below it.
fn is_within(base: &Path, path: &Path, allow_equal: bool) -> bool {
    let base = path_key(base);
    let path = path_key(path);

    if path == base {
        return allow_equal;
    }

    let boundary = format!("{base}\\");
    path.starts_with(&boundary)
}

/// True when `path` is `base` or below it.
pub(crate) fn is_under(base: &Path, path: &Path) -> bool {
    is_within(base, path, true)
}

pub(crate) fn is_excluded(path: &Path, excluded: &[PathBuf]) -> bool {
    excluded.iter().any(|excluded| is_under(excluded, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::TempFixture;

    fn directory_facts(path: &Path) -> (FileMeta, PathBuf) {
        let meta = file_meta(&std::fs::symlink_metadata(path).expect("fixture metadata"));
        let canonical = std::fs::canonicalize(path).expect("fixture canonicalizes");
        (meta, canonical)
    }

    fn test_known() -> KnownFolders {
        KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
            profile: Some(PathBuf::from(r"C:\Users\tester")),
            temp: Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp")),
            windows: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            ..KnownFolders::default()
        }
    }

    #[test]
    fn rejects_unc_and_device_namespace_roots() {
        let known = test_known();
        let deny = Denylist::new(&known);
        let meta = FileMeta {
            kind: EntryKind::Directory,
            len: 0,
            attributes: 0,
        };

        for root in [
            r"\\server\share\Temp",
            r"\\?\UNC\server\share\Temp",
            r"\\.\C:\Temp",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\Temp",
        ] {
            let error = evaluate_root(
                "user_temp",
                Path::new(root),
                &known,
                &deny,
                &[],
                Some(&meta),
                None,
                &[],
            )
            .expect_err("UNC and device roots must be rejected");
            assert!(
                error.contains("UNC") || error.contains("device"),
                "{root}: {error}"
            );
        }
    }

    #[test]
    fn accepts_a_root_inside_temp() {
        let fixture = TempFixture::new("validate-accept");
        let root = fixture.join("cache");
        std::fs::create_dir_all(&root).expect("create root");
        let canonical = std::fs::canonicalize(&root).expect("fixture canonicalizes");

        let mut known = test_known();
        known.temp = Some(std::env::temp_dir());
        // Exercise the production gate: it must canonicalize the base as well
        // as the root, because the runner's %TEMP% is a junction to D:\a\_temp.
        let gate = RealRootGate::new(&known, &[]);
        let result = gate.validate("user_temp", &root);

        assert_eq!(result.expect("root should be accepted"), canonical);
    }

    #[test]
    fn accepts_a_root_whose_lexical_base_redirects() {
        // Simulates %TEMP% being a junction: the lexical base and root are on
        // C:, the canonical base and root are on D:.
        let known = KnownFolders {
            temp: Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp")),
            ..KnownFolders::default()
        };
        let deny = Denylist::new(&known);
        let meta = FileMeta {
            kind: EntryKind::Directory,
            len: 0,
            attributes: 0,
        };
        let root = Path::new(r"C:\Users\tester\AppData\Local\Temp\void-...\cache");
        let canonical = Path::new(r"\\?\D:\a\_temp\void-...\cache");
        let canonical_bases = [PathBuf::from(r"\\?\D:\a\_temp")];

        let result = evaluate_root(
            "user_temp",
            root,
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(canonical),
            &canonical_bases,
        );

        assert_eq!(
            result.expect("a redirected base should be accepted"),
            canonical
        );
    }

    #[test]
    fn rejects_a_canonical_root_outside_the_canonical_base() {
        let known = KnownFolders {
            temp: Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp")),
            ..KnownFolders::default()
        };
        let deny = Denylist::new(&known);
        let meta = FileMeta {
            kind: EntryKind::Directory,
            len: 0,
            attributes: 0,
        };
        let canonical_bases = [PathBuf::from(r"\\?\D:\a\_temp")];

        let error = evaluate_root(
            "user_temp",
            Path::new(r"C:\Users\tester\AppData\Local\Temp\cache"),
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(Path::new(r"\\?\D:\elsewhere\cache")),
            &canonical_bases,
        )
        .expect_err("a canonical root outside the canonical base must be rejected");

        assert!(
            error.contains("canonical path leaves the allowed base"),
            "{error}"
        );
    }

    #[test]
    fn rejects_when_no_allowed_base_canonicalizes() {
        let known = KnownFolders {
            temp: Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp")),
            ..KnownFolders::default()
        };
        let deny = Denylist::new(&known);
        let meta = FileMeta {
            kind: EntryKind::Directory,
            len: 0,
            attributes: 0,
        };

        let error = evaluate_root(
            "user_temp",
            Path::new(r"C:\Users\tester\AppData\Local\Temp\cache"),
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(Path::new(r"\\?\C:\Users\tester\AppData\Local\Temp\cache")),
            &[],
        )
        .expect_err("an unresolvable base must fail closed");

        assert!(error.contains("could not be canonicalized"), "{error}");
    }

    #[test]
    fn rejects_an_arbitrary_path_outside_the_known_base() {
        let fixture = TempFixture::new("validate-outside");
        let base = fixture.join("local");
        let outside = fixture.join("outside");
        std::fs::create_dir_all(&base).expect("create base");
        std::fs::create_dir_all(&outside).expect("create outside");
        let (meta, canonical) = directory_facts(&outside);

        let mut known = test_known();
        known.local_app_data = Some(base);
        let deny = Denylist::new(&known);

        let error = evaluate_root(
            "crash_dumps",
            &outside,
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(&canonical),
            &[],
        )
        .expect_err("an arbitrary root must be rejected");

        assert!(error.contains("outside the allowed base"), "{error}");
    }

    #[test]
    fn rejects_a_reparse_root() {
        let mut known = test_known();
        known.temp = Some(std::env::temp_dir());
        let deny = Denylist::new(&known);
        let meta = FileMeta {
            kind: EntryKind::Directory,
            len: 0,
            attributes: FILE_ATTRIBUTE_REPARSE_POINT,
        };

        let error = evaluate_root(
            "user_temp",
            &std::env::temp_dir().join("link"),
            &known,
            &deny,
            &[],
            Some(&meta),
            None,
            &[],
        )
        .expect_err("a reparse root must be rejected");

        assert!(error.contains("reparse"), "{error}");
    }

    #[test]
    fn rejects_the_windows_directory() {
        let known = test_known();
        let deny = Denylist::new(&known);
        let root = PathBuf::from(r"C:\Windows");
        let (meta, canonical) = directory_facts(&root);

        let error = evaluate_root(
            "user_temp",
            &root,
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(&canonical),
            &[],
        )
        .expect_err("C:\\Windows must be rejected");

        assert!(
            error.contains("outside the allowed base") || error.contains("denylisted"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_root_that_equals_a_non_temp_base() {
        let fixture = TempFixture::new("validate-equal");
        let (meta, canonical) = directory_facts(fixture.path());
        let mut known = test_known();
        known.local_app_data = Some(fixture.path().to_path_buf());
        let deny = Denylist::new(&known);

        let error = evaluate_root(
            "crash_dumps",
            fixture.path(),
            &known,
            &deny,
            &[],
            Some(&meta),
            Some(&canonical),
            &[],
        )
        .expect_err("only the temp root may equal its base");

        assert!(error.contains("outside the allowed base"), "{error}");
    }

    #[test]
    fn rejects_a_missing_root() {
        let known = test_known();
        let deny = Denylist::new(&known);

        let error = evaluate_root(
            "user_temp",
            Path::new(r"C:\Users\tester\AppData\Local\Temp\missing"),
            &known,
            &deny,
            &[],
            None,
            None,
            &[],
        )
        .expect_err("a missing root must be rejected");

        assert!(error.contains("missing"), "{error}");
    }
}
