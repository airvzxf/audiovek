#!/usr/bin/env bash
# Package the window that build-flatpak.sh built once more, as "AudioVek
# (Devel)", with an application id of its own, so that it can be
# installed and open beside a release:
#   target/flatpak/audiovek-devel-<version>-<arch>.flatpak
#
# It compiles nothing: it changes the id in a copy of target/flatpak/build
# and leaves that folder as it is. The permissions are the same ones. The
# bundle does not update itself.
#
# DEVEL_SUBJECT says what the build was made from; `flatpak info
# io.github.airvzxf.audiovek.Devel` shows it as "Subject". The default is
# the version and the commit of this checkout.
set -euo pipefail
cd "$(dirname "$0")/../.."

id=io.github.airvzxf.audiovek
devel=io.github.airvzxf.audiovek.Devel
out=target/flatpak
flathub=https://dl.flathub.org/repo/flathub.flatpakrepo
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n 1)"
bundle="$out/audiovek-devel-$version-$(flatpak --default-arch).flatpak"
build="$out/devel-build"
fail() {
    echo "error: $*" >&2
    exit 1
}

subject="${DEVEL_SUBJECT:-}"
if [ -z "$subject" ]; then
    subject="AudioVek $version"
    # A source archive has no .git, and git would then look for one in
    # the folders above.
    if [ -e .git ] && commit="$(git describe --always --exclude='*' \
        --dirty 2>/dev/null)"; then
        subject="$subject, commit $commit"
    fi
fi

rm -f "$out"/audiovek-devel-*.flatpak
if [ ! -f "$out/build/metadata" ]; then
    fail "no build in $out/build: run packaging/flatpak/build-flatpak.sh first"
fi
rm -rf "$build" "$out/devel-repo"
cp -a "$out/build" "$build"
# What was made for the old id: `flatpak build-finish` writes export/
# again, and the installed copy does not need the other two.
rm -rf "$build/export" "$build/files/share/app-info" \
    "$build/files/manifest.json"

old="${id//./\\.}"
sed -i "s/^name=$old\$/name=$devel/" "$build/metadata"
# The list is complete before the first change: the new names match too.
mapfile -d '' -t paths < <(find "$build/files/share" -depth \
    -name "$id*" -print0)
for path in "${paths[@]}"; do
    name="${path##*/}"
    mv "$path" "${path%/*}/$devel${name#"$id"}"
done
sed -i -e "s/$old/$devel/g" -e 's/^Name=AudioVek$/Name=AudioVek (Devel)/' \
    "$build/files/share/applications/$devel.desktop"
sed -i -e "s/$old/$devel/g" \
    -e 's|^\( *\)<name>AudioVek</name>$|\1<name>AudioVek (Devel)</name>|' \
    "$build/files/share/metainfo/$devel.metainfo.xml"
flatpak build-finish "$build"

# Check the result: `sed` does not fail when it replaces nothing, and
# Flatpak leaves out a file with another id with only a message.
desktop="$build/export/share/applications/$devel.desktop"
metainfo="$build/export/share/metainfo/$devel.metainfo.xml"
icons="$build/export/share/icons/hicolor"
has() {
    grep -qF "$2" "$1" || fail "$1 does not have '$2'"
}
has "$build/metadata" "name=$devel"
for file in "$desktop" "$metainfo" "$icons/scalable/apps/$devel.svg" \
    "$icons/symbolic/apps/$devel-symbolic.svg"; do
    [ -f "$file" ] || fail "Flatpak did not export $file"
done
has "$desktop" "Name=AudioVek (Devel)"
has "$desktop" "Icon=$devel"
has "$desktop" "StartupWMClass=$devel"
has "$metainfo" "<id>$devel</id>"
has "$metainfo" "<name>AudioVek (Devel)</name>"
has "$metainfo" ">$devel.desktop</launchable>"
# The old id is the start of the new one: take the new one away first.
if sed "s/$old\.Devel//g" "$desktop" "$metainfo" | grep "$old"; then
    fail "the desktop file or the metainfo still has the id $id"
fi

flatpak build-export --subject="$subject" "$out/devel-repo" "$build" devel
# The bundle names Flathub, so installing it also finds the runtime.
flatpak build-bundle --runtime-repo="$flathub" \
    "$out/devel-repo" "$bundle" "$devel" devel
echo "$bundle"
