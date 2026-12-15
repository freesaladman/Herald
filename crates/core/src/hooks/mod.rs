//! Hook matching and running.

pub mod explain;
pub mod gate;
pub mod matcher;
pub mod runner;

pub use explain::{HookExplain, explain, preview};
pub use gate::HookGate;
pub use matcher::{
    CompiledHookFilter, MissingPlaceholder, expand, lookup, match_table, type_matches,
};
pub(crate) use runner::placeholder_paths;
pub use runner::{HookRunner, RunNowError};
