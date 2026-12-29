# Contributing

❤ Contributions of this project are always welcome!

Follow this simple steps to start the adventure:

- [Create a GitHub issue first][new-issue] for new features, changes, bugs,
  doubts, questions or issues.

- Do you want to get your hands dirty? Fork the main branch of the project,
  create a new branch, hack your changes and create a pull request.
    - [Fork a repo][fork-a-repo].
    - [Make a pull request][about-pull-requests].
    - [General information][contribute-github].

- Check the [developer notes][development-notes] to get more familiar with the
  project idea, and structure.

- Optional, we can have a Google meeting to discuss the changes, also we can
  share the screen.

## Translating the GUI

The graphical interface (`crates/audiovek-gui`) uses [Fluent][fluent].
Each language is one file in `crates/audiovek-gui/locales/`, named
after its language code: `en.ftl` (English, the source language and the
fallback), `es.ftl` (Spanish). The GUI follows the desktop language
(`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`) and shows English for
anything a translation lacks.

To add a language, for example French:

1. Copy `en.ftl` to `fr.ftl` (`pt-BR.ftl` for a regional variant).
2. Translate the text after each `=`. Keep the message ids (left of
   the `=`), the `{ $name }` arguments, and the brand names (Bose,
   Bose Connect, BlueZ, RFCOMM) as they are.
3. Run `cargo test -p audiovek-gui`: it fails if a file does not
   parse or does not have exactly the messages of `en.ftl`.
4. Check it in the window: `LC_ALL=fr_FR.UTF-8 cargo run -p
   audiovek-gui`. Without a Bose device, add
   `AUDIOVEK_GUI_SIMULATOR=1` to see every setting.

No code change is needed: the build embeds every `.ftl` file it finds.
When you add or change a message in the code, add it to `en.ftl` and
to every other locale (in English if you cannot translate it); the
same test points out what is missing.

## Versioning and releases

- Version nomenclature `v1.2.20210809.9ee26d8`, this is the description for
  each `vMajorVersion.MinorVersion.Date.CommitID`.
- Each developer works on his own fork.
- Create a merge request directly to `main` branch.
- If this project grows, I'll create the branches `dev` -> `beta` ->
  `main`.

## Contact

It will be a good idea to create a Slack channel or use other platform, but
this project is very small. My personal email is `israel.alberto.rv@gmail.com`.

## Build the application

Build and test with a local Rust toolchain, as described in the
"Build and Installation" section of the [README][readme-build]. The
pull request checks run the same commands.

### Build the window

The window (`crates/audiovek-gui`) needs GTK 4.14, libadwaita 1.5 and
Rust 1.92, or newer. To work only on the library and the command line
tool, none of this is needed: add `--exclude audiovek-gui` to the
`cargo` commands with `--workspace`.

| Distribution | Packages |
| --- | --- |
| Arch Linux, CachyOS, Manjaro | `sudo pacman -S --needed base-devel git rust gtk4 libadwaita` |
| Debian 13, Ubuntu 24.04, Linux Mint 22, or newer | `sudo apt install build-essential git pkg-config libgtk-4-dev libadwaita-1-dev librsvg2-common` |
| Fedora 43 or newer | `sudo dnf install gcc git cargo clippy rustfmt gtk4-devel libadwaita-devel` |
| openSUSE Tumbleweed | `sudo zypper install gcc git cargo gtk4-devel libadwaita-devel glycin-loaders` |

- The Rust of Debian 13, Ubuntu 24.04 and Linux Mint 22 is too old. Use
  their package of rustup: `sudo apt install rustup`, then
  `rustup default stable`. Ubuntu 26.04 has a new enough Rust:
  `sudo apt install cargo rust-clippy rustfmt`. On any distribution you
  can use [rustup][rustup] instead of its package of Rust.
- Without `librsvg2-common` (`glycin-loaders` on openSUSE), five tests
  fail with "Unrecognized image file format".

Build it, test it and open it:

```bash
cargo build -p audiovek-gui --locked
cargo test -p audiovek-gui --all-targets --locked
AUDIOVEK_GUI_SIMULATOR=qc-ultra cargo run -p audiovek-gui
```

The last command opens the window with simulated headphones: no Bose
device is needed. There are [more simulated devices][simulators]. Close
an installed AudioVek first: both have the same application id, so the
new one would only bring the open window to the front.

New code has to stay within these versions: the compiler does not see
newer functions of GTK and libadwaita, and CI checks the window with
GTK 4.14, libadwaita 1.5 and Rust 1.92.

#### On an older system

Debian 12 and Ubuntu 22.04 have an older GTK. Build inside the GNOME SDK
from Flathub. Flatpak has to be installed first
(`sudo apt install flatpak`):

```bash
flatpak remote-add --user --if-not-exists flathub \
  https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.gnome.Sdk//51 \
  org.freedesktop.Sdk.Extension.rust-stable//26.08
flatpak run --filesystem="$PWD" --share=network \
  --env=GLYCIN_DISABLE_SANDBOX=i-know-the-risks \
  --command=sh org.gnome.Sdk//51 -c '
  . /usr/lib/sdk/rust-stable/enable.sh
  export CARGO_HOME="$PWD/target/flatpak-dev/cargo"
  export CARGO_TARGET_DIR="$PWD/target/flatpak-dev"
  cargo test -p audiovek-gui --all-targets --locked'
```

`GLYCIN_DISABLE_SANDBOX` is for glycin, the library that draws SVG
pictures there. It starts a second sandbox for each picture, and Flatpak
refuses that to an SDK, which is not an application: without the
variable, five tests fail. With exactly that value, glycin draws without
the second sandbox. That is fine here: the pictures are AudioVek's own
icon and those of the SDK, and everything still runs inside the sandbox
of the SDK. It is only for these commands: do not set it on the whole
system, where glycin also opens pictures that come from others.

