# Kina

Kina is a fast, simple photo and video viewer for Linux. Open a file, browse
the rest of its folder in one window, and keep your files where they are: no
imports, no library, no tracking, and no network access. Controls stay out of
the way until you move the pointer or press `Tab`.

<p align="center">
  <img
    src="docs/assets/kina.webp"
    alt="Kina showing a photo with its controls visible"
    width="760"
  >
</p>

## What it does

- **One window for photos and videos:** opens stills, animated GIF/WebP/PNG,
  SVGs, and videos in the same sorted folder list.
- **Built to stay fast and light:** initializes GStreamer when you first open a
  video, and keeps neighbor decoding inside a bounded memory cache
  (`cache-budget-mb`).
- **Full playback and view controls:** zoom, pan, rotate, fullscreen, video
  seek, playback speed, volume, audio track and subtitle selection, and native
  Wayland idle inhibition during playback where supported (with a GTK session
  fallback).
- **Safe file handling:** viewing and Quick Markup never touch source files.
  Rotate Save writes atomically (lossless for JPEG), preserves owner,
  permissions, access time, and `user.*` xattrs, and aborts if it detects a
  source change before replacement. Trash Undo, when available, stays usable
  for 60 seconds via `Ctrl+Z` or the menu, restores the exact entry moved, and
  won't overwrite a recreated file. See
  [CONTRIBUTING.md](CONTRIBUTING.md#safety-rules-and-limits) for the exact
  guarantees.
- **Quick Markup:** draw boxes and arrows on a still image and copy the result
  to your clipboard without modifying the original.
- **Offline by design:** no library, no database, no private on-disk cache, no
  background daemon, and no network access.

## Install

Kina targets **Wayland** (X11 isn't supported). It doesn't require GNOME, and
it isn't guaranteed across every Linux distro or compositor:

- **Fedora 44 Workstation (GNOME on Wayland, x86-64):** officially supported
  with a prebuilt RPM.
- **Arch Linux and Omarchy (Hyprland on Wayland, x86-64):** experimental
  [local Arch package](docs/DISTRIBUTION.md#arch-linux-and-omarchy).

Kina used to be called `open-mpv`. Close the old app before upgrading. The old
command and file associations still launch Kina, and existing
[settings](docs/CONFIGURATION.md) load without moving anything.

### Fedora

If you previously installed from source, follow the
[source-to-RPM migration steps](docs/DISTRIBUTION.md#migrate-a-source-installation-to-rpm)
first so the old binary doesn't shadow the RPM.

```sh
sudo dnf install https://github.com/TheRealShek/kina/releases/latest/download/kina-fedora44-x86_64.rpm
```

Run the same command again to update. Because GitHub Releases isn't a DNF
repository, `dnf upgrade` won't pick up new versions on its own.

To uninstall:

```sh
sudo dnf remove kina
```

Installing Kina leaves your default apps alone. To make it the default for a
file type, right-click a file in Files, choose **Open With**, and pick Kina.

## Open media

Start Kina and choose **Open File** or **Open Folder**, open a file from your
file manager, drag one onto the window, or pass a path on the command line:

```sh
kina ~/Pictures/photo.jpg
kina ~/Videos/video.mp4
kina ~/Pictures
```

Opening a file browses every supported image and video in the same folder.
Opening a folder starts with its first supported file. If another app edits the
current image on disk, Kina reloads it automatically and clears any unsaved
Quick Markup.

If a static photo is moved or deleted outside Kina, it stays visible until you
navigate or close the window, with Trash, Save, Undo, and handoff disabled.

## Controls

Move the pointer or press `Tab` / `Shift+Tab` to show controls. Click the
filename pill in the top-left corner for local file details, use the top-right
`More` button (or right-click) for file actions and shortcuts, and press `?` to
list every active shortcut. Side arrows appear only when a folder has multiple
files.

The bottom bar adapts to the current file: still images show zoom, rotation,
and `Markup` controls (rotating reveals a preview or view-only status,
`Reset`, and `Save rotation to file` for editable formats); videos show
playback, timeline, speed, volume, and `Tracks`. Hold the middle mouse button
to drag the window at any zoom, or middle-click to toggle fit and actual size.

| Key or gesture | What it does |
| --- | --- |
| `Ctrl+O` / `Ctrl+Shift+O` | Open a file / folder |
| `Ctrl+Alt+F` / `Ctrl+Alt+O` | Show in Files / Open With |
| `Right` / `Left` | Next / previous file, or pan when zoomed in |
| Scroll / pinch | Zoom in or out |
| Left-drag | Pan overflowing media, or draw in Quick Markup |
| Middle-drag / middle-click | Move the window / toggle fit and actual size |
| `0` / `1` / `Z` | Fit to window / actual size / toggle between them |
| `R` / `Shift+R` | Rotate right / left |
| `S` | Save the rotation, if the format supports it |
| `Delete` | Move the file to trash |
| `Ctrl+Z` | Undo a markup change or recent trash |
| `Space` | Pause or resume video/animation; next file on a still image |
| `J` / `L` | Seek back / forward 10 seconds in a video |
| `A` | Start or cancel Quick Markup |
| `F` / `F11` / double-click | Toggle fullscreen |
| `Escape` | Cancel the current mode, leave fullscreen, or quit |

To change shortcuts or defaults, see
[docs/CONFIGURATION.md](docs/CONFIGURATION.md).

## File formats

- **Images:** JPEG, PNG, WebP, AVIF, HEIF/HEIC, JPEG XL, TIFF, SVG, GIF, and
  more, depending on your installed Glycin loaders. Animated GIF, WebP, and
  PNG loop automatically and can be paused with `Space`.
- **Videos:** MP4, MKV, WebM, MOV, and AVI, depending on your installed
  GStreamer plugins. Hardware decoding is used when your GPU and drivers
  support it.

## Troubleshooting

If images won't open, check that `glycin-loaders` (Fedora) or `glycin` (Arch)
is installed. If videos won't play, you may need `gstreamer1-plugin-libav`
(Fedora) or `gst-libav` (Arch) for software decoding.

For decoder checks, log reading, and crash backtraces, see
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md). When launched from your
file manager, you can read logs with:

```sh
journalctl -b _COMM=kina
```

## Contributing

Want to build from source or send a patch? See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE).
