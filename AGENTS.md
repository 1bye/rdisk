# rdisk

Rust workspace using edition 2024. All crates require Rust 1.98 to match Rake.

- Run `./scripts/check.sh` for formatting, compilation, Clippy, tests, and docs.
- Run `cargo run` to launch the desktop app. Rake SDK and build helper use pinned crates.io releases. Bundle resources live in `crates/rdisk/assets/`; do not write package sources from build scripts.
- Workflow source and all upstream scripts are bundled under `.workflow/`.
- Run `./scripts/workflow.sh --dry-run` to preview reinstalling the recorded workflow selection.
- All bundled skills are available under `.agents/skills/`; select them by task.

<!-- workflow:begin -->
## Rust workflow

For Rust work, read `.agents/workflow/rust/AGENTS.md` and its task-specific guides.
For Rust runtime and target boundaries, read `.agents/workflow/rust/stacks.md`.
Preserve this project's specific instructions and existing tooling.
<!-- workflow:end -->
