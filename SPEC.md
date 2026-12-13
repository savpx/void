# Void - Specification

**Status:** approved v1.1 scope
**Owner:** savpx
**License:** GPL-3.0-only

## 1. What Void is

Void is a minimal, dark-themed Windows disk cleanup tool. It scans a fixed
whitelist of user-space locations, shows how much space can be reclaimed and
why each category is safe, and deletes only after the user explicitly confirms.
Files are normally moved to the Recycle Bin; when the bin cannot hold a file,
the shell may delete it permanently and Void reports that outcome as such.
Categories whose files regenerate themselves are deleted permanently by
default, after a one-time warning; everything else still goes to the Recycle
Bin.

Void is deliberately small in scope. It does not clean the registry, does not
"boost RAM", does not run in the background, and collects no telemetry.

## 2. Goals

- Reclaim disk space while keeping user-data risk as low as practical.
- Show exactly what will be deleted and why it is safe.
- Be honest: no scareware, no invented features, no fake "optimization".
- Stay small: portable single executable, fast startup, no background service.

## 3. Non-goals for v1

- No administrator rights and no UAC prompt at startup.
- No system-wide cleaning: `C:\Windows\Temp`, Windows Update cache, Prefetch,
  Windows.old, WinSxS/DISM, Delivery Optimization.
- No registry cleaning.
- No startup manager, no RAM "booster", no antivirus.
- No macOS or Linux build.
- No auto-update.
- No network access at runtime.
- No tray icon, no background process and no autostart in v1.0. Closing the
  window, or choosing close from the taskbar, exits the process completely.

## 4. Platform

- Windows 10 1809+ and Windows 11, x64.
- WebView2 Evergreen runtime (preinstalled on supported systems).
- Portable binary, plus a per-user NSIS installer from v1.1.

## 5. Approved product decisions

| Decision | Value |
|---|---|
| Name | Void (release artifacts carry the version, e.g. `void-<version>-windows-x64.zip`) |
| UI stack | Tauri 2 + Svelte 5 + TypeScript |
| Core | Rust |
| Privileges | User-level only, never elevated in v1 |
| Deletion | Recycle Bin by default; regenerable categories are deleted permanently when `permanent_delete_regenerable` is on (default), after a one-time warning; the recycle_bin category is explicitly permanent |
| Flow | Scan -> review -> confirm -> clean |
| License | GPL-3.0-only, with the project name and logo kept as a trademark |
| Telemetry | None |
| Close behaviour | Closing the window exits the process; nothing stays resident |
| Tray | No tray icon in v1 |
| Autostart | Off by default; when enabled it opens the Void window at Windows sign-in. Stored as the per-user `HKCU` Run value `Void`, never in `settings.json`. Offered only by the installed build (v1.1); the portable ZIP has no `uninstall.exe` and its toggle stays disabled |
| Memory budget | At most 150 MB for the whole process tree (Void plus WebView2 children) with the window open in a release build; zero when closed |

## 6. Product principles

1. Whitelist only. No heuristics such as "older than 30 days" or "unused".
2. Nothing is deleted without an explicit user action.
3. Deletions are recoverable by default (Recycle Bin). The exception is a
   category whose files regenerate themselves: when
   `permanent_delete_regenerable` is on, those categories are deleted
   permanently after a one-time warning. `user_temp` can hold unsaved work and
   is never permanent. If the bin cannot hold a file, the shell may delete it
   permanently; the result reports it as permanently deleted.
4. No elevation in v1. The app must not be able to damage the OS.
5. No telemetry and no network calls.
6. Every category carries a plain-language explanation.

## 7. User flow

1. The app opens with a single primary action: **Scan**.
2. Scan runs with progress and can be cancelled.
3. The result shows the total reclaimable size and a list of categories with
   size, file count, risk badge and description.
4. The user deselects what they want to keep and presses **Free N GB**.
5. A confirmation dialog lists the selected categories and which of them will
   be permanently deleted and which go to the Recycle Bin. It states that files
   in a permanent category cannot be restored, that a file the bin cannot hold
   may be deleted permanently and will be reported as permanently deleted, and
   that the Recycle Bin itself will be permanently emptied when that category
   is selected alone. Before the first real clean that would permanently delete
   files, a one-time warning lists those categories and requires explicit
   acknowledgement.
6. Cleaning runs with progress. The summary shows freed bytes, moved,
   permanently deleted, skipped and failed counts with reasons.
7. A log file is written for the run and its path is shown in the summary.

## 8. Functional requirements

### FR-1 Scan

