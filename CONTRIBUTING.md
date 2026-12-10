# Contributing to Void

Void is Windows-only and the scope is intentionally small. Please open an
issue before starting a large change so the scope can be agreed first.

## Ground rules

- Keep the app user-level: no administrator rights, no UAC prompt, no system
  directories, no registry cleaning.
- Deletions go to the Recycle Bin, except for the regenerable categories that
  SPEC section 9 marks permanent, the explicit Recycle Bin category, and a file
  the bin cannot hold. Never add a permanent-delete fallback.
- No telemetry and no network calls at runtime.
- Do not add dependencies, UI libraries or icon packs without discussing it
  in an issue first.
- Keep the public behaviour honest: no scareware, no invented metrics, no
  features that are not implemented.

The approved product scope is in [SPEC.md](SPEC.md).

## Development setup

Install the prerequisites listed in the [README](README.md), then:

```powershell
npm ci
npm run tauri dev
```

## Before opening a pull request

Run the checks that CI runs:

```powershell
npm run check
npm test
npm run build
cargo fmt --check        # run inside src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
```

- Keep the change focused. Unrelated refactors belong in a separate pull
  request.
- Add or update tests for behaviour changes.
- Update the documentation when behaviour or commands change.
- Describe what changed, why, and how you verified it.

## Commit messages

Use a short English subject with a conventional prefix, for example
`fix: skip unreadable directories during scan` or `docs: explain build steps`.

## License

By contributing you agree that your contribution is licensed under the GNU
General Public License, version 3 only (GPL-3.0-only), as described in
[LICENSE](LICENSE).
