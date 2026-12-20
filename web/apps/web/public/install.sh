#!/bin/sh
# rdisk installer: curl -fsSL https://rdisk.1bye.dev/install.sh | sh
# Env: RDISK_INSTALL_DIR (default ~/.local/bin), RDISK_BASE_URL (default https://rdisk.1bye.dev/dl)
set -eu

BASE_URL="${RDISK_BASE_URL:-https://rdisk.1bye.dev/dl}"
INSTALL_DIR="${RDISK_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
fail() { printf 'rdisk install: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || fail "missing required command: $1"; }

need curl
need tar
need uname

case "$(uname -s)" in
  Darwin) ;;
  *) fail "rdisk currently supports macOS only (found $(uname -s))." ;;
esac

case "$(uname -m)" in
  arm64 | aarch64) target="aarch64-apple-darwin" ;;
  x86_64)
    # Prefer the native build under Rosetta.
    if [ "$(sysctl -in sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
      target="aarch64-apple-darwin"
    else
      target="x86_64-apple-darwin"
    fi
    ;;
  *) fail "unsupported architecture: $(uname -m)" ;;
esac

archive="rdisk-${target}.tar.gz"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading rdisk for ${target}..."
curl -fsSL "${BASE_URL}/${archive}" -o "${tmp}/${archive}" || fail "download failed: ${BASE_URL}/${archive}"
curl -fsSL "${BASE_URL}/${archive}.sha256" -o "${tmp}/${archive}.sha256" || fail "checksum download failed"

expected="$(awk '{print $1}' "${tmp}/${archive}.sha256")"
actual="$(shasum -a 256 "${tmp}/${archive}" | awk '{print $1}')"
[ "$expected" = "$actual" ] || fail "checksum mismatch (expected ${expected}, got ${actual})"

tar -xzf "${tmp}/${archive}" -C "$tmp"
mkdir -p "$INSTALL_DIR"
install -m 0755 "${tmp}/rdisk" "${INSTALL_DIR}/rdisk"

say "Installed $("${INSTALL_DIR}/rdisk" --version 2>/dev/null || echo rdisk) to ${INSTALL_DIR}/rdisk"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    say ""
    say "Add it to your PATH:"
    say "  echo 'export PATH=\"${INSTALL_DIR}:\$PATH\"' >> ~/.zshrc && exec zsh"
    ;;
esac
say ""
say "Try it (read-only):  rdisk plan --mode quick"
