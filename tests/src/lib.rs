//! Integration and unit tests for nexus-core modules.

/// A client that leaves the machine identity of the user alone.
#[cfg(test)]
fn test_client(
    url: &str,
    token: Option<String>,
) -> Result<nexus_core::api::NexusClient, nexus_core::Error> {
    nexus_core::api::NexusClient::with_machine_id(url, token, Some("test-machine".into()))
}

#[cfg(test)]
mod auth_tests;

#[cfg(test)]
mod client_tests;

#[cfg(test)]
mod config_tests;

#[cfg(test)]
mod error_tests;

#[cfg(test)]
mod export_limit_tests;

#[cfg(test)]
mod link_tests;

#[cfg(test)]
mod project_token_tests;

#[cfg(test)]
mod classification_tests;
#[cfg(test)]
mod code_signals_tests;
#[cfg(test)]
mod settings_tests;

#[cfg(test)]
mod dispatch_tests;

#[cfg(test)]
mod sync_tests;

#[cfg(test)]
mod types_tests;
