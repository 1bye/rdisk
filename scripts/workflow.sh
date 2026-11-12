#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
snapshot=$(mktemp -d "${TMPDIR:-/tmp}/rdisk-workflow.XXXXXX")
trap 'rm -rf "$snapshot"' EXIT HUP INT TERM

# The installer requires its source to be outside the target project.
cp -R "$root/.workflow/." "$snapshot/"
bun run "$snapshot/scripts/install.ts" "$root" "$@"
