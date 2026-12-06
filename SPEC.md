# Void - Specification

**Status:** approved v1 scope
**Owner:** savpx
**License:** GPL-3.0-only

## 1. What Void is

Void is a minimal, dark-themed Windows disk cleanup tool. It scans a fixed
whitelist of user-space locations, shows how much space can be reclaimed and
why each category is safe, and deletes only after the user explicitly confirms.
Everything it deletes goes to the Recycle Bin.

Void is deliberately small in scope. It does not clean the registry, does not
"boost RAM", does not run in the background, and collects no telemetry.

## 2. Goals

- Reclaim disk space with zero risk to user data.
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
- Portable binary, no installer in v1.

## 5. Approved product decisions

| Decision | Value |
|---|---|
| Name | Void (release artifacts carry the version, e.g. `void-1.0.0-windows-x64.zip`) |
| UI stack | Tauri 2 + Svelte 5 + TypeScript |
| Core | Rust |
| Privileges | User-level only, never elevated in v1 |
| Deletion | Recycle Bin, never permanent delete |
| Flow | Scan -> review -> confirm -> clean |
| License | GPL-3.0-only, with the project name and logo kept as a trademark |
| Telemetry | None |
| Close behaviour | Closing the window exits the process; nothing stays resident |
| Tray | No tray icon in v1 |
| Autostart | Off by default; when enabled it opens the Void window at Windows sign-in; ships with the installer release (v1.1), not with the portable ZIP |
| Memory budget | At most 120 MB for the whole process tree (Void plus WebView2 children) with the window open in a release build; zero when closed |

## 6. Product principles

1. Whitelist only. No heuristics such as "older than 30 days" or "unused".
2. Nothing is deleted without an explicit user action.
3. Deletions are recoverable by default (Recycle Bin).
4. No elevation in v1. The app must not be able to damage the OS.
5. No telemetry and no network calls.
6. Every category carries a plain-language explanation.

## 7. User flow

1. The app opens with a single primary action: **Scan**.
2. Scan runs with progress and can be cancelled.
3. The result shows the total reclaimable size and a list of categories with
   size, file count, risk badge and description.
4. The user deselects what they want to keep and presses **Free N GB**.
5. A confirmation dialog lists the selected categories and states that items
   go to the Recycle Bin.
6. Cleaning runs with progress. The summary shows freed bytes, skipped files
   and failures with reasons.
7. A log file is written for the run and its path is shown in the summary.

## 8. Functional requirements

### FR-1 Scan

- Enumerate only the categories defined in section 9.
- Compute sizes from file metadata only; never open file contents.
- Never follow reparse points (symlinks, junctions). Skip and report them.
- Never hydrate OneDrive/cloud placeholder files.
- Handle locked and inaccessible files without failing the whole scan.
- Walk in parallel with bounded concurrency; UI stays responsive.
- Cancellable at any time.
- Target: under 3 s for a typical 20 GB temp on an SSD.

### FR-2 Results

- Per category: id, display name, description, bytes, file count, skipped
  count, risk (`safe` | `caution`), default selection.
- Total selected size is always visible.
- A category with zero bytes is shown greyed out, not hidden.

### FR-3 Clean

- Delete only the selected categories.
- Move files and folders to the Recycle Bin using `IFileOperation` with
  `FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT |
  FOF_NOERRORUI`.
- Skip locked or in-use files and report them; do not retry in a loop.
- If moving to the Recycle Bin fails, do not fall back to permanent delete.
  Report the failure.
- A failure in one category must not abort the others.
- Report freed bytes, moved count, skipped count and failures with reasons.

### FR-4 Dry run

- A toggle computes what would be done without touching the disk.

### FR-5 Logging

