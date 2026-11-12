#!/bin/sh
set -eu
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
./scripts/build-agents.sh
rdisk_rake="${RDISK_RAKE_CLI:-../rake/target/debug/rake}"
if [ ! -x "$rdisk_rake" ]; then
    cargo build --manifest-path ../rake/Cargo.toml -p rake-app-cli
fi
exec "$rdisk_rake" bundle --manifest-path crates/rdisk/Cargo.toml --package rdisk --format app --output dist "$@"
