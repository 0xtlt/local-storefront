//! Checkout-free app configuration and manifest types used by the Admin API and webhooks.
//!
//! Holds the subset of `shopify.app.toml` and extension metadata that the Admin API needs:
//! client id, scopes, OAuth redirect URLs, webhook/event subscriptions, app proxy, declared order
//! metafield definitions, Shopify Function specs, and customer account app extension pages.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The client id of the app when there is none (no `--app`, or no `client_id` in
/// `shopify.app.toml`).
pub const LOCAL_CLIENT_ID: &str = "lsf-local-client-id";

/// The topics of `[[events.subscription]]` lsf delivers.
pub const EVENT_TOPICS: &[&str] = &["Product"];

/// What every page and message says of the app's extensions while the app is not installed on
/// the shop: uninstalled by `POST /__lsf/admin/uninstall` or `appUninstall`, as a merchant
/// uninstalls it on Shopify.
pub const NOT_INSTALLED: &str = "the app is not installed on the shop";

/// How the app is installed again, as the messages say it.
pub const INSTALL_AGAIN: &str =
    "`POST /__lsf/admin/install`, OAuth or a token exchange installs it again";

/// What the app is while it is not installed on the shop, as the home page and the terminal
/// say it.
pub fn uninstalled_app_reason() -> String {
    format!(
        "{NOT_INSTALLED}: its UI extensions do not render and its Functions do not run until it \
         is installed again ({INSTALL_AGAIN})"
    )
}

/// Why no UI extension of the app renders while it is not installed on the shop.
pub fn uninstalled_extensions_reason() -> String {
    format!(
        "{NOT_INSTALLED}: uninstalling it removed its UI extensions from the checkout, the \
         thank-you page and the customer account, which render again once it is installed \
         ({INSTALL_AGAIN})"
    )
}

/// Why the storefront answers its own `404` on the path of the app proxy (`path`) while the app
/// is not installed on the shop.
pub fn uninstalled_proxy_reason(path: &str) -> String {
    format!(
        "{NOT_INSTALLED}: uninstalling it removed its app proxy, so {path} is the storefront's \
         404 and no request reaches the backend until it is installed again ({INSTALL_AGAIN})"
    )
}

/// What the client id is when `shopify.app.toml` has none: the message of the warning, with
/// the handle the admin opens the app at.
pub fn no_client_id(handle: &str) -> String {
    no_client_id_in("shopify.app.toml", handle)
}

/// What the client id is when `config_file` has none: the message of the warning, with
/// the handle the admin opens the app at.
pub fn no_client_id_in(config_file: &str, handle: &str) -> String {
    format!(
        "{config_file} has no client_id (client_id = \"\", as the app template ships it), and neither the environment nor the app's .env has SHOPIFY_API_KEY: lsf uses its own client id, {id}, and the admin opens the app at /admin/apps/{handle}. The backend's session tokens are refused unless its SHOPIFY_API_KEY is that value. Set client_id (shopify app config link writes it), or SHOPIFY_API_KEY in the app's .env to the backend's.",
        id = LOCAL_CLIENT_ID
    )
}

/// Where the client id of the app came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClientIdSource {
    /// `client_id` of the app configuration file.
    #[default]
    File,
    /// `SHOPIFY_API_KEY` of the environment, the app configuration file having none
    /// (`client_id = ""`, as the app templates ship it).
    Environment,
    /// `SHOPIFY_API_KEY` of the app's `.env`.
    DotEnv,
    /// Nowhere: lsf uses its own (`lsf-local-client-id`).
    None,
}

impl ClientIdSource {
    /// Where the client id came from, as the start lines say it: `None` for the file.
    pub fn describe(self, config_file: &str) -> Option<String> {
        match self {
            ClientIdSource::File => None,
            ClientIdSource::Environment => Some(format!(
                "from SHOPIFY_API_KEY of the environment ({config_file} has client_id = \"\")"
            )),
            ClientIdSource::DotEnv => Some(format!(
                "from SHOPIFY_API_KEY of the app's .env ({config_file} has client_id = \"\")"
            )),
            ClientIdSource::None => Some(format!(
                "lsf's own: {config_file} has client_id = \"\" and there is no SHOPIFY_API_KEY; set one of them to the backend's SHOPIFY_API_KEY"
            )),
        }
    }
}