- Enumerate only the categories defined in section 9.
- Compute sizes from file metadata only; never open file contents.
- Never follow reparse points (symlinks, junctions). Skip and report them.
- Never hydrate OneDrive/cloud placeholder files.
- Handle locked and inaccessible files without failing the whole scan.
- Walk in parallel with bounded concurrency; UI stays responsive.
- Query Recycle Bin totals on a separate worker. The scan returns without
  waiting; the row stays pending until the `scan://recycle-bin` event arrives.
  After 5 s without a result the UI shows "not measured", and any later result
  for that scan is discarded.
- At most one Recycle Bin probe runs at a time across the app. A scan that
  starts while the probe is busy stays pending and then times out.
- Cancellable at any time.
- Target: under 3 s for a typical 20 GB temp on an SSD.

### FR-2 Results

- Per category: id, display name, description, bytes, file count, skipped
  count, risk (`safe` | `caution`), default selection.
- The total file count excludes Recycle Bin items; the bin size and item count
  are shown on the Recycle Bin row only.
- Total selected size is always visible.
- A category with zero bytes is shown greyed out, not hidden.

### FR-3 Clean

- Clean only the selected categories, in registry order. Duplicate category ids
  are deduplicated.
- `recycle_bin` cannot be combined with any other category in one request.
  Emptying the bin after moving files there would permanently destroy the
  files just recycled, so the request is rejected in either order.
- Move files to the Recycle Bin using `IFileOperation` with `FOF_ALLOWUNDO |
  FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING | FOF_NOCONFIRMATION | FOF_SILENT |
  FOF_NOERRORUI`.
- With `permanent_delete_regenerable` on, categories marked regenerable in
  section 9 are deleted permanently instead, with `DeleteFileW` called directly
  for one validated path at a time. No COM and no shell are involved. A single
  run may use both paths when the selection mixes categories. `user_temp` and
  `recycle_bin` never take the permanent path.
- On the permanent path, a locked, read-only or missing file is reported as
  failed and the rest of the batch continues. File attributes are never
  changed, directories are never recursed into by the deleter itself, and a
  failure never falls back to the shell.
- Before the first real clean that would permanently delete files, a one-time
  warning lists the affected categories and states that the files cannot be
  restored. The acknowledgement is written to `settings.json` before deletion
  starts; if that save fails, the clean does not start. A real clean of a
  permanent-safe category also requires that stored acknowledgement, and the
  request flag and the settings file must both allow permanent deletion. A dry
  run neither shows the warning nor deletes anything.
- Only files are moved or deleted. Directories that become empty are left in
  place.
- Skip locked or in-use files and report them; do not retry in a loop.
- A per-item failure never stops the walk: the remaining roots and categories
  are still cleaned. A shell abort retries the unattempted tail once in a fresh
  batch. If the retry leaves paths unattempted with no real per-item error, the
  affected category stops; later categories still run.
- If moving to the Recycle Bin fails, do not fall back to permanent delete.
  Report the failure. The permanent path is only ever chosen by the setting and
  the category flag, never to work around a failure.
- If a volume or the Recycle Bin cannot hold a file and the shell deletes it
  permanently, a progress sink observes `PostDeleteItem` and the file is
  reported as permanently deleted, never as moved. A setting-driven permanent
  deletion is logged and reported separately from this fallback.
- Emptying the Recycle Bin category is inherently permanent and is marked as
  such in the result and the log.
- Before every batch, shell or direct, each path is re-checked: reparse points
  are dropped, the path is canonicalized, and it must stay under its validated
  root. Batches never span directories or roots.
- A failure in one category must not abort the others.
- Report freed bytes, moved count, permanently deleted count, skipped count and
  failures with reasons.

### FR-4 Dry run

- A toggle computes what would be done without touching the disk.
- A dry run does not require `confirmed: true`, creates no log, does not call
  the recycler or the permanent deleter, does not empty the Recycle Bin and
  never shows the permanent-delete warning.

### FR-5 Logging

