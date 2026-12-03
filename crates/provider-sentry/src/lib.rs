//! Sentry provider for Herald: polls the issues API and reports new and regressed issues.

pub mod client;
pub mod connection;
pub mod issues;

pub use connection::SentryProviderFactory;
