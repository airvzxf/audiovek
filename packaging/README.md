# Packaging

The packages of the window ask for GTK 4.22, libadwaita 1.9 and GLib
2.88 or newer, which their distributions have: Arch Linux (and CachyOS,
Manjaro), Ubuntu 26.04 and Fedora 44 and 45. Debian 13 does not. The
code itself builds with older versions: see "Build the window" in
[`CONTRIBUTING.md`](../CONTRIBUTING.md#build-the-window).

The Debian package and the Arch package `audiovek-gui` install:

* the window: `/usr/bin/audiovek-gui`
* the command line tool: `/usr/bin/audiovek` (Debian
  only; on Arch it is the `audiovek-cli` package)
* launcher entry:
  `/usr/share/applications/io.github.airvzxf.audiovek.desktop`
* AppStream metadata:
  `/usr/share/metainfo/io.github.airvzxf.audiovek.metainfo.xml`
* the icon:
  `/usr/share/icons/hicolor/scalable/apps/io.github.airvzxf.audiovek.svg`
* the symbolic icon:
  `/usr/share/icons/hicolor/symbolic/apps/io.github.airvzxf.audiovek-symbolic.svg`
* tab completion for the window:
  `/usr/share/bash-completion/completions/audiovek-gui`

The C library (`libaudiovek.so`, `audiovek.h`) stays a
release asset for developers; the packages do not install it.

The desktop file, the metainfo and the icons live in `linux/`. The
names matter: the window's application id and its notifications use
`io.github.airvzxf.audiovek`, and KDE Plasma finds the
notification's icon and name only through a desktop file of that
name.

## Arch Linux (`aur/`)

Two recipes, one per AUR package; both build the release tarball of
the tag `v<pkgver>`:

* `aur/audiovek-gui/PKGBUILD`: the window. It does not use the
  command line tool and does not depend on it.
* `aur/audiovek-cli/PKGBUILD`: the command line tool alone,
  `/usr/bin/audiovek`. It needs neither GTK nor
  libadwaita.

From the recipe's folder:

```bash
makepkg -si
```

The recipes here keep `sha256sums=('SKIP')`, because the tarball
exists only after the tag; the release PR only sets `pkgver`. The
release workflow ends by calling the `packages` workflow, which runs
`aur/publish-aur.sh` for each recipe of the tag: it pins the
tarball's checksum (`updpkgsums`), writes `.SRCINFO`, builds and
tests the package, and pushes both files to the AUR as
`Update to <pkgver>-<pkgrel>`. The commit is signed with the SSH key
that pushes it, the `AUR_SSH_PRIVATE_KEY` secret of the `release`
environment: a key added to the AUR account for this workflow alone,
so it can be revoked on its own. To publish a released tag again,
run the workflow by hand (Actions → packages → Run workflow); it
skips a package whose files the AUR already has.

## Debian and Ubuntu (`cargo deb`)

The configuration is the `[package.metadata.deb]` table of
`crates/audiovek-gui/Cargo.toml`. Build it with:

```bash
packaging/debian/build-deb.sh
# → target/debian/audiovek_<version>-1_amd64.deb
sudo apt install ./target/debian/audiovek_*.deb
```

The script installs the pinned `cargo-deb` if needed, builds both
binaries and packs them. CI builds the package on every pull request
(job `deb`), and the release workflow attaches it to the GitHub
Release.

Build it on the oldest release it should install on (Ubuntu 26.04):
`$auto` takes the library versions from the build system.

## Fedora (`rpm/`)

One spec, `rpm/audiovek.spec`, builds the release tarball of the
tag `v<Version>` into two packages, split like the AUR ones:

* `audiovek-gui`: the window, with the files listed above.
* `audiovek-cli`: the command line tool alone.

Fedora 44 is the first release with the GTK and libadwaita the spec
asks for; the code itself builds with those of Fedora 43. Cargo
downloads the crates while building, so the build needs network access.
Build it in a Fedora 44 container:

```bash
podman run --rm -it -v "$PWD/packaging/rpm:/work:Z" \
    registry.fedoraproject.org/fedora:44 bash
dnf -y install rpm-build rpmdevtools dnf-plugins-core
cd /work && rpmdev-setuptree
spectool -g -R audiovek.spec
dnf -y builddep audiovek.spec
rpmbuild -ba audiovek.spec
# → ~/rpmbuild/RPMS/x86_64/audiovek-{gui,cli}-<version>-1.fc44.x86_64.rpm
```

The COPR project is `airvzxf/audiovek`, with the `fedora-44` and
`fedora-45` chroots for `x86_64` and `aarch64`. It needs "Enable
internet access during builds". Its package `audiovek` builds from a
clone of `main` (source type SCM, method `make_srpm`): COPR runs
`.copr/Makefile`, which downloads the tarball the spec names and
makes the source package.

The `packages` workflow, called at the end of the release workflow,
starts that build through the project's custom webhook, the
`COPR_WEBHOOK_URL` secret of the `release` environment
(`https://copr.fedorainfracloud.org/webhooks/custom/<id>/<uuid>/audiovek/`,
from the project's Settings → Integrations), and waits for its
result. The URL does not expire. It checks first that the spec on
`main` still carries the released version, and skips a version COPR
has already built. By hand: `copr-cli build-package audiovek --name
audiovek`.

On each release, set `Version`, reset `Release` to 1 and add a
`%changelog` entry.

## Flatpak (`flatpak/`)

`flatpak/io.github.airvzxf.audiovek.yml` builds the
window from this checkout on the GNOME 51 runtime. It brings its own
GTK, so it does not depend on the one of the distribution. Cargo
downloads the crates while building. Build a bundle and open it with:

```bash
packaging/flatpak/build-flatpak.sh
# → target/flatpak/audiovek-devel-<version>-x86_64.flatpak
flatpak install --user ./target/flatpak/audiovek-devel-*.flatpak
flatpak run io.github.airvzxf.audiovek.Devel
```

The script needs `flatpak` and `flatpak-builder` (or the Flatpak
`org.flatpak.Builder`). It is not on Flathub.

What it makes depends on the signing key:

* Without a key, as above: "AudioVek (Devel)". It does not update
  itself, so it has its own application id,
  `io.github.airvzxf.audiovek.Devel`. It installs beside a release, with
  its own settings and its own entry in the menu, and both can be open at
  once. Its header bar has stripes.
* With a key: the bundle and the repository of a release, with the id
  `io.github.airvzxf.audiovek`. See "The Flatpak repository" below.

`flatpak/devel-bundle.sh` makes "AudioVek (Devel)" from the last build
in `target/flatpak/build`, without compiling again. `build-flatpak.sh`
calls it when there is no key. `flatpak info
io.github.airvzxf.audiovek.Devel` shows what the build was made from as
"Subject": the version and the commit, or the text in `DEVEL_SUBJECT`.

### The Flatpak repository

Each release publishes a signed Flatpak repository on GitHub Pages,
<https://airvzxf.github.io/audiovek/>, which holds only that release.
Users add it once, through `io.github.airvzxf.audiovek.flatpakref` or
`audiovek.flatpakrepo`, and `flatpak update` installs every later
release; Flatpak downloads only the files that changed.

With `GPG_KEY_ID` (and `GPG_HOMEDIR`) set, `build-flatpak.sh` signs the
repository and writes the site to `target/flatpak/site/`, for the
address in `SITE_URL` (default the one above). The bundle then carries
that address and the public key, so it updates from the repository too.

* The key: OpenPGP ed25519, `4C5D 19F6 5ACD D919 F21E  8FE0 6505 C460
  BF3E B326`, "AudioVek Flatpak repository", no expiry. Its public half
  is `flatpak/audiovek-flatpak.asc`; its private half is the
  `FLATPAK_GPG_PRIVATE_KEY` secret of the `release` environment, and
  the maintainer keeps a backup. The release fails if the secret is
  another key. A new key breaks updates: every user would have to add
  the repository again.
* The release: the `flatpak` job of `release.yml` builds and signs the
  bundle and the repository; the `pages` job deploys the repository
  after the GitHub Release exists. GitHub Pages publishes from GitHub
  Actions, and the `github-pages` environment allows `v*` tags.
* CI: the `flatpak` job of `ci.yml` signs with a throwaway key, serves
  the site on the runner and runs `flatpak/test-flatpak.sh`: install
  from the `.flatpakref`, install the bundle, then publish a new commit
  in a new repository, as a release does, and update the bundle to it.
  Last, it installs "AudioVek (Devel)" beside it and checks both. The job
  then uploads that one, so that a pull request can be tried without
  building it: see
  [`CONTRIBUTING.md`](../CONTRIBUTING.md#try-a-pull-request-without-building-it).

The sandbox cannot see `mpris-proxy` or restart WirePlumber, so the
window hides the `mpris-proxy` notice and the button that sets
44.1 kHz.

## Check the metadata

```bash
appstreamcli validate --no-net \
    packaging/linux/metainfo/io.github.airvzxf.audiovek.metainfo.xml
desktop-file-validate packaging/linux/desktop/audiovek-gui.desktop
```
