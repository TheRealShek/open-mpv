# Kina

Kina is a fast, simple photo and video viewer for GNOME. Open a file and browse
the rest of its folder in one window. Move the pointer when you need controls.
They stay out of the way while you look.

Your files stay where they are. There's no library to manage, no import step,
and no tracking or network access.

<p align="center">
  <img
    src="docs/assets/kina.webp"
    alt="Kina showing a photo with its controls visible"
    width="760"
  >
</p>

## What it does

- Opens photos, animated images, SVGs, and videos in one shared folder list.
- Lets you zoom, pan, rotate the view, and go fullscreen.
- Plays videos with seek, speed, volume, audio track, and subtitle controls.
- Moves files to trash with a short Undo that restores the exact version moved.
- Saves rotations for supported image formats (lossless for JPEG) and stops if
  the file changed on disk since you opened it. See
  [CONTRIBUTING.md](CONTRIBUTING.md#safety-rules-and-limits) for the exact
  guarantees.
- Gives you Quick Markup to draw boxes and arrows on a still image, then copy
  the result to your clipboard without touching the original file.

Viewing and Quick Markup never change source files. Files change only when you
save a rotation, move them to trash, or undo a trash.

## Install

Kina used to be called `open-mpv`. Close the old app before upgrading. The old
command and file associations still launch Kina, and existing
[settings](docs/CONFIGURATION.md) load without moving anything.

Official support covers **Fedora 44 Workstation, GNOME, Wayland, and x86-64**.
For Arch Linux and Omarchy on Hyprland, there's an experimental
[native Arch package](docs/DISTRIBUTION.md#arch-linux-and-omarchy).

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

Start Kina and choose **Open File** or **Open Folder**. You can also open a
file from Files, drag one onto the window, or pass a path on the terminal:

```sh
kina ~/Pictures/photo.jpg
kina ~/Videos/video.mp4
kina ~/Pictures
```

Opening a file lets you browse every supported image and video in the same
folder. Opening a folder starts with its first supported file. If another app
edits the current image on disk, Kina reloads it automatically and clears any
unsaved Quick Markup.

If a static photo is moved or deleted outside Kina, it stays visible on screen
until you navigate or close the window, with Trash, Save, Undo, and handoff
disabled.

## Controls

Move the pointer or press `Tab` / `Shift+Tab` to show the controls.
Click the filename pill in the top-left corner to inspect local file details.
Use the top-right three-dot button (`More`) or right-click the media for file
commands, `Move to Trash`, and shortcuts, and press `?` to view every active
shortcut. Side navigation arrows appear only when a folder has multiple files.

The bottom bar adapts to the current file: still images show the `Fit` / zoom
menu, both rotations, and `Markup`; rotating reveals a preview or view-only
status, `Reset`, and `Save rotation to file` for editable formats; videos keep
playback, timeline, speed, volume, and `Tracks` controls up front.

Hold the middle mouse button to drag the window at any zoom, or middle-click
without dragging to switch between fit and actual size. Left-drag pans when the
media overflows the window, and draws when Quick Markup is active.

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
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md). When launched from Files,
you can read logs with:

```sh
journalctl -b _COMM=kina
```

## Contributing

Want to build from source or send a patch? See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE).
