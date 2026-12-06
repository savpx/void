# Void

Void is a minimal, user-space disk cleanup tool for Windows. It is meant to
scan a fixed whitelist of user-level locations, show how much space can be
reclaimed and why each category is safe, and move only what the user confirms
to the Recycle Bin.

## Status

Early scaffolding. The repository contains the Tauri 2 + Svelte 5 + TypeScript
shell, the idle screen, a read-only scanner core and the `scan`, `cancel_scan`
and `categories` Tauri commands. The idle screen loads the category list and
starts a scan on click or Enter; the results screen shows the real per-category
sizes, file counts, skipped counts and scan errors, and a running scan can be
cancelled. There is still no cleaner, so nothing is deleted by this code.

The product scope and safety rules are defined in [SPEC.md](SPEC.md).

## Safety principles

These are design rules, not features that exist today:

- Whitelist only. Void only looks at a fixed list of user-level locations.
- Nothing is deleted without an explicit user action.
- Deletions go to the Recycle Bin and stay recoverable.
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
