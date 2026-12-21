//! mpv-style plain-text configuration (FR-8).
//!
//! Format: `key=value` lines and whole-line `#` comments. Keybindings use repeated
//! `bind=<key> <action>` lines; a user bind for a key overrides the
//! default binding of that key. Unknown or malformed lines warn on
//! stderr and are skipped — a bad config never prevents startup (FR-8.3).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// Primary sort key for the folder navigation set (FR-3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortOrder {
    Name,
    Date,
}

/// Folder ordering: which key, and which way. Reversing is separate from
/// the key because the useful direction differs — names read naturally
/// ascending, dates newest-first (FR-3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sort {
    pub order: SortOrder,
    pub reverse: bool,
}

/// Initial zoom mode when opening media (FR-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FitMode {
    Fit,
    Actual,
}

/// Whether matching video subtitle sidecars attach automatically on open (FR-10.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubtitleMode {
    Auto,
    Off,
}

/// Loaded user configuration and keybindings; defaults remain safe if the file is absent or malformed.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub background: String,
    pub sort: Sort,
    pub wrap: bool,
    /// Replay a video at end of stream, the way animated images loop
    /// (FR-10.3). Off means the last frame simply stays up.
    pub loop_video: bool,
    /// Open fullscreen instead of sized to the media (FR-6.6).
    pub start_fullscreen: bool,
    /// Starting playback volume, 0.0..=1.5.
    pub volume: f64,
    /// Whether each video starts with GStreamer's automatic subtitle
    /// selection or with text streams disabled (FR-10.7).
    pub subtitles: SubtitleMode,
    pub fit: FitMode,
    /// Seconds of mouse inactivity before overlay controls fade out.
    pub overlay_timeout: Duration,
    /// Hide the pointer along with the overlay controls, the way mpv
    /// does. Any pointer movement brings both back.
    pub hide_cursor: bool,
    /// Megabytes of decoded frames the cache may hold *beyond* the
    /// image on screen (NFR-2.1). 0 disables neighbor preloading's
    /// memory entirely.
    pub cache_budget_mb: u32,
    /// Key → action name, merged over the built-in defaults.
    pub binds: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            background: "#121212".into(),
            sort: Sort {
                order: SortOrder::Name,
                reverse: false,
            },
            wrap: false,
            loop_video: true,
            start_fullscreen: false,
            volume: 1.0,
            subtitles: SubtitleMode::Auto,
            fit: FitMode::Fit,
            overlay_timeout: Duration::from_secs(2),
            hide_cursor: true,
            cache_budget_mb: 256,
            binds: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Load from the default path, falling back to defaults if absent.
    pub(crate) fn load() -> Config {
        Self::load_from(&gtk4::glib::user_config_dir())
    }

    /// Only a missing Kina configuration permits using the old file.
    fn load_from(root: &Path) -> Config {
        let path = root.join("kina/kina.conf");

        if Self::missing(&path) {
            let legacy = root.join("open-mpv/open-mpv.conf");
            if !Self::missing(&legacy) {
                return Self::load_path(&legacy);
            }

            crate::applog!("config: {} absent, using defaults", path.display());
            return Config::default();
        }

        Self::load_path(&path)
    }

    /// A dangling symlink is a configuration error, not an invitation to reuse old settings.
    fn missing(path: &Path) -> bool {
        matches!(path.symlink_metadata(), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    }

    fn load_path(path: &Path) -> Config {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let cfg = Config::parse(&text, &path.display().to_string());
                crate::applog!(
                    "config: loaded {} ({} binds)",
                    path.display(),
                    cfg.binds.len()
                );
                cfg
            }
            Err(error) => {
                eprintln!(
                    "kina: cannot read config {}: {error}; using defaults",
                    path.display()
                );
                Config::default()
            }
        }
    }

    pub(crate) fn parse(text: &str, origin: &str) -> Config {
        let mut cfg = Config::default();
        for (lineno, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warn(origin, lineno, raw, "expected key=value");
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "background" => cfg.background = value.to_string(),
                "sort" => match value {
                    "name" => cfg.sort.order = SortOrder::Name,
                    "date" => cfg.sort.order = SortOrder::Date,
                    _ => warn(origin, lineno, raw, "sort must be name|date"),
                },
                "sort-reverse" => match parse_bool(value) {
                    Some(b) => cfg.sort.reverse = b,
                    None => warn(origin, lineno, raw, "sort-reverse must be yes|no"),
                },
                "loop" => match parse_bool(value) {
                    Some(b) => cfg.loop_video = b,
                    None => warn(origin, lineno, raw, "loop must be yes|no"),
                },
                "start-fullscreen" => match parse_bool(value) {
                    Some(b) => cfg.start_fullscreen = b,
                    None => warn(origin, lineno, raw, "start-fullscreen must be yes|no"),
                },
                "volume" => match value.parse::<f64>() {
                    Ok(v) if (0.0..=150.0).contains(&v) => cfg.volume = v / 100.0,
                    _ => warn(origin, lineno, raw, "volume must be a percentage, 0-150"),
                },
                "subtitles" => match value {
                    "auto" => cfg.subtitles = SubtitleMode::Auto,
                    "off" => cfg.subtitles = SubtitleMode::Off,
                    _ => warn(origin, lineno, raw, "subtitles must be auto|off"),
                },
                "wrap" => match parse_bool(value) {
                    Some(b) => cfg.wrap = b,
                    None => warn(origin, lineno, raw, "wrap must be yes|no"),
                },
                "fit" => match value {
                    "fit" => cfg.fit = FitMode::Fit,
                    "actual" => cfg.fit = FitMode::Actual,
                    _ => warn(origin, lineno, raw, "fit must be fit|actual"),
                },
                "overlay-timeout" => match value.parse::<f64>().ok().and_then(overlay_duration) {
                    Some(duration) => cfg.overlay_timeout = duration,
                    _ => warn(
                        origin,
                        lineno,
                        raw,
                        "overlay-timeout must be finite seconds from 0 to 4294967.295",
                    ),
                },
                "hide-cursor" => match parse_bool(value) {
                    Some(b) => cfg.hide_cursor = b,
                    None => warn(origin, lineno, raw, "hide-cursor must be yes|no"),
                },
                "cache-budget-mb" => match value.parse::<u32>() {
                    Ok(mb) => cfg.cache_budget_mb = mb,
                    _ => warn(origin, lineno, raw, "cache-budget-mb must be megabytes"),
                },
                "bind" => match value.split_once(' ') {
                    Some((k, action)) if !k.is_empty() && !action.trim().is_empty() => {
                        cfg.binds.insert(k.to_string(), action.trim().to_string());
                    }
                    _ => warn(origin, lineno, raw, "bind needs `<key> <action>`"),
                },
                _ => warn(origin, lineno, raw, "unknown option"),
            }
        }
        cfg
    }
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "yes" | "true" | "on" => Some(true),
        "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

