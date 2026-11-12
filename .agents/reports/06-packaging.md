# Milestone 6 — packaging and onboarding

Implemented rake-build metadata validation, app identity/icon, privacy strings,
agent resource staging, four-target build script, and a Rake bundle script.
The local native bundle is dist/0/rdisk.app. Rake reported ad-hoc signing; no
Developer ID, notarization, or distribution publication was attempted.

Kubai SVGs are vendored from kubai-icons-static@0.7.0, whose tarball includes an MIT
license. This is distinct from the upstream repository's separate skill license.
Geist/Geist Mono include their SIL OFL. Asset sources and SHA-256 values are recorded
in apps/rdisk/assets/SOURCES.json. Native file icons use NSWorkspace at the app boundary.

The Allow action opens the macOS Full Disk Access settings URL. It never blocks the
remaining scan and does not grant permissions automatically. A real privacy grant
was not made during verification.

Validation: workspace checks, cross-target headless builds, local Rake app bundling,
and native launch. See verification.md for final artifact and command results.
