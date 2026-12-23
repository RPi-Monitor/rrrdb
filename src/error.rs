//! Public error type of the rrrdb crate.

use std::fmt;

/// Errors returned by the public API of rrrdb.
///
/// Validation errors and I/O errors are separate variants so that callers can
/// distinguish a bad specification from a filesystem problem.
/// Caller-input validation (`InvalidSpec`) is kept separate from internal
/// invariant violations (`InternalInvariant`, P64 A16/CA-4): the latter
/// signal a bug in the crate, not bad caller input.
///
/// # Example
///
/// ```
/// let err = rrrdb::Error::FileExists("example.rrd".into());
/// assert!(matches!(err, rrrdb::Error::FileExists(_)));
/// assert!(err.to_string().contains("file already exists"));
/// ```
#[derive(Debug)]
pub enum Error {
    /// A specification failed validation (details in the message).
    InvalidSpec(String),
    /// An internal invariant was violated — indicates a crate bug, not bad
    /// caller input (P64 A16/CA-4). Only reachable if a `validate()`
    /// precondition was bypassed.
    InternalInvariant(String),
    /// Two data sources share the same name.
    DuplicateDataSource(String),
    /// A data source type name is not a recognized RRDtool type, or
    /// `COMPUTE` was submitted as an input [`DataSourceSpec::Input`] instead
    /// of [`DataSourceSpec::compute`].
    ///
    /// [`DataSourceSpec::Input`]: crate::DataSourceSpec::Input
    /// [`DataSourceSpec::compute`]: crate::DataSourceSpec::compute
    UnsupportedDsType(String),
    /// The target file already exists and `overwrite` was not requested (ADR-0005).
    FileExists(String),
    /// The file exists but is not a readable, valid RRD file.
    CorruptFile(String),
    /// A timestamp submitted to `update` is invalid: not strictly after the
    /// file's `last_up`, or outside the native `time_t` range (P41).
    InvalidTimestamp(String),
    /// Underlying I/O error.
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidSpec(msg) => write!(f, "invalid specification: {msg}"),
            Error::InternalInvariant(msg) => write!(f, "internal invariant violated: {msg}"),
            Error::DuplicateDataSource(name) => write!(f, "duplicate data source name: {name}"),
            Error::UnsupportedDsType(t) => write!(f, "unsupported data source type: {t}"),
            Error::FileExists(path) => write!(f, "file already exists: {path}"),
            Error::CorruptFile(path) => write!(f, "corrupt RRD file: {path}"),
            Error::InvalidTimestamp(msg) => write!(f, "invalid timestamp: {msg}"),
            Error::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Error::Io(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn display_formats_each_variant() {
        assert_eq!(
            Error::InvalidSpec("bad".into()).to_string(),
            "invalid specification: bad"
        );
        assert_eq!(
            Error::InternalInvariant("boom".into()).to_string(),
            "internal invariant violated: boom"
        );
        assert_eq!(
            Error::DuplicateDataSource("ds".into()).to_string(),
            "duplicate data source name: ds"
        );
        assert_eq!(
            Error::UnsupportedDsType("COUNTER".into()).to_string(),
            "unsupported data source type: COUNTER"
        );
        assert_eq!(
            Error::FileExists("/tmp/x.rrd".into()).to_string(),
            "file already exists: /tmp/x.rrd"
        );
        assert_eq!(
            Error::CorruptFile("/tmp/x.rrd".into()).to_string(),
            "corrupt RRD file: /tmp/x.rrd"
        );
        assert_eq!(
            Error::InvalidTimestamp("too old".into()).to_string(),
            "invalid timestamp: too old"
        );
    }

    #[test]
    fn io_variant_displays_with_prefix() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert!(Error::Io(io_err).to_string().starts_with("I/O error: "));
    }

    #[test]
    fn io_error_converts_and_chains() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let err: Error = io_err.into();
        assert!(matches!(err, Error::Io(_)));
        assert!(err.source().is_some());
        assert!(Error::InvalidSpec("x".into()).source().is_none());
        assert!(Error::InternalInvariant("x".into()).source().is_none());
    }
}