- One log file per run in `%LOCALAPPDATA%\Void\logs\`.
- Format: one line per action with timestamp, category, path, result and error
  code. Paths are the only personal data and never leave the machine.
- Keep the last 10 runs, delete older logs.
- The log path is shown in the result summary so users can attach it to a bug
  report.

### FR-6 Settings

- v1 settings are minimal: dry-run default and log retention.
- Stored in `%LOCALAPPDATA%\Void\settings.json`.
- No other configuration in v1.

## 9. Cleaning categories for v1

All paths are user-level. `%LOCALAPPDATA%` and `%APPDATA%` are resolved through
`SHGetKnownFolderPath`, not from environment variables.

| id | Path | Description | Risk | Default |
|---|---|---|---|---|
| `user_temp` | `%TEMP%` | Temporary files of the current user | safe | on |
| `wer_reports` | `%LOCALAPPDATA%\Microsoft\Windows\WER` | Windows Error Reporting queue | safe | on |
| `crash_dumps` | `%LOCALAPPDATA%\CrashDumps` | Application crash dumps | safe | on |
| `chrome_cache` | `%LOCALAPPDATA%\Google\Chrome\User Data\*\Cache`, `Code Cache`, `GPUCache` | Chrome web cache | safe | on |
| `edge_cache` | `%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Cache`, `Code Cache`, `GPUCache` | Edge web cache | safe | on |
| `firefox_cache` | `%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2` | Firefox web cache | safe | on |
| `app_caches` | Discord, Teams, Slack cache directories | Chat app caches | caution | off |
| `package_caches` | npm, pip, NuGet v3 http cache, Cargo registry cache | Developer package caches | caution | off |
| `recycle_bin` | `SHEmptyRecycleBin` | Empties the Recycle Bin | caution | off |
| `thumbnails` | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | Thumbnail cache, often locked by Explorer | caution | off |

`recycle_bin` and `thumbnails` are never selected by default. `app_caches` and
`package_caches` are only shown when a matching directory exists.

## 10. Safety rules (hard requirements)

1. Every path is canonicalized and verified to be inside its expected root
   immediately before deletion. No exception.
2. Reparse points are never traversed and never deleted in v1. Skip and report.
3. A denylist is checked before every deletion. Never delete anything under:
   drive roots, `%WINDIR%`, `%PROGRAMFILES%`, `%PROGRAMFILES(X86)%`,
   `%USERPROFILE%` itself, `Desktop`, `Documents`, `Downloads` (unless an
   explicit large-file feature is added later), `Pictures`, `Videos`, `Music`,
   `OneDrive` root, `%APPDATA%` root.
4. The app never deletes its own installation directory or its log directory.
5. If the process happens to be elevated, Void still never touches system-level
   paths in v1.
6. Unknown or unreadable paths are reported, never guessed at.
7. Long paths use the `\\?\` prefix for Win32 calls.

## 11. Architecture

- Tauri 2 application, single window.
- `src-tauri/`:
  - `core`: category registry, scanner, cleaner, `FileOps` trait.
  - `win`: Win32 specifics: known folders, reparse point detection,
    `IFileOperation` recycle-bin move, `SHEmptyRecycleBin`.
  - `commands`: Tauri commands `scan`, `clean`, `cancel`, `categories`.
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
}

struct ScanItem {
    category_id: String,
    bytes: u64,
    files: u64,
    skipped: u64,
    errors: Vec<String>,
}

struct ScanResult {
    items: Vec<ScanItem>,
    total_bytes: u64,
    duration_ms: u64,
    scanned_at: String,
}

struct CleanRequest {
    category_ids: Vec<String>,
    dry_run: bool,
}

struct CleanResult {
    freed_bytes: u64,
    moved: u64,
    skipped: u64,
    failed: Vec<CleanFailure>,
    log_path: String,
}
```

## 13. Non-functional requirements

- Cold start under 1 s.
- Binary size target under 12 MB (zipped release).
- At most 120 MB for the whole process tree (Void.exe plus its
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
  and upgrades in place, removing files from the previous version. It also
  creates or removes the per-user autostart entry when that setting changes.
- User settings and logs live in `%LOCALAPPDATA%\Void`, outside the install
  directory, so upgrades and uninstalls do not touch them. The uninstaller asks
  whether to keep or delete them.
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
  `cargo test`, `npm ci`, `npm run check`, `npm run build`.

## 16. Roadmap after v1

- Per-user installer with in-place upgrade (v1.1), plus a per-user autostart
  toggle (off by default, ships with the installer).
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
