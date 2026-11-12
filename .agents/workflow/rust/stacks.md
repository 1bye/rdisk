# Installed Rust profiles

Selected: rust-cli.

Use [the baseline](AGENTS.md), [architecture](architecture.md),
[testing](testing.md), [documentation](rustdoc.md), and [config guidance](configs/README.md).

## Apply a profile

1. Read manifests, toolchain configuration, Cargo aliases, scripts, and CI. Record
   the supported edition, MSRV, features, targets, and required native libraries.
2. Select only profiles that match the code being worked on. Profiles add guidance;
   they do not choose dependencies, change the toolchain, or scaffold an application.
3. Establish actual commands for format, check, lint, test, docs, and any target
   build. Keep fixes separate from checks and generator steps explicit.
4. Follow existing project choices. When adding a dependency, inspect its installed
   version's docs, enabled features, platform support, and ownership requirements.

For mixed TypeScript/Rust projects, combine a TypeScript profile with the Rust
profiles. Apply each language's baseline to its own code. Verify both consumers
when a generated contract or binding changes.

## CLI

- Keep `main.rs` focused on arguments, runtime setup, output, and exit status.
  Extract reusable/testable behavior into the library when there is substance
  to separate; avoid a library made solely of forwarding wrappers.
- Preserve stdout for the advertised machine-readable or user result, stderr for
  diagnostics, and deliberate exit codes. Validate paths and inputs at the boundary.
- Keep configuration precedence explicit. Inject operation-specific configuration
  instead of reading environment variables throughout domain code.
- Use an existing argument parser when present; a new dependency is justified by
  actual command complexity. Handle interruption and child-process cleanup.
- **Verify:** argument errors, success/failure exit codes, stdout/stderr, file
  outputs, and relevant cleanup through a spawned binary. In Cargo integration
  tests, `env!("CARGO_BIN_EXE_<binary-name>")` identifies a built binary; replace
  the name with the actual Cargo binary target.

## Common skills and optional dependencies

Every Rust profile includes [Rust development](../../skills/rust-development/SKILL.md)
for ownership diagnostics, API changes, and Rust-specific implementation/review.
The skill supports this workflow's project conventions and remains usable on its own.

Prefer standard Cargo tooling initially. nextest, property tests, snapshots,
benchmarks, dependency audits, and coverage are additions for demonstrated needs.
Keep installed runners and relevant existing dependencies. A profile does not
mandate Tokio, an error derive crate, a web framework, or an optimization library.
