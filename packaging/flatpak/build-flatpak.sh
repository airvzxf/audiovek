#!/usr/bin/env bash
# Build the Flatpak of the window.
#
# With GPG_KEY_ID set (and GPG_HOMEDIR, when the key is not in the
# default keyring), it makes what a release publishes:
#   target/flatpak/audiovek-gui-<version>-<arch>.flatpak   the bundle
#   target/flatpak/site/                                    the repository
# The script signs the repository and writes the site for SITE_URL: the
# repository, a .flatpakrepo and a .flatpakref file. The bundle carries
# the address and the public key of the repository, so `flatpak update`
# updates it too.
#
# Without a key it ends with devel-bundle.sh, which makes
#   target/flatpak/audiovek-devel-<version>-<arch>.flatpak
# This bundle does not update itself, so it has an application id of its
# own: it installs beside a release and does not take its place.
set -euo pipefail
cd "$(dirname "$0")/../.."

id=io.github.airvzxf.audiovek
out=target/flatpak
flathub=https://dl.flathub.org/repo/flathub.flatpakrepo
site_url="${SITE_URL:-https://airvzxf.github.io/audiovek}"
site_url="${site_url%/}"
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n 1)"
bundle="$out/audiovek-gui-$version-$(flatpak --default-arch).flatpak"

builder=(flatpak-builder)
if ! command -v flatpak-builder >/dev/null; then
    builder=(flatpak run org.flatpak.Builder)
fi
sign=()
if [ -n "${GPG_KEY_ID:-}" ]; then
    sign=(--gpg-sign="$GPG_KEY_ID")
    if [ -n "${GPG_HOMEDIR:-}" ]; then
        sign+=(--gpg-homedir="$GPG_HOMEDIR")
    fi
fi

mkdir -p "$out"
rm -rf "$out/repo" "$out/site"
flatpak remote-add --user --if-not-exists flathub "$flathub"
# Flathub sometimes answers 503 for a static delta (a prepacked download).
# Without deltas it is slower, but it installs the same commit.
install() {
    local flags=(--user -y --noninteractive --or-update)
    flatpak install "${flags[@]}" flathub "$1" && return
    echo "::warning::$1: download failed, retrying without static deltas"
    flatpak install "${flags[@]}" --no-static-deltas flathub "$1"
}
runtime="$(sed -n "s/^runtime-version: *'\(.*\)'/\1/p" "packaging/flatpak/$id.yml")"
install "org.gnome.Platform//$runtime"
install "org.gnome.Sdk//$runtime"
# The SDK names the branch of its extensions.
branch="$(flatpak info --user --show-metadata "org.gnome.Sdk//$runtime" |
    sed -n '/^\[Extension org.freedesktop.Sdk.Extension\]/,/^\[/s/^version *= *//p')"
install "org.freedesktop.Sdk.Extension.rust-stable//$branch"
# A new repository on every build: it holds only this version. Flatpak
# updates by content, so an installed copy still downloads only the
# files that changed.
"${builder[@]}" --user --force-clean --install-deps-from=flathub \
    "${sign[@]}" --state-dir="$out/state" --repo="$out/repo" \
    "$out/build" "packaging/flatpak/$id.yml"

if [ ${#sign[@]} -eq 0 ]; then
    exec packaging/flatpak/devel-bundle.sh
fi

gpg_args=()
if [ -n "${GPG_HOMEDIR:-}" ]; then
    gpg_args=(--homedir "$GPG_HOMEDIR")
fi
key="$out/audiovek.gpg"
gpg "${gpg_args[@]}" --export "$GPG_KEY_ID" >"$key"
if [ ! -s "$key" ]; then
    echo "error: no public key for $GPG_KEY_ID" >&2
    exit 1
fi
key64="$(base64 -w 0 "$key")"
summary="$(sed -n 's|^ *<summary>\(.*\)</summary>$|\1|p' \
    "packaging/linux/metainfo/$id.metainfo.xml")"
homepage=https://github.com/airvzxf/audiovek

# Titles and deltas (one download for a new install) for the summary.
flatpak build-update-repo "${sign[@]}" --title=AudioVek \
    --comment="$summary" --homepage="$homepage" \
    --generate-static-deltas "$out/repo"
# The bundle names Flathub, so installing it also finds the runtime. It
# points at the repository and trusts its key, so the installed copy
# updates from it.
flatpak build-bundle --runtime-repo="$flathub" \
    --repo-url="$site_url/repo/" --gpg-keys="$key" \
    "$out/repo" "$bundle" "$id"

site="$out/site"
mkdir -p "$site"
cp -a "$out/repo" "$site/repo"
rm -rf "$site/repo/tmp" "$site/repo/.lock"
cp "$key" "$site/audiovek.gpg"
cp packaging/linux/icons/hicolor/scalable/apps/audiovek-gui.svg "$site/audiovek.svg"
cat >"$site/audiovek.flatpakrepo" <<EOF
[Flatpak Repo]
Title=AudioVek
Url=$site_url/repo/
Homepage=$homepage
Comment=$summary
Icon=$site_url/audiovek.svg
GPGKey=$key64
EOF
cat >"$site/$id.flatpakref" <<EOF
[Flatpak Ref]
Title=AudioVek
Name=$id
Branch=master
Url=$site_url/repo/
SuggestRemoteName=audiovek
Homepage=$homepage
Comment=$summary
Icon=$site_url/audiovek.svg
RuntimeRepo=$flathub
IsRuntime=false
GPGKey=$key64
EOF
sed "s|@SITE_URL@|$site_url|g; s|@VERSION@|$version|g" \
    packaging/flatpak/index.html >"$site/index.html"
echo "$bundle"
echo "$site"
