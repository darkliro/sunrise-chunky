//! Crate error type.

use thiserror::Error;

/// Every fallible operation in the crate returns this.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum Error {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error(
        "unknown shape '{0}'; expected one of: square, circle, ellipse, rectangle, diamond, star, triangle, pentagon, hexagon"
    )]
    UnknownShape(String),

    #[error("unknown pattern '{0}'; expected one of: loop, concentric, spiral, ring, strip")]
    UnknownPattern(String),

    #[error("a generation task is already running for world '{0}'")]
    TaskAlreadyRunning(String),

    #[error("no generation task is running")]
    NoTask,

    #[error("no paused task to continue")]
    NoPausedTask,

    #[error("value {0} is outside the world limit of +/-30000000")]
    PastWorldLimit(f64),

    #[error("{0}")]
    Message(String),
}

pub type Result<T> = std::result::Result<T, Error>;
