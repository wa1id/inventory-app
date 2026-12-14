//! What recognition writes to the logs: the outcome, timings, the model and
//! token counts; never the key, the photo, the hint or the suggestion.
//!
//! Its own test binary: it installs a process-wide subscriber at TRACE (with
//! the `log` bridge, so reqwest and hyper are captured too) and reads back
//! everything written.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::*;
use serde_json::json;
use thuis_recognize::RecognizeConfig;
use thuis_recognize::config::{BASE_URL_VAR, KEY_FILE_VAR};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

#[tokio::test]
async fn the_logs_never_hold_the_key_the_photo_the_hint_or_the_suggestion() {
    let logs = Captured::default();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish()
        .try_init()
        .expect("the only subscriber in this test binary");

    // The key comes from a file, as in production.
    let dir = std::env::temp_dir().join(format!("thuis-recognize-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let key_file = dir.join("anthropic_api_key");
    std::fs::write(&key_file, format!("{KEY}\n")).unwrap();
    let api = MockApi::start(Reply::answer(json!({
        "identified": true,
        "name": "Zebra-striped teapot",
        "category": "Kitchenware",
        "tags": ["porcelain"],
        "confidence": 0.8
    })))
    .await;
    let path = key_file.to_str().unwrap().to_owned();
    let base = api.url.to_string();
    let config = RecognizeConfig::load(&move |name: &str| match name {
        KEY_FILE_VAR => Some(path.clone()),
        BASE_URL_VAR => Some(base.clone()),
        _ => None,
    })
    .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(config.is_enabled());
    assert!(!format!("{config:?}").contains(KEY));
    let app = app(RecognizeConfig {
        tuning: quick(),
        ..config
    })
    .await;
    let people = people(&app).await;

    // A suggestion with a hint, then failures whose bodies echo the key.
    let hint = "Grandmas%20secret%20kettle";
    let ok = recognize(
        &app,
        Some(&people.kid),
        &format!("name_hint={hint}"),
        Some("image/jpeg"),
        jpeg(),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert_eq!(ok.value()["suggestion"]["category"], "Kitchenware");
    api.script([
        Reply::error(
            401,
            "authentication_error",
            &format!("invalid x-api-key: {KEY}"),
        ),
        Reply::error(500, "api_error", &format!("upstream saw {KEY}")),
        Reply::error(500, "api_error", &format!("upstream saw {KEY}")),
        Reply::Json(
            200,
            vec![],
            json!({"content": [{"type": "text", "text": "Porcelain kettle shaped like a zebra"}]}),
        ),
    ]);
    for _ in 0..3 {
        let response = recognize_jpeg(&app, &people.kid).await;
        assert!(!response.text().contains(KEY));
        assert!(
            response
                .headers
                .iter()
                .all(|(_, v)| !v.as_bytes().windows(KEY.len()).any(|w| w == KEY.as_bytes()))
        );
    }
    // The key reached the API, in the header only.
    assert!(api.seen().iter().all(|s| s.headers["x-api-key"] == KEY));

    let text = logs.text();
    assert!(
        text.contains("recognition finished"),
        "nothing logged?\n{text}"
    );
    assert!(text.contains("outcome=\"suggested\""), "{text}");
    assert!(text.contains("input_tokens=1500"), "{text}");
    assert!(text.contains("hinted=true"), "{text}");
    assert!(text.contains("recognition failed"), "{text}");
    assert!(text.contains("request_id=\"req_401\""), "{text}");
    let photo_b64 = STANDARD.encode(jpeg());
    for secret in [
        KEY,
        "TESTKEY",
        "Grandmas",
        "secret kettle",
        "Zebra-striped",
        "Kitchenware",
        "porcelain",
        "Porcelain kettle",
        &photo_b64[..40],
        "Identify the item",
        "household objects",
    ] {
        assert!(!text.contains(secret), "the logs hold {secret:?}:\n{text}");
    }
}
