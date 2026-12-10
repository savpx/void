<p align="center">
  <img src="assets/icon/void-icon-1024.png" width="96" alt="Void">
</p>

<h1 align="center">Void</h1>

<p align="center">
  A fast, safe, user-space Windows disk cleaner: no admin, no telemetry,
  and cleaned files normally go to the Recycle Bin.
</p>

<p align="center">
  <a href="https://github.com/savpx/void/releases/latest">
    <img src="https://img.shields.io/badge/Download-Windows%20x64%20(latest)-ff5c8a?style=flat-square" alt="Download Void for Windows x64">
  </a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/license-GPL--3.0--only-ff5c8a?style=flat-square" alt="GPL-3.0-only">
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-111111?style=flat-square" alt="Windows 10/11 x64">
  <img src="https://img.shields.io/github/v/release/savpx/void?style=flat-square&amp;label=latest&amp;color=ff5c8a" alt="Latest release">
</p>

<p align="center">
  <img src="docs/demo.gif" width="900" alt="Void: scan, toggle dry run, preview the confirmation dialog and see the dry-run summary">
</p>

<p align="center">
  <picture>
    <img src="assets/divider.svg" alt="" width="100%">
  </picture>
</p>

## What it does

- Scans ten fixed user-space locations: temporary files, error reports, crash dumps, browser caches, chat and package caches, the Recycle Bin and thumbnails.
- Shows the real size, file count, skipped items and read errors for every category.
- Dry run counts what would move or be destroyed without writing, deleting or creating a log.
- Recycles most confirmed files and writes one log per real clean. The Recycle Bin category is permanently destructive.
- **v1.1:** regenerable categories (browser, chat and package caches, thumbnails, error reports, crash dumps) are deleted permanently instead of filling the bin, after a one-time warning. The **PERMANENT DELETE** toggle in Settings turns that off; temporary files and the Recycle Bin keep their behaviour. Published 1.0.x releases recycle everything except the Recycle Bin category.

## Screenshots

| Results | Confirmation | Dry run |
| --- | --- | --- |
| <a href="docs/screenshots/results.png"><img src="docs/screenshots/results.png" width="300" alt="Void scan results with real sizes and file counts"></a> | <a href="docs/screenshots/dialog.png"><img src="docs/screenshots/dialog.png" width="300" alt="Void confirmation dialog"></a> | <a href="docs/screenshots/dry-run.png"><img src="docs/screenshots/dry-run.png" width="300" alt="Void dry-run summary"></a> |
| Real sizes, file counts, skips and read errors. | Nothing is deleted until you confirm; the permanent-delete caveat is shown. | `WOULD MOVE` or `WOULD DELETE`: the app counts what would happen and deletes nothing. |

<p align="center">
  <picture>
    <img src="assets/divider-thin.svg" alt="" width="100%">
  </picture>
</p>

## Install

Void ships as a per-user installer and as a portable zip, both 64-bit Windows builds.

### Installer (v1.1 and newer)

The setup executable ships from v1.1. Published 1.0.x releases are portable-only.