fn warn(origin: &str, lineno: usize, line: &str, msg: &str) {
    eprintln!("kina: {origin}:{}: ignoring `{line}`: {msg}", lineno + 1);
}

/// Extensions routed to glycin (FR-2). This mirrors what the installed
/// glycin loaders advertise — deliberately a static list rather than a
/// `Loader::supported_mime_types()` query, because the folder scan runs
/// before the first frame and a D-Bus round trip there would eat the
/// cold-start budget (NFR-1.1). `format_list_covers_installed_loaders`
/// fails when installed loaders drop a format listed here and warns when
/// loaders advertise a format not yet mapped.
pub(crate) const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "apng", "webp", "avif", "avifs", "bmp", "gif", "svg", "svgz", "heic",
    "heif", "hif", "jxl", "tif", "tiff", "jp2", "jpg2", "j2c", "jpc", "j2k", "ico", "cur", "tga",
    "qoi", "exr", "dds", "pnm", "pbm", "pgm", "ppm", "xbm", "xpm",
];

/// Video containers routed to the GStreamer player instead of glycin
/// (FR-10.1). The codec set inside is whatever the installed hardware and
/// software GStreamer plugins decode.
pub(crate) const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mkv", "webm", "mov", "avi"];

/// Text sidecars whose rendering is supplied by the base GStreamer stack
/// on the target Fedora installation (FR-10.7). They are deliberately not
/// part of `is_supported`: subtitles attach to a video and never enter the
/// folder navigation set.
pub(crate) const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "vtt"];

/// True if the path has an extension we try to open (FR-2, FR-10).
pub(crate) fn is_supported(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    matches_extension(extension, IMAGE_EXTENSIONS) || matches_extension(extension, VIDEO_EXTENSIONS)
}

pub(crate) fn is_image(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

pub(crate) fn is_video(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub(crate) fn is_subtitle(path: &Path) -> bool {
    has_extension(path, SUBTITLE_EXTENSIONS)
}

/// Case-insensitive extension match, without lowercasing into a fresh
/// `String` first: this runs for every entry in a directory during a
/// folder scan, on the cold-start path (NFR-1.1).
fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|extension| matches_extension(extension, extensions))
}

