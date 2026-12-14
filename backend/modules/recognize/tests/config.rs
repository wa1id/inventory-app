//! Loading the settings from a key file (the unit tests in `src/config.rs`
//! cover the checks that need no file).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use thuis_kernel::config::ConfigError;
use thuis_recognize::RecognizeConfig;
use thuis_recognize::config::{DEFAULT_MODEL, KEY_FILE_VAR, MODEL_VAR};

fn temp_file(contents: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("thuis-recognize-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("anthropic_api_key");
    std::fs::write(&path, contents).unwrap();
    path
}

fn load(key_file: &str, model: Option<&str>) -> Result<RecognizeConfig, ConfigError> {
    let key_file = key_file.to_owned();
    let model = model.map(str::to_owned);
    RecognizeConfig::load(&move |name: &str| match name {
        KEY_FILE_VAR => Some(key_file.clone()),
        MODEL_VAR => model.clone(),
        _ => None,
    })
}

#[test]
fn a_key_file_turns_recognition_on() {
    let path = temp_file("  sk-ant-test-file-key \n");
    let config = load(path.to_str().unwrap(), None).unwrap();
    assert!(config.is_enabled());
    assert_eq!(config.model, DEFAULT_MODEL);
    assert!(!format!("{config:?}").contains("sk-ant-test-file-key"));
    let config = load(path.to_str().unwrap(), Some("claude-sonnet-5-5")).unwrap();
    assert_eq!(config.model, "claude-sonnet-5-5");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn an_empty_key_file_leaves_it_off() {
    for contents in ["", "\n", "   \n\n"] {
        let path = temp_file(contents);
        let config = load(path.to_str().unwrap(), None).unwrap();
        assert!(!config.is_enabled(), "{contents:?}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn a_key_file_that_cannot_be_read_names_the_variable() {
    let missing =
        std::env::temp_dir().join(format!("thuis-recognize-missing-{}", uuid::Uuid::new_v4()));
    let err = load(missing.to_str().unwrap(), None).unwrap_err();
    let ConfigError::Invalid { var, reason } = &err else {
        panic!("{err}");
    };
    assert_eq!(*var, KEY_FILE_VAR);
    assert!(reason.contains("cannot read"), "{reason}");
    // A directory is not a key file either.
    let dir = std::env::temp_dir();
    assert!(load(dir.to_str().unwrap(), None).is_err());
}
