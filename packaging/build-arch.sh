#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
project="$PWD"
binary="${CARGO_TARGET_DIR:-target}/release/starisle"
test -x "$binary" || { echo '请先执行 cargo build --locked --release' >&2; exit 1; }
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cp "$binary" packaging/{PKGBUILD,io.starisle.Launcher.desktop} assets/starisle.png README.md GUIDE.md COMPATIBILITY.md "$dir/"
mapfile -t pictures < <(sed -n 's/^screenshots=(\(.*\))$/\1/p' packaging/PKGBUILD | tr ' ' '\n')
cp -- "${pictures[@]}" "$dir/"
cd "$dir"
version=$(sed -n 's/^pkgver=//p' PKGBUILD)
test "$(./starisle --version)" = "Starisle $version"
sums=$(sha256sum starisle io.starisle.Launcher.desktop starisle.png README.md GUIDE.md COMPATIBILITY.md "${pictures[@]}" | cut -d' ' -f1 | paste -sd ' ')
sed -i "s/^sha256sums=.*/sha256sums=($sums)/" PKGBUILD
PKGDEST="$project" PKGEXT=.pkg.tar.zst makepkg -f --noconfirm
