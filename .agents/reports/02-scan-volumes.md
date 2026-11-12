# Milestone 2 — scanner and volumes

Implemented known-path probes followed by an eight-worker-bounded parallel walk,
streamed Found/Sized events, cancellation, permission warnings, private atomic
cache replacement, allocated-block sizing, and conservative hardlink accounting.
Source/commit activity is cached once per project and excludes generated output.
All project types default to 30 days. Temporary files also consider access time.
Roots and configured temporary/shared-target aliases are canonicalized together.

The read-only CLI requires an explicit root and sends timing to stderr, JSON to
stdout. System-disk app scans search the home and user temporary directory;
external selections stay within their mount. macOS uses diskutil's native storage
metadata; Linux uses mountinfo, statvfs, and sysfs rotational/removable metadata.

Validation: full workspace checks, Rust 1.85 core check, and Linux-target Clippy
passed. Fixture tests cover streams, cache replacement, cancellation, source age,
shared hardlinks, symlink roots, and recently accessed temporary data. Linux-only
non-UTF-8 preservation coverage is compiled by the cross-target check.

A real-home performance run was deliberately excluded by the handoff's test safety
rule. Fixture timings are recorded in verification.md; the under-10-second target
for arbitrary real developer homes is not established by those measurements.

An external-volume regression first failed with zero items, then passed after project
matching was separated from home-relative cache paths. Manifest-shaped directories
are rejected as markers; actual files and Xcode project bundles supply marker evidence.
