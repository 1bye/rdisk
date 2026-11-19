#!/bin/sh
set -eu
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

if [ "$#" -eq 0 ]; then
    set -- "$(rustc -vV | sed -n 's/^host: //p')"
fi

for rdisk_target in "$@"; do
    case "$rdisk_target" in
        aarch64-apple-darwin|x86_64-apple-darwin) cargo build --locked --release -p rdisk-agent --target "$rdisk_target" ;;
        aarch64-unknown-linux-musl|x86_64-unknown-linux-musl)
            rdisk_lld="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/rust-lld"
            cargo build --locked --release -p rdisk-agent --target "$rdisk_target" \
                --config "target.$rdisk_target.linker=\"$rdisk_lld\"" \
                --config "target.$rdisk_target.rustflags=[\"-Clinker-flavor=ld.lld\"]"
            ;;
        *) echo "Unsupported agent target: $rdisk_target" >&2; exit 2 ;;
    esac
    rdisk_destination="crates/rdisk/assets/agents/$rdisk_target"
    mkdir -p "$rdisk_destination"
    cp "target/$rdisk_target/release/rdisk-agent" "$rdisk_destination/rdisk-agent"
done
