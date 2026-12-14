//! Thuis kernel: everything every feature needs.
//!
//! * Foundation (stable, shared by everyone): [`config`], [`error`], [`ids`],
//!   [`clock`], [`actor`], [`acting`], [`access`], [`permission`], [`scope`], [`module`]
//!   (the module contract and registry), [`migrations`], [`services`],
//!   [`boot`], [`people`], [`db`].
//! * Areas, each owned by one workstream (see `CONVENTIONS.md`, AREA MAP):
//!   [`identity`], [`authz`], [`audit`], [`events`], [`jobs`], [`files`],
//!   [`links`], [`notifications`], [`status`], [`settings`], [`secrets`],
//!   [`printing`].
//!
//! Module crates depend on this crate and `thuis-api`, never on `thuis-db`.

pub mod access;
pub mod acting;
pub mod actor;
pub mod boot;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod ids;
pub mod migrations;
pub mod module;
pub mod page;
pub mod people;
pub mod permission;
pub mod scope;
pub mod services;

pub mod audit;
pub mod authz;
pub mod events;
pub mod files;
pub mod identity;
pub mod jobs;
pub mod links;
pub mod notifications;
pub mod printing;
pub mod secrets;
pub mod settings;
pub mod status;

pub use access::{Access, SpaceKind, SpaceRole};
pub use actor::{AGENT_SCOPES, Actor, SessionKind};
pub use clock::{Clock, SharedClock, SystemClock};
pub use config::Config;
pub use error::{Error, Reason, Result};
pub use module::{
    ClientEntry, ConsolePages, ManifestContext, Module, ModuleMigrations, ModuleRegistry,
};
pub use page::{Page, PageQuery};
pub use permission::Permission;
pub use scope::SpaceScope;
