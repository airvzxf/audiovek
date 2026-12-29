# Builds the release tarball of the tag v<Version> into two packages,
# like the AUR recipes:
#   - audiovek-gui: the GTK 4 + libadwaita window
#   - audiovek-cli: the command line tool, without GTK
#
# Cargo downloads the crates in %%prep, so the build needs network
# access (on COPR: enable "internet access during builds").
#
# Test locally: `spectool -g -R audiovek.spec` and
# `rpmbuild -ba audiovek.spec`.

Name:           audiovek
Version:        0.19.1
Release:        1%{?dist}
Summary:        Control Bose Bluetooth headphones and speakers
License:        AGPL-3.0-or-later
URL:            https://github.com/airvzxf/audiovek
Source0:        %{url}/archive/refs/tags/v%{version}/audiovek-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo >= 1.95
BuildRequires:  rust >= 1.95
BuildRequires:  gcc
BuildRequires:  pkgconfig(gtk4) >= 4.22
BuildRequires:  pkgconfig(libadwaita-1) >= 1.9
BuildRequires:  pkgconfig(glib-2.0) >= 2.88
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib

# The release profile has no debug info, so there is no debuginfo
# package; Cargo strips the binaries instead.
%global debug_package %{nil}

%description
Control Bose Bluetooth headphones and speakers on Linux: noise
control, volume, paired devices, party mode and more.

%package gui
# The packages were called bose-connect-gui up to 0.10.0.
Obsoletes:      bose-connect-gui < 0.11.0
Provides:       bose-connect-gui = %{version}-%{release}
Summary:        Control Bose Bluetooth headphones and speakers (GTK 4 window)
Requires:       bluez
Requires:       hicolor-icon-theme
Recommends:     pulseaudio-utils
Recommends:     wireplumber

%description gui
The window of AudioVek, built with GTK 4. It does not
need the command line tool.

%package cli
# The packages were called bose-connect-cli up to 0.10.0.
Obsoletes:      bose-connect-cli < 0.11.0
Provides:       bose-connect-cli = %{version}-%{release}
Summary:        Control Bose Bluetooth headphones and speakers from the command line
Requires:       bluez

%description cli
The command line tool of AudioVek,
audiovek. It does not need GTK.

%prep
%autosetup -n audiovek-%{version}
cargo fetch --locked

%build
export CARGO_TARGET_DIR=target
export CARGO_PROFILE_RELEASE_STRIP=symbols
cargo build --frozen --release -p audiovek-gui -p audiovek-cli

%install
linux=packaging/linux
install -Dm755 target/release/audiovek-gui -t %{buildroot}%{_bindir}/
install -Dm755 target/release/audiovek -t %{buildroot}%{_bindir}/
install -Dm644 ${linux}/desktop/audiovek-gui.desktop \
    %{buildroot}%{_datadir}/applications/io.github.airvzxf.audiovek.desktop
install -Dm644 ${linux}/metainfo/io.github.airvzxf.audiovek.metainfo.xml \
    %{buildroot}%{_metainfodir}/io.github.airvzxf.audiovek.metainfo.xml
install -Dm644 ${linux}/icons/hicolor/scalable/apps/audiovek-gui.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.airvzxf.audiovek.svg
install -Dm644 ${linux}/icons/hicolor/symbolic/apps/audiovek-gui.svg \
    %{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/io.github.airvzxf.audiovek-symbolic.svg
install -Dm644 ${linux}/bash-completion/audiovek-gui \
    %{buildroot}%{_datadir}/bash-completion/completions/audiovek-gui

%check
export CARGO_TARGET_DIR=target
export CARGO_PROFILE_RELEASE_STRIP=symbols
cargo test --frozen --release -p audiovek -p audiovek-gui -p audiovek-cli
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.airvzxf.audiovek.desktop
appstream-util validate-relax --nonet \
    %{buildroot}%{_metainfodir}/io.github.airvzxf.audiovek.metainfo.xml

%files gui
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/audiovek-gui
%{_datadir}/applications/io.github.airvzxf.audiovek.desktop
%{_metainfodir}/io.github.airvzxf.audiovek.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.airvzxf.audiovek.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.airvzxf.audiovek-symbolic.svg
%{_datadir}/bash-completion/completions/audiovek-gui

%files cli
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/audiovek

%changelog
* Tue Dec 29 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.19.1-1
- Version 0.19.1: noise cancelling button of the QC35 II shown at once in the GUI, volume row that stays in place, no party mode on the QC35 II, no active source read as none.

* Mon Dec 28 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.19.0-1
- Version 0.19.0: QuietComfort Headphones (2nd Gen), favourite audio modes, profiles and quiet mode in the GUI, SoundLink Color II joins in the session count, tray icon fixes, zbus security fix.

* Mon Dec 21 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.18.0-1
- Version 0.18.0: experimental Windows transport in the library and the CLI, in-memory test transport in the library. Nothing changes on Linux.

* Fri Dec 18 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.17.0-1
- Version 0.17.0: SoundLink Color II session count in the CLI and the GUI, make install uses the application id.

* Fri Dec 11 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.16.0-1
- Version 0.16.0: library BoseError non-exhaustive, active_device deprecated.

* Fri Dec 11 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.15.2-1
- Version 0.15.2: a connection fails at once when retrying cannot help, busy channel error.

* Fri Dec 11 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.15.1-1
- Version 0.15.1: QC Ultra active source when none played, media key names in the CLI.

* Fri Dec 11 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.15.0-1
- Version 0.15.0: CLI pause on the QC35 II and SoundLink Color II, quick clear error for a device that is off.

* Thu Dec 10 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.14.0-1
- Version 0.14.0: QC Ultra play and pause by the source's state, GUI clicks after a redraw.

* Wed Dec 09 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.13.0-1
- Version 0.13.0: QC35 II Action button, GUI shortcut row, signed Flatpak repository.

* Mon Dec 07 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.12.2-1
- Version 0.12.2: drop chrono (RUSTSEC-2026-0543), refresh dependencies.

* Mon Dec 07 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.12.1-1
- Version 0.12.1: serde_json 1.0.157 (RUSTSEC-2026-0649).

* Mon Dec 07 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.12.0-1
- Version 0.12.0: swap left and right of two SoundLink Color II in stereo.

* Sun Dec 06 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.11.1-1
- Version 0.11.1: valid AppStream metadata.

* Sat Dec 05 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.11.0-1
- Version 0.11.0: the project is now called AudioVek.

* Fri Dec 04 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.10.0-1
- Version 0.10.0.

* Wed Dec 02 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.9.0-1
- Version 0.9.0.

* Sat Nov 28 2026 Israel Roldan <israel.alberto.rv@gmail.com> - 0.8.0-1
- First RPM package: audiovek-gui and audiovek-cli.
