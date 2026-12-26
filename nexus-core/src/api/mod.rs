//! Nexus API client module.
//!
//! Provides the HTTP client for communicating with the Nexus API.

mod client;
mod types;

pub use client::{
    read_bounded_body, read_bounded_text, NexusClient, DISPATCH_LIST_LIMIT, MAX_RESPONSE_BYTES,
};
pub use types::*;
