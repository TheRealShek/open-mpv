# Kina

Kina is a fast, simple photo and video viewer for GNOME. Open a file and
browse the photos and videos in its folder, all in one window. Move the
pointer when you need the controls; they stay out of the way while you view.

Your files stay where they are. There is nothing to import, no media library
to manage, and no tracking or network access.

<p align="center">
  <img
    src="docs/assets/kina.webp"
    alt="Kina showing a photo with its controls visible"
    width="760"
  >
</p>

## What you can do

- View photos, animated images, SVGs and videos.
- Zoom in, move around an image, rotate the view or go fullscreen.
- Pause videos, seek, change speed and volume, and choose audio or subtitles.
- Move unwanted files to trash and use Undo to bring them back shortly after.
- Save a rotation in supported image formats. JPEG rotations keep the original
  image quality. Saves check for source changes and reject detected conflicts.
  Reopen the file before trying again. See the
  [save guarantees](docs/REQUIREMENTS.md).
- Use **Quick Markup** to draw boxes and arrows on a still image, then copy the
  result to the clipboard.

Viewing and Quick Markup leave the original file unchanged. Files change only
when you choose to save a rotation, move them to trash or restore them.

## Install

Kina was previously called open-mpv. Close the old app before upgrading.
The old command and file associations still launch Kina. Existing
[settings](docs/CONFIGURATION.md) work without moving any files.

