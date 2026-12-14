//! Shared helpers of the inventory tests.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_inventory::InventoryModule;
use thuis_kernel::{ModuleRegistry, SpaceRole};
use thuis_testkit::{TestApp, TestResponse};
use uuid::Uuid;

/// The API prefix.
pub const API: &str = "/api/v1/inventory";

/// The app with the inventory module.
pub async fn app() -> TestApp {
    TestApp::with_modules(ModuleRegistry::new().register(InventoryModule).unwrap()).await
}

/// A person with a session.
#[derive(Debug, Clone)]
pub struct Who {
    pub id: Uuid,
    pub personal: Uuid,
    pub token: String,
}

/// A person with a seeded preset ("Partner", "Kid", "House-sitter") or
/// none (`""`).
pub async fn person(app: &TestApp, name: &str, preset: &str) -> Who {
    let user = app.db.user(name).await;
    if !preset.is_empty() {
        let p = app.db.preset(preset).await;
        app.db.set_preset(user.id, Some(p)).await;
    }
    let token = app.db.session(user.id).await;
    Who {
        id: user.id,
        personal: user.personal_space,
        token,
    }
}

/// The household admin.
pub async fn admin(app: &TestApp, name: &str) -> Who {
    let user = app.db.admin(name).await;
    let token = app.db.session(user.id).await;
    Who {
        id: user.id,
        personal: user.personal_space,
        token,
    }
}

/// A shared space with members.
pub async fn shared(app: &TestApp, name: &str, members: &[(&Who, SpaceRole)]) -> Uuid {
    let space = app.db.shared_space(name).await;
    for (who, role) in members {
        app.db.add_member(space, who.id, *role, None).await;
    }
    space
}

/// Any request: JSON body, If-Match version.
pub async fn call(
    app: &TestApp,
    method: Method,
    path: &str,
    token: Option<&str>,
    if_match: Option<i64>,
    body: Option<Value>,
) -> TestResponse {
    let mut b = Request::builder()
        .method(method)
        .uri(format!("{API}{path}"));
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if let Some(v) = if_match {
        b = b.header(header::IF_MATCH, format!("\"{v}\""));
    }
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => Body::empty(),
    };
    app.request(b.body(body).unwrap()).await
}

/// A raw body (photo bytes).
pub async fn upload(
    app: &TestApp,
    method: Method,
    path: &str,
    token: &str,
    bytes: Vec<u8>,
    content_type: &str,
) -> TestResponse {
    let request = Request::builder()
        .method(method)
        .uri(format!("{API}{path}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .unwrap();
    app.request(request).await
}

pub async fn get(app: &TestApp, path: &str, who: &Who) -> TestResponse {
    call(app, Method::GET, path, Some(&who.token), None, None).await
}

pub async fn post(app: &TestApp, path: &str, who: &Who, body: Value) -> TestResponse {
    call(app, Method::POST, path, Some(&who.token), None, Some(body)).await
}

pub async fn patch(
    app: &TestApp,
    path: &str,
    who: &Who,
    version: i64,
    body: Value,
) -> TestResponse {
    call(
        app,
        Method::PATCH,
        path,
        Some(&who.token),
        Some(version),
        Some(body),
    )
    .await
}

pub async fn delete(app: &TestApp, path: &str, who: &Who, version: i64) -> TestResponse {
    call(
        app,
        Method::DELETE,
        path,
        Some(&who.token),
        Some(version),
        None,
    )
    .await
}

/// Asserts a status, showing the body when it differs.
#[track_caller]
pub fn expect(r: &TestResponse, status: u16) -> Value {
    assert_eq!(
        r.status,
        StatusCode::from_u16(status).unwrap(),
        "body: {}",
        r.text()
    );
    if r.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&r.body).unwrap_or(Value::Null)
    }
}

pub fn id(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}

pub fn version(v: &Value) -> i64 {
    v["version"].as_i64().unwrap()
}

/// A place in `space`.
pub async fn place(app: &TestApp, who: &Who, space: Uuid, name: &str) -> Value {
    let r = post(
        app,
        "/places",
        who,
        json!({"space_id": space, "name": name}),
    )
    .await;
    expect(&r, 201)
}

/// A container in `place`.
pub async fn container(app: &TestApp, who: &Who, place: Uuid, name: &str) -> Value {
    let r = post(
        app,
        "/containers",
        who,
        json!({"place_id": place, "name": name, "visual_type": "box"}),
    )
    .await;
    expect(&r, 201)
}

/// An item in `container`.
pub async fn item(app: &TestApp, who: &Who, container: Uuid, name: &str, tags: &[&str]) -> Value {
    let r = post(
        app,
        "/items",
        who,
        json!({"container_id": container, "name": name, "tags": tags}),
    )
    .await;
    expect(&r, 201)
}

/// A place, a container in it and an item in that, in `space`.
pub async fn tree(app: &TestApp, who: &Who, space: Uuid) -> (Value, Value, Value) {
    let p = place(app, who, space, "Garage").await;
    let c = container(app, who, id(&p), "Tools").await;
    let i = item(app, who, id(&c), "Drill", &["werk"]).await;
    (p, c, i)
}

/// A real PNG of `w` x `h` (decodable, for thumbnails).
pub fn real_png(w: u32, h: u32, shade: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(w, h, image::Rgb([shade, 80, 120]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}