/// The parts of `shopify.app*.toml` the Admin API and webhooks read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppConfig {
    /// The file name this configuration was read from (`shopify.app.toml`, `shopify.app.dev.toml`),
    /// or `None` when constructed directly (displayed as `shopify.app.toml`).
    pub file_name: Option<String>,
    /// `application_url`: where Shopify loads the app, and the base of the relative webhook
    /// `uri`s.
    pub application_url: Option<String>,
    /// `embedded`.
    pub embedded: Option<bool>,
    /// `[access_scopes] scopes`, split on commas and trimmed.
    pub scopes: Vec<String>,
    /// `[access_scopes] optional_scopes`.
    pub optional_scopes: Vec<String>,
    /// `[auth] redirect_urls`.
    pub redirect_urls: Vec<String>,
    /// `[webhooks] api_version`.
    pub webhooks_api_version: Option<String>,
    /// `[[webhooks.subscriptions]]`, in the order of the file.
    pub webhook_subscriptions: Vec<WebhookSubscriptionConfig>,
    /// `[app_proxy]`: `url`, `subpath`, `prefix`.
    pub app_proxy: Option<AppProxyConfig>,
    /// `[events] api_version`.
    pub events_api_version: Option<String>,
    /// `[[events.subscription]]`, in the order of the file: Shopify's Events.
    pub event_subscriptions: Vec<EventSubscriptionConfig>,
    /// The order metafield definitions declared (`[order.metafields.<namespace>.<key>]`), in
    /// the order of the file.
    pub order_metafields: Vec<DeclaredMetafieldDefinition>,
}

impl AppConfig {
    /// The file name this configuration was read from (`shopify.app.toml`, `shopify.app.dev.toml`),
    /// or `"shopify.app.toml"` when none was set.
    pub fn file_name(&self) -> &str {
        self.file_name.as_deref().unwrap_or("shopify.app.toml")
    }
}

/// A metafield definition `shopify.app.toml` declares: `[order.metafields.app.gift_message]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeclaredMetafieldDefinition {
    /// `$app` for `app`, else as written.
    pub namespace: String,
    pub key: String,
    /// `type`.
    pub kind: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// `capabilities.cart_to_order_copyable`.
    pub cart_to_order_copyable: bool,
}

/// One `[[webhooks.subscriptions]]` of `shopify.app.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebhookSubscriptionConfig {
    /// `topics`, as written (`orders/create`).
    pub topics: Vec<String>,
    /// `compliance_topics` (`customers/data_request`, `customers/redact`, `shop/redact`).
    pub compliance_topics: Vec<String>,
    /// `uri`: an absolute URL, or a path relative to `application_url`.
    pub uri: String,
    /// `filter`, in Shopify's search syntax.
    pub filter: Option<String>,
    /// `include_fields`.
    pub include_fields: Vec<String>,
    /// `name`.
    pub name: Option<String>,
}

/// A `[[events.subscription]]` of `shopify.app.toml`: Shopify's Events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventSubscriptionConfig {
    /// `handle`: in the body and in `Shopify-Handle`.
    pub handle: String,
    /// `topic`: a resource, `Product`.
    pub topic: String,
    /// `actions`: `create`, `update`, `delete`.
    pub actions: Vec<String>,
    /// `triggers`: the fields whose change is an `update`.
    pub triggers: Vec<String>,
    /// `uri`: as for a webhook subscription.
    pub uri: String,
    /// `query`: a GraphQL Admin API query run with the ids of what changed.
    pub query: Option<String>,
    /// `query_filter`: Shopify's search syntax over what `query` answers.
    pub query_filter: Option<String>,
}

/// `[app_proxy]` of `shopify.app.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppProxyConfig {
    pub url: String,
    pub subpath: String,
    pub prefix: String,
}

impl AppProxyConfig {
    /// `/<prefix>/<subpath>`: the storefront path that is proxied, spaces and slashes around
    /// each part left out.
    pub fn path(&self) -> String {
        format!(
            "/{}/{}",
            self.prefix.trim().trim_matches('/'),
            self.subpath.trim().trim_matches('/')
        )
    }
}

/// The Admin API owner kind for a non-discount Function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminFunctionOwner {
    CartTransform,
    DeliveryCustomization,
    PaymentCustomization,
    Validation,
}

