//! Diagnostic logging defaults to on. Set `KINA_LOG=0` to disable it.
//! When unset, `OPEN_MPV_LOG` remains the fallback. Disabled `applog!`
//! calls only check an atomic bool. Lines carry monotonic ms since launch so the
//! log doubles as a performance trace against the NFR-1 budgets.
//! Never log from the render path (`ImageView::snapshot`).

use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();

/// Anchor the timestamp clock; called first thing in `main`.
pub(crate) fn init() {
    START.get_or_init(Instant::now);
    if enabled() {
        crate::applog!("logging enabled");
    }
}

pub(crate) fn enabled() -> bool {
    *ENABLED.get_or_init(|| {
        enabled_for(
            std::env::var_os("KINA_LOG").as_deref(),
            std::env::var_os("OPEN_MPV_LOG").as_deref(),
        )
    })
}

fn enabled_for(value: Option<&std::ffi::OsStr>, legacy: Option<&std::ffi::OsStr>) -> bool {
    value.or(legacy) != Some(std::ffi::OsStr::new("0"))
}

pub(crate) fn write(args: std::fmt::Arguments) {
    let ms = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    eprintln!("kina [{ms:9.1} ms] {args}");
}

/// Skip formatting arguments when diagnostic logging is disabled.
#[macro_export]
macro_rules! applog {
    ($($arg:tt)*) => {
        if $crate::log::enabled() {
            $crate::log::write(format_args!($($arg)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logging_is_on_unless_explicitly_disabled() {
        let off = Some(std::ffi::OsStr::new("0"));
        let on = Some(std::ffi::OsStr::new("1"));

        assert!(enabled_for(None, None));
        assert!(enabled_for(Some(std::ffi::OsStr::new("")), off));
        assert!(enabled_for(on, off));
        assert!(!enabled_for(off, on));
        assert!(!enabled_for(None, off));
    }
}
