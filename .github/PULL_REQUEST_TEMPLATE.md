## Summary

<!-- What does this pull request change, in one or two sentences? -->

## Why

<!-- Link the issue: Closes #123. Explain the problem, not only the patch. -->

## What changed

<!-- Bullet points. Keep them true of the diff. -->

-

## Testing

<!-- Exact commands you ran and their results. Say what was not tested. -->

-

## Checklist

- [ ] The change stays within the approved scope in `SPEC.md`.
- [ ] Nothing requires administrator rights or touches system directories.
- [ ] Deletions go to the Recycle Bin, except the documented exceptions: regenerable categories the user acknowledged, the Recycle Bin category itself, and the permanent fallback when the bin cannot hold a file.
- [ ] No telemetry, no network calls, no secrets in the code or logs.
- [ ] Documentation is updated where behaviour or commands changed.
- [ ] `npm run check` and `npm run build` pass.
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass in `src-tauri`.
