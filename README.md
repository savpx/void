# Void

Void is a minimal, user-space disk cleanup tool for Windows. It is meant to
scan a fixed whitelist of user-level locations, show how much space can be
reclaimed and why each category is safe, and delete only after the user
confirms. Normally files are moved to the Recycle Bin; when the bin cannot hold
a file, the shell may delete it permanently and Void reports that outcome
instead of calling it a move.

## Status

Early scaffolding. The repository contains the Tauri 2 + Svelte 5 + TypeScript
shell, the idle screen, a read-only scanner core and the `scan`, `cancel_scan`
and `categories` Tauri commands. The idle screen loads the category list and
starts a scan on click or Enter; the results screen shows the real per-category
sizes, file counts, skipped counts and scan errors, and a running scan can be
cancelled.

The Rust side also has a cleaner (`clean`) whose real runs require explicit
confirmation. It validates the ten category roots, pre-scans the selected ones,
and normally moves files to the Recycle Bin in bounded batches with a per-run
log. Only files are moved: directories that become empty are left in place. A
dry run does not require confirmation and never creates a log, writes to disk,
or calls the recycler. The `recycle_bin` category empties the bin permanently
and cannot be combined with any other category in one request, because emptying
after a recycle would destroy the files just moved there. It is not wired to
the frontend yet, so the current UI never invokes it.

Deletions are recoverable in the normal case, but a move is not guaranteed to
stay recoverable: if the Recycle Bin is disabled, full or on a volume that does
not support it, the Windows shell may delete a file permanently. Void reports
that file as permanently deleted, never as moved.

The product scope and safety rules are defined in [SPEC.md](SPEC.md).

## Safety principles

These design rules are enforced by the scanner and cleaner:

- Whitelist only. Void only looks at a fixed list of user-level locations.
- Nothing is deleted without an explicit user action.
- Deletions normally go to the Recycle Bin and stay recoverable. If the bin
  cannot hold a file, the shell may delete it permanently; Void reports it as
  permanently deleted, not as a move.
- No administrator rights and no UAC prompt.
- No telemetry, no network access at runtime, no background service.

The finished app must never touch system directories such as `C:\Windows`,
`Program Files`, drive roots or personal folders.

## Requirements

- Windows 10 1809 or newer, or Windows 11, x64.
- [Node.js](https://nodejs.org/) 20.19+ or 22.12+.
- [Rust](https://www.rust-lang.org/tools/install) stable with the MSVC toolchain.
- Visual Studio Build Tools with the "Desktop development with C++" workload
  (the MSVC linker and the Windows SDK).
- WebView2 Evergreen runtime (preinstalled on supported Windows versions).

## Build and run

```powershell
npm install
npm run tauri dev
```

Build the desktop application:

```powershell
npm run tauri build
```

`npm run build` builds only the frontend bundle into `dist/`.

## Checks

```powershell
npm run check
npm run build
cargo fmt --check        # run inside src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
```

The same checks run on `windows-latest` in GitHub Actions.

## Project layout

```
src/                  Svelte frontend
src-tauri/            Tauri application and Rust crate
src-tauri/src/        Rust crate: scanner, Tauri commands, entry point
.github/workflows/    CI
SPEC.md               Approved product specification
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Please report security issues
privately as described in [SECURITY.md](SECURITY.md).

## License

Void is free software, licensed under the GNU General Public License, version 3
only (GPL-3.0-only). You may redistribute and modify it under those terms.
There is no warranty, to the extent permitted by law.

Copyright (C) 2026 savpx. The full license text is in [LICENSE](LICENSE).

The frontend uses [Departure Mono](https://departuremono.com/) by Helena Zhang,
licensed under the SIL Open Font License 1.1. See
[licenses/DepartureMono-OFL.txt](licenses/DepartureMono-OFL.txt).