impl AdminFunctionOwner {
    /// The GraphQL type name of the owner record.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::CartTransform => "CartTransform",
            Self::DeliveryCustomization => "DeliveryCustomization",
            Self::PaymentCustomization => "PaymentCustomization",
            Self::Validation => "Validation",
        }
    }

    /// The `MetafieldOwnerType` enum value for the owner's metafields.
    pub fn metafield_owner_type(self) -> &'static str {
        match self {
            Self::CartTransform => "CARTTRANSFORM",
            Self::DeliveryCustomization => "DELIVERY_CUSTOMIZATION",
            Self::PaymentCustomization => "PAYMENT_CUSTOMIZATION",
            Self::Validation => "VALIDATION",
        }
    }
}

/// Minimal Function metadata needed by the Admin API to seed `ShopifyFunction` and owner records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminFunctionSpec {
    pub handle: String,
    pub name: Option<String>,
    pub api_type: String,
    pub api_version: Option<String>,
    pub input_query: Option<String>,
    pub owners: Vec<AdminFunctionOwner>,
}

impl AdminFunctionSpec {
    /// Display title for the Function: `name` when non-empty, else `handle`.
    pub fn title(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.handle.clone())
    }
}

/// Minimal customer account full-page extension metadata needed to seed
/// `CustomerAccountAppExtensionPage` records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomerAccountPageSpec {
    pub handle: String,
    pub name: Option<String>,
}

impl CustomerAccountPageSpec {
    /// Display title for the page: `name` when non-empty, else `handle`.
    pub fn title(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.handle.clone())
    }
}

/// Checkout-free app manifest consumed by `AdminApi`, `ShopState::seeded`, and webhooks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminApp {
    pub root: PathBuf,
    /// The app configuration file that was read (`shopify.app.toml`, `shopify.app.dev.toml`, ...).
    pub config_file: Option<PathBuf>,
    /// `name` of the app configuration file.
    pub name: Option<String>,
    /// `client_id` of the app configuration file, else `SHOPIFY_API_KEY` ([`ClientIdSource`]).
    pub client_id: Option<String>,
    /// Where `client_id` came from.
    pub client_id_source: ClientIdSource,
    /// Warnings from the app configuration file shown as banners in lsf's admin.
    pub admin_warnings: Vec<String>,
    pub handle: Option<String>,
    /// App configuration read by Admin API and webhooks.
    pub config: AppConfig,
    /// Function specifications seeded as `ShopifyFunction` and owner records.
    pub functions: Vec<AdminFunctionSpec>,
    /// Full-page customer account extensions (`customer-account.page.render`).
    pub customer_account_pages: Vec<CustomerAccountPageSpec>,
}

impl AdminApp {
    /// Loads the admin-relevant manifest of a Shopify app directory.
    pub fn load(dir: &Path) -> Result<AdminApp, String> {
        Self::load_with_config(dir, None)
    }

    /// Loads the admin-relevant manifest of a Shopify app directory, reading `config` when given.
    pub fn load_with_config(dir: &Path, config: Option<&str>) -> Result<AdminApp, String> {
        if !dir.is_dir() {
            return Err(format!("{} is not a directory", dir.display()));
        }
        let root = lsf_core::util::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let config_file = resolve_config_file(dir, &root, config)?;
        let mut app = AdminApp {
            root: root.clone(),
            config_file: config_file.clone(),
            ..AdminApp::default()
        };

        if let Some(file) = config_file.as_deref()
            && let Ok(table) = read_toml(file)
        {
            let file_name = app.config_file_name().to_string();
            let text = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::to_string);
            app.name = text("name");
            let declared_empty = text("client_id").is_some_and(|id| id.trim().is_empty());
            app.client_id = text("client_id").filter(|id| !id.trim().is_empty());
            app.handle = text("handle");
            let dotenv_key =
                crate::admin::auth::dotenv_value(&app.root.join(".env"), "SHOPIFY_API_KEY");
            match &app.client_id {
                None => {
                    let environment = std::env::var("SHOPIFY_API_KEY")
                        .ok()
                        .filter(|key| !key.trim().is_empty());
                    (app.client_id, app.client_id_source) = match (environment, dotenv_key) {
                        (Some(key), _) => (Some(key), ClientIdSource::Environment),
                        (None, Some(key)) => (Some(key), ClientIdSource::DotEnv),
                        (None, None) => {
                            if declared_empty {
                                let handle = app
                                    .admin_handle()
                                    .unwrap_or_else(|| LOCAL_CLIENT_ID.to_string());
                                app.admin_warnings
                                    .push(no_client_id_in(&file_name, &handle));
                                (None, ClientIdSource::None)
                            } else {
                                (None, ClientIdSource::File)
                            }
                        }
                    };
                }
                Some(id) => {
                    if let Some(key) = dotenv_key.filter(|key| key != id) {
                        app.admin_warnings.push(format!(
                            "client_id of {file_name} is {id}, and SHOPIFY_API_KEY of the app's .env is {key}: the session tokens lsf mints are for {id}, which a backend whose apiKey is {key} refuses. Make them the same."
                        ));
                    }
                }
            }
            app.config = parse_app_config(&table, Some(file_name.clone()));
            let (definitions, _) = parse_declared_definitions(&table, "order", &file_name);
            app.config.order_metafields = definitions;
            for event in &app.config.event_subscriptions {
                if !EVENT_TOPICS.contains(&event.topic.as_str()) {
                    app.admin_warnings.push(format!(
                        "{file_name}: [[events.subscription]] {}: lsf delivers the Events of topic {} only, not of {}: nothing is sent for it",
                        event.handle,
                        EVENT_TOPICS.join(", "),
                        event.topic
                    ));
                }
            }
        }