- One log file per run in `%LOCALAPPDATA%\Void\logs\`.
- Format: one line per attempted path with timestamp, category, path, result
  (`OK`, `PERM`, `FAIL`) and error. A `PERM` line says whether the deletion was
  requested by the setting or forced because the bin could not hold the file.
  The permanent Recycle Bin action gets its own `NOTE` line.
- The log starts with a `NOTE` of the planned file and byte totals and a `NOTE`
  naming every category that will be permanently deleted. It also notes
  optional roots that were not found and any category stopped by a shell-level
  abort, naming that category.
- A scan whose Recycle Bin probe exceeds 5 s appends one `NOTE` line to
  `scan.log` in the same directory. Scan notes are separate from clean logs.
- The file is flushed after every batch.
- A log is capped at 50 MB or 1,000,000 lines, with a clear truncation note.
- The log directory is rejected if it is a reparse point.
- Clean logs older than the configured retention (default 30 days, 1 to 365)
  are moved to the Recycle Bin, using the UTC date in the file name. `scan.log`,
  unrelated files and reparse points are never touched. The shell may delete an
  old log permanently if the bin cannot hold it; the app never calls a
  permanent-delete API for logs itself.
- The log path is shown in the result summary so users can attach it to a bug
  report.

### FR-6 Settings

- Schema version 2, stored in `%LOCALAPPDATA%\Void\settings.json`:
  `{"version":2,"dry_run_default":false,"permanent_delete_regenerable":true,"permanent_delete_ack":false,"log_retention_days":30,"language":"en","corrupt_recovered":false}`.
- `dry_run_default` sets the initial state of the dry-run switch on the main
  window.
- `permanent_delete_regenerable` defaults to `true`. When on, categories marked
  regenerable in section 9 are deleted permanently; when off they go to the
  Recycle Bin as before. `user_temp` and `recycle_bin` are not affected.
- `permanent_delete_ack` starts as `false` and is set to `true` when the user
  accepts the one-time permanent-delete warning. The acknowledgement is saved
  before the first permanent deletion starts; a save failure aborts the clean.
  Restarting or switching `permanent_delete_regenerable` does not reset it.
- `log_retention_days` accepts 1 to 365 and drives clean-log retention.
- `language` accepts only `en` in this version. The screen shows the current
  value as read-only English and notes that Russian arrives in v1.2.
- Saves are atomic: the JSON is written to a temporary file in the same
  directory, flushed, then renamed over `settings.json`.
- A missing file is a fresh install: it uses the product defaults without
  writing, and permanent deletion is on. A corrupt or invalid file is replaced
  with untrusted defaults, with `permanent_delete_regenerable` forced off,
  carrying `corrupt_recovered: true`; the settings screen shows a one-time notice
  and the next save clears the flag.
- A version 1 file is migrated in memory to version 2: every value it stores is
  preserved, the two permanent-delete fields take their defaults, no corrupt
  notice is shown and `corrupt_recovered` is not set. The next save writes
  version 2. A version 1 file whose stored values fail validation is recovered
  as corrupt.
- A file that could not be read (a sharing or permission error) and a file
  whose `version` is newer than this build use untrusted defaults in memory,
  with `permanent_delete_regenerable` forced off, and are left untouched. Only a
  file that was read but failed to parse or validate is recovered.
- `permanent_delete_ack` is written only by the acknowledgement command. A
  settings save reloads the stored flag and keeps it, so a stale snapshot can
  neither clear it nor set it.
- No other configuration in `settings.json`. Autostart is not part of this
  file: it is only the per-user value `Void` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, which is off by default.
  Only the installed build offers the toggle: the portable ZIP ships without
  `uninstall.exe`, so its row is disabled with a short explanation. The
  settings screen shows the live registry state; a value that cannot be read is
  shown as unknown, never as off, and the toggle stays usable so a write acts as
  the retry. Turning it on writes the quoted path of the running `void.exe`;
  turning it off deletes the value. A value that points at another copy of Void
  counts as off, and a `REG_EXPAND_SZ` value is compared after expanding
  `%NAME%`. The stock uninstaller removes the value when it is not updating.

## 9. Cleaning categories for v1

Most paths are user-level and resolved through `SHGetKnownFolderPath`, not from
environment variables. The temp directory is the exception: `GetTempPathW`
reads `TMP`/`TEMP`, so it is sanity-checked and falls back to
`%LOCALAPPDATA%\Temp` when it resolves to a drive/share root, a UNC path,
`%WINDIR%` (or below it), `%LOCALAPPDATA%`, `%APPDATA%`, `%USERPROFILE%`,
`%ProgramData%` (or below it), or `%USERPROFILE%\..` (`C:\Users`).

| id | Path | Description | Risk | Default | Permanent |
|---|---|---|---|---|---|
| `user_temp` | `%TEMP%` | Temporary files of the current user | safe | on | no |
| `wer_reports` | `%LOCALAPPDATA%\Microsoft\Windows\WER` | Windows Error Reporting queue | safe | on | yes |
| `crash_dumps` | `%LOCALAPPDATA%\CrashDumps` | Application crash dumps | safe | on | yes |
| `chrome_cache` | `%LOCALAPPDATA%\Google\Chrome\User Data\*\Cache`, `Code Cache`, `GPUCache` | Chrome web cache | safe | on | yes |
| `edge_cache` | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Cache`, `Code Cache`, `GPUCache` | Edge web cache | safe | on | yes |
| `firefox_cache` | `%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2` | Firefox web cache | safe | on | yes |
| `app_caches` | Discord, Teams, Slack cache directories | Chat app caches | caution | off | yes |
| `package_caches` | npm, pip, NuGet v3 http cache, Cargo registry cache | Developer package caches | caution | off | yes |
| `recycle_bin` | `SHEmptyRecycleBin` | Empties the Recycle Bin permanently; can only be selected alone | caution | off | no (empties) |
| `thumbnails` | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | Thumbnail cache, often locked by Explorer | caution | off | yes |

