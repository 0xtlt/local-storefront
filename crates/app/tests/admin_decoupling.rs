//! Boundary and isolation checks for the decoupled `admin` module.

use std::path::{Path, PathBuf};

use lsf_app::admin::app_config::{AdminApp, AdminFunctionOwner, CustomerAccountPageSpec};
use lsf_app::admin::checkout_bridge;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lsf-admin-decoupling-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, content).expect("write fixture file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("read admin directory");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn admin_crate_has_zero_checkout_wasmtime_or_oxc_references() {
    let admin_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../admin");
    let cargo_toml = std::fs::read_to_string(admin_root.join("Cargo.toml"))
        .expect("read crates/admin/Cargo.toml");
    for forbidden in [
        "lsf-app",
        "wasmtime",
        "oxc",
        "shopify_function_trampoline",
        "rmp-serde",
        "wasmparser",
        "wasm-encoder",
        "git =",
    ] {
        assert!(
            !cargo_toml.contains(forbidden),
            "crates/admin/Cargo.toml must not reference `{forbidden}`"
        );
    }

    let admin_src = admin_root.join("src");
    let mut files = Vec::new();
    collect_rs_files(&admin_src, &mut files);
    assert!(
        files.len() > 1,
        "expected Rust files under crates/admin/src"
    );

    let mut violations = Vec::new();
    for file in files {
        let content = std::fs::read_to_string(&file).expect("read admin source file");
        for (index, line) in content.lines().enumerate() {
            if line.contains("crate::checkout::")
                || line.contains("crate::config::")
                || line.contains("lsf_app")
            {
                violations.push(format!("{}:{}: {}", file.display(), index + 1, line.trim()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "found forbidden checkout/config/lsf_app references inside crates/admin/src:\n{}",
        violations.join("\n")
    );
}

#[test]
fn admin_app_from_config_app_matches_admin_app_load() {
    let app_fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let admin_fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../admin/tests/fixtures");
    for (fixture, dir) in [
        ("app", app_fixtures.join("app")),
        ("admin-app", admin_fixtures.join("admin-app")),
        ("platform-app", admin_fixtures.join("platform-app")),
    ] {
        let full = lsf_app::config::load(&dir).expect("full config::App loads");
        let converted = AdminApp::from(&full);
        let direct = AdminApp::load(&dir).expect("AdminApp::load succeeds");

        assert_eq!(converted, direct, "{fixture}");
    }

    let full = lsf_app::config::load(&app_fixtures.join("app")).unwrap();
    let converted = AdminApp::from(&full);
    let transform = converted
        .function("bundle-transform")
        .expect("bundle-transform present");
    assert_eq!(transform.api_type, "cart_transform");
    assert_eq!(transform.owners, vec![AdminFunctionOwner::CartTransform]);
}

#[test]
fn admin_app_load_matches_config_app_for_legacy_extension_points_and_full_manifest() {
    let dir = TempDir::new("legacy-extension-points");
    dir.write(
        "shopify.app.toml",
        r#"
name = "Legacy Page App"
client_id = "legacy-client-id"
handle = "legacy-page-app"
application_url = "https://legacy.example.com"
embedded = false

[access_scopes]
scopes = "read_products, write_orders"
optional_scopes = ["read_customers"]

[auth]
redirect_urls = ["https://legacy.example.com/auth/callback"]

[app_proxy]
url = "https://legacy.example.com/proxy"
subpath = "tools"
prefix = "apps"

[webhooks]
api_version = "2026-10"

  [[webhooks.subscriptions]]
  topics = ["orders/create"]
  uri = "/webhooks/orders"

[events]
api_version = "2026-10"

  [[events.subscription]]
  handle = "order-events"
  topic = "Order"
  actions = ["create"]
  uri = "/events/orders"
"#,
    );
    dir.write(
        "extensions/account-page/shopify.extension.toml",
        r#"
api_version = "2026-10"

[[extensions]]
type = "ui_extension"
name = "Legacy Account Page"
handle = "legacy-account-page"
extension_points = ["customer-account.page.render"]
"#,
    );

    let full = lsf_app::config::load(&dir.0).expect("full config::App loads");
    let converted = AdminApp::from(&full);
    let direct = AdminApp::load(&dir.0).expect("AdminApp::load succeeds");

    assert_eq!(converted, direct);
    assert_eq!(
        direct.customer_account_pages,
        vec![CustomerAccountPageSpec {
            handle: "legacy-account-page".to_string(),
            name: Some("Legacy Account Page".to_string()),
        }]
    );
    assert_eq!(
        direct.config.application_url.as_deref(),
        Some("https://legacy.example.com")
    );
    assert_eq!(direct.config.embedded, Some(false));
    assert_eq!(
        direct.config.redirect_urls,
        vec!["https://legacy.example.com/auth/callback"]
    );
    assert!(direct.config.app_proxy.is_some());
    assert_eq!(
        direct.config.webhooks_api_version.as_deref(),
        Some("2026-10")
    );
    assert_eq!(direct.config.events_api_version.as_deref(), Some("2026-10"));
    assert!(
        !direct.admin_warnings.is_empty(),
        "unsupported event topic should populate admin_warnings identically"
    );
}

#[test]
fn checkout_bridge_code_discount_conversion_preserves_fields() {
    let bridge = checkout_bridge::CodeDiscountConfig {
        id: 42,
        title: "Spring".into(),
        codes: vec!["SPRING10".into()],
        effect: checkout_bridge::CodeDiscountEffect::AmountOff {
            value: checkout_bridge::CodeDiscountValue::Amount {
                cents: 1000,
                each: true,
            },
            items: checkout_bridge::CodeDiscountItems::Listed {
                products: vec![1, 2],
                variants: vec![3],
            },
        },
        minimum: Some(checkout_bridge::MinimumRequirement::Subtotal(5000)),
        refused: Some("expired".into()),
    };
    let converted: lsf_app::checkout::CodeDiscountConfig = bridge.into();
    assert_eq!(converted.id, 42);
    assert_eq!(converted.title, "Spring");
    assert_eq!(converted.codes, vec!["SPRING10"]);
    assert_eq!(
        converted.effect,
        lsf_app::checkout::CodeDiscountEffect::AmountOff {
            value: lsf_app::checkout::CodeDiscountValue::Amount {
                cents: 1000,
                each: true,
            },
            items: lsf_app::checkout::CodeDiscountItems::Listed {
                products: vec![1, 2],
                variants: vec![3],
            },
        }
    );
    assert_eq!(
        converted.minimum,
        Some(lsf_app::checkout::MinimumRequirement::Subtotal(5000))
    );
    assert_eq!(converted.refused.as_deref(), Some("expired"));
}