1. Download `void-<version>-windows-x64-setup.exe` from the [latest release](https://github.com/savpx/void/releases/latest).
2. Run it. It installs under `%LOCALAPPDATA%\Void` for the current user only, so there is no administrator prompt and no UAC.
3. Start Void from the Start Menu.

The installer creates a Start Menu shortcut and an uninstaller, which you can reach from Windows Settings -> Apps. Running a newer setup upgrades the existing installation in place. Logs in `%LOCALAPPDATA%\Void\logs` and `settings.json` are kept on upgrade and after a normal uninstall; if you tick **Delete app data**, the uninstaller removes the settings and logs and removes the `%LOCALAPPDATA%\Void` folder when no other files remain in it.

The installed build can start Void at Windows sign-in. The **START WITH WINDOWS** toggle in Settings is off by default and writes only the per-user `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Void`, pointing at the installed `Void.exe`; turning it off deletes the value, and the uninstaller removes it. The row always shows the live registry state, and a value that points at a different copy of Void shows as Off. The portable ZIP does not offer autostart.

### Portable zip

1. Download `void-<version>-windows-x64.zip` from the [latest release](https://github.com/savpx/void/releases/latest).
2. Extract the zip anywhere you can write to.
3. Run `Void.exe`.

> **Windows SmartScreen:** both the installer and the portable build are unsigned, so Windows may show "Windows protected your PC". Click **More info** -> **Run anyway**. The source is public and each release ships SHA-256 checksums for both files.

![Windows SmartScreen: click More info, then Run anyway](docs/screenshots/smartscreen-howto.png)

Windows shows this in the system language; pick More info, then Run anyway.

There is no auto-update yet: download a newer release and either run its setup or replace the portable `Void.exe`. No elevated or system-wide cleaning, and English UI only.

<p align="center">
  <picture>
    <img src="assets/divider-thin.svg" alt="" width="100%">
  </picture>
</p>

## Safety

- Fixed whitelist of ten user-space locations. Personal folders and Windows system paths are never touched.
- Temporary files go to the Recycle Bin and stay recoverable. In v1.1, regenerable categories (browser, chat and package caches, thumbnails, error reports, crash dumps) are deleted permanently instead, after a one-time warning; the **PERMANENT DELETE** setting turns that off. Published 1.0.x releases recycle everything except the Recycle Bin category.
- For recycled categories, permanent deletion happens only when the Recycle Bin cannot hold a file, and Void always reports it as permanent.
- The Recycle Bin category is permanently destructive and cannot be combined with other categories.
- No administrator rights, no UAC prompt, no telemetry and no network access at runtime.
- Dry runs never write, delete or create a log.

<p align="center">
  <picture>
    <img src="assets/divider-thin.svg" alt="" width="100%">
  </picture>
</p>

## FAQ

**Is it safe?**

Void scans a fixed whitelist. Temporary files and the Recycle Bin category keep their behaviour: temporary files are recycled, the bin is emptied permanently. In v1.1, regenerable categories (browser, chat and package caches, thumbnails, error reports, crash dumps) are deleted permanently by default, after a one-time warning; the **PERMANENT DELETE** setting turns that off. For recycled categories, permanent deletion only happens when the bin cannot hold a file, and is reported.

**Which Windows versions does it support, and do I need admin?**

Windows 10 1809 or newer and Windows 11, x64, with the WebView2 Evergreen runtime. No admin rights or UAC prompt are needed.

**Why does Windows warn about the download?**

The build is unsigned, so SmartScreen may warn the first time. To confirm the download, compare its SHA-256 with the checksum in the release; the source is public.

**Does it phone home?**

No. Void has no telemetry and makes no network calls at runtime.

**Where are the logs?**

A real clean writes one log per run to `%LOCALAPPDATA%\Void\logs`; logs older than the retention setting (30 days by default) are recycled. Dry runs create no log. A Recycle Bin probe slower than 5 s appends a NOTE to `scan.log` in the same directory.

**How do I change the dry-run default, permanent delete or log retention?**

Version 1.1 adds a settings screen for these; they are stored in `%LOCALAPPDATA%\Void\settings.json`. The published 1.0.3 release does not include the screen.

<p align="center">
  <picture>
    <img src="assets/divider-thin.svg" alt="" width="100%">
  </picture>
</p>

## Build from source

Requires Node.js 20.19+ (or 22.12+), Rust stable with the MSVC toolchain, Visual Studio Build Tools with the Desktop C++ workload, and the WebView2 Evergreen runtime.

```powershell
npm ci
npm run tauri build
```

<p align="center">
  <picture>
    <img src="assets/divider-thin.svg" alt="" width="100%">
  </picture>
</p>

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

Committers and reviewers: [@savpx](https://github.com/savpx). Approvers: [@savpx](https://github.com/savpx). Every change from outside the project goes through a pull request review before merge.

Signed binaries are produced only by the release workflow from the tagged source in this repository; no binary is signed from a local build.

This program does not transfer any information to other networked systems unless specifically requested by the user.

Code signing is planned through SignPath Foundation once the project has broader adoption; the Foundation reviewed the application and asked us to reapply later. Current releases are unsigned, so Windows may warn on first launch; see the SmartScreen section above.

## License

Void is licensed under [GPL-3.0-only](LICENSE).

The UI uses [Departure Mono](https://departuremono.com/) by Helena Zhang, licensed under the [SIL Open Font License 1.1](licenses/DepartureMono-OFL.txt).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Security

Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