To open the window with simulated headphones, without building a
Flatpak:

```bash
flatpak run --filesystem="$PWD" --share=network --share=ipc \
  --socket=wayland --socket=fallback-x11 --device=dri \
  --own-name=io.github.airvzxf.audiovek \
  --env=GLYCIN_DISABLE_SANDBOX=i-know-the-risks \
  --env=AUDIOVEK_GUI_SIMULATOR=qc-ultra --command=sh org.gnome.Sdk//51 -c '
  . /usr/lib/sdk/rust-stable/enable.sh
  export CARGO_HOME="$PWD/target/flatpak-dev/cargo"
  export CARGO_TARGET_DIR="$PWD/target/flatpak-dev"
  cargo run -p audiovek-gui --locked'
```

Without `--own-name` the window ends with "Failed to register", because
the sandbox does not let it take its name on the session bus. The tray
icon and the notifications draw the same icon as the tests, so this
command has `GLYCIN_DISABLE_SANDBOX` too.

That command has no access to Bluetooth. To install the window of your
branch and use it with a real device, `packaging/flatpak/build-flatpak.sh`
makes a Flatpak of it, "AudioVek (Devel)". It installs beside a released
AudioVek and does not take its place. With a signing key the script makes
the Flatpak of a release instead: see "Flatpak" in
[`packaging/README.md`][packaging-flatpak].

#### Try a pull request without building it

CI makes a Flatpak of the window for each pull request, and for each
change of `main`. It is "AudioVek (Devel)": it installs beside a released
AudioVek, and both can be open at the same time. The stripes in its header
bar tell them apart.

**Warning:** this is the code of the pull request, and it has access to
Bluetooth, the network, the audio and the folder of the session count. The
pull request can also change the permissions of the Flatpak, how it is
built and what its "Subject" says. Read the whole diff before you install
it, also `packaging/` and `.github/`, above all when it comes from a fork.

1. Download it. Among the checks of the pull request, open "T2 · Flatpak
   bundle and repository" and then "Summary", at the left. For the Flatpak
   of `main`, open its last run in the [list of CI runs][ci-runs].
   `audiovek-devel-flatpak` is under "Artifacts", at the end of that page,
   for 30 days. It is a ZIP file: unpack it in a new folder,
   `audiovek-devel-<run>`. You need a GitHub account.

   Or use the [GitHub command line tool][github-cli]. `<run>` is the
   number after `/runs/` in the address of that page, which also has these
   commands with the number in place:

   ```bash
   gh run download <run> -R airvzxf/audiovek -n audiovek-devel-flatpak -D audiovek-devel-<run>
   ```

2. Install it. The Flatpak of another pull request replaces the one you
   had. If it is the very same Flatpak, the command ends with "already
   installed", and that is fine:

   ```bash
   flatpak install --user ./audiovek-devel-<run>/audiovek-devel-*.flatpak
   ```

3. Check what it was built from. "Subject" has the pull request and the
   commit:

   ```bash
   flatpak info io.github.airvzxf.audiovek.Devel
   ```

4. Open it, from the menu or with the first command. The second one opens
   it with simulated headphones, so no Bose device is needed. Close
   AudioVek (Devel) before it: with the window already open, that command
   only brings it to the front, without the simulator.

   ```bash
   flatpak run io.github.airvzxf.audiovek.Devel
   flatpak run --env=AUDIOVEK_GUI_SIMULATOR=qc-ultra io.github.airvzxf.audiovek.Devel
   ```

5. Remove it, with its settings:

   ```bash
   flatpak uninstall --user --delete-data io.github.airvzxf.audiovek.Devel
   ```

Good to know:

- It is only for x86_64 computers.
- It does not update itself. For a newer version, download it again.
- It has its own settings. The session count of the SoundLink Color II is
  the same one that the other AudioVek programs use, on purpose: the
  speaker counts the sessions of all of them.
- Only one program at a time can talk to a device. Close the released
  AudioVek, or disconnect the device there, before you connect here.

### Build with Docker

The `build` stage of the `Dockerfile` has the Rust toolchain and the
BlueZ headers, so it can run the checks without installing Rust. It
covers the library and the command line tool; the window is left out,
because the image does not install the development files of GTK.

```bash
docker build --target build -t audiovek-build .

docker run --rm --user "$(id -u):$(id -g)" \
  -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/src/target/docker \
  audiovek-build \
  cargo test --workspace --exclude audiovek-gui --all-targets --locked
```

`CARGO_TARGET_DIR` keeps the container's build apart from the host's
`target/`. With rootless Podman, replace `--user "$(id -u):$(id -g)"`
with `--userns=keep-id` (on SELinux hosts, also mount with
`-v "$PWD":/src:Z`).

To build only the release files, see "Docker" in the
[README][readme-build].

[new-issue]: https://github.com/airvzxf/audiovek/issues/new

[fork-a-repo]: https://help.github.com/articles/fork-a-repo/

[about-pull-requests]: https://help.github.com/articles/about-pull-requests/

[contribute-github]: https://docs.github.com/en/github/collaborating-with-pull-requests

[development-notes]: ./DEVELOPMENT.md

[fluent]: https://projectfluent.org/

[readme-build]: ./README.md#build-and-installation

[rustup]: https://rustup.rs/

[github-cli]: https://cli.github.com/

[ci-runs]: https://github.com/airvzxf/audiovek/actions/workflows/ci.yml

[simulators]: ./crates/audiovek-gui/README.md#simulated-device-developers-only

[packaging-flatpak]: ./packaging/README.md#flatpak-flatpak
