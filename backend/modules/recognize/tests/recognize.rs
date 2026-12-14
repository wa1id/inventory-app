//! The recognize endpoints against a local stand-in for the Messages API:
//! success, refusals and unreadable answers, provider errors, timeouts,
//! oversized and wrong photos, the limits, and who may ask.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::*;
use serde_json::{Value, json};
use thuis_recognize::prompt::{DUTCH, Language, SYSTEM_PROMPT, USER_PROMPT, user_prompt};
use thuis_recognize::{RateLimits, RecognizeConfig, RecognizeResult, RecognizeStatus, Tuning};

#[tokio::test]
async fn suggests_a_name_category_and_tags() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;

    let response = recognize_jpeg(&app, &people.kid).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let result: RecognizeResult = response.json();
    assert_eq!(
        response.value(),
        json!({
            "outcome": "suggested",
            "suggestion": {
                "name": "Cordless drill",
                "category": "Power Tools",
                "tags": ["dewalt", "18v"],
                "confidence": 0.92
            }
        })
    );
    assert!(result.suggestion.is_some());

    // The request is the contract's.
    let seen = api.seen();
    assert_eq!(seen.len(), 1);
    let call = &seen[0];
    assert_eq!(call.headers["x-api-key"], KEY);
    assert_eq!(call.headers["anthropic-version"], "2026-10-21");
    assert_eq!(call.headers["content-type"], "application/json");
    assert!(call.headers.get("authorization").is_none());
    let body = &call.body;
    assert_eq!(body["model"], "claude-haiku-5-5");
    assert_eq!(body["max_tokens"], 4096);
    assert_eq!(body["system"], SYSTEM_PROMPT);
    assert_eq!(body["output_config"]["effort"], "low");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(
        body["output_config"]["format"]["schema"]["required"],
        json!(["identified", "name", "category", "tags", "confidence"])
    );
    for absent in ["temperature", "top_p", "top_k", "thinking"] {
        assert!(body.get(absent).is_none(), "{absent}");
    }
    let content = &body["messages"][0]["content"];
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["source"]["type"], "base64");
    assert_eq!(content[0]["source"]["media_type"], "image/jpeg");
    assert_eq!(
        STANDARD
            .decode(content[0]["source"]["data"].as_str().unwrap())
            .unwrap(),
        jpeg()
    );
    // In the person's language: Dutch, the default.
    assert_eq!(
        content[1],
        json!({"type": "text", "text": user_prompt(None, Language::Nl)})
    );
}

#[tokio::test]
async fn suggestions_come_in_the_persons_language() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;
    let text = |i: usize| {
        api.seen()[i].body["messages"][0]["content"][1]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    // A Dutch person (the default) is answered in Dutch.
    assert_eq!(recognize_jpeg(&app, &people.kid).await.status, 200);
    assert_eq!(text(0), format!("{USER_PROMPT}\n\n{DUTCH}"));

    // `language` overrides it, both ways.
    for (i, (query, expected)) in [
        ("language=en", USER_PROMPT.to_owned()),
        ("language=nl", format!("{USER_PROMPT}\n\n{DUTCH}")),
    ]
    .into_iter()
    .enumerate()
    {
        let response = recognize(&app, Some(&people.kid), query, Some("image/jpeg"), jpeg()).await;
        assert_eq!(response.status, 200, "{}", response.text());
        assert_eq!(text(i + 1), expected, "{query}");
    }

    // Someone who chose English gets today's English question.
    let ann = app.db.user("Ann").await;
    let preset = app.db.preset("Kid").await;
    app.db.set_preset(ann.id, Some(preset)).await;
    sqlx::query("UPDATE core.users SET locale = 'en' WHERE id = $1")
        .bind(ann.id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let token = app.db.session(ann.id).await;
    assert_eq!(recognize_jpeg(&app, &token).await.status, 200);
    assert_eq!(text(3), USER_PROMPT);
}

#[tokio::test]
async fn the_type_sent_is_read_from_the_bytes() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;
    // A WebP declared as JPEG (what today's app did for months), and one
    // sent as plain bytes: both reach the API as image/webp.
    for content_type in [Some("image/jpeg"), Some("application/octet-stream"), None] {
        let response = recognize(&app, Some(&people.kid), "", content_type, webp()).await;
        assert_eq!(response.status, 200, "{}", response.text());
    }
    for call in api.seen() {
        assert_eq!(
            call.body["messages"][0]["content"][0]["source"]["media_type"],
            "image/webp"
        );
    }
}

