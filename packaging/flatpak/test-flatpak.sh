#!/usr/bin/env bash
# Test the signed repository and the bundle that build-flatpak.sh made,
# served from this machine: install from the .flatpakref, install the
# bundle, then publish a new commit in a new repository, as a release
# does, and check that `flatpak update` installs it on the bundle. Last,
# install the bundle that devel-bundle.sh made beside the release one,
# and check that neither takes the place of the other.
#
#   export SITE_URL=http://127.0.0.1:8080 GPG_KEY_ID=<key> GPG_HOMEDIR=<dir>
#   packaging/flatpak/build-flatpak.sh
#   packaging/flatpak/devel-bundle.sh
#   packaging/flatpak/test-flatpak.sh
#
# It installs into the user installation and removes what it added.
set -euo pipefail
cd "$(dirname "$0")/../.."

id=io.github.airvzxf.audiovek
devel=io.github.airvzxf.audiovek.Devel
out=target/flatpak
site_url="${SITE_URL:?the http://127.0.0.1:<port> address the site was built for}"
site_url="${site_url%/}"
port="${site_url##*:}"
: "${GPG_KEY_ID:?the key that signed the repository}"
sign=(--gpg-sign="$GPG_KEY_ID")
if [ -n "${GPG_HOMEDIR:-}" ]; then
    sign+=(--gpg-homedir="$GPG_HOMEDIR")
fi
fail() {
    echo "error: $*" >&2
    exit 1
}

devel_bundle=("$out"/audiovek-devel-*.flatpak)
if [ ! -f "${devel_bundle[0]}" ]; then
    fail "no $out/audiovek-devel-*.flatpak: run packaging/flatpak/devel-bundle.sh first"
fi

# Never touch a real installation of the app or of its repository.
for app in "$id" "$devel"; do
    if flatpak info --user "$app" >/dev/null 2>&1; then
        fail "$app is already installed for this user"
    fi
done
remotes="$(flatpak remotes --user --show-disabled --columns=name)"
if grep -qxF audiovek <<<"$remotes"; then
    fail "this user already has a remote named audiovek"
fi

# Serve a copy: the update test replaces its repository.
served="$out/test-site"
rm -rf "$served"
cp -a "$out/site" "$served"
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$served" \
    >/dev/null 2>&1 &
server=$!
cleanup() {
    # One at a time: one that is not installed must not stop the other.
    for app in "$id" "$devel"; do
        flatpak uninstall --user -y --noninteractive "$app" >/dev/null 2>&1 || true
    done
    flatpak remote-delete --user --force audiovek >/dev/null 2>&1 || true
    kill "$server" 2>/dev/null || true
}
trap cleanup EXIT
for _ in $(seq 50); do
    curl -fs -o /dev/null "$site_url/repo/config" 2>/dev/null && break
    sleep 0.1
done

echo "== Install from the .flatpakref"
flatpak install --user -y --noninteractive --from "$site_url/$id.flatpakref"
flatpak run "$id" --version
flatpak uninstall --user -y --noninteractive "$id"
flatpak remote-delete --user audiovek

echo "== Install the bundle"
flatpak install --user -y --noninteractive "$out"/audiovek-gui-*.flatpak
flatpak run "$id" --version
origin="$(flatpak info --user --show-origin "$id")"
read -r url options < <(flatpak remotes --user --columns=name,url,options |
    awk -v o="$origin" '$1 == o { print $2, $3 }')
[ "$url" = "$site_url/repo/" ] || fail "the bundle's remote is '$url'"
case "$options" in
*no-gpg-verify*) fail "the bundle's remote does not check signatures" ;;
esac

echo "== Publish a new commit in a new repository, then update"
old="$(flatpak info --user --show-commit "$id")"
next="$out/repo-next"
rm -rf "$next"
flatpak build-export "${sign[@]}" --subject="Update test" \
    "$next" "$out/build" master
flatpak build-update-repo "${sign[@]}" "$next"
rm -rf "$served/repo"
cp -a "$next" "$served/repo"
flatpak update --user -y --noninteractive "$id"
new="$(flatpak info --user --show-commit "$id")"
[ "$new" != "$old" ] || fail "flatpak update kept commit $old"
flatpak run "$id" --version
echo "OK: commit $old → $new"

echo "== Install the Devel bundle beside the release"
flatpak install --user -y --noninteractive "${devel_bundle[0]}"
apps="$(flatpak list --user --app --columns=application)"
exports="${FLATPAK_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/flatpak}/exports/share"
for app in "$id" "$devel"; do
    flatpak run "$app" --version
    grep -qxF "$app" <<<"$apps" || fail "flatpak list does not have $app"
    for file in "applications/$app.desktop" \
        "icons/hicolor/scalable/apps/$app.svg" \
        "icons/hicolor/symbolic/apps/$app-symbolic.svg"; do
        [ -f "$exports/$file" ] || fail "$app does not export $file"
    done
done
# The same permissions: only the name is another one.
metadata="$(flatpak info --user --show-metadata "$id" |
    sed "s/^name=${id//./\\.}\$/name=$devel/")"
devel_metadata="$(flatpak info --user --show-metadata "$devel")"
diff <(echo "$metadata") <(echo "$devel_metadata") ||
    fail "the metadata of $devel differs in more than the name"
# No address to update from. Flatpak lists such a remote only as a
# disabled one. The URL is empty, so split only at tabs.
origin="$(flatpak info --user --show-origin "$devel")"
url="$(flatpak remotes --user --show-disabled --columns=name,url,options |
    awk -F'\t' -v o="$origin" '$1 == o { found = 1; print $2 }
        END { exit !found }')" || fail "no remote named '$origin'"
[ -z "$url" ] || fail "the remote of $devel has the address '$url'"
echo "OK: $devel beside $id"
