#!/bin/sh
# Build release rdisk binaries for macOS and stage them for the website's /dl route.
set -eu
cd "$(dirname "$0")/.."
out="web/apps/web/public/dl"
mkdir -p "$out"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release -p rdisk --target "$target"
  stage="$(mktemp -d)"
  cp "target/$target/release/rdisk" "$stage/rdisk"
  strip -x "$stage/rdisk" 2>/dev/null || true
  codesign --force --sign - "$stage/rdisk"
  tar -czf "$out/rdisk-$target.tar.gz" -C "$stage" rdisk
  (cd "$out" && shasum -a 256 "rdisk-$target.tar.gz" > "rdisk-$target.tar.gz.sha256")
  rm -rf "$stage"
done
version="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="rdisk"))')"
base="${RDISK_DL_BASE:-https://rdisk.1bye.dev/dl}"
python3 - "$out" "$version" "$base" <<'PY'
import json, pathlib, sys
out, version, base = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
targets = {}
for sha in sorted(out.glob("rdisk-*.tar.gz.sha256")):
    archive = sha.name[: -len(".sha256")]
    target = archive[len("rdisk-") : -len(".tar.gz")]
    targets[target] = {"url": f"{base}/{archive}", "sha256": sha.read_text().split()[0]}
(out / "latest.json").write_text(json.dumps({"version": version, "targets": targets}, indent=2) + "\n")
PY
ls -lh "$out"
cat "$out/latest.json"