        let extensions_dir = root.join("extensions");
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&extensions_dir) {
            for entry in entries.flatten() {
                let file = entry.path().join("shopify.extension.toml");
                if file.is_file() {
                    files.push(file);
                }
            }
        }
        files.sort();
        for file in files {
            load_admin_extension(&mut app, &file);
        }

        Ok(app)
    }

    /// The file name of the app configuration file that was read (`shopify.app.toml`,
    /// `shopify.app.dev.toml`, ...), or `"shopify.app.toml"` when none was read.
    pub fn config_file_name(&self) -> &str {
        self.config_file
            .as_deref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("shopify.app.toml")
    }

    /// The handle lsf's admin names the app by (`/admin/apps/<handle>`).
    pub fn admin_handle(&self) -> Option<String> {
        if let Some(handle) = self.handle.as_ref().filter(|handle| !handle.is_empty()) {
            return Some(handle.clone());
        }
        let name = self.name.as_deref()?;
        let mut slug = String::new();
        for c in name.chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c.to_ascii_lowercase());
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
        }
        let slug = slug.trim_end_matches('-').to_string();
        (!slug.is_empty()).then_some(slug)
    }

    /// What lsf's admin says of the app now: the warnings of `shopify.app.toml` read at start,
    /// and those of the template's files read again.
    pub fn admin_warnings_now(&self) -> Vec<String> {
        let mut warnings = self.admin_warnings.clone();
        warnings.extend(template_warnings(&self.root));
        warnings
    }

    /// Finds a Function specification by handle.
    pub fn function(&self, handle: &str) -> Option<&AdminFunctionSpec> {
        self.functions
            .iter()
            .find(|function| function.handle == handle)
    }
}

/// Maps a Function target name to its Admin API `ShopifyFunction.apiType`.
pub fn api_type_for_target(target: &str) -> &'static str {
    match target {
        "cart.lines.discounts.generate.run"
        | "cart.delivery-options.discounts.generate.run"
        | "cart.lines.discounts.generate.fetch"
        | "cart.delivery-options.discounts.generate.fetch" => "discounts",
        "purchase.product-discount.run" => "product_discounts",
        "purchase.order-discount.run" => "order_discounts",
        "purchase.shipping-discount.run" => "shipping_discounts",
        "cart.transform.run" | "purchase.cart-transform.run" => "cart_transform",
        "cart.delivery-options.transform.run" | "purchase.delivery-customization.run" => {
            "delivery_customization"
        }
        "cart.payment-methods.transform.run" | "purchase.payment-customization.run" => {
            "payment_customization"
        }
        "cart.validations.generate.run"
        | "purchase.validation.run"
        | "cart.validations.generate.fetch" => "cart_checkout_validation",
        _ => {
            if target.contains("fulfillment-constraint") {
                "fulfillment_constraints"
            } else if target.contains("order-routing") {
                "order_routing_location_rule"
            } else if target.contains("pickup-point") {
                "pickup_point_delivery_option_generator"
            } else if target.contains("local-pickup") {
                "local_pickup_delivery_option_generator"
            } else {
                "function"
            }
        }
    }
}