#[tokio::test]
async fn a_name_hint_steers_the_question_and_wins() {
    let api = MockApi::start(Reply::answer(json!({
        "identified": true,
        "name": "Angle Grinder (corded, 125mm)",
        "category": "Power Tools",
        "tags": ["grinder"],
        "confidence": 0.7
    })))
    .await;
    let app = app(api.config()).await;
    let people = people(&app).await;

    let response = recognize(
        &app,
        Some(&people.partner),
        "name_hint=%20%20Angle%0A%0Agrinder%20",
        Some("image/jpeg"),
        jpeg(),
    )
    .await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.value()["suggestion"]["name"], "Angle grinder");
    assert_eq!(
        api.seen()[0].body["messages"][0]["content"][1]["text"],
        user_prompt(Some("Angle grinder"), Language::Nl)
    );

    // A blank hint is no hint.
    recognize(
        &app,
        Some(&people.partner),
        "name_hint=%20",
        Some("image/jpeg"),
        jpeg(),
    )
    .await;
    assert_eq!(
        api.seen()[1].body["messages"][0]["content"][1]["text"],
        user_prompt(None, Language::Nl)
    );

    // 80 characters is fine, 81 is a 422 and no call.
    let ok = format!("name_hint={}", "a".repeat(80));
    assert_eq!(
        recognize(&app, Some(&people.partner), &ok, Some("image/jpeg"), jpeg())
            .await
            .status,
        200
    );
    let long = format!("name_hint={}", "a".repeat(81));
    let response = recognize(
        &app,
        Some(&people.partner),
        &long,
        Some("image/jpeg"),
        jpeg(),
    )
    .await;
    assert_problem(
        &response,
        422,
        "invalid",
        "The name can be at most 80 characters.",
    );
    // The reason the app shows in its own words, with the field and limit.
    let refused = response.value();
    assert_eq!(refused["reason"], "recognize.hint_too_long");
    assert_eq!(refused["params"]["field"], "name_hint");
    assert_eq!(refused["params"]["max"], "80");
    assert_eq!(api.calls(), 3);
}

#[tokio::test]
async fn unrecognized_photos_are_a_200_without_a_suggestion() {
    let refusal = Reply::Json(
        200,
        vec![],
        json!({
            "content": [],
            "stop_reason": "refusal",
            "stop_details": {"type": "refusal", "category": "general_harms", "explanation": "x"},
            "usage": {"input_tokens": 10, "output_tokens": 0}
        }),
    );
    let not_json = Reply::Json(
        200,
        vec![],
        json!({"content": [{"type": "text", "text": "It's a drill!"}], "stop_reason": "end_turn"}),
    );
    let cut_off = Reply::Json(
        200,
        vec![],
        json!({"content": [{"type": "thinking", "thinking": ""}], "stop_reason": "max_tokens"}),
    );
    let not_identified = Reply::answer(json!({
        "identified": false, "name": null, "category": null, "tags": [], "confidence": 0.1
    }));
    let no_name = Reply::answer(json!({
        "identified": true, "name": "   ", "category": "Tools", "tags": [], "confidence": 0.4
    }));
    let wrong_shape = Reply::answer(json!({"identified": "yes"}));
    let api = MockApi::start(Reply::drill()).await;
    api.script([
        refusal,
        not_json,
        cut_off,
        not_identified,
        no_name,
        wrong_shape,
    ]);
    let app = app(api.config()).await;
    let people = people(&app).await;

    for i in 0..6 {
        let response = recognize_jpeg(&app, &people.admin).await;
        assert_eq!(response.status, 200, "case {i}: {}", response.text());
        assert_eq!(
            response.value(),
            json!({"outcome": "unrecognized", "suggestion": null}),
            "case {i}"
        );
    }
    // None of these is retried.
    assert_eq!(api.calls(), 6);
}

