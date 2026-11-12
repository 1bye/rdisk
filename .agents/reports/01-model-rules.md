# Milestone 1 — model and rules

Implemented in the standalone rdisk workspace, per the approved repository choice.
Domain/wire/schema types live in rdisk-model; the pure catalog owns category, tier,
staleness, recovery hint, action, and primary documentation links. Managed tool
policies require live evidence. Review items are never automatically selected.

Every static catalog detector is exercised against a fresh temporary tree, with
negative coverage for unrelated paths and credentials. Managed detectors use
Git fixture repositories or isolated subprocess fixtures. Known npm, Cargo, Bun,
pip, pnpm, Homebrew, Xcode, Claude, and Codex roots were checked for presence on
this Mac without recursively scanning them. Missing tools/roots remain optional.

Validation: full `./scripts/check.sh` passed; Rust 1.85 core compilation passed.
No Rake source changes are required. Core retains Rust 1.85; app/UI require 1.95.
