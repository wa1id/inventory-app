//! Mount points of the kernel areas. Each file belongs to one workstream
//! (see `CONVENTIONS.md`, AREA MAP); [`crate::router`] already merges them all
//! under `/api/v1`. Add routes inside your own file only, under your own path
//! prefixes, and tag them with your area's tag (`crate::openapi::tags`).

pub mod authz;
pub mod events;
pub mod identity;
pub mod platform;
pub mod printing;