#[tokio::test]
async fn provider_errors_become_plain_503s() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config_with(quick())).await;
    let people = people(&app).await;
    let not_working = "Photo recognition isn't working right now.";
    let busy = "Photo recognition is busy. Try again in a minute.";

    // A 500 is retried once; the second answer counts.
    api.script([Reply::error(500, "api_error", "Internal server error")]);
    let response = recognize_jpeg(&app, &people.kid).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(api.calls(), 2);

    // Two 500s: not working.
    api.script([
        Reply::error(500, "api_error", "Internal server error"),
        Reply::error(502, "api_error", "Bad gateway"),
    ]);
    assert_problem(
        &recognize_jpeg(&app, &people.kid).await,
        503,
        "unavailable",
        not_working,
    );
    assert_eq!(api.calls(), 4);

    // Overloaded twice: busy, with the default wait.
    api.script([
        Reply::error(529, "overloaded_error", "Overloaded"),
        Reply::error(529, "overloaded_error", "Overloaded"),
    ]);
    let response = recognize_jpeg(&app, &people.kid).await;
    assert_problem(&response, 503, "unavailable", busy);
    assert_eq!(response.header("retry-after"), Some("60"));
    assert_eq!(api.calls(), 6);

    // Rate limited by the API: busy at once (no retry), its wait passed on.
    api.script([Reply::Json(
        429,
        vec![("retry-after", "7".into())],
        json!({"type": "error", "error": {"type": "rate_limit_error", "message": "slow down"}}),
    )]);
    let response = recognize_jpeg(&app, &people.kid).await;
    assert_problem(&response, 503, "unavailable", busy);
    assert_eq!(response.header("retry-after"), Some("7"));
    assert_eq!(api.calls(), 7);

    // A bad key or a refused request: not working, no retry.
    for (status, kind) in [
        (401, "authentication_error"),
        (403, "permission_error"),
        (400, "invalid_request_error"),
        (404, "not_found_error"),
    ] {
        let before = api.calls();
        api.script([Reply::error(status, kind, "nope")]);
        let response = recognize_jpeg(&app, &people.kid).await;
        assert_problem(&response, 503, "unavailable", not_working);
        assert!(response.header("retry-after").is_none());
        assert_eq!(api.calls(), before + 1, "{status}");
    }
}

#[tokio::test]
async fn an_unreachable_api_is_not_working() {
    // A port nobody listens on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let config = RecognizeConfig::new(thuis_recognize::ApiKey::new(KEY).unwrap(), url);
    let app = app(config).await;
    let people = people(&app).await;
    assert_problem(
        &recognize_jpeg(&app, &people.kid).await,
        503,
        "unavailable",
        "Photo recognition isn't working right now.",
    );
}

#[tokio::test]
async fn a_slow_api_times_out() {
    let api = MockApi::start(Reply::Slow(
        Duration::from_secs(5),
        Box::new(Reply::drill()),
    ))
    .await;
    let app = app(api.config_with(Tuning {
        call_timeout: Duration::from_millis(400),
        ..quick()
    }))
    .await;
    let people = people(&app).await;
    let started = std::time::Instant::now();
    assert_problem(
        &recognize_jpeg(&app, &people.kid).await,
        503,
        "unavailable",
        "Photo recognition took too long. Try again.",
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );

    // A retry is only made when time is left for it.
    let api = MockApi::start(Reply::Slow(
        Duration::from_millis(300),
        Box::new(Reply::error(500, "api_error", "x")),
    ))
    .await;
    let second = common::app(api.config_with(Tuning {
        call_timeout: Duration::from_millis(500),
        retry_delay: Duration::from_millis(300),
        ..quick()
    }))
    .await;
    let token = kid_token(&second).await;
    assert_problem(
        &recognize_jpeg(&second, &token).await,
        503,
        "unavailable",
        "Photo recognition isn't working right now.",
    );
    assert_eq!(api.calls(), 1);
}

async fn kid_token(app: &thuis_testkit::TestApp) -> String {
    let kid = app.db.user("Noor").await;
    let preset = app.db.preset("Kid").await;
    app.db.set_preset(kid.id, Some(preset)).await;
    app.db.session(kid.id).await
}

