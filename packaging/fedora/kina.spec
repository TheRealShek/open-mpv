%global debug_package %{nil}

Name:           kina
Version:        1.2.0
Release:        1%{?dist}
Summary:        Fast, distraction-free local photo and video viewer
License:        MIT AND Apache-2.0 AND Apache-2.0 WITH LLVM-exception AND ISC AND MPL-2.0 AND Unicode-3.0
URL:            https://github.com/TheRealShek/kina
Source0:        %{name}-%{version}.tar.gz
Provides:       open-mpv = %{version}-%{release}
Obsoletes:      open-mpv < 1.2.0
ExclusiveArch:  x86_64

BuildRequires:  ImageMagick
BuildRequires:  ShellCheck
BuildRequires:  appstream
BuildRequires:  cargo
BuildRequires:  dbus-daemon
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  glycin-devel >= 2.1
BuildRequires:  gstreamer1-devel
BuildRequires:  gtk4-devel >= 4.22
BuildRequires:  rust
BuildRequires:  wayland-devel
Requires:       glycin-loaders >= 2.1
Requires:       gstreamer1-plugin-gtk4
Requires:       gstreamer1-plugins-base
Requires:       gtk4 >= 4.22
Recommends:     gstreamer1-plugin-libav
# Supplies the Intel QSV decoders preferred by the target playback path.
Recommends:     gstreamer1-plugins-bad-free
# Supplies scaletempo for pitch-preserving playback speed.
Recommends:     gstreamer1-plugins-good

%description
Kina is a fast, distraction-free photo and video viewer for Linux. Open a local
file and browse its folder in one window, with no imports, library, tracking,
or network access. This RPM is packaged and tested for Fedora Workstation
(GNOME on Wayland, x86-64).

%prep
%autosetup

%build
RUSTFLAGS="${RUSTFLAGS} -Cdebuginfo=0 -Cstrip=symbols" cargo build --release --frozen --offline

%install
./install.sh --no-build --prefix %{_prefix} --destdir %{buildroot}
set +x
for crate_dir in vendor/*; do
    crate_name=$(basename "$crate_dir")
    for license_file in "$crate_dir"/LICENSE* "$crate_dir"/COPYING* \
        "$crate_dir"/NOTICE* "$crate_dir"/UNLICENSE*; do
        [ -f "$license_file" ] || continue
        # These crates offer MPL-2.0 or LGPL-2.1-or-later. This package uses
        # their MPL-2.0 option, matching the License tag above.
        case $(basename "$license_file") in
            *LGPL*) continue ;;
        esac
        install -D -m 644 "$license_file" \
            "%{buildroot}%{_licensedir}/kina/dependencies/${crate_name}/$(basename "$license_file")"
    done
done
set -x

%check
shellcheck -x install.sh uninstall.sh packaging/source-ownership.sh
sh -n install.sh uninstall.sh
desktop-file-validate data/io.github.TheRealShek.Kina.desktop
appstreamcli validate --no-net data/io.github.TheRealShek.Kina.metainfo.xml
install -d -m 700 %{_builddir}/kina-runtime
# Match %%build so Cargo can reuse the vendored release dependencies.
RUSTFLAGS="${RUSTFLAGS} -Cdebuginfo=0 -Cstrip=symbols" \
XDG_RUNTIME_DIR=%{_builddir}/kina-runtime \
    dbus-run-session -- cargo test --release --frozen --offline

%files
%license %{_licensedir}/kina
%doc README.md
%{_bindir}/kina
%{_bindir}/open-mpv
%{_datadir}/applications/io.github.TheRealShek.OpenMpv.desktop
%{_datadir}/applications/io.github.TheRealShek.Kina.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.TheRealShek.Kina.svg
%{_datadir}/icons/hicolor/*/apps/io.github.TheRealShek.Kina.png
%{_datadir}/metainfo/io.github.TheRealShek.Kina.metainfo.xml

%changelog
* Sun Dec 20 2026 therealshek <TheRealShek@users.noreply.github.com> - 1.2.0-1
- Rebrand open-mpv to Kina with legacy migration support

* Sat Dec 19 2026 therealshek <TheRealShek@users.noreply.github.com> - 1.1.0-1
- More accessible controls, safer file operations and more reliable playback

* Thu Oct 15 2026 therealshek <TheRealShek@users.noreply.github.com> - 1.0.1-1
- Consistent monochrome Lucide controls across desktop themes

* Sun Sep 27 2026 therealshek <TheRealShek@users.noreply.github.com> - 1.0.0-1
- Viewer stability fixes and experimental Arch packaging

* Mon Sep 14 2026 therealshek <TheRealShek@users.noreply.github.com> - 0.1.4-1
- UI and Performance Improvements

* Wed Sep 09 2026 therealshek <TheRealShek@users.noreply.github.com> - 0.1.3-1
- Fix image loading flicker and update dependencies

* Tue Sep 01 2026 therealshek <TheRealShek@users.noreply.github.com> - 0.1.2-1
- Add audio-track selection and improve navigation and playback reliability

* Fri Aug 21 2026 therealshek <TheRealShek@users.noreply.github.com> - 0.1.1-1
- Publish the first installable GitHub Release RPM

* Thu Aug 20 2026 therealshek <TheRealShek@users.noreply.github.com> - 0.1.0-1
- First packaged release
