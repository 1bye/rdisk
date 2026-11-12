# Final verification — 2026-11-12

Implemented in this repository with the approved sibling Rake dependency, a uniform
30-day project threshold, and agent upload support. No real home was recursively
scanned or cleaned during verification. All cleanup exercises used generated
temporary fixture homes. Existing changes in the sibling Rake checkout were preserved.

## Automated checks

- `./scripts/check.sh` passed after the final shutdown fix: rustfmt, workspace
  compilation, Clippy with warnings denied, 28 tests, and documentation.
- `cargo +1.85.0 check --locked` passed for all seven headless/core packages.
  Desktop/UI use Rust 1.95 to match Rake.
- Clippy with warnings denied passed for all seven core packages and all Cargo
  targets on `aarch64-unknown-linux-musl`.
- Release agents built for `aarch64-apple-darwin`, `x86_64-apple-darwin`,
  `aarch64-unknown-linux-musl`, and `x86_64-unknown-linux-musl`.
  `file` confirmed Mach-O macOS executables and static Linux executables.
- Fixture tests cover rule boundaries and markers, source age, symlinks,
  hardlinks, cache persistence, cancellation, managed tool eligibility, plan
  identity/invalidation, in-use skipping, journal locking, restart Undo,
  conflicts, external-root project detection, NDJSON schemas, and SSH transport.
  SSH tests use a fake executable and an isolated HOME, including the real upload
  shell script, version negotiation, cancellation, split UTF-8, and timeouts.
- CLI missing-root, invalid threshold, and unknown-command cases returned exit 1
  with actionable errors.

## Native app and packaging

`./scripts/bundle.sh --debug` passed through Rake's bundle tooling. The local
artifact is `dist/0/rdisk.app` (0.1.0, aarch64 macOS), ad-hoc signed and not notarized.
Rake reported artifact SHA-256
`be412398269e5d91d75e92dddb2519da0f535936e73bd3b81f0e56b0bb4b8543`.
The bundle includes all four staged agents. Asset sources, licenses, and hashes
are recorded in `apps/rdisk/assets/SOURCES.json`.

Native accessibility-tree and screenshot inspection verified the ready layout,
category expansion, selected/Review states, plan review, cleanup result, empty
scan state, protected-folder banner, and SSH entry/paste/dismissal. No Full Disk
Access permission was granted and no remote host was contacted.

Rake advertised all seven typed commands. `scan.results {}` and fixture
`scan.start` worked. `clean.run` with a forged plan ID failed without changing files.

The final native cleanup plan contained four exact fixture paths totaling 32,768
allocated bytes. Confirming moved all four to Trash, while the two Review items
remained. After restarting, the app displayed **Undo previous clean**. Undo
restored the four files; all six fixture payloads retained their original 8,192-byte
contents and a rescan found six items. Removing the fixture permission restriction
also removed the inline warning.

Restart testing exposed a perpetual presentation task blocking Rake's finite-job
quit wait. The observer is now a view-owned GPUI subscription; scan and cleanup
remain Rake-managed finite jobs. After the fix and rebuilt bundle,
`rake ctl … quit --jobs wait` exited the process successfully.

## Performance evidence

A generated 600-project Rust/JavaScript/Python fixture produced 1,001 matched
items in 1,343 ms, with the first match at 19 ms. A separate six-item fixture took
51 ms with the first match at 1 ms. These measurements do not establish the
under-10-second target on a typical real developer home.

## Limits of verification

- Actual SSH authentication/network behavior and remote-host execution were not
  exercised; transport/upload behavior was tested with isolated local fixtures.
- macOS Intel and Linux binaries were cross-built, not run on those systems.
- Live Docker, rustup, simulator, pnpm, uv, and Git cleanup against user data was
  not performed. Tool behavior was exercised with fixtures/fake tools.
- Physical external-drive Trash/Undo and Linux desktop Trash integration were not
  run. Root-relative external-volume detection and cleanup were fixture-tested.
- Full VoiceOver navigation, high contrast, enlarged text, IME entry, and a real
  Full Disk Access grant remain unverified. SSH entry currently supports ASCII
  host names and aliases; it is not a general text editor.
- Open-file checks are a snapshot, not a lock against a process opening a path
  later. Allocated sizes can differ from reclaimed APFS clone/compression capacity.
- Light theme is implemented. Category cell rendering is capped at 4,096 cells;
  displayed totals retain full values. Nonstandard tool locations are not exhaustive.
- Distribution signing/notarization and real-home performance remain release work.
