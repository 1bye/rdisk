#!/bin/sh
set -eu
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
./scripts/build-agents.sh
rdisk_rake="${RDISK_RAKE_CLI:-${CARGO_HOME:-$HOME/.cargo}/bin/rake}"
if [ ! -x "$rdisk_rake" ]; then
    echo "Install the Rust Rake CLI with cargo install rake-app-cli --version 0.1.0-alpha.6 --locked, or set RDISK_RAKE_CLI." >&2
    exit 1
fi
exec "$rdisk_rake" bundle --manifest-path crates/rdisk/Cargo.toml --package rdisk --format app --output dist "$@"