/// Maps a Function target name to its Admin API owner kind, if any.
pub fn owner_for_target(target: &str) -> Option<AdminFunctionOwner> {
    Some(match target {
        "cart.transform.run" | "purchase.cart-transform.run" => AdminFunctionOwner::CartTransform,
        "cart.delivery-options.transform.run" | "purchase.delivery-customization.run" => {
            AdminFunctionOwner::DeliveryCustomization
        }
        "cart.payment-methods.transform.run" | "purchase.payment-customization.run" => {
            AdminFunctionOwner::PaymentCustomization
        }
        "cart.validations.generate.run" | "purchase.validation.run" => {
            AdminFunctionOwner::Validation
        }
        _ => return None,
    })
}

fn load_admin_extension(app: &mut AdminApp, file: &Path) {
    let dir = file.parent().expect("a file has a parent");
    let dir_name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("extension")
        .to_string();
    let Ok(table) = read_toml(file) else {
        return;
    };
    let entries: Vec<&toml::Table> = match table.get("extensions").and_then(|v| v.as_array()) {
        Some(array) => array.iter().filter_map(|v| v.as_table()).collect(),
        None => vec![&table],
    };
    let file_api_version = table
        .get("api_version")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    for entry in entries {
        let kind = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let handle = entry
            .get("handle")
            .and_then(|v| v.as_str())
            .map_or_else(|| dir_name.clone(), str::to_string);
        let name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .and_then(|name| localized(dir, name).ok());
        let api_version = entry
            .get("api_version")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| file_api_version.clone());

        match kind {
            "function" => {
                let mut first_target: Option<&str> = None;
                let mut input_query: Option<String> = None;
                let mut owners = Vec::new();
                for target in entry
                    .get("targeting")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_table())
                {
                    let Some(target_name) = target.get("target").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if first_target.is_none() {
                        first_target = Some(target_name);
                    }
                    if let Some(owner) = owner_for_target(target_name)
                        && !owners.contains(&owner)
                    {
                        owners.push(owner);
                    }
                    if input_query.is_none()
                        && let Some(path) = target.get("input_query").and_then(|v| v.as_str())
                        && let Ok(query) = std::fs::read_to_string(dir.join(path))
                        && !query.trim().is_empty()
                    {
                        input_query = Some(query);
                    }
                }
                app.functions.push(AdminFunctionSpec {
                    handle,
                    name,
                    api_type: api_type_for_target(first_target.unwrap_or("")).to_string(),
                    api_version,
                    input_query,
                    owners,
                });
            }
            "ui_extension" => {
                let is_full_page = entry
                    .get("targeting")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_table())
                    .any(|target| {
                        target.get("target").and_then(|v| v.as_str())
                            == Some("customer-account.page.render")
                    })
                    || entry
                        .get("extension_points")
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str())
                        .any(|point| point == "customer-account.page.render");
                if is_full_page {
                    app.customer_account_pages
                        .push(CustomerAccountPageSpec { handle, name });
                }
            }
            _ => {}
        }
    }
}

/// Whether `name` is a Shopify app configuration file name (`shopify.app.toml` or
/// `shopify.app.<name>.toml`).
pub fn is_app_config_file_name(name: &str) -> bool {
    name == "shopify.app.toml"
        || (name.starts_with("shopify.app.")
            && name.ends_with(".toml")
            && name.len() > "shopify.app..toml".len())
}

/// Whether `dir` contains a Shopify app configuration file (`shopify.app.toml` or
/// `shopify.app.<name>.toml`).
pub fn has_app_config(dir: &Path) -> bool {
    if dir.join("shopify.app.toml").is_file() {
        return true;
    }
    std::fs::read_dir(dir).ok().is_some_and(|entries| {
        entries.flatten().any(|entry| {
            let path = entry.path();
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_app_config_file_name)
                && path.is_file()
        })
    })
}

/// Every Shopify app configuration file in `root`: `shopify.app.toml` first when present, then
/// `shopify.app.<name>.toml` sorted by name.
pub fn available_config_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let main = root.join("shopify.app.toml");
    if main.is_file() {
        files.push(main);
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut others: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name != "shopify.app.toml" && is_app_config_file_name(name))
                    && path.is_file()
            })
            .collect();
        others.sort();
        files.extend(others);
    }
    files
}

