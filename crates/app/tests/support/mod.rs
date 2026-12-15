//! Helpers for the `lsf-app` integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use lsf_core::Store;
use lsf_core::store::load::{DataSource, LoadOptions, load};

/// A fixture of `crates/admin/tests/fixtures`.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../admin/tests/fixtures")
        .join(name)
}

/// The demo store of lsf-core.
pub fn demo_store() -> Store {
    store(&DataSource::Demo)
}

/// A store of `crates/admin/tests/fixtures`, which must load without error.
pub fn fixture_store(name: &str) -> Store {
    store(&DataSource::Directory(fixture(name)))
}

fn store(source: &DataSource) -> Store {
    let (store, diagnostics) = load(source, &LoadOptions::default());
    assert!(
        !diagnostics.has_errors(),
        "the store data has errors:\n{diagnostics:?}"
    );
    store
}

/// The app of `crates/admin/tests/fixtures/admin-app`.
pub fn fixture_app() -> lsf_app::admin::app_config::AdminApp {
    lsf_app::admin::app_config::AdminApp::from(
        &lsf_app::config::load(&fixture("admin-app")).expect("the fixture app loads"),
    )
}
