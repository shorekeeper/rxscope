//! Foundation types shared by every subsystem: errors, logging, timing and the lock-free queue used to move audio between threads.

pub mod error;
pub mod log;
pub mod pool;
pub mod ring;
pub mod time;

pub use error::{Error, Result};
pub use time::Instant;