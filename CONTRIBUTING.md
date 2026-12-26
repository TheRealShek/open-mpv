# Contributing to Kina

Kina is a fast, minimal photo and video viewer for Linux on Wayland, written
in Rust with GTK4, Glycin, GStreamer, and GIO. The reference RPM target is
Fedora Workstation (GNOME on Wayland, x86-64). Arch and Omarchy on Hyprland
have an experimental local package recipe.

Before changing behavior, check the safety rules and limits below. For
packaging and releases, see [docs/DISTRIBUTION.md](docs/DISTRIBUTION.md).

## Scope and boundaries

Images and videos are equally central. The app owns one window, stays offline,
and has no media library, database, or private on-disk cache. Source files
change only on explicit Trash, Undo, or Rotate Save actions.

The current priority is keeping the Viewer solid before building an Explorer
grid. Image Edit mode comes later. Video editing, frame stepping, slideshows,
network playback, X11 support, and Flatpak distribution aren't in the current
plan.

## Build from source

Install the Fedora development dependencies:

```sh
sudo dnf install ImageMagick cargo desktop-file-utils gcc git glycin-devel \
  glycin-loaders gstreamer1-devel gstreamer1-plugin-gtk4 \
  gstreamer1-plugins-base gstreamer1-plugins-good gtk4-devel rust wayland-devel xdg-utils
```

Clone and run:

```sh
git clone https://github.com/TheRealShek/kina.git
cd kina
cargo run -- <file-or-folder>
```

