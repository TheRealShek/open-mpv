# Distribution and releases

Kina ships as a native Fedora 44 x86-64 RPM hosted on GitHub Releases, plus an
experimental local Arch package recipe. It doesn't include an in-app updater and
never changes default file associations on install.

## Application ID and legacy migration

The permanent application ID is `io.github.TheRealShek.Kina`. Desktop entry,
icon, AppStream metadata, and D-Bus single-instance identity all use it.

Kina replaces `open-mpv`. A hidden `io.github.TheRealShek.OpenMpv.desktop` entry
and an `open-mpv` symlink route legacy associations and commands to `kina`.
Close any running old build before upgrading because its D-Bus ID is different.
Fedora packages obsolete `open-mpv`, and the Arch recipe declares a replacement
and conflict. To roll back across the rename, remove Kina and reinstall the old
`open-mpv` package.

## Packaging overview

- **Fedora 44 x86-64 (official):** Every release uploads
  `kina-fedora44-x86_64.rpm`, so `releases/latest/download/kina-fedora44-x86_64.rpm`
  stays stable across versions. Because GitHub Releases isn't a DNF repo,
  users update by re-running `sudo dnf install <url>`.
- **Arch Linux / Omarchy x86-64 (experimental):** Local `makepkg` recipe in
  [`packaging/arch/PKGBUILD`](../packaging/arch/PKGBUILD).
- **Copr / Flatpak:** Deferred until update discovery or cross-distro demand
  justifies the maintenance and sandbox validation.

Required runtime stack: GTK 4.22, Glycin and its loaders, GStreamer with
`gtk4paintablesink`, and Wayland client libraries for native idle inhibition.
Keep `data/icons/LICENSE.lucide` embedded in the binary and installed with
package licenses (see [data/icons/README.md](../data/icons/README.md)).

## Arch Linux and Omarchy

The local recipe in [`packaging/arch/PKGBUILD`](../packaging/arch/PKGBUILD)
builds a snapshot of this checkout. It isn't on the AUR, and Fedora stays the
reference environment for full support claims.