`Permanent` means the category is deleted permanently when
`permanent_delete_regenerable` is on; with the setting off it goes to the
Recycle Bin like every other category. `user_temp` can hold unsaved work and is
always recycled. The `recycle_bin` category is never marked `permanent_safe` in
the registry: it is emptied permanently by its own action, regardless of the
setting, and is marked as such in its result.

`recycle_bin` and `thumbnails` are never selected by default. `app_caches` and
`package_caches` are only shown when a matching directory exists.
`recycle_bin` must be the only category in a clean request.

## 10. Safety rules (hard requirements)

1. Every root is canonicalized and verified to be inside its expected known
   folder before the pre-scan and again immediately before the walk. Every path
   in a shell batch is re-checked with `symlink_metadata`, dropped if it became
   a reparse point, canonicalized, and required to stay under its validated
   root. No exception.
2. Reparse points are never traversed and never deleted in v1. Roots that are
   reparse points are rejected. Skip and report points inside the walk.
3. A denylist is checked before every deletion. Never delete anything under:
   drive roots, `%WINDIR%`, `%PROGRAMFILES%`, `%PROGRAMFILES(X86)%`,
   `%USERPROFILE%` itself, `Desktop`, `Documents`, `Downloads` (unless an
   explicit large-file feature is added later), `Pictures`, `Videos`, `Music`,
   `OneDrive` root, `%APPDATA%` root, `%LOCALAPPDATA%` root, `%ProgramData%`
   root. The profile, Roaming AppData, Local AppData and ProgramData roots are
   exact entries; their subdirectories remain available to the cache
   categories.
4. `%TEMP%` is sanity-checked because `GetTempPathW` reads `TMP`/`TEMP`. A
   drive/share root, a UNC path, `%WINDIR%` or a path below it, one of the
   exact roots above, or `C:\Users` is rejected and replaced by
   `%LOCALAPPDATA%\Temp`.
5. The app never deletes its own installation directory or anything under its
   `%LOCALAPPDATA%\Void` directory (logs, settings and future files).
6. If the process happens to be elevated, Void still never touches system-level
   paths in v1.
7. Unknown or unreadable paths are reported, never guessed at.
8. Long paths use the `\\?\` prefix for Win32 calls where required.
9. The batch re-check narrows, but cannot atomically bind, the residual
   same-user TOCTOU window: a path can be swapped after canonicalization and
   before the shell resolves it. The check is a mitigation, not a lock.

## 11. Architecture

- Tauri 2 application, single window.
- `src-tauri/`:
  - `scanner`: category registry, known folders, reparse detection, the
    read-only scan and the `FileOps` boundary.
  - `cleaner`: root validation, pre-scan, batch re-check, `IFileOperation`
    recycling with a progress sink, direct `DeleteFileW` permanent deletion,
    `SHEmptyRecycleBin`, and clean logs.
  - `commands`: Tauri commands `scan`, `clean`, `cancel_scan`, `scan_bin_timeout`,
    `categories`.
- Frontend: Svelte 5 + TypeScript + Vite, no heavy UI library. Dark theme via
  CSS variables.
- Progress is streamed to the UI through Tauri events.
- COM/shell operations run on a dedicated thread with COM initialized, never
  on the async runtime worker.

## 12. Data model

```rust
struct CategoryDef {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    risk: Risk,           // Safe | Caution
    default_selected: bool,
    permanent_safe: bool, // deleted permanently when the setting is on
}

struct ScanItem {
    category_id: String,
    bytes: u64,
    files: u64,
    skipped: u64,
    errors: Vec<String>,
    pending: bool,         // true only for the Recycle Bin until its probe arrives
}

struct ScanResult {
    items: Vec<ScanItem>,
    total_bytes: u64,
    total_files: u64,      // filesystem files only; excludes the Recycle Bin
    duration_ms: u64,
    scanned_at_ms: u64,
    cancelled: bool,
}