#[tokio::test]
async fn bad_photos_are_refused_before_any_call() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;
    let kid = Some(people.kid.as_str());

    // Larger than 5 MiB, declared: refused before reading.
    let mut big = jpeg();
    big.resize(5 * 1024 * 1024 + 1, 0);
    let response = recognize(&app, kid, "", Some("image/jpeg"), big.clone()).await;
    assert_problem(
        &response,
        413,
        "payload_too_large",
        "The photo is larger than 5 MB.",
    );
    // Every refusal carries the reason the app translates.
    assert_eq!(response.value()["reason"], "recognize.photo_too_large");
    assert_eq!(response.value()["params"]["max_bytes"], "5242880");

    // Larger than 5 MiB, streamed without a length.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
        big.chunks(64 * 1024).map(|c| Ok(c.to_vec())).collect();
    let request = http::Request::builder()
        .method("POST")
        .uri("/api/v1/recognize")
        .header("authorization", format!("Bearer {}", people.kid))
        .header("content-type", "image/jpeg")
        .body(axum::body::Body::from_stream(futures_util::stream::iter(
            chunks,
        )))
        .unwrap();
    let response = app.request(request).await;
    assert_problem(
        &response,
        413,
        "payload_too_large",
        "The photo is larger than 5 MB.",
    );
    assert_eq!(response.value()["reason"], "recognize.photo_too_large");

    // Exactly 5 MiB is fine.
    big.truncate(5 * 1024 * 1024);
    assert_eq!(
        recognize(&app, kid, "", Some("image/jpeg"), big)
            .await
            .status,
        200
    );
    assert_eq!(api.calls(), 1);

    // Empty.
    let response = recognize(&app, kid, "", Some("image/jpeg"), Vec::new()).await;
    assert_problem(&response, 422, "invalid", "The photo is empty.");
    assert_eq!(response.value()["reason"], "recognize.photo_empty");

    // Cut off on the way.
    let broken: Vec<Result<Vec<u8>, std::io::Error>> = vec![
        Ok(jpeg()),
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "gone",
        )),
    ];
    let request = http::Request::builder()
        .method("POST")
        .uri("/api/v1/recognize")
        .header("authorization", format!("Bearer {}", people.kid))
        .header("content-type", "image/jpeg")
        .body(axum::body::Body::from_stream(futures_util::stream::iter(
            broken,
        )))
        .unwrap();
    let response = app.request(request).await;
    assert_problem(
        &response,
        422,
        "invalid",
        "The photo did not arrive completely. Try again.",
    );
    assert_eq!(response.value()["reason"], "recognize.photo_cut_off");

    // HEIC (the iPhone's own format), PDF, text: declared or sniffed.
    let wrong = "Send the photo as JPEG, PNG, WebP or GIF.";
    let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
    for (content_type, bytes) in [
        (Some("image/heic"), heic.clone()),
        (Some("image/jpeg"), heic.clone()),
        (None, heic),
        (Some("application/pdf"), b"%PDF-1.7".to_vec()),
        (Some("application/json"), b"{\"image\":\"...\"}".to_vec()),
        (Some("image/png"), b"just text".to_vec()),
    ] {
        let response = recognize(&app, kid, "", content_type, bytes).await;
        assert_problem(&response, 415, "unsupported_media_type", wrong);
        assert_eq!(response.value()["reason"], "recognize.photo_type");
    }
    assert_eq!(api.calls(), 1);
}

#[tokio::test]
async fn each_person_has_an_allowance_and_the_household_a_ceiling() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config_with(Tuning {
        rate: RateLimits {
            per_person_per_minute: 2,
            per_person_per_hour: 60,
            household_per_day: 5,
        },
        ..quick()
    }))
    .await;
    let people = people(&app).await;

    // Refused photos do not count.
    for _ in 0..3 {
        recognize(&app, Some(&people.kid), "", Some("image/jpeg"), Vec::new()).await;
    }
    assert_eq!(recognize_jpeg(&app, &people.kid).await.status, 200);
    assert_eq!(recognize_jpeg(&app, &people.kid).await.status, 200);
    let response = recognize_jpeg(&app, &people.kid).await;
    assert_problem(
        &response,
        429,
        "too_many_requests",
        "You asked for a lot of photo suggestions just now. Try again in a minute.",
    );
    assert_eq!(response.value()["type"], "/problems/too-many-requests");
    let wait: u64 = response.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    assert_eq!(api.calls(), 2);

    // Someone else still may, until the household's day is used up.
    assert_eq!(recognize_jpeg(&app, &people.partner).await.status, 200);
    assert_eq!(recognize_jpeg(&app, &people.partner).await.status, 200);
    assert_eq!(recognize_jpeg(&app, &people.admin).await.status, 200);
    let response = recognize_jpeg(&app, &people.admin).await;
    assert_problem(
        &response,
        429,
        "too_many_requests",
        "You asked for a lot of photo suggestions. Try again later.",
    );
    let wait: u64 = response.header("retry-after").unwrap().parse().unwrap();
    assert!(wait > 23 * 3600, "{wait}");
    assert_eq!(api.calls(), 5);
}

