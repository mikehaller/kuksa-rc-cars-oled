// SPDX-License-Identifier: Apache-2.0
//! Minimal leveled logging on stderr — no external dependencies.
//!
//! The global level is set once at startup (`--log <level>` or the
//! `log` config key, default `info`); messages of a level above the
//! current one are dropped.  Keeping this in-tree avoids pulling a
//! logging framework (and its transitive dependencies) into a lean
//! binary.

use std::sync::atomic::{AtomicU8, Ordering};

/// Severity levels, ordered from most to least severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Problems that make the run unusable.
    Error,
    /// Suspicious configuration or runtime conditions.
    Warn,
    /// Ordinary operational messages.
    Info,
    /// Verbose details for troubleshooting.
    Debug,
}

impl Level {
    /// Parse a level name (case-insensitive); `None` when unknown.
    pub fn parse(name: &str) -> Option<Level> {
        match name.to_ascii_lowercase().as_str() {
            "error" => Some(Level::Error),
            "warn" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            _ => None,
        }
    }

    /// The level name in lower case.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }

    /// All level names, for help texts and error messages.
    pub const NAMES: &'static str = "error, warn, info, debug";
}

/// Global log level; index 2 is [`Level::Info`].
static LEVEL: AtomicU8 = AtomicU8::new(2);

/// Set the global log level (startup only, before logging).
pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

/// The current global log level.
pub fn level() -> Level {
    match LEVEL.load(Ordering::Relaxed) {
        0 => Level::Error,
        1 => Level::Warn,
        2 => Level::Info,
        _ => Level::Debug,
    }
}

/// Whether a message of `level` would be emitted right now.
pub fn enabled(level: Level) -> bool {
    level as u8 <= LEVEL.load(Ordering::Relaxed)
}

/// Emit one leveled line on stderr (used by the `log_*!` macros).
pub fn emit(level: Level, msg: &str) {
    if enabled(level) {
        eprintln!("[{}] {}", level.as_str(), msg);
    }
}

/// Log an error message.
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Error, &format!($($arg)*))
    };
}

/// Log a warning message.
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Warn, &format!($($arg)*))
    };
}

/// Log an informational message.
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Info, &format!($($arg)*))
    };
}

/// Log a debug message.
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Debug, &format!($($arg)*))
    };
}