/// Resolves the app configuration file for `dir` (whose canonical path is `root`).
///
/// With `Some(requested)`, resolves `--config` strictly and returns `Err` when the file is
/// missing. With `None`, checks Shopify CLI's cached selection (`shopify app config use`),
/// then `shopify.app.toml`, then the first `shopify.app.<name>.toml`.
pub fn resolve_config_file(
    dir: &Path,
    root: &Path,
    config: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    resolve_config_file_with_store(
        dir,
        root,
        config,
        shopify_cli_config_store_path().as_deref(),
    )
}

pub(crate) fn resolve_config_file_with_store(
    dir: &Path,
    root: &Path,
    config: Option<&str>,
    store_file: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    if let Some(requested) = config {
        return resolve_requested_config(root, requested).map(Some);
    }
    if let Some(cached) = store_file.and_then(|store| cached_config_in_file(store, dir, root))
        && is_single_file_name(&cached)
    {
        let candidate = root.join(&cached);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    Ok(available_config_files(root).into_iter().next())
}

fn resolve_requested_config(root: &Path, requested: &str) -> Result<PathBuf, String> {
    let requested = requested.trim();
    if requested.is_empty() {
        return Err("--config cannot be empty".to_string());
    }
    let path = Path::new(requested);
    if path.is_absolute() {
        return if path.is_file() {
            Ok(lsf_core::util::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
        } else {
            Err(missing_config_error(requested, root))
        };
    }
    if requested.contains('/') || (cfg!(windows) && requested.contains('\\')) {
        let in_root = root.join(path);
        if in_root.is_file() {
            return Ok(lsf_core::util::canonicalize(&in_root).unwrap_or(in_root));
        }
        if path.is_file() {
            return Ok(lsf_core::util::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        }
        return Err(missing_config_error(requested, root));
    }
    if is_app_config_file_name(requested) || requested.ends_with(".toml") {
        let candidate = root.join(requested);
        return if candidate.is_file() {
            Ok(candidate)
        } else {
            Err(missing_config_error(requested, root))
        };
    }
    let exact = format!("shopify.app.{requested}.toml");
    let exact_path = root.join(&exact);
    if exact_path.is_file() {
        return Ok(exact_path);
    }
    let slug = slugify_config_name(requested);
    if !slug.is_empty() && slug != requested {
        let slug_path = root.join(format!("shopify.app.{slug}.toml"));
        if slug_path.is_file() {
            return Ok(slug_path);
        }
    }
    if requested.eq_ignore_ascii_case("default") {
        let default_path = root.join("shopify.app.toml");
        if default_path.is_file() {
            return Ok(default_path);
        }
        return Err(missing_config_error("shopify.app.toml", root));
    }
    let expected = if slug.is_empty() {
        exact
    } else {
        format!("shopify.app.{slug}.toml")
    };
    Err(missing_config_error(&expected, root))
}

fn missing_config_error(expected: &str, root: &Path) -> String {
    let available: Vec<String> = available_config_files(root)
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
        })
        .collect();
    if available.is_empty() {
        format!("cannot find {expected} in {}", root.display())
    } else {
        format!(
            "cannot find {expected} in {} (available: {})",
            root.display(),
            available.join(", ")
        )
    }
}

fn slugify_config_name(text: &str) -> String {
    let mut slug = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if (c.is_whitespace() || c == '_' || c == '-')
            && !slug.is_empty()
            && !slug.ends_with('-')
        {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_string()
}

fn is_single_file_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn shopify_cli_config_store_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("Preferences")
                .join("shopify-cli-app-nodejs")
                .join("config.json"),
        )
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
            })?;
        Some(
            base.join("shopify-cli-app-nodejs")
                .join("Config")
                .join("config.json"),
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })?;
        Some(base.join("shopify-cli-app-nodejs").join("config.json"))
    }
}