fn matches_extension(extension: &str, extensions: &[&str]) -> bool {
    extensions
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
}

/// GLib's timeout interval is an unsigned 32-bit count of milliseconds.
fn overlay_duration(seconds: f64) -> Option<Duration> {
    let duration = Duration::try_from_secs_f64(seconds).ok()?;
    (duration <= Duration::from_millis(u64::from(u32::MAX)))
        .then_some(duration.max(Duration::from_millis(200)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_handoff_bindings_parse() {
        let cfg = Config::parse(
            "bind = <Control><Alt>f show-in-files\nbind = <Control><Alt>o open-with\n",
            "test",
        );
        for (key, name) in [
            ("<Control><Alt>f", "show-in-files"),
            ("<Control><Alt>o", "open-with"),
        ] {
            assert_eq!(cfg.binds.get(key).map(String::as_str), Some(name));
        }
    }

    #[test]
    fn overlay_timeout_rejects_values_outside_the_timer_range() {
        for value in ["inf", "-inf", "1e100", "NaN", "-1", "4294967.296"] {
            let cfg = Config::parse(&format!("overlay-timeout={value}"), "test");
            assert_eq!(cfg.overlay_timeout, Duration::from_secs(2), "{value}");
        }
        for (value, expected) in [
            ("0", 200),
            ("0.1", 200),
            ("0.2", 200),
            ("1.5", 1500),
            ("4294967.295", u64::from(u32::MAX)),
        ] {
            let cfg = Config::parse(&format!("overlay-timeout={value}"), "test");
            assert_eq!(
                cfg.overlay_timeout,
                Duration::from_millis(expected),
                "{value}"
            );
        }
    }

    #[test]
    fn legacy_config_only_applies_when_kina_config_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("open-mpv")).unwrap();
        std::fs::write(root.join("open-mpv/open-mpv.conf"), "wrap=yes").unwrap();
        assert!(Config::load_from(root).wrap);

        std::fs::create_dir(root.join("kina")).unwrap();
        let current = root.join("kina/kina.conf");
        std::fs::write(&current, "wrap=no").unwrap();
        assert!(!Config::load_from(root).wrap);

        std::fs::write(&current, "").unwrap();
        assert!(!Config::load_from(root).wrap);

        std::fs::write(&current, [0xff]).unwrap();
        assert!(!Config::load_from(root).wrap);

        std::fs::remove_file(&current).unwrap();
        std::os::unix::fs::symlink("missing", &current).unwrap();
        assert!(!Config::load_from(root).wrap);
    }

    #[test]
    fn unreadable_and_non_utf8_config_keep_safe_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kina.conf");
        assert_eq!(
            Config::load_path(&path).overlay_timeout,
            Duration::from_secs(2)
        );
        std::fs::write(&path, [0xff]).unwrap();
        assert_eq!(
            Config::load_path(&path).overlay_timeout,
            Duration::from_secs(2)
        );
        assert_eq!(
            Config::load_path(dir.path()).overlay_timeout,
            Duration::from_secs(2)
        );
    }

    #[test]
    fn defaults_on_empty() {
        let c = Config::parse("", "t");
        assert_eq!(c.background, "#121212");
        assert_eq!(c.sort.order, SortOrder::Name);
        assert!(!c.sort.reverse);
        assert!(!c.wrap);
        assert_eq!(c.fit, FitMode::Fit);
        assert_eq!(c.overlay_timeout, Duration::from_secs(2));
        assert_eq!(c.cache_budget_mb, 256);
        assert_eq!(c.subtitles, SubtitleMode::Auto);
        assert!(c.binds.is_empty());
    }

    #[test]
    fn parses_options_and_binds() {
        let text = "\n# comment\nbackground = #000000\nsort=date\nsort-reverse=yes\nwrap=yes\nfit=actual\noverlay-timeout=1.5\nhide-cursor=no\nloop=no\nstart-fullscreen=yes\nvolume=70\nsubtitles=off\ncache-budget-mb=64\nbind=n next\nbind=BackSpace prev\n";
        let c = Config::parse(text, "t");
        assert_eq!(c.cache_budget_mb, 64);
        assert_eq!(c.background, "#000000");
        assert_eq!(c.sort.order, SortOrder::Date);
        assert!(c.wrap);
        assert_eq!(c.fit, FitMode::Actual);
        assert_eq!(c.overlay_timeout, Duration::from_millis(1500));
        assert!(c.sort.reverse);
        assert!(!c.hide_cursor);
        assert!(!c.loop_video);
        assert!(c.start_fullscreen);
        assert_eq!(c.volume, 0.7);
        assert_eq!(c.subtitles, SubtitleMode::Off);
        assert_eq!(c.binds.get("n").map(String::as_str), Some("next"));
        assert_eq!(c.binds.get("BackSpace").map(String::as_str), Some("prev"));
    }

    #[test]
    fn documented_config_example_parses_as_shown() {
        let guide = include_str!("../docs/CONFIGURATION.md");
        let example = guide
            .split_once("```ini\n")
            .and_then(|(_, rest)| rest.split_once("\n```"))
            .map(|(example, _)| example)
            .expect("configuration guide must contain an ini example");

        let c = Config::parse(example, "docs/CONFIGURATION.md");
        assert_eq!(c.background, "#202020");
        assert_eq!(c.sort.order, SortOrder::Date);
        assert_eq!(c.fit, FitMode::Actual);
        assert_eq!(c.volume, 0.7);
        assert_eq!(c.subtitles, SubtitleMode::Off);
        assert!(!c.sort.reverse);
        assert!(!c.wrap);
        assert_eq!(c.overlay_timeout, Duration::from_secs(2));
        assert!(c.hide_cursor);
        assert!(!c.start_fullscreen);
        assert!(c.loop_video);
        assert_eq!(c.cache_budget_mb, 256);
        assert_eq!(c.binds.get("q").map(String::as_str), Some("none"));
    }

    #[test]
    fn configuration_guide_lists_every_setting() {
        let guide = include_str!("../docs/CONFIGURATION.md");
        let settings = [
            "background",
            "sort",
            "sort-reverse",
            "wrap",
            "fit",
            "overlay-timeout",
            "hide-cursor",
            "start-fullscreen",
            "loop",
            "volume",
            "subtitles",
            "cache-budget-mb",
            "bind",
        ];

        for setting in settings {
            assert!(
                guide.contains(&format!("`{setting}`")),
                "configuration guide does not document `{setting}`"
            );
        }
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let text = "nonsense\nsort=upside-down\nwrap=maybe\nbind=x\nunknown=1\ncache-budget-mb=lots\nvolume=999\nsubtitles=maybe\nloop=perhaps\nsort=date\n";
        let c = Config::parse(text, "t");
        // The one valid line still applies; everything else falls back.
        assert_eq!(c.sort.order, SortOrder::Date);
        assert_eq!(c.cache_budget_mb, 256);
        assert!(!c.wrap);
        // Out-of-range and unparseable values keep their defaults.
        assert_eq!(c.volume, 1.0);
        assert_eq!(c.subtitles, SubtitleMode::Auto);
        assert!(c.loop_video);
        assert!(c.binds.is_empty());
    }

    #[test]
    fn supported_extensions() {
        assert!(is_supported(Path::new("a/b/photo.JPG")));
        assert!(is_supported(Path::new("scan.jpeg")));
        assert!(is_supported(Path::new("scan.JPEG")));
        assert!(is_supported(Path::new("anim.webp")));
        assert!(is_supported(Path::new("v.svgz")));
        // Formats the installed loaders decode that the allowlist used to
        // refuse on extension alone.
        assert!(is_supported(Path::new("IMG_0042.HEIC")));
        assert!(is_supported(Path::new("photo.jxl")));
        assert!(is_supported(Path::new("scan.tiff")));
        assert!(!is_supported(Path::new("doc.pdf")));
        assert!(!is_supported(Path::new("noext")));
    }

    fn image_mime_types() -> std::collections::BTreeSet<String> {
        IMAGE_EXTENSIONS
            .iter()
            .map(|extension| {
                gtk4::gio::content_type_guess(Some(format!("x.{extension}")), None::<&[u8]>)
                    .0
                    .to_string()
            })
            .collect()
    }

    struct LoaderCoverageDiff {
        unsupported_by_loaders: Vec<String>,
        unmapped_from_loaders: Vec<String>,
    }

    /// Compares Kina's declared MIME types against installed loader MIME types.
    /// `no_glob` entries are matched literally and suppress only unmapped-loader warnings.
    fn compare_loader_coverage(
        supported_by_kina: &std::collections::BTreeSet<String>,
        installed_loaders: &[String],
        no_glob: &[&str],
    ) -> LoaderCoverageDiff {
        let unsupported_by_loaders = supported_by_kina
            .iter()
            .filter(|mime| {
                !installed_loaders
                    .iter()
                    .any(|loader| gtk4::gio::content_type_equals(mime, loader))
            })
            .cloned()
            .collect();

        let unmapped_from_loaders = installed_loaders
            .iter()
            .filter(|loader| {
                !supported_by_kina
                    .iter()
                    .any(|mime| gtk4::gio::content_type_equals(mime, loader))
                    && !no_glob.contains(&loader.as_str())
            })
            .cloned()
            .collect();

        LoaderCoverageDiff {
            unsupported_by_loaders,
            unmapped_from_loaders,
        }
    }

    /// The extension list is static so the folder scan never waits on
    /// D-Bus (NFR-1.1). Block if installed glycin loaders drop a format
    /// Kina declares in `IMAGE_EXTENSIONS`, and warn when loaders add a
    /// new MIME type that Kina has not mapped yet.
    #[test]
    fn format_list_covers_installed_loaders() {
        // Alias types that shared-mime-info knows no filename glob for:
        // no extension can map to them, so they are not our gap.
        const NO_GLOB: &[&str] = &["image/x-qoi"];

        let ctx = gtk4::glib::MainContext::new();
        let _acquired = ctx.acquire().unwrap();
        let supported: Vec<String> = ctx
            .with_thread_default(|| ctx.block_on(glycin::Loader::supported_mime_types()))
            .unwrap()
            .into_iter()
            .map(|mime| mime.to_string())
            .collect();
        assert!(
            !supported.is_empty(),
            "no glycin loaders installed; cannot verify format coverage"
        );

        let supported_by_kina = image_mime_types();
        let diff = compare_loader_coverage(&supported_by_kina, &supported, NO_GLOB);

        if !diff.unmapped_from_loaders.is_empty() {
            eprintln!(
                "warning: glycin loaders advertise unmapped MIME types not in IMAGE_EXTENSIONS: {:?}",
                diff.unmapped_from_loaders
            );
        }

        assert!(
            diff.unsupported_by_loaders.is_empty(),
            "IMAGE_EXTENSIONS expects {:?} but installed glycin loaders do not advertise them",
            diff.unsupported_by_loaders
        );
    }

    #[test]
    fn loader_coverage_separates_blocking_gaps_from_unmapped_warnings() {
        use std::collections::BTreeSet;

        let supported_by_kina = BTreeSet::from([
            "image/bmp".to_string(),
            "image/jxl".to_string(),
            "image/png".to_string(),
        ]);
        let installed_loaders = vec![
            "image/png".to_string(),
            "image/x-bmp".to_string(),
            "image/vnd.radiance".to_string(),
            "image/x-qoi".to_string(),
        ];

        let diff =
            compare_loader_coverage(&supported_by_kina, &installed_loaders, &["image/x-qoi"]);

        assert_eq!(diff.unsupported_by_loaders, vec!["image/jxl".to_string()]);
        assert_eq!(
            diff.unmapped_from_loaders,
            vec!["image/vnd.radiance".to_string()]
        );
    }

    /// Adding a format to `IMAGE_EXTENSIONS` without registering its MIME
    /// type means double-clicking the file in Files still opens something
    /// else — the format works from the CLI and nowhere else (FR-9.1).
    #[test]
    fn desktop_entry_registers_every_image_format() {
        use std::collections::BTreeSet;

        let desktop = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/data/io.github.TheRealShek.Kina.desktop"
        ))
        .expect("desktop entry must be readable");
        let registered: BTreeSet<&str> = desktop
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .expect("desktop entry must declare MimeType")
            .split(';')
            .filter(|s| !s.is_empty())
            .collect();

        let unregistered: Vec<String> = image_mime_types()
            .into_iter()
            .filter(|mime| {
                !registered
                    .iter()
                    .any(|registered| gtk4::gio::content_type_equals(registered, mime))
            })
            .collect();
        assert!(
            unregistered.is_empty(),
            "IMAGE_EXTENSIONS opens {unregistered:?} but the .desktop MimeType line omits them"
        );
    }

    #[test]
    fn video_extensions() {
        assert!(is_video(Path::new("clip.mp4")));
        assert!(is_video(Path::new("CLIP.MKV")));
        assert!(is_video(Path::new("a/b.webm")));
        assert!(is_video(Path::new("v.mov")));
        assert!(!is_video(Path::new("photo.jpg")));
        assert!(!is_image(Path::new("clip.mp4")));
        // Videos are supported paths, but never images.
        assert!(is_supported(Path::new("clip.mp4")));
    }

    #[test]
    fn subtitle_extensions_attach_but_never_enter_navigation() {
        assert!(is_subtitle(Path::new("clip.en.SRT")));
        assert!(is_subtitle(Path::new("clip.vtt")));
        assert!(!is_subtitle(Path::new("clip.ass")));
        assert!(!is_supported(Path::new("clip.srt")));
    }
}
