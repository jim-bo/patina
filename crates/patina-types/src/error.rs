use thiserror::Error;

/// Errors shared by every source and store implementation.
#[derive(Debug, Error)]
pub enum PatinaError {
    #[error("unsupported: {0}")]
    Unsupported(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("tile {level}/{col}/{row} is outside the slide")]
    TileOutOfRange { level: u32, col: u64, row: u64 },

    /// A save was based on an older revision than the one stored.
    #[error("conflict: expected revision {expected}, found {actual}")]
    Conflict { expected: u64, actual: u64 },

    /// The signed-in user may not do this; the message says why.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// The server can't take what was sent; the message says why. Sending
    /// the same again won't help.
    #[error("{0}")]
    Invalid(String),

    /// Not signed in, or the sign-in has expired.
    #[error("not signed in: {0}")]
    Unauthorized(String),

    #[error("slide backend error: {0}")]
    Backend(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T, E = PatinaError> = std::result::Result<T, E>;