#[tokio::test]
async fn only_so_many_calls_at_once() {
    let api = MockApi::start(Reply::Slow(
        Duration::from_millis(800),
        Box::new(Reply::drill()),
    ))
    .await;
    let app = app(api.config_with(Tuning {
        concurrent_calls: 1,
        queue_wait: Duration::from_millis(100),
        rate: RateLimits {
            per_person_per_minute: 1,
            ..RateLimits::default()
        },
        ..quick()
    }))
    .await;
    let people = people(&app).await;

    let (a, b) = tokio::join!(
        recognize_jpeg(&app, &people.kid),
        recognize_jpeg(&app, &people.partner)
    );
    let mut statuses = [a.status.as_u16(), b.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 503]);
    let (refused, token) = if a.status == 503 {
        (&a, &people.kid)
    } else {
        (&b, &people.partner)
    };
    assert_problem(
        refused,
        503,
        "unavailable",
        "Photo recognition is busy. Try again in a minute.",
    );
    assert_eq!(refused.header("retry-after"), Some("10"));
    assert_eq!(api.calls(), 1);

    // The call that never went out was given back: with one a minute, the
    // same person may try again at once.
    assert_eq!(recognize_jpeg(&app, token).await.status, 200);
    assert_eq!(api.calls(), 2);
}

#[tokio::test]
async fn who_may_ask() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;

    for token in [&people.admin, &people.partner, &people.kid] {
        assert_eq!(recognize_jpeg(&app, token).await.status, 200);
        assert_eq!(
            app.get_as("/api/v1/recognize/status", token).await.status,
            200
        );
    }
    for token in [&people.sitter, &people.nobody] {
        let response = recognize_jpeg(&app, token).await;
        assert_problem(
            &response,
            403,
            "forbidden",
            "you do not have the inventory.write permission",
        );
        let response = app.get_as("/api/v1/recognize/status", token).await;
        assert_eq!(response.status, 403);
    }
    // Signed out.
    let response = recognize(&app, None, "", Some("image/jpeg"), jpeg()).await;
    assert_eq!(response.status, 401);
    assert_eq!(app.get("/api/v1/recognize/status").await.status, 401);
    // An agent token (the print agent's) is never a person.
    let walid = app.db.admin("Print computer owner").await;
    let agent = app.db.agent_session(walid.id, &["printing.agent"]).await;
    assert_eq!(recognize_jpeg(&app, &agent).await.status, 403);
    assert_eq!(api.calls(), 3);
}

#[tokio::test]
async fn without_a_key_it_says_so_and_calls_nobody() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(RecognizeConfig {
        api_key: None,
        ..api.config()
    })
    .await;
    let people = people(&app).await;

    let status: RecognizeStatus = app
        .get_as("/api/v1/recognize/status", &people.kid)
        .await
        .json();
    assert_eq!(
        status,
        RecognizeStatus {
            available: false,
            max_image_bytes: 5 * 1024 * 1024,
            accepted_types: vec![
                "image/jpeg".into(),
                "image/png".into(),
                "image/webp".into(),
                "image/gif".into()
            ],
        }
    );
    let refused = recognize_jpeg(&app, &people.kid).await;
    assert_problem(
        &refused,
        503,
        "unavailable",
        "Photo recognition isn't set up on this server.",
    );
    // The reason the app shows in its own words.
    assert_eq!(refused.value()["reason"], "recognize.not_configured");
    // The permission still comes first.
    assert_eq!(recognize_jpeg(&app, &people.sitter).await.status, 403);
    assert_eq!(api.calls(), 0);

    let on = common::app(api.config()).await;
    let token = kid_token(&on).await;
    let status: Value = on.get_as("/api/v1/recognize/status", &token).await.value();
    assert_eq!(status["available"], true);
}

#[tokio::test]
async fn it_never_shows_in_the_apps() {
    let api = MockApi::start(Reply::drill()).await;
    let app = app(api.config()).await;
    let people = people(&app).await;
    for token in [&people.admin, &people.kid, &people.nobody] {
        let me = app.get_as("/api/v1/me", token).await;
        assert_eq!(me.status, 200, "{}", me.text());
        let text = me.text();
        assert!(!text.contains("\"recognize\""), "{text}");
    }
    // The inventory (which declares the permission) does show for the kid.
    let me = app.get_as("/api/v1/me", &people.kid).await.text();
    assert!(me.contains("\"inventory\""), "{me}");
}

#[tokio::test]
async fn the_key_and_the_photo_never_come_back() {
    // An API that echoes the key in its error message, as a buggy proxy
    // might: the person sees our words only.
    let api = MockApi::start(Reply::error(
        401,
        "authentication_error",
        &format!("invalid x-api-key {KEY}"),
    ))
    .await;
    let app = app(api.config()).await;
    let people = people(&app).await;
    let response = recognize_jpeg(&app, &people.kid).await;
    assert_eq!(response.status, 503);
    let everything = format!("{:?} {}", response.headers, response.text());
    assert!(!everything.contains(KEY), "{everything}");
    assert!(!everything.contains("sk-ant"), "{everything}");
    assert!(!everything.contains("invalid x-api-key"), "{everything}");
}
