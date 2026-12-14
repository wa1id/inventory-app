//! Per-area fixtures. Each workstream adds `impl TestDb { ... }` blocks or
//! free functions in its own file only.

pub mod authz;
pub mod console;
pub mod events;
pub mod identity;
pub mod platform;
pub mod printing;
