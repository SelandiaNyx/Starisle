#!/usr/bin/env bash
# No network, no live profile. Exercise the README pipe and the offline installer.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd -P)
box=$(mktemp -d)
trap 'rm -rf -- "$box"' EXIT
export HOME="$box/Home Space" XDG_DATA_HOME="$box/App Data" TMPDIR="$box/tmp"
export PATH="$box/mock:$PATH" FIXTURES="$box/files"
mkdir -p "$box/mock" "$FIXTURES" "$TMPDIR" "$XDG_DATA_HOME/starisle"
printf 'untouched' > "$XDG_DATA_HOME/starisle/library.json"
cd "$FIXTURES"
mkdir Starisle
cp -R "$repo"/{assets,packaging,install.sh} Starisle/
cat > Starisle/starisle <<'SH'
#!/bin/bash
# io.starisle.Launcher
[[ $1 == --version ]] || exit 1
echo "Starisle 1.2.3"
SH
chmod +x Starisle/starisle
tar -czf Starisle-1.2.3-linux-x86_64.tar.gz Starisle
sha256sum Starisle-1.2.3-linux-x86_64.tar.gz > SHA256SUMS
cat > "$box/mock/curl" <<'SH'
#!/bin/bash
set -eu
while (($#)); do
    if [[ $1 == --output ]]; then dst=$2;shift 2;else url=$1;shift;fi
done
case $url in
    https://github.com/SelandiaNyx/Starisle/releases/latest/download/SHA256SUMS)
        cp "$FIXTURES/SHA256SUMS" "$dst"
        if [[ $CASE == duplicate ]]; then cat "$FIXTURES/SHA256SUMS" >> "$dst";fi ;;
    https://github.com/SelandiaNyx/Starisle/releases/download/v1.2.3/Starisle-1.2.3-linux-x86_64.tar.gz)
        if [[ $CASE == interrupted ]];then exit 22;fi
        cp "$FIXTURES/Starisle-1.2.3-linux-x86_64.tar.gz" "$dst"
        if [[ $CASE == corrupt ]];then echo corrupt >> "$dst";fi ;;
    *) exit 1 ;;
esac
SH
chmod +x "$box/mock/curl"
bin="$HOME/.local/bin/starisle"
desktop="$XDG_DATA_HOME/applications/io.starisle.Launcher.desktop"
export CASE=interrupted
bash Starisle/install.sh
cmp Starisle/starisle "$bin"
cd Starisle
# The piped installer must ignore the launcher's files in the working directory.
printf '#!/bin/bash\nexit 1\n' > starisle
printf '# io.starisle.Launcher\nold\n' > "$bin"
cp "$bin" "$box/old"
for CASE in interrupted duplicate corrupt; do
    if bash < "$repo/install.sh" > "$box/log" 2>&1; then echo "Unexpected success: $CASE"; exit 1;fi
    cmp "$box/old" "$bin"
done
CASE=success
bash < "$repo/install.sh"
[[ $("$bin" --version) == 'Starisle 1.2.3' ]]
grep -Fxq "Exec=\"$bin\" %f" "$desktop"
test -s "$XDG_DATA_HOME/icons/hicolor/192x192/apps/io.starisle.Launcher.png"
if command -v desktop-file-validate >/dev/null;then desktop-file-validate "$desktop";fi
bash "$repo/install.sh" --online
[[ $(cat "$XDG_DATA_HOME/starisle/library.json") == untouched ]]
[[ -z $(ls -A "$TMPDIR") ]]
echo 'Installation, repeat install and failure checks passed.'
