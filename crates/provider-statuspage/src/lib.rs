//! Status page provider for Herald: polls an Atlassian Statuspage-compatible JSON API and
//! reports incidents and component status changes.

pub mod client;
pub mod components;
pub mod connection;
pub mod incidents;

pub use connection::StatusPageProviderFactory;
