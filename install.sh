#!/usr/bin/env bash
# Starisle • user installation from a release archive, a local build or GitHub.
# Keep the call to main at EOF so an incomplete download cannot start an install.
set -euo pipefail
# Inside a function Bash may report 'bash' as the source for stdin.
script_file=${BASH_SOURCE[0]:-}

fail() { printf '星屿安装失败，%s\n' "$*" >&2; exit 1; }

cleanup() {
    if [[ -n ${work:-} ]]; then rm -rf -- "$work"; fi
    if [[ -n ${pending:-} ]]; then rm -f -- "$pending"; fi
    if [[ -n ${desktop:-} ]]; then rm -f -- "$desktop"; fi
    if [[ -n ${image:-} ]]; then rm -f -- "$image"; fi
}

download() {
    curl -q --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-redirs 5 --connect-timeout 12 --max-time 180 --retry 2 --max-filesize "$3" \
        --output "$2" "$1" || fail "无法下载 $1，请检查网络或从发布页下载免安装包。"
}

online() {
    local releases=https://github.com/SelandiaNyx/Starisle/releases
    local line pattern digest='' name='' entry reader=bsdtar
    for tool in curl sha256sum; do
        command -v "$tool" >/dev/null || fail "缺少 $tool，请安装后重试。"
    done
    if ! command -v bsdtar >/dev/null; then
        command -v tar >/dev/null || fail '需要 bsdtar 或 tar 解压安装包。'
        reader=tar
        printf '提示：运行环境安装和应用内更新还需要 bsdtar。\n'
    fi
    printf '正在查找星屿最新正式版…\n'
    download "$releases/latest/download/SHA256SUMS" "$work/sums" 65536
    # Bind the file URL to the exact version in the manifest, even during a release.
    pattern='^([0-9a-f]{64})  (Starisle-([0-9]+\.[0-9]+\.[0-9]+)-linux-x86_64\.tar\.gz)$'
    while IFS= read -r line || [[ -n $line ]]; do
        if [[ $line =~ $pattern ]]; then
            [[ -z $name ]] || fail '校验清单中有多个 Linux 安装包。'
            digest=${BASH_REMATCH[1]}
            name=${BASH_REMATCH[2]}
            expected=${BASH_REMATCH[3]}
        fi
    done < "$work/sums"
    [[ -n $name ]] || fail '找不到匹配的 Linux x86_64 正式版。'
    printf '正在下载星屿 V%s…\n' "$expected"
    download "$releases/download/v$expected/$name" "$work/pkg" 67108864
    [[ "$(sha256sum < "$work/pkg")" == "$digest  -" ]] || fail '安装包 SHA-256 校验未通过，已停止安装。'
    printf '安装包校验通过。\n'
    # Write only these regular file contents. Never extract archive paths or run its scripts.
    mkdir -p -- "$work/assets" "$work/packaging"
    for entry in starisle assets/starisle.png packaging/io.starisle.Launcher.desktop; do
        "$reader" -xOzf "$work/pkg" "Starisle/$entry" > "$work/$entry" || fail "无法读取 $entry。"
        [[ -s "$work/$entry" ]] || fail "安装包缺少 $entry。"
    done
    source_dir=$work
    binary=$work/starisle
}

main() {
    local source_dir='' binary='' expected='' data program shortcut icon actual target
    case "${1:-}" in
        -h|--help) printf '运行 ./install.sh 安装本地版本，或运行 ./install.sh --online 下载最新正式版。\n';return ;;
        --online) ;;
        '') # A pipe must never run files from the caller's working directory.
            if [[ -n $script_file ]]; then
                source_dir=$(cd -- "$(dirname -- "$script_file")" && pwd -P)
                if [[ -f "$source_dir/packaging/io.starisle.Launcher.desktop" && -f "$source_dir/assets/starisle.png" ]]; then
                    binary="$source_dir/starisle"
                    if [[ ! -x $binary ]]; then
                        binary="${CARGO_TARGET_DIR:-$source_dir/target}/release/starisle"
                    fi
                    [[ -x $binary ]] || fail '请先执行 cargo build --release --locked，或运行 ./install.sh --online。'
                fi
            fi ;;
        *) fail '未知选项，请使用 --help 查看用法。' ;;
    esac
    (( EUID != 0 )) || fail '请用普通用户执行，无需 sudo。'
    [[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail '当前安装包仅支持 Linux x86_64。'
    [[ ${HOME:-} == /* ]] || fail '无法确定当前用户的主目录。'
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    [[ $data == /* ]] || data="$HOME/.local/share"
    program="$HOME/.local/bin/starisle"
    shortcut="$data/applications/io.starisle.Launcher.desktop"
    icon="$data/icons/hicolor/192x192/apps/io.starisle.Launcher.png"
    for target in "$program" "$shortcut" "$icon"; do
        [[ ! -L $target && ( ! -e $target || -f $target ) ]] || fail "目标是链接或特殊文件，请检查 $target"
    done
    if [[ -f $program ]] && ! LC_ALL=C grep -aqF 'io.starisle.Launcher' "$program"; then
        fail "目标位置已有其他文件，请先检查 $program。"
    fi
    work='' pending='' desktop='' image=''
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    work=$(mktemp -d "${TMPDIR:-/tmp}/starisle.XXXXXXXX")
    if [[ -z $binary ]]; then online; fi
    mkdir -p -- "${program%/*}" "${shortcut%/*}" "${icon%/*}"
    pending=$(mktemp "$program.XXXXXXXX")
    install -m755 -- "$binary" "$pending"
    actual=$("$pending" --version) || fail '程序无法启动，请检查 GTK 4、glibc 和 libarchive，或按使用指南从源码编译。'
    [[ $actual =~ ^Starisle\ [0-9]+\.[0-9]+\.[0-9]+$ ]] || fail '启动程序的版本信息无效。'
    [[ -z $expected || $actual == "Starisle $expected" ]] || fail '安装包中的程序与发布版本不符。'
    desktop=$(mktemp "$shortcut.XXXXXXXX")
    image=$(mktemp "$icon.XXXXXXXX")
    {
        grep -v '^Exec=' "$source_dir/packaging/io.starisle.Launcher.desktop"
        printf 'Exec="%s" %%f\n' "$(printf '%s' "$program" | sed -e 's/[\\"$`]/\\\\&/g' -e 's/%/%%/g')"
    } > "$desktop"
    chmod 644 "$desktop"
    install -m644 -- "$source_dir/assets/starisle.png" "$image"
    mv -fT -- "$image" "$icon"
    mv -fT -- "$desktop" "$shortcut"
    mv -fT -- "$pending" "$program"
    printf '%s 已安装到 %s\n从应用菜单打开「星屿」，或运行 ~/.local/bin/starisle。\n' "$actual" "$program"
}

main "$@"
