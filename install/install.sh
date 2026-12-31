#!/bin/sh
# Downloads a prebuilt ruqam-eye-map binary from GitHub Releases.
# Usage: REPO=owner/name VERSION=latest sh install.sh
set -eu

REPO="${REPO:-hamode2020/ruqam-eye-map}"
VERSION="${VERSION:-latest}"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"

os="$(uname -s)"
arch="$(uname -m)"
case "$arch" in
  x86_64|amd64) cpu="x86_64" ;;
  arm64|aarch64) cpu="aarch64" ;;
  *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
esac
case "$os" in
  Linux)  target="$cpu-unknown-linux-gnu" ;;
  Darwin) target="$cpu-apple-darwin" ;;
  *) echo "Unsupported OS: $os (use install.ps1 on Windows)" >&2; exit 1 ;;
esac

asset="ruqam-eye-map-$target.tar.gz"
if [ "$VERSION" = "latest" ]; then
  url="https://github.com/$REPO/releases/latest/download/$asset"
else
  url="https://github.com/$REPO/releases/download/$VERSION/$asset"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$url" -o "$tmp/$asset" || {
  echo "Download failed. If the repository slug differs, set REPO=owner/name." >&2
  exit 1
}
tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$INSTALL_DIR"
install -m 755 "$tmp/ruqam-eye-map" "$INSTALL_DIR/ruqam-eye-map"

echo "Installed $INSTALL_DIR/ruqam-eye-map"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "Add it to your PATH:  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
echo
echo "Next steps:"
echo "  cd <your-project>; ruqam-eye-map ensure"
echo "  ruqam-eye-map setup            # prints the plan for detected agents"
echo "  ruqam-eye-map setup --yes      # applies it"
