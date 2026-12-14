//! Photo recognition (`recognize`): a photo of an item in, a suggested name,
//! category and tags out, through the Anthropic Messages API. The port of
//! today's Vercel function (`server/`): the same prompts, the same answer
//! rules, behind sign-in instead of a shared secret.
//!
//! | Method | Path | Operation id | Who |
//! |---|---|---|---|
//! | GET | `/api/v1/recognize/status` | `recognize_status_get` | `inventory.write` |
//! | POST | `/api/v1/recognize[?name_hint=]` | `recognize_suggestion_create` | `inventory.write` |
//!
//! * No tables, no jobs, no permission of its own (whoever may add items may
//!   ask for a suggestion), and no tab: [`Module::shows_in_apps`] is false.
//! * Configuration ([`RecognizeConfig`]) comes from the binary. Without a
//!   key the module answers 503 "isn't set up" and never calls out.
//! * Cost guard ([`limits`]): per person 6 a minute and 60 an hour, the
//!   household 500 a day (429 with `Retry-After`); at most 4 calls at once
//!   (a fifth waits up to 5 s, then 503); 20 s per call, one retry after a
//!   529 or 5xx.
//! * Logs carry the outcome, latency, model, token counts, the image's size
//!   and type and whether a hint was given; never the image, the hint, the
//!   suggestion or the key. Recognize writes no audit rows.

pub mod anthropic;
pub mod config;
pub mod image;
pub mod limits;
pub mod prompt;
mod routes;

use std::sync::Arc;

use axum::Extension;
use thuis_api::AppState;
use thuis_kernel::{ClientEntry, ManifestContext, Module, Permission};
use tokio::sync::Semaphore;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub use config::{ApiKey, RecognizeConfig, Tuning};
pub use limits::RateLimits;
pub use routes::{
    RecognizeOutcome, RecognizeResult, RecognizeStatus, RecognizeSuggestion, SuggestionQuery,
};

use crate::anthropic::Client;
use crate::limits::RateLimiter;

/// The permission both endpoints need (declared by the inventory module).
pub const REQUIRED_PERMISSION: &str = "inventory.write";

/// The module (key `recognize`).
#[derive(Debug, Clone)]
pub struct RecognizeModule {
    service: Arc<Service>,
}

/// Whether calls can be made.
#[derive(Debug)]
pub(crate) enum Provider {
    /// No key configured.
    Off,
    /// A key, but the HTTP client could not be built (logged at start).
    Broken,
    /// Ready.
    Ready(Client),
}

/// What every request shares.
#[derive(Debug)]
pub(crate) struct Service {
    pub(crate) provider: Provider,
    pub(crate) limiter: RateLimiter,
    pub(crate) slots: Semaphore,
    pub(crate) tuning: Tuning,
}

impl RecognizeModule {
    /// The module with `config` (from `bins/thuis/src/registry.rs`).
    pub fn new(config: RecognizeConfig) -> Self {
        let provider = match Client::new(&config) {
            Ok(Some(client)) => {
                tracing::info!(model = %client.model(), "photo recognition is on");
                Provider::Ready(client)
            }
            Ok(None) => Provider::Off,
            Err(err) => {
                tracing::error!(error = %err, "photo recognition: could not build the HTTP client");
                Provider::Broken
            }
        };
        Self {
            service: Arc::new(Service {
                provider,
                limiter: RateLimiter::new(config.tuning.rate),
                slots: Semaphore::new(config.tuning.concurrent_calls.max(1)),
                tuning: config.tuning,
            }),
        }
    }

    /// Whether recognition can be asked for (a key is configured).
    pub fn is_available(&self) -> bool {
        matches!(self.service.provider, Provider::Ready(_))
    }
}

impl Module<AppState> for RecognizeModule {
    fn key(&self) -> &'static str {
        "recognize"
    }

    fn permissions(&self) -> &'static [Permission] {
        &[]
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::new()
            .routes(routes!(routes::get_status))
            .routes(routes!(routes::create_suggestion))
            .layer(Extension(self.service.clone()))
    }

    fn manifest(&self, cx: &ManifestContext<'_>) -> ClientEntry {
        // Never listed (shows_in_apps is false); filled in for completeness.
        ClientEntry {
            key: String::new(),
            title: if cx.locale == "nl" {
                "Fotosuggesties"
            } else {
                "Photo suggestions"
            }
            .into(),
            icon: "camera.viewfinder".into(),
            order: 1000,
            home_card: false,
        }
    }

    fn shows_in_apps(&self) -> bool {
        false
    }
}