On Arch or Omarchy, install the dependencies from the
[native Arch package guide](docs/DISTRIBUTION.md#arch-linux-and-omarchy) and
run `cargo run --locked -- <file-or-folder>`. Validate `PKGBUILD` edits with
`shellcheck packaging/arch/PKGBUILD` and `bash -n packaging/arch/PKGBUILD`.

To switch an existing source install to the RPM, follow the
[source-to-RPM migration steps](docs/DISTRIBUTION.md#migrate-a-source-installation-to-rpm).

## How the code is organized

```text
open request -> window state/action -> folder
                                  -> loader or player -> viewer

user action  -> typed window action -> fileops -> update folder state
```

| Module | Owns |
| --- | --- |
| `main` | GTK lifecycle, activation, single-instance entry point |
| `config` | Defaults, config parsing, supported extensions, key bindings |
| `folder` | Sorted folder list, current destination, generation (no GTK/GIO) |
| `loader` | Bounded, deduplicated Glycin image decoding and neighbor cache |
| `annotation` | Bounded Quick Markup shapes and preview/copy drawing |
| `viewer` | Fit, zoom, pan, view rotation, transforms for any paintable |
| `player` | GStreamer setup, playback, seeking, track selection |
| `fileops` | Trash, restore, and atomic rotate-save |
| `window` | UI composition, folder monitors, overlays, typed actions |
| `log` | Timed diagnostics outside rendering paths |

Keep every command on the typed action layer in `window`, keep I/O and
decoding off the GTK main loop, and reject stale async results when the media
or generation has moved on.

## Safety rules and limits

- **Rotate Save:** Editable static images only; JPEG stays lossless. Writes
  are atomic and preserve owner, group, Unix permissions, access time, and
  `user.*` extended attributes. Before replacing, Kina rechecks source device,
  inode, size, nanosecond mtime/ctime, and path entry; detected conflicts abort
  without replacing. Because the recheck and atomic rename aren't a single
  transaction, a concurrent edit between them can still be overwritten.
- **Trash and Undo:** Trash stays disabled while a destination is loading. Undo
  tracks the exact trash entry from that operation (never matching by path or
  timestamp), stages it on the trash filesystem, and never overwrites a file
  recreated at the original path.
- **External changes:** File-change notifications invalidate cached neighbors
  and pending decodes immediately. The current image reloads after a 100 ms
  quiet period. Removing a static photo keeps its pixels visible (with Trash,
  Save, Undo, and handoff disabled) until you navigate or close.
- **Bounded workers and cache:**
  - Folder scan, auto subtitle discovery, and manual subtitle validation each
    allow at most 1 active worker (including cancelled work) and 1 replaceable
    pending request.
  - First-frame image decoding allows at most 2 active jobs (including
    cancelled work) and 3 queued requests (current + 2 neighbors), with at most
    1 uncancelled speculative job.
  - SVG zoom rerenders allow 1 active request and 1 replaceable pending request,
    capped at 4096 pixels per dimension.
  - Video seeking times out after 1.5 seconds if the pipeline doesn't finish,
    then resyncs to actual position. GStreamer initializes only when the first
    video opens and never enters the image cache.
  - `cache-budget-mb` counts actual retained Glycin first-frame buffer bytes
    for neighbors only (excluding the displayed image, decoder processes, GPU
    copies, and library overhead).
- **Performance targets:** Cold launch to a 12 MP JPEG <= 300 ms; warm open
  and cached-neighbor navigation <= 100 ms; single 12 MP image <= 100 MB PSS;
  binary and bundled assets <= 15 MB.

## Bundled icons

Viewer icons are Lucide SVGs compiled with `glib-compile-resources`. Read
[data/icons/README.md](data/icons/README.md) before adding or editing icons.
Use `kina-` icon names so desktop themes don't replace them, and keep explicit
GTK symbolic paint classes on each shape (`transparent-fill foreground-stroke`
for outlines, `foreground-fill` for solids) alongside standard SVG paint
attributes.

After icon changes, run the offscreen check in a Wayland session:

```sh
G_DEBUG=fatal-criticals cargo test --locked window::assembly::tests::bundled_icons_render_monochrome_across_themes_and_scales -- --ignored --exact
```

## Verify a change

Run the smallest test for what you touched first. Before opening a PR, run:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

`cargo test` runs real trash and rotate-save tests, so it needs a user session
and ImageMagick. If you touch scripts, packaging, or desktop metadata, also
run:

```sh
shellcheck install.sh uninstall.sh packaging/build-rpm.sh
sh -n install.sh uninstall.sh packaging/build-rpm.sh
desktop-file-validate data/io.github.TheRealShek.Kina.desktop
appstreamcli validate --no-net data/io.github.TheRealShek.Kina.metainfo.xml
rpmspec -P packaging/fedora/kina.spec >/dev/null
```

Close any running Kina instance before testing a new build, because
single-instance activation forwards requests to the existing process.
Keyboard, pointer, clipboard, and visual behavior still need a manual check
in a Wayland session (GNOME is the reference target).

### Extra Wayland stress and regression checks

These tests use unmapped GTK windows and run separately in a Wayland session:

```sh
cargo test --locked window::decode_tests::svg_zoom_requests_are_bounded_and_superseded_results_never_display -- --ignored --exact
cargo test --locked window::decode_tests::high_precision_navigation_evicts_neighbors_and_settles_pss -- --ignored --exact --nocapture
cargo test --locked window::decode_tests::rapid_navigation_bounds_slow_decodes -- --ignored --exact --nocapture
```

For sustained real decoding against a disposable folder of at least 12 valid
images:

```sh
KINA_STRESS_DIR=/path/to/fixtures cargo test --release --locked window::decode_tests::sustained_real_decodes -- --ignored --exact --nocapture
```

It runs six rounds of 200 selections (25 ms apart) with three seconds to
settle after each round. Watch `Pss` in `/proc/<pid>/smaps_rollup` and count
Glycin loader processes across rounds.

## Docs to keep in sync

When behavior changes, update the owning doc in the same PR:

- User-visible behavior or controls: `README.md`
- Config settings, defaults, or actions: `docs/CONFIGURATION.md`, `src/config.rs`, and tests
- Packaging, dependencies, or supported systems: `docs/DISTRIBUTION.md`, installer, RPM, and metadata
- Supported media formats: `src/config.rs`, `README.md`, installer, and desktop MIME metadata
