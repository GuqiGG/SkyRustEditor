use std::fmt;

/// Every failure carries the file it came from and a human-readable reason,
/// so the UI can tell the user exactly which file broke and why.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Error {
    pub kind: ErrorKind,
    pub path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ErrorKind {
    /// Data ended before a structure was complete.
    Truncated,
    /// Magic number or version not recognised.
    BadMagic,
    /// Structure is well-formed but uses something we don't support yet.
    Unsupported,
    /// Structure is malformed.
    Invalid,
    /// File or directory missing.
    NotFound,
    /// Browser / IO failure.
    Io,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, path: None, message: message.into() }
    }
    pub fn truncated(what: impl fmt::Display) -> Self {
        Self::new(ErrorKind::Truncated, format!("unexpected end of data while reading {what}"))
    }
    pub fn bad_magic(expected: impl fmt::Display, found: impl fmt::Display) -> Self {
        Self::new(ErrorKind::BadMagic, format!("expected {expected}, found {found}"))
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unsupported, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Io, message)
    }
    /// Attach the file path, keeping an already-attached (more specific) one.
    pub fn at(mut self, path: impl Into<String>) -> Self {
        if self.path.is_none() {
            self.path = Some(path.into());
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{p}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}

/// `result.at(path)` on any `Result<T, Error>`.
pub trait ResultExt<T> {
    fn at(self, path: impl Into<String>) -> Result<T>;
}

impl<T> ResultExt<T> for Result<T> {
    fn at(self, path: impl Into<String>) -> Result<T> {
        self.map_err(|e| e.at(path))
    }
}
