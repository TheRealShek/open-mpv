# Troubleshooting Kina

## Images won't open

Make sure `glycin-loaders` (Fedora) or `glycin` (Arch) is installed. Kina uses
whatever image loaders Glycin registers, so a missing loader leaves that format
unavailable.

## Videos won't play

Video playback depends on installed GStreamer plugins, your graphics driver,
and codecs.

- **Fedora:** `gstreamer1-plugins-bad-free` adds hardware-decoder plugins,
  `gstreamer1-plugin-libav` adds software fallbacks for more formats, and
  `gstreamer1-plugins-good` enables pitch-preserving playback speed.
- **Arch:** `gst-libav` adds software fallbacks and `gst-plugins-good` covers
  common playback features.

Intel QSV is verified on the reference environment. Other machines may have
VA-API or NVIDIA NVDEC, though those paths aren't officially verified yet.

Check which H.264 decoders are installed:

```sh
gst-inspect-1.0 qsvh264dec
gst-inspect-1.0 vah264dec
gst-inspect-1.0 nvh264dec
gst-inspect-1.0 avdec_h264
```

A missing hardware decoder is normal when your driver doesn't provide it. A
missing `avdec_h264` means the software fallback isn't installed.

## Read the logs

Kina logs to stderr. When launched from Files, read it from the journal:

```sh
journalctl -b _COMM=kina
```

Add `-f` to follow logs while reproducing an issue. Set `KINA_LOG=0` to silence
routine messages (errors still print). `OPEN_MPV_LOG` is honored when
`KINA_LOG` is unset.

For video issues, include the codec/stream lines, the selected decoder (hardware
or software), the media format, and your `gst-inspect-1.0` output when filing a
bug.

## Config and folder-watch errors

A missing config file quietly uses defaults. If the file exists but can't be
read (including invalid UTF-8), stderr prints the path and cause, then falls
back to defaults. Invalid settings print a warning and keep the previous value
or default. See [CONFIGURATION.md](CONFIGURATION.md) for valid ranges.

If folder monitoring fails to start, stderr logs the operation, path, and
cause. Reopen the folder to pick up external changes.

## Unexpected crashes

Release binaries and RPMs are stripped. For a reproducible panic, build the
matching source revision with the `diagnostic` profile:

```sh
cargo build --profile diagnostic --locked
RUST_BACKTRACE=1 ./target/diagnostic/kina /path/to/media
```

Close any running Kina first so the single-instance launch hits this build. Use
`RUST_BACKTRACE=full` if you need the full stack.

Normal returned errors don't unwind, so `RUST_BACKTRACE` won't add stacks to
them. Their causes print directly to stderr. For native crashes, inspect a
core dump with `coredumpctl debug` alongside the matching diagnostic binary and
distro debuginfo packages.

See [DISTRIBUTION.md](DISTRIBUTION.md#diagnostic-builds) for the symbol policy.
