//! The OpenAPI 3.1 document's fixed parts. Paths come from the
//! `#[utoipa::path]` handlers collected by the routers.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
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

/// Every `$ref` in `doc` that points at nothing in it. The client
/// generators cannot resolve one (the iPhone client's `prepare.mjs` stops
/// on it), so `thuis openapi` and the tests refuse a document with any.
///
/// The usual cause is an enum only a query parameter uses: utoipa writes a
/// `$ref` for an `IntoParams` field but collects schemas from request and
/// response bodies only. Publish such a schema with the module's routes
/// (returns: `QuerySchemas` in `modules/returns/src/lib.rs`).
pub fn unresolved_references(doc: &utoipa::openapi::OpenApi) -> Vec<String> {
    let value = match serde_json::to_value(doc) {
        Ok(value) => value,
        Err(err) => return vec![format!("the document does not serialise: {err}")],
    };
    let mut references = BTreeSet::new();
    collect_references(&value, &mut references);
    references
        .into_iter()
        .filter(|reference| match reference.strip_prefix('#') {
            // A JSON pointer into this document (`#/components/schemas/X`).
            Some(pointer) => value.pointer(pointer).is_none(),
            // Another document: nothing here can resolve it.
            None => true,
        })
        .collect()
}

fn collect_references(value: &Value, into: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                match (key.as_str(), child) {
                    ("$ref", Value::String(reference)) => {
                        into.insert(reference.clone());
                    }
                    _ => collect_references(child, into),
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_references(child, into);
            }
        }
        _ => {}
    }
}

/// The operation extension that marks an operation the apps never call:
/// `"x-thuis-audience": "agent" | "browser" | "console" | "probe"` (the
/// values are in [`audience`]). An operation without it is for the apps;
/// the iPhone client keeps exactly those. Set it in the handler's
/// `#[utoipa::path(..., extensions(("x-thuis-audience" = json!("agent"))))]`;
/// operation ids stay as they are. CONVENTIONS.md §6 has the rule.
pub const AUDIENCE: &str = "x-thuis-audience";

/// The values of [`AUDIENCE`].
pub mod audience {
    /// A machine credential (`AgentAuth`): the print agent and
    /// thuis-backup.
    pub const AGENT: &str = "agent";
    /// A page or form a browser opens by its URL (invites, the console's QR
    /// code, login links). App builds up to 20 open `/invite/{code}` in
    /// ASWebAuthenticationSession; no app calls them as an API.
    pub const BROWSER: &str = "browser";
    /// The admin web console's own tools: the cookie session's CSRF token
    /// and sign-out form, background jobs, the audit log.
    pub const CONSOLE: &str = "console";
    /// Container health probes (`/healthz`, `/readyz`).
    pub const PROBE: &str = "probe";
    /// Every value.
    pub const ALL: &[&str] = &[AGENT, BROWSER, CONSOLE, PROBE];
}

/// The audience of every operation that has one, by operation id.
pub fn audiences(doc: &utoipa::openapi::OpenApi) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut paths = doc.paths.paths.clone();
    for item in paths.values_mut() {
        for operation in operations_mut(item) {
            let value = operation
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.get(AUDIENCE));
            if let (Some(id), Some(value)) = (&operation.operation_id, value) {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                found.insert(id.clone(), value);
            }
        }
    }
    found
}

/// Operations whose [`AUDIENCE`] is not one of [`audience::ALL`] (a typo
/// would put a console tool back in the app's client).
pub fn unknown_audiences(doc: &utoipa::openapi::OpenApi) -> Vec<String> {
    audiences(doc)
        .into_iter()
        .filter(|(_, value)| !audience::ALL.contains(&value.as_str()))
        .map(|(id, value)| format!("{id}: {AUDIENCE} {value:?}"))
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

#[cfg(test)]
mod tests {
    use utoipa::openapi::extensions::ExtensionsBuilder;
    use utoipa::openapi::path::{HttpMethod, OperationBuilder, PathItem};
    use utoipa::openapi::schema::{ObjectBuilder, Ref};
    use utoipa::openapi::{ComponentsBuilder, OpenApiBuilder, PathsBuilder};

    use super::*;

    fn operation(id: &str, audience: Option<&str>) -> PathItem {
        let mut operation = OperationBuilder::new().operation_id(Some(id));
        if let Some(audience) = audience {
            operation = operation.extensions(Some(
                ExtensionsBuilder::new().add(AUDIENCE, audience).build(),
            ));
        }
        PathItem::new(HttpMethod::Get, operation.build())
    }

    #[test]
    fn references_to_nothing_are_found() {
        let holder = ObjectBuilder::new()
            .property("filter", Ref::from_schema_name("CaseFilter"))
            .property("page", Ref::from_schema_name("Page"))
            .build();
        let mut doc = OpenApiBuilder::new()
            .components(Some(
                ComponentsBuilder::new()
                    .schema("Holder", holder)
                    .schema("Page", ObjectBuilder::new().build())
                    .build(),
            ))
            .build();
        assert_eq!(
            unresolved_references(&doc),
            vec!["#/components/schemas/CaseFilter".to_owned()]
        );
        doc.components
            .as_mut()
            .unwrap()
            .schemas
            .insert("CaseFilter".into(), ObjectBuilder::new().build().into());
        assert_eq!(unresolved_references(&doc), Vec::<String>::new());
    }

    #[test]
    fn audiences_are_read_per_operation_and_checked() {
        let doc = OpenApiBuilder::new()
            .paths(
                PathsBuilder::new()
                    .path("/a", operation("area_a_get", None))
                    .path("/b", operation("area_b_get", Some(audience::AGENT)))
                    .path("/c", operation("area_c_get", Some("agents"))),
            )
            .build();
        let found = audiences(&doc);
        assert_eq!(found.get("area_a_get"), None);
        assert_eq!(found.get("area_b_get").map(String::as_str), Some("agent"));
        assert_eq!(
            unknown_audiences(&doc),
            vec![r#"area_c_get: x-thuis-audience "agents""#.to_owned()]
        );
    }
}