Currently supported on **Fedora 44 Workstation, GNOME, Wayland and x86-64**.
For Arch Linux and Omarchy on Hyprland, use the experimental
[native Arch package instructions](docs/DISTRIBUTION.md#arch-linux-and-omarchy).
Other environments have not completed the full support checklist.

### Fedora

Previously installed from source? Follow the [source-to-RPM migration guide](docs/DISTRIBUTION.md#migrate-a-source-installation-to-rpm) first so an old binary or desktop launcher does not hide the RPM.

The following command applies once the first Kina RPM is published.
Until then, use the [source build](CONTRIBUTING.md#build-from-source)
or the [latest open-mpv release](https://github.com/TheRealShek/kina/releases/latest).

```sh
sudo dnf install https://github.com/TheRealShek/kina/releases/latest/download/kina-fedora44-x86_64.rpm
```

To update, run the same command when a new release is available. Updates are
manual: the usual `dnf upgrade` command will not find new GitHub releases.

To uninstall:

```sh
sudo dnf remove kina
```

Installing Kina leaves your default apps unchanged. To use it as the
default for a file type, right-click a file in Files, choose **Open With**,
then select Kina as the default.

## Open a photo or video

Start Kina and choose **Open File** or **Open Folder**. You can also open a
file with Kina from Files, or drag one into the window.

Opening a file lets you browse the other supported photos and videos in the
same folder. Opening a folder starts with its first supported file.
Folder and automatic subtitle discovery run in the background so an already
open window stays responsive while storage is busy. The latest open request wins.
External subtitles are checked in the background too. Only readable regular
files are accepted, and navigating or closing discards pending attachment results.
Edits made by another application refresh the current image after file-change
notifications settle. Cached neighbors are invalidated too. Refreshing resets
the image view and clears any transient Quick Markup. Background refreshes,
errors and folder changes do not raise or activate the window. Opening a path
or activating the application brings it forward once, before loading finishes.
If a displayed static photo moves out of the folder or is removed externally,
its pixels stay visible until you navigate, open another path or close the window.
The folder list stays current. Trash, Rotate Save, trash Undo and external
handoff stay disabled for this retained snapshot, even if its old path is recreated.
Animated images, SVGs and videos still follow the folder's replacement behavior.
The window starts at a size that fits your display and keeps that size as
you browse. Rapid navigation keeps image-loading work bounded and gives the
current photo priority over preloading neighbors. A loading message identifies
pending navigation, and Trash stays disabled until loading finishes. SVG zooming
keeps one rerender active and only the latest requested resolution pending;
older results cannot replace the latest view.
Opening another folder releases cached images from the previous folder. The
[neighbor cache budget](docs/CONFIGURATION.md#neighbor-image-cache) counts retained image buffers,
including high-precision pixels and row padding. Switching between photos and videos
keeps playback controls responsive. If seeking is refused or takes too long,
a brief message explains the failure and progress returns to the reported
playback position. Try another position or reopen the video.

Trash Undo restores the exact file version moved by that operation, including
when older versions from the same path are already in Trash. It never replaces
a file recreated at the original path. If the exact trash entry cannot be
identified, use Files to restore it. If moving a video to Trash fails, playback
returns to its previous position and playing or paused state, unless you have
already navigated or opened another session.

If you prefer the terminal:

```sh
kina ~/Pictures/photo.jpg
kina ~/Videos/video.mp4
kina ~/Pictures
```

## Controls

Move the pointer or use `Tab` / `Shift+Tab` to reach the controls. Controls stay
visible while one has keyboard focus. If a control disappears when the media
or mode changes, focus returns to the media view. `Space` / `Enter` activate
focused buttons; arrow keys adjust a focused playback slider. Right-click the photo or video,
or click the three-dot button, for more options. Press `?` for all shortcuts.
Help wraps and scrolls in small windows or with large text. Use the arrow keys,
`Page Up` / `Page Down`, or the pointer to scroll; `Escape` dismisses help and
returns focus to the previous control when it is still available. The playback
position slider exposes elapsed time and duration to assistive technology.
Viewer controls use bundled monochrome [Lucide icons](https://lucide.dev/), so their shapes and colors stay
consistent across desktop icon themes.
Hold the scroll-wheel (middle) button and drag to move the window at any
zoom. A middle-click without dragging switches between fit and actual size.
Left-drag pans when the image or video extends beyond the window; it does
nothing when the media fits. A grab cursor shows when panning is available and changes
to grabbing during a pan. Panning stops at the media edges; drag back to move
again. Window borders still resize, and Quick Markup uses left-drag to draw.

| Key or gesture | What it does |
| --- | --- |
| `Ctrl+O` / `Ctrl+Shift+O` | Open a file / folder |
| `Ctrl+Alt+F` / `Ctrl+Alt+O` | Show in Files / Open With… |
| `Right` / `Left` | Next / previous file; move around the image when zoomed in |
| Scroll / pinch | Zoom in or out |
| Left-drag | Pan overflowing media; draw in Quick Markup |
| Middle-drag / middle-click | Move the window / switch fit and actual size |
| `0` / `1` / `Z` | Fit to the window / actual size / switch between them |
| `R` / `Shift+R` | Rotate right / left |
| `S` | Save the rotation, if the format supports it |
| `Delete` | Move the file to trash |
| `Ctrl+Z` | Undo a markup change or restore the file while Undo is available |
| `Space` | Pause or resume a video or animation; next file from a still image |
| `J` / `L` | Go back / forward 10 seconds in a video |
| `A` | Start or cancel Quick Markup |
| `F` / `F11` / double-click | Enter or leave fullscreen |
| `Escape` | Cancel the current mode, leave fullscreen or quit |

The three-dot **More** menu keeps **Open File…**, **Open Folder…**, and
**Keyboard Shortcuts** directly accessible. **File** contains **Show in Files**
and **Open With…**; **View** contains **Fit to Window** and **Actual Size**;
**Navigate** contains **First File** and **Last File**. Rotation and **Quick
Markup** stay in the bottom toolbar and right-click menu. Quick Markup appears
only for supported decoded static raster images. Video audio-track and subtitle
options remain contextual in both menus.

The More menu's **File** submenu and the right-click menu offer file handoff.
Show in Files reveals the source file in its folder. Open With always asks for
an application and requests writable access where your permissions allow it.
It sends the original file, without saving pending view rotation or changing
video or animation playback. Both actions are unavailable during Quick Markup
or while a handoff request is pending, but work for existing files that cannot
be decoded. Cancellation is silent; launch failures appear as a brief message.
To assign shortcuts, see [Custom key bindings](docs/CONFIGURATION.md#custom-key-bindings).

## File formats

**Images:** JPEG, PNG, WebP, AVIF, HEIF/HEIC, JPEG XL, TIFF, SVG, GIF and more,
depending on the installed image loaders. Animated GIF, WebP and PNG files
play automatically and loop. Press `Space` or the play/pause button to pause
an animation and resume from the same frame.

**Videos:** MP4, MKV, WebM, MOV and AVI. Playback depends on the codecs installed
on your system. Kina uses hardware decoding when compatible hardware and
drivers are available.

## Make it yours

You do not need a configuration file to get started. To change defaults or
keyboard shortcuts, follow the [configuration guide](docs/CONFIGURATION.md).

## Having trouble?

If images do not open, check that Fedora's `glycin-loaders` or Arch's `glycin`
package is installed. If a video will not play, you may need additional codecs.
Fedora's `gstreamer1-plugin-libav` and Arch's `gst-libav` add software decoding
for more video formats.

The [troubleshooting guide](docs/TROUBLESHOOTING.md) explains how to check
video support, understand configuration failures, and capture crash backtraces. If you opened the app from
Files, you can read its logs with:

```sh
journalctl -b _COMM=kina
```

## Contributing

Want to build from source or help with development? See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE).
