//! The crate's error type. Sensor, file and settings problems become values of this type, never panics.

use std::path::PathBuf;

/// Everything that can go wrong outside the render loop.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A sensor or OS counter is missing or failed. The HUD shows "n/a".
    #[error("sensor unavailable: {0}")]
    Sensor(String),
    /// A file could not be read or written.
    #[error("file {path}: {source}")]
    Io {
        /// The file involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// A settings file or environment variable could not be parsed.
    #[error("invalid {what}: {detail}")]
    Parse {
        /// What was being parsed (for example `CPU_BLOOM_FAKE_LOAD`).
        what: &'static str,
        /// Why it was rejected.
        detail: String,
    },
    /// The feature is not available on this platform.
    #[error("not supported on this platform: {0}")]
    Unsupported(&'static str),
}

/// Shorthand for results using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_readable() {
        let e = Error::Parse {
            what: "CPU_BLOOM_FAKE_LOAD",
            detail: "bad number".into(),
        };
        assert_eq!(e.to_string(), "invalid CPU_BLOOM_FAKE_LOAD: bad number");
        assert_eq!(Error::Sensor("gpu".into()).to_string(), "sensor unavailable: gpu");
    }
}