struct CleanRequest {
    category_ids: Vec<String>,
    dry_run: bool,
    confirmed: bool,       // required only for a real run
    permanent_delete_regenerable: bool, // the UI's belief; the backend ANDs it with settings.json
}

struct CleanCategoryResult {
    category_id: String,
    bytes: u64,            // pre-scan total
    files: u64,            // pre-scan total
    moved: u64,            // recycled files only
    failed: u64,
    permanent_deleted: u64, // setting-driven and bin-could-not-hold together
    skipped: u64,          // skipped files, plus one per validation-rejected root; missing optional roots are only logged
    bytes_moved: u64,
    bytes_permanent: u64,  // bytes of every permanent deletion; not part of bytes_moved
    permanent_by_setting: bool, // true when the setting chose the permanent path
    permanent: bool,       // true only for recycle_bin
    errors: Vec<String>,
}

struct CleanResult {
    dry_run: bool,
    moved: u64,
    failed: u64,
    permanent_deleted: u64,
    skipped: u64,
    bytes_moved: u64,
    log_path: String,
    categories: Vec<CleanCategoryResult>,
    aborted: bool,         // a shell abort left a tail unattempted after one retry; that category stopped early
}
```

`CleanProgress` is emitted as `clean://progress`:

```rust
struct CleanProgress {
    category_id: String,
    done_files: u64,
    done_bytes: u64,
    total_files: u64,
    total_bytes: u64,
}
```

## 13. Non-functional requirements

- Cold start under 1 s.
- Binary size target under 12 MB (zipped release).
- At most 150 MB for the whole process tree (void.exe plus its
  msedgewebview2.exe children) with the window open in a release build, and
  zero when closed. Measured by summing those processes in a release build.
- The scanner streams progress and per-category results, stays cancellable at
  any time, and never holds a whole directory listing in memory when that
  listing can be streamed.
- Scan speed matters: a typical user profile finishes in a few seconds on an
  SSD, and the first category results appear while the scan is still running.
  Real numbers are measured and published per release, not promised.
- No blocking of the UI thread.
- No network access in v1.
- English UI in v1. Localization comes later.

## 14. Distribution

- v1.0: primary artifact is `void-<version>-windows-x64.zip` containing
  `Void.exe` and a short `README.txt` with the SmartScreen explanation and the
  checksum. No installer in v1.0.
- Every release also ships `SHA256SUMS`, a link to the VirusTotal report for the
  exact build, and GitHub build provenance.
- v1.1: NSIS per-user installer, no administrator rights and no UAC, installs
  under `%LOCALAPPDATA%\Void`, adds a Start Menu shortcut and an uninstaller,
  and upgrades in place, replacing files from the previous version. The
  uninstaller removes the per-user autostart value `Void` when it is not
  updating, so no entry is left behind.
- `%LOCALAPPDATA%\Void` is both the install directory and the data directory:
  `settings.json` and `logs\` live there. Upgrades and a normal uninstall leave
  them untouched. The uninstaller removes `logs\`, `settings.json` and any
  leftover `settings.json.tmp-*` only when the user ticks "delete app data",
  then removes the directory itself when no other files remain; it deletes
  nothing else in that folder.
- v1.2: auto-update through `tauri-plugin-updater`. Update artifacts are signed
  with a minisign key; the private key lives only in CI secrets and never in the
  repository; the app rejects unsigned or invalid updates.
- The portable ZIP stays as a secondary artifact for users who do not want an
  installation. It does not offer autostart.
- No Authenticode code signing at first. The SmartScreen warning on first
  download is expected. SignPath Foundation is a later step.

## 15. Testing

- Unit tests on a fake filesystem for the scanner, whitelist validation, path
  normalization and reparse point skipping.
- Integration tests against a temporary sandbox directory selected through a
  test-only root override.
- Destructive flows are tested manually in Windows Sandbox or a VM only.
- CI on `windows-latest`: `cargo fmt --check`, `cargo clippy -D warnings`,
  `cargo test`, `npm ci`, `npm run check`, `npm test`, `npm run build`.

## 16. Roadmap after v1

- Per-user installer with in-place upgrade (v1.1).
- Signed auto-update through `tauri-plugin-updater` (v1.2).
- Elevated mode: Windows Update cache, `C:\Windows\Temp`, Windows.old,
  WinSxS/DISM component cleanup, Delivery Optimization.
- Disk usage treemap ("where did the space go").
- Large file finder and duplicate finder.
- Scheduled scans.
- ARM64 build.
- Code signing through SignPath Foundation.

## 17. Open questions

- Visual design, layout and icon: to be decided separately before the UI work.
- Whether app caches (Discord/Teams/Slack) ship in v1 or move to v2.