fn normalize_dir_key(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while normalized.len() > 1 && normalized.ends_with('/') {
        if normalized.len() == 3 && normalized.as_bytes()[1] == b':' {
            break;
        }
        normalized.pop();
    }
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn dir_matches(candidate: &str, targets: &[String], canonical_root: &Path) -> bool {
    let normalized = normalize_dir_key(candidate);
    if targets.iter().any(|target| target == &normalized) {
        return true;
    }
    lsf_core::util::canonicalize(Path::new(candidate))
        .ok()
        .is_some_and(|path| path == canonical_root)
}

fn cached_config_in_file(store_file: &Path, dir: &Path, root: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(store_file).ok()?;
    let text = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    let json: Value = serde_json::from_str(text).ok()?;
    let map = json.as_object()?;
    let mut targets = vec![normalize_dir_key(&root.to_string_lossy())];
    let dir_key = normalize_dir_key(&dir.to_string_lossy());
    if !targets.contains(&dir_key) {
        targets.push(dir_key);
    }
    if let Ok(abs) = std::path::absolute(dir) {
        let abs_key = normalize_dir_key(&abs.to_string_lossy());
        if !targets.contains(&abs_key) {
            targets.push(abs_key);
        }
    }
    find_cached_config(map, None, &targets, root)
}

fn find_cached_config(
    object: &serde_json::Map<String, Value>,
    prefix: Option<&str>,
    targets: &[String],
    canonical_root: &Path,
) -> Option<String> {
    if let Some(file) = object
        .get("configFile")
        .and_then(Value::as_str)
        .filter(|file| !file.trim().is_empty())
    {
        let matched_key = prefix.is_some_and(|key| dir_matches(key, targets, canonical_root));
        let matched_dir = object
            .get("directory")
            .and_then(Value::as_str)
            .is_some_and(|directory| dir_matches(directory, targets, canonical_root));
        if matched_key || matched_dir {
            return Some(file.to_string());
        }
    }
    for (key, value) in object {
        let Some(child) = value.as_object() else {
            continue;
        };
        let next = match prefix {
            Some(prefix) => format!("{prefix}.{key}"),
            None => key.clone(),
        };
        if let Some(found) = find_cached_config(child, Some(&next), targets, canonical_root) {
            return Some(found);
        }
    }
    None
}

/// What the React Router template (`app/shopify.server.ts`) lacks to run against lsf.
pub fn template_warnings(root: &Path) -> Vec<String> {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).ok();
    let Some(server) = read("app/shopify.server.ts").or_else(|| read("app/shopify.server.js"))
    else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    if !server.contains("setAbstractFetchFunc") {
        warnings.push(
            "app/shopify.server.ts does not replace the fetch function of @shopify/shopify-api (setAbstractFetchFunc): its token exchange and Admin API calls go to Shopify, not to lsf. Add the recipe of \"Point the backend at lsf\" in lsf's docs/admin.md, and set LSF_URL."
                .to_string(),
        );
    }
    if let Some(layout) = read("app/routes/app.tsx").or_else(|| read("app/routes/app.jsx"))
        && !layout.contains("boundary.headers")
    {
        warnings.push(
            "app/routes/app.tsx does not export headers (export const headers = (headersArgs) => boundary.headers(headersArgs)): a 401 of billing.request loses X-Shopify-API-Request-Failure-Reauthorize-Url, and App Bridge has nowhere to send the merchant."
                .to_string(),
        );
    }
    warnings
}

/// A text of `shopify.extension.toml` as Shopify shows it: `t:<key>` resolves from
/// `locales/<lang>.default.json`; any other text is returned as-is.
pub fn localized(dir: &Path, text: &str) -> Result<String, String> {
    let Some(key) = text.strip_prefix("t:") else {
        return Ok(text.to_string());
    };
    let key = key.trim();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("locales"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".default.json"))
        })
        .collect();
    files.sort();
    let Some(file) = files.first() else {
        return Err(format!(
            "`{text}`: no default locale file (locales/<lang>.default.json) to read `{key}` from"
        ));
    };
    let shown = format!(
        "locales/{}",
        file.file_name().unwrap_or_default().to_string_lossy()
    );
    let json: Value = std::fs::read_to_string(file)
        .map_err(|error| format!("`{text}`: {shown}: {error}"))
        .and_then(|source| {
            serde_json::from_str(&source).map_err(|error| format!("`{text}`: {shown}: {error}"))
        })?;
    key.split('.')
        .try_fold(&json, |value, part| value.get(part))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("`{text}`: {shown} has no text at `{key}`"))
}

