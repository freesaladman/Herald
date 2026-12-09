//! JSON watch provider for Herald: polls one URL, extracts a value by JSON pointer and
//! reports changes or threshold and regex matches.

pub mod client;
pub mod connection;
pub mod settings;
pub mod watch;

pub use connection::JsonProviderFactory;
