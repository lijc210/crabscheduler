//! Shared domain model, API contracts and scheduling primitives.
//!
//! This crate is intentionally free of I/O and transport concerns so that the
//! control plane (`cs-server`) and the executor (`cs-agent`) can share a single
//! source of truth for the wire protocol.

pub mod api;
pub mod error;
pub mod model;
pub mod release;
pub mod schedule;

pub use error::{CsError, CsResult};