On an up-to-date Arch system with a stable Rust toolchain (either `rust` or
rustup, don't mix them), build from a temporary directory so generated files
stay outside the checkout:

```sh
sudo pacman -S --needed base-devel
build=$(mktemp -d)
cp packaging/arch/PKGBUILD "$build/"
tar --transform='s,^,kina-1.2.0/,' -czf "$build/kina-1.2.0.tar.gz" \
    Cargo.toml Cargo.lock build.rs src data docs LICENSE README.md install.sh
cd "$build"
export KINA_SOURCE_SHA256=$(sha256sum kina-1.2.0.tar.gz | cut -d' ' -f1)
makepkg --syncdeps
sudo pacman -U ./kina-1.2.0-1-x86_64.pkg.tar.zst
```

Run `makepkg` as your normal user, not root, because the test suite uses GIO
trash and ImageMagick.

Key runtime packages: `gst-plugin-gtk4`, `gst-plugins-good`, `gst-libav`,
`glycin`, and `libheif` (for HEIF/AVIF). Extra codecs and hardware decoders
come from `gst-plugins-bad` and `gst-plugins-ugly`. Verify video display
support with:

```sh
gst-inspect-1.0 gtk4paintablesink
```

For updates, create a fresh archive and rebuild (`pacman -Syu` won't see local
packages). Remove with `sudo pacman -R kina`. Do not use `uninstall.sh` on
pacman-owned files.

To check Wayland idle inhibition on Hyprland with no other Kina instance
running (`ffmpeg`, `hyprctl`, and `wtype` required):

```sh
python3 packaging/arch/check-idle.py target/release/kina
```

## Migrate a source installation to RPM

A source install in `~/.local` can shadow the RPM through both `PATH` and the
per-user desktop launcher. Check first:

```sh
type -a kina
command -v kina
rg '^Exec=' ~/.local/share/applications/io.github.TheRealShek.Kina.desktop
```

Also check `${XDG_DATA_HOME:-$HOME/.local/share}/applications` for custom XDG
paths, plus `io.github.TheRealShek.OpenMpv.desktop` and
`dev.thakur.OpenMpv.desktop` from older installs.

1. Close Kina completely, then remove the known source install with its real
   prefix:

   ```sh
   ./uninstall.sh --prefix "$HOME/.local"
   ```

   Source scripts preflight destinations and refuse RPM-owned paths. For
   staged packaging builds, use
   `install.sh --no-build --prefix /usr --destdir <buildroot>`.

2. Install the RPM:

   ```sh
   sudo dnf install https://github.com/TheRealShek/kina/releases/latest/download/kina-fedora44-x86_64.rpm
   ```

3. Open a fresh shell (or run `rehash` in zsh) and verify:

   ```sh
   command -v kina
   rpm -qf "$(command -v kina)"
   rpm -V kina
   rg '^Exec=' /usr/share/applications/io.github.TheRealShek.Kina.desktop
   ```

   `command -v kina` should resolve to `/usr/bin/kina`, owned by `kina`.

4. Launch from GNOME and check `readlink /proc/$(pgrep -n -x kina)/exe` points
   to `/usr/bin/kina`.

## Release workflow

Versions match across `Cargo.toml`, the signed tag (`vX.Y.Z`), the RPM spec,
and AppStream metadata.

```text
Prepare release workflow -> PR updates version metadata -> merge to main
  -> approve release-signing environment -> signed tag pushed
  -> Package signed release workflow -> Fedora CI + RPM build -> GitHub draft
  -> manual verification + publish
```

Source checks and the clean Fedora 44 RPM build run in parallel on the
verified commit. Source checks run the default test profile with debug
assertions. The RPM builds offline with a fresh Cargo home and tests the
release profile so it can reuse the vendored dependencies it just compiled.

Both jobs must pass before the draft job rechecks the tag and the tested RPM
checksum. Workflow artifacts expire after one day. If a handoff expires,
rerun packaging for the signed tag. Draft assets are independent of that
retention period.

### Cut a new release

1. Run **Actions > Prepare release > Run workflow** on `main` with the new
   version (for example `1.2.1`) and a short single-line description. Leave
   `pr` empty.
2. Open the created PR, click **Approve workflows to run** if GitHub prompts,
   wait for checks, and merge normally.
3. After merge, approve the `release-signing` environment on the signing run.
   The job validates the merged metadata against `.github/release-request.json`
   and signs that exact commit.
4. When **Package signed release** finishes, download `kina-fedora44-x86_64.rpm`
   and `SHA256SUMS` from the draft into a fresh directory and verify:

   ```sh
   sha256sum -c SHA256SUMS
   ```

5. Test the downloaded RPM in GNOME/Wayland (or explicitly approve skipping
   personal testing), finish the draft notes, and publish manually.

Only one release preparation can be active at a time. To retry a denied or
failed signing run after merge, rerun **Prepare release** with only the merged
`pr` number. To retry packaging for an existing signed tag, run
**Actions > Package signed release > Run workflow** with that tag.

### Signing key setup and recovery

The `release-signing` environment requires owner approval, allows only `main`,
and holds:

- Secret `RELEASE_SIGNING_KEY`: dedicated unattended release-only OpenPGP
  private key (never committed).
- Variables `RELEASE_SIGNING_FINGERPRINT` (40-char uppercase primary
  fingerprint) and `RELEASE_SIGNING_EMAIL` (verified on GitHub).

Its public half is [`.github/release-signing.asc`](../.github/release-signing.asc)
and must stay registered under GitHub **Settings > SSH and GPG keys**. When
rotating or revoking the key, replace the secret, fingerprint, email, and
committed public file together while no signing job is active. Never move or
delete a published tag.

### Retrying partial uploads

Packaging is serialized per tag and refuses published releases. Retries keep
edited draft notes and verify existing assets against `release-source.json` and
`SHA256SUMS`. No upload overwrites an existing asset. If a partial upload stops
the run while the release is still a draft, either restore the matching asset
set from the failed run or remove all three preparation assets
(`release-source.json`, RPM, `SHA256SUMS`) and retry.

### Verify a published release

Release immutability is enabled on the repository. Never delete and republish
a version to fix a bad binary. Cut a new version instead. After publishing:

```sh
tag=v1.2.0
gh release verify "$tag" --repo TheRealShek/kina
gh release verify-asset "$tag" kina-fedora44-x86_64.rpm --repo TheRealShek/kina
gh release verify-asset "$tag" SHA256SUMS --repo TheRealShek/kina
```

Also confirm the latest download URL matches the approved RPM:

```sh
curl --fail --location --output latest.rpm \
  https://github.com/TheRealShek/kina/releases/latest/download/kina-fedora44-x86_64.rpm
cmp kina-fedora44-x86_64.rpm latest.rpm
```

## Diagnostic builds

Release binaries and RPMs are stripped and ship without debuginfo packages.
To reproduce a panic or crash with symbols, build the `diagnostic` Cargo
profile from the matching revision and keep that exact binary with the logs.
See [Troubleshooting](TROUBLESHOOTING.md#unexpected-crashes) for commands.
