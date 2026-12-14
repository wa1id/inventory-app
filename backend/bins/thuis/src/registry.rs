//! The modules this binary runs. A new module is one line in [`build`] (plus
//! its crate in `Cargo.toml`), in the order the tab bar should list them.
//!
//! Module settings from the environment are read here, and only for `thuis
//! serve` ([`for_serving`]): `migrate`, `verify` and `openapi` build the same
//! modules with those settings off or at their defaults ([`modules`]), so a
//! bad or missing setting never stops them.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use thuis_api::AppState;
use thuis_kernel::ModuleRegistry;
use thuis_kernel::config::{ConfigError, Env, Source};
use thuis_kernel::module::RegistryError;
use thuis_recognize::{RecognizeConfig, RecognizeModule};
use thuis_render::pdfium::{DEFAULT_LIBRARY_PATH, LIBRARY_ENV};
use thuis_render::{PdfiumConfig, PdfiumRenderer, WorkerCommand};
use thuis_returns::ReturnsModule;

use crate::error::CliError;

/// Every module of the production binary, with settings that need no
/// environment: photo recognition off, the label renderer at its default
/// library path (never used by these commands). For `migrate`, `verify`,
/// `openapi`.
pub fn modules() -> Result<ModuleRegistry<AppState>, RegistryError> {
    let labels = Arc::new(pdfium_renderer(PathBuf::from(DEFAULT_LIBRARY_PATH)));
    build(RecognizeConfig::off(), labels)
}

/// What `thuis serve` runs: the modules, configured from the environment,
/// and the label renderer they share (`serve` checks it once at start-up
/// for the System page, see `render_check`).
#[derive(Debug)]
pub struct Serving {
    /// Every module.
    pub modules: ModuleRegistry<AppState>,
    /// The returns module's label renderer.
    pub labels: Arc<PdfiumRenderer>,
}

/// Every module, configured from the environment, for `thuis serve`. A
/// setting that is set but unusable (a `THUIS_ANTHROPIC_API_KEY_FILE` that
/// cannot be read, a bad `THUIS_ANTHROPIC_BASE_URL`, a relative
/// `THUIS_PDFIUM_LIBRARY`) stops the server with the variable's name. A
/// missing pdfium library does not: the server starts, PDF labels answer
/// 503 "Label printing isn't set up on the server." and the System page
/// says why.
pub fn for_serving() -> Result<Serving, CliError> {
    serving_from(&Env)
}

/// [`for_serving`] with the settings from `src`.
pub fn serving_from(src: &dyn Source) -> Result<Serving, CliError> {
    let recognize = RecognizeConfig::load(src)?;
    let labels = Arc::new(label_renderer(src)?);
    let modules = build(recognize, labels.clone())?;
    Ok(Serving { modules, labels })
}

fn build(
    recognize: RecognizeConfig,
    labels: Arc<PdfiumRenderer>,
) -> Result<ModuleRegistry<AppState>, RegistryError> {
    let registry = ModuleRegistry::new()
        .register(thuis_inventory::InventoryModule)?
        .register(ReturnsModule::new(labels))?
        .register(RecognizeModule::new(recognize))?;
    Ok(registry)
}

/// The label renderer from `THUIS_PDFIUM_LIBRARY` (unset: the image's
/// `/usr/local/lib/libpdfium.so`): pdfium in a sandboxed child process of
/// this binary (`thuis render-worker`). Building it touches no files;
/// whether the library is there is checked on use.
pub fn label_renderer(src: &dyn Source) -> Result<PdfiumRenderer, ConfigError> {
    let value = src.get(LIBRARY_ENV);
    let library = PdfiumConfig::library_path_from_env(value.as_deref().map(OsStr::new)).map_err(
        |reason| ConfigError::Invalid {
            var: LIBRARY_ENV,
            reason,
        },
    )?;
    Ok(pdfium_renderer(library))
}

fn pdfium_renderer(library: PathBuf) -> PdfiumRenderer {
    // The worker is this binary (`thuis render-worker`). `current_exe` only
    // fails without /proc; the worker then cannot start and labels answer
    // 503, which the start-up check reports.
    let program = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("thuis"));
    PdfiumRenderer::new(PdfiumConfig::new(library, WorkerCommand::thuis(program)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation_id(registry: &ModuleRegistry<AppState>, path: &str, get: bool) -> Option<String> {
        let document = thuis_api::openapi_document(registry);
        let item = document.paths.paths.get(path)?;
        let op = if get {
            item.get.as_ref()
        } else {
            item.post.as_ref()
        }?;
        op.operation_id.clone()
    }

    #[test]
    fn every_module_is_registered_in_tab_order() {
        let registry = modules().unwrap();
        let keys: Vec<&str> = registry.iter().map(thuis_kernel::Module::key).collect();
        assert_eq!(keys, ["inventory", "returns", "recognize"]);
    }

    #[test]
    fn recognize_is_registered_off_without_settings() {
        let modules = modules().unwrap();
        assert!(modules.keys().contains("recognize"));
        assert_eq!(
            operation_id(&modules, "/api/v1/recognize/status", true).as_deref(),
            Some("recognize_status_get")
        );
        assert_eq!(
            operation_id(&modules, "/api/v1/recognize", false).as_deref(),
            Some("recognize_suggestion_create")
        );
    }

    #[test]
    fn the_pdfium_library_comes_from_the_environment() {
        let serving = serving_from(&|name: &str| {
            (name == LIBRARY_ENV).then(|| "/opt/pdfium/libpdfium.so".to_owned())
        })
        .unwrap();
        assert_eq!(
            serving.labels.config().library_path,
            PathBuf::from("/opt/pdfium/libpdfium.so")
        );
        assert_eq!(
            serving.labels.config().worker.args,
            [std::ffi::OsString::from("render-worker")]
        );
        let default = serving_from(&|_: &str| None).unwrap();
        assert_eq!(
            default.labels.config().library_path,
            PathBuf::from(DEFAULT_LIBRARY_PATH)
        );
        assert!(default.modules.keys().contains("returns"));
    }

    #[test]
    fn a_relative_pdfium_library_stops_the_server_with_the_variable() {
        let err =
            serving_from(&|name: &str| (name == LIBRARY_ENV).then(|| "libpdfium.so".to_owned()))
                .unwrap_err();
        assert!(err.to_string().contains(LIBRARY_ENV), "{err}");
    }
}
