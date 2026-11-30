#!/bin/sh
# agentctl installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/inhesrom/agentctl/main/install.sh | sh
#
# Environment:
#   AGENTCTL_VERSION      release tag to install (default: latest), e.g. v0.1.0
#   AGENTCTL_INSTALL_DIR  install directory (default: ~/.local/bin)
set -eu

REPO="inhesrom/agentctl"
VERSION="${AGENTCTL_VERSION:-latest}"
INSTALL_DIR="${AGENTCTL_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf 'agentctl-install: %s\n' "$*" >&2; }
err() { say "error: $*"; exit 1; }

download() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1"
  else
    err "curl or wget is required"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    err "sha256sum or shasum is required to verify the download"
  fi
}

os=$(uname -s)
arch=$(uname -m)
case "$os" in
  Linux) os_target="unknown-linux-musl" ;;
  Darwin) os_target="apple-darwin" ;;
  MINGW* | MSYS* | CYGWIN*)
    err "on Windows run in PowerShell: irm https://raw.githubusercontent.com/$REPO/main/install.ps1 | iex" ;;
  *) err "unsupported OS: $os" ;;
esac
case "$arch" in
  x86_64 | amd64) arch_target="x86_64" ;;
  arm64 | aarch64) arch_target="aarch64" ;;
  *) err "unsupported architecture: $arch" ;;
esac
# A shell running under Rosetta reports x86_64; install the native Apple Silicon build.
if [ "$os" = "Darwin" ] && [ "$arch_target" = "x86_64" ] &&
  [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
  arch_target="aarch64"
fi

asset="agentctl-${arch_target}-${os_target}.tar.gz"
if [ "$VERSION" = "latest" ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi

command -v tar >/dev/null 2>&1 || err "tar is required"
tmp=$(mktemp -d 2>/dev/null || mktemp -d -t agentctl)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading $asset ($VERSION)"
download "$base/$asset" "$tmp/$asset" || err "download failed: $base/$asset"
download "$base/SHA256SUMS" "$tmp/SHA256SUMS" || err "download failed: $base/SHA256SUMS"

expected=$(awk -v a="$asset" '$2 == a || $2 == "*" a { print $1 }' "$tmp/SHA256SUMS")
[ -n "$expected" ] || err "SHA256SUMS has no entry for $asset"
actual=$(sha256 "$tmp/$asset")
[ "$expected" = "$actual" ] || err "checksum mismatch for $asset (expected $expected, got $actual)"

tar -xzf "$tmp/$asset" -C "$tmp"
[ -f "$tmp/agentctl" ] || err "archive did not contain agentctl"

mkdir -p "$INSTALL_DIR"
# Copy next to the target, then rename: replacing a running binary in place fails on Linux.
cp "$tmp/agentctl" "$INSTALL_DIR/.agentctl.new"
chmod 755 "$INSTALL_DIR/.agentctl.new"
mv -f "$INSTALL_DIR/.agentctl.new" "$INSTALL_DIR/agentctl"

say "installed $("$INSTALL_DIR/agentctl" --version) to $INSTALL_DIR/agentctl"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    say "$INSTALL_DIR is not on your PATH. Add it, e.g.:"
    say "  echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> ~/.bashrc   # or ~/.zshrc"
    ;;
esac
say "get started: agentctl --help"
