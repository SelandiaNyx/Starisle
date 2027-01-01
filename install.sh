#!/usr/bin/env bash
# Install in the current user's account. No sudo or network connection needed.
set -euo pipefail
cd -- "$(dirname -- "$0")"
binary=./starisle
if [[ ! -x "$binary" ]]; then binary="${CARGO_TARGET_DIR:-target}/release/starisle"; fi
if [[ ! -x "$binary" ]]; then echo '请先运行 cargo build --release --locked' >&2; exit 1; fi
"$binary" --version
data="${XDG_DATA_HOME:-$HOME/.local/share}"
program="$HOME/.local/bin/starisle"
shortcut="$data/applications/io.starisle.Launcher.desktop"
icon="$data/icons/hicolor/192x192/apps/io.starisle.Launcher.png"
mkdir -p -- "$(dirname "$program")" "$(dirname "$shortcut")" "$(dirname "$icon")"
pending=$(mktemp "$program.XXXXXXXX")
desktop=$(mktemp "$shortcut.XXXXXXXX")
trap 'rm -f -- "$pending" "$desktop"' EXIT
install -m755 "$binary" "$pending"
{
    grep -v '^Exec=' packaging/io.starisle.Launcher.desktop
    printf 'Exec="%s" %%f\n' "$(printf '%s' "$program" | sed -e 's/[\\"$`]/\\\\&/g' -e 's/%/%%/g')"
} > "$desktop"
chmod 644 "$desktop"
install -m644 assets/starisle.png "$icon"
mv -fT -- "$pending" "$program"
mv -fT -- "$desktop" "$shortcut"
echo "已安装到 $program，可从应用菜单打开星屿。"
