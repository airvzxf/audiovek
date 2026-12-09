#!/usr/bin/env bash
# Publishes one recipe of packaging/aur/ to the AUR package of the
# same name. The `packages` workflow runs it after each release.
#
# Usage: publish-aur.sh <recipe-dir> <version>
#   <recipe-dir>  a copy of a recipe folder, such as audiovek-gui/;
#                 the script writes into it
#   <version>     the released version, such as 0.13.0; the PKGBUILD's
#                 pkgver must be the same
#
# Steps: pin the checksum of the release tarball (updpkgsums), write
# .SRCINFO, compare both files with the AUR, and when they differ
# build and test the package with makepkg, commit the two files and
# push them. Run it as a normal user (makepkg refuses root), with the
# recipe's dependencies and pacman-contrib (updpkgsums) installed.
#
# Environment:
#   AUR_SSH_KEY  private key file the AUR accepts for the package; it
#                also signs the commit (SSH signature). Not needed
#                with DRY_RUN=1.
#   DRY_RUN=1    build and commit, but do not push.

set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <recipe-dir> <version>" >&2
    exit 2
fi
recipe="$(cd "$1" && pwd)"
version="$2"
dry_run="${DRY_RUN:-0}"

# The AUR's ed25519 host key, as listed on https://aur.archlinux.org/
# (SHA256:RFzBCUItH9LZS0cKB5UE6ceAYhBD5C8GeOBip8Z11+4).
aur_host_key='aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN'

cd "$recipe"
# shellcheck source=/dev/null # the recipe is only known at run time
read -r pkgname pkgver pkgrel < <(. ./PKGBUILD && echo "$pkgname $pkgver $pkgrel")
if [ "$pkgver" != "$version" ]; then
    echo "ERROR: $pkgname has pkgver $pkgver, the release is $version" >&2
    exit 1
fi

echo "==> $pkgname $pkgver-$pkgrel: pinning the tarball checksum"
updpkgsums
makepkg --printsrcinfo > .SRCINFO

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git clone --quiet "https://aur.archlinux.org/${pkgname}.git" "$work/aur"
cp PKGBUILD .SRCINFO "$work/aur/"
git -C "$work/aur" add PKGBUILD .SRCINFO
if git -C "$work/aur" diff --cached --quiet; then
    echo "==> $pkgname $pkgver-$pkgrel: the AUR already has these files; nothing to push"
    exit 0
fi
git -C "$work/aur" diff --cached --stat

echo "==> $pkgname $pkgver-$pkgrel: building and testing"
makepkg --cleanbuild --force --noconfirm
rm -rf src pkg ./*.pkg.tar.*

# The commit takes its author from the recipe's Maintainer line, like
# the ones pushed by hand.
maintainer="$(sed -n 's/^# Maintainer: //p' PKGBUILD | head -n 1)"
author_name="${maintainer% <*}"
author_email="${maintainer##*<}"
author_email="${author_email%>}"
config=(-c "user.name=$author_name" -c "user.email=$author_email")
if [ -n "${AUR_SSH_KEY:-}" ]; then
    config+=(-c commit.gpgsign=true -c gpg.format=ssh -c "user.signingkey=$AUR_SSH_KEY")
else
    config+=(-c commit.gpgsign=false)
fi
git -C "$work/aur" "${config[@]}" commit --quiet -m "Update to ${pkgver}-${pkgrel}"
git -C "$work/aur" log -1 --format='%h %an %s'

if [ "$dry_run" = 1 ]; then
    echo "==> DRY_RUN=1: not pushing $pkgname"
    exit 0
fi
if [ -z "${AUR_SSH_KEY:-}" ]; then
    echo "ERROR: AUR_SSH_KEY is not set" >&2
    exit 1
fi
printf '%s\n' "$aur_host_key" > "$work/known_hosts"
export GIT_SSH_COMMAND="ssh -i $AUR_SSH_KEY -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$work/known_hosts"
git -C "$work/aur" push --quiet "ssh://aur@aur.archlinux.org/${pkgname}.git" HEAD:master
echo "==> $pkgname $pkgver-$pkgrel pushed to the AUR"
