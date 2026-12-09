#!/usr/bin/env bash
# Test the signed repository and the bundle that build-flatpak.sh made,
# served from this machine: install from the .flatpakref, install the
# bundle, then publish a new commit in a new repository, as a release
# does, and check that `flatpak update` installs it on the bundle.
#
#   export SITE_URL=http://127.0.0.1:8080 GPG_KEY_ID=<key> GPG_HOMEDIR=<dir>
#   packaging/flatpak/build-flatpak.sh
#   packaging/flatpak/test-flatpak.sh
#
# It installs into the user installation and removes what it added.
set -euo pipefail
cd "$(dirname "$0")/../.."

id=io.github.airvzxf.audiovek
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

# Never touch a real installation of the app or of its repository.
if flatpak info --user "$id" >/dev/null 2>&1; then
    fail "$id is already installed for this user"
fi
if flatpak remotes --user --columns=name | grep -qx audiovek; then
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
    flatpak uninstall --user -y --noninteractive "$id" >/dev/null 2>&1 || true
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
