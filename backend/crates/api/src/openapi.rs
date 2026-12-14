//! The OpenAPI 3.1 document's fixed parts. Paths come from the
//! `#[utoipa::path]` handlers collected by the routers.

use std::collections::BTreeMap;

use thuis_kernel::module::operations_mut;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::Problem;
use crate::extract::SESSION_COOKIE;

/// Security scheme names for `#[utoipa::path(security(...))]`.
pub const BEARER: &str = "bearer";
/// The web console's cookie.
pub const COOKIE: &str = "session_cookie";

/// Operation ids used more than once, or not at all, in `doc` (each entry
/// names the id and its paths). OpenAPI requires unique ids, and the Swift
/// client generator names its methods after them, so `thuis openapi` and the
/// tests refuse a document with any. Convention:
/// `operation_id = "<area or module key>_<entity>_<verb>"`.
pub fn duplicate_operation_ids(doc: &utoipa::openapi::OpenApi) -> Vec<String> {
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut missing = Vec::new();
    let mut paths = doc.paths.paths.clone();
    for (path, item) in &mut paths {
        for operation in operations_mut(item) {
            match &operation.operation_id {
                Some(id) => seen.entry(id.clone()).or_default().push(path.clone()),
                None => missing.push(format!("{path}: no operation_id")),
            }
        }
    }
    seen.into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(id, paths)| format!("{id}: {}", paths.join(", ")))
        .chain(missing)
        .collect()
}

/// Tag names, one per area, so the generated clients group operations.
pub mod tags {
    /// Health and readiness.
    pub const SYSTEM: &str = "system";
    /// The signed-in person.
    pub const ME: &str = "me";
    /// Invites, sessions, sign-in.
    pub const IDENTITY: &str = "identity";
    /// Permissions, presets, spaces, people.
    pub const AUTHZ: &str = "authz";
    /// Events (SSE), notifications.
    pub const EVENTS: &str = "events";
    /// Files, links, audit, system status, settings.
    pub const PLATFORM: &str = "platform";
    /// Label printing: jobs, printer status, the print agent.
    pub const PRINTING: &str = "printing";
}

/// The document root.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Thuis API",
        description = "The household home platform. Every row belongs to a space; \
                       access = admin, or permission held and space role high enough."
    ),
    tags(
        (name = "system", description = "Health and readiness"),
        (name = "me", description = "The signed-in person, their spaces, permissions and modules"),
        (name = "identity", description = "Invites, sessions and sign-in"),
        (name = "authz", description = "Permissions, presets, spaces and people"),
        (name = "events", description = "Live updates and notifications"),
        (name = "platform", description = "Files, links, audit log, system status, settings"),
        (name = "printing", description = "Label printing: jobs, printer status, the print agent"),
    ),
    components(schemas(Problem)),
    modifiers(&SecuritySchemes)
)]
pub struct ApiDoc;

struct SecuritySchemes;

impl Modify for SecuritySchemes {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            BEARER,
            SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
        );
        components.add_security_scheme(
            COOKIE,
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(SESSION_COOKIE))),
        );
    }
}