pub(crate) fn parse_declared_definitions(
    table: &toml::Table,
    owner: &str,
    file_name: &str,
) -> (Vec<DeclaredMetafieldDefinition>, Vec<String>) {
    let mut definitions = Vec::new();
    let mut warnings = Vec::new();
    let namespaces = table
        .get(owner)
        .and_then(|owner| owner.get("metafields"))
        .and_then(|metafields| metafields.as_table());
    for (namespace, keys) in namespaces.into_iter().flatten() {
        for (key, entry) in keys.as_table().into_iter().flatten() {
            let Some(entry) = entry.as_table() else {
                continue;
            };
            let text = |name: &str| entry.get(name).and_then(|v| v.as_str()).map(str::to_string);
            let Some(kind) = text("type") else {
                warnings.push(format!(
                    "{file_name}: `[{owner}.metafields.{namespace}.{key}]` has no `type`: \
                     the definition is left out"
                ));
                continue;
            };
            definitions.push(DeclaredMetafieldDefinition {
                namespace: if namespace == "app" {
                    "$app".to_string()
                } else {
                    namespace.clone()
                },
                key: key.clone(),
                kind,
                name: text("name"),
                description: text("description"),
                cart_to_order_copyable: entry
                    .get("capabilities")
                    .and_then(|capabilities| capabilities.get("cart_to_order_copyable"))
                    .and_then(|enabled| enabled.as_bool())
                    .unwrap_or(false),
            });
        }
    }
    (definitions, warnings)
}

fn strings(value: Option<&toml::Value>) -> Vec<String> {
    match value {
        Some(toml::Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        Some(toml::Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str())
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn parse_app_config(table: &toml::Table, file_name: Option<String>) -> AppConfig {
    let section = |name: &str| table.get(name).and_then(|value| value.as_table());
    let text_in = |table: Option<&toml::Table>, key: &str| {
        table
            .and_then(|table| table.get(key))
            .and_then(|value| value.as_str())
            .map(str::to_string)
    };
    let access_scopes = section("access_scopes");
    let webhooks = section("webhooks");
    let webhook_subscriptions = webhooks
        .and_then(|webhooks| webhooks.get("subscriptions"))
        .and_then(|value| value.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.as_table())
                .map(|entry| WebhookSubscriptionConfig {
                    topics: strings(entry.get("topics")),
                    compliance_topics: strings(entry.get("compliance_topics")),
                    uri: text_in(Some(entry), "uri").unwrap_or_default(),
                    filter: text_in(Some(entry), "filter"),
                    include_fields: strings(entry.get("include_fields")),
                    name: text_in(Some(entry), "name"),
                })
                .collect()
        })
        .unwrap_or_default();
    let app_proxy = section("app_proxy").map(|proxy| AppProxyConfig {
        url: text_in(Some(proxy), "url").unwrap_or_default(),
        subpath: text_in(Some(proxy), "subpath").unwrap_or_default(),
        prefix: text_in(Some(proxy), "prefix").unwrap_or_default(),
    });
    let events = section("events");
    let event_subscriptions = events
        .and_then(|events| events.get("subscription"))
        .and_then(|value| value.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.as_table())
                .map(|entry| EventSubscriptionConfig {
                    handle: text_in(Some(entry), "handle").unwrap_or_default(),
                    topic: text_in(Some(entry), "topic").unwrap_or_default(),
                    actions: strings(entry.get("actions")),
                    triggers: strings(entry.get("triggers")),
                    uri: text_in(Some(entry), "uri").unwrap_or_default(),
                    query: text_in(Some(entry), "query"),
                    query_filter: text_in(Some(entry), "query_filter"),
                })
                .collect()
        })
        .unwrap_or_default();
    AppConfig {
        file_name,
        events_api_version: text_in(events, "api_version"),
        event_subscriptions,
        application_url: text_in(Some(table), "application_url"),
        embedded: table.get("embedded").and_then(|value| value.as_bool()),
        scopes: strings(access_scopes.and_then(|scopes| scopes.get("scopes"))),
        optional_scopes: strings(access_scopes.and_then(|scopes| scopes.get("optional_scopes"))),
        redirect_urls: strings(section("auth").and_then(|auth| auth.get("redirect_urls"))),
        webhooks_api_version: text_in(webhooks, "api_version"),
        webhook_subscriptions,
        app_proxy,
        order_metafields: Vec::new(),
    }
}

fn read_toml(file: &Path) -> Result<toml::Table, String> {
    let content = std::fs::read_to_string(file)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    content
        .parse::<toml::Table>()
        .map_err(|error| format!("{}: {}", file.display(), error.message()))
}
