//! Everything a render needs to know that does not change while it runs: the theme, the store,
//! the request and the visitor's session.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{DateTime, Utc};
use lsf_core::session::Session;
use lsf_core::store::Store;

use crate::theme::{BuyerContext, TemplateJson, Theme, Translations};

/// The request being rendered.
#[derive(Clone, Debug)]
pub struct Request {
    /// `localhost:9292`: the host the visitor used, which generated URLs point back to.
    pub host: String,
    /// `http` or `https`.
    pub scheme: String,
    /// The path without the locale prefix: `/products/shirt`.
    pub path: String,
    /// Decoded query parameters, in order.
    pub query: Vec<(String, String)>,
    /// The language being served, e.g. `en`.
    pub locale: String,
    /// The prefix of every storefront URL in this language: empty, `/fr`, or `/fr-ca` under the
    /// subfolders of a market.
    pub root: String,
    /// The handle of the market whose subfolders the URL is under (`/fr-ca/...`): `None` at
    /// `/`, where the primary market and the markets without a subfolder are served.
    pub market: Option<String>,
}

/// Default host used by [`Request::get`] and [`crate::Renderer::render_path`] when the caller
/// does not specify one.
pub const DEFAULT_HOST: &str = "shop.local";

/// Decodes a single query component (`+` as space, `%XX` percent-decoded).
fn decode_query_component(input: &str) -> String {
    lsf_core::urls::percent_decode(&input.replace('+', " "))
}

impl Request {
    pub fn new(host: impl Into<String>, path: impl Into<String>) -> Self {
        Request {
            host: host.into(),
            scheme: "http".to_string(),
            path: path.into(),
            query: Vec::new(),
            locale: "en".to_string(),
            root: String::new(),
            market: None,
        }
    }

    /// Builds a request for `host` from a path that may include a query string or fragment
    /// (for example `"/products/shirt?variant=1"`). Any `#fragment` is discarded and the path
    /// is percent-decoded.
    pub fn from_path(host: impl Into<String>, path_and_query: &str) -> Self {
        let without_fragment = path_and_query
            .split_once('#')
            .map_or(path_and_query, |(before, _)| before);
        let (raw_path, raw_query) = without_fragment
            .split_once('?')
            .unwrap_or((without_fragment, ""));
        let decoded_path = lsf_core::urls::percent_decode(raw_path);
        let path = if decoded_path.is_empty() {
            "/".to_string()
        } else if decoded_path.starts_with('/') {
            decoded_path
        } else {
            format!("/{decoded_path}")
        };
        let mut request = Request::new(host, path);
        request.query = raw_query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (decode_query_component(key), decode_query_component(value))
            })
            .collect();
        request
    }

    /// Shorthand for [`Request::from_path`] with [`DEFAULT_HOST`].
    pub fn get(path_and_query: &str) -> Self {
        Self::from_path(DEFAULT_HOST, path_and_query)
    }

    /// Resolves any locale or market subfolder prefix in `self.path` (such as `/fr/products/shirt`
    /// or `/en-be/products/shirt`) against `store`, updating `locale`, `market`, `root`, and `path`.
    pub fn for_store(mut self, store: &Store) -> Self {
        let (language, root, rest) = store.split_locale(&self.path);
        self.locale = language.iso_code.clone();
        self.market = store
            .market_of_root(&root)
            .map(|market| market.handle.clone());
        self.root = root;
        self.path = rest;
        self
    }

    /// The first value of a query parameter.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every value of a repeated query parameter.
    pub fn params<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.query
            .iter()
            .filter(move |(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// `http://localhost:9292`.
    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }

    /// Prefixes a storefront path with the locale root: `/cart` → `/fr/cart`.
    pub fn localized(&self, path: &str) -> String {
        if self.root.is_empty() {
            path.to_string()
        } else if path == "/" {
            self.root.clone()
        } else {
            format!("{}{path}", self.root)
        }
    }

    /// The parameters of the request that the URLs Liquid builds from it keep: all but those
    /// that render a section alone (`section_id`, `sections`), since those URLs lead to the page.
    pub fn page_query(&self) -> impl Iterator<Item = (&str, &str)> {
        self.query
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "section_id" | "sections" | "sections[]"))
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// A URL of the current page with these parameters, written as Shopify writes those of
    /// `paginate` and of filters: `page` first when there is one, then the others sorted by
    /// name, each name's values in their order (`/collections/all?page=2&sort_by=price-ascending`).
    pub fn page_url<'a>(
        &self,
        page: Option<usize>,
        params: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> String {
        self.page_url_with("page", page, params)
    }

    /// [`Request::page_url`] with the page in `param`, a list's own (`page_b72aba52`).
    pub fn page_url_with<'a>(
        &self,
        param: &str,
        page: Option<usize>,
        params: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> String {
        use lsf_core::urls::encode_component;
        let mut params: Vec<(&str, &str)> = params.into_iter().collect();
        params.sort_by_key(|(key, _)| *key);
        let pairs: Vec<String> = page
            .map(|page| format!("{param}={page}"))
            .into_iter()
            .chain(params.iter().map(|(key, value)| {
                format!("{}={}", encode_component(key), encode_component(value))
            }))
            .collect();
        let path = self.localized(&self.path);
        if pairs.is_empty() {
            path
        } else {
            format!("{path}?{}", pairs.join("&"))
        }
    }

    /// The path and query as requested, e.g. `/fr/search?q=mug`.
    pub fn path_with_query(&self) -> String {
        let path = self.localized(&self.path);
        if self.query.is_empty() {
            return path;
        }
        let query: Vec<String> = self
            .query
            .iter()
            .map(|(key, value)| {
                format!(
                    "{}={}",
                    lsf_core::urls::encode_component(key),
                    lsf_core::urls::encode_component(value)
                )
            })
            .collect();
        format!("{path}?{}", query.join("&"))
    }
}

pub struct Site {
    pub theme: Arc<Theme>,
    pub store: Arc<Store>,
    pub request: Request,
    pub session: Session,
    /// The instant `'now'` resolves to for this render.
    pub now: DateTime<Utc>,
    /// What the cart transforms of the shop make of each line of the session's cart, by its
    /// index there (`None` for a line they leave as it is); empty without an app.
    pub cart_transforms: Vec<Option<lsf_core::cart::TransformedLine>>,
    // A page translates hundreds of keys. The theme's translations are looked up once per
    // render, because asking the theme takes locks that every other render takes too.
    translations: OnceLock<[(String, Arc<Translations>); 2]>,
    schema_translations: OnceLock<Arc<Translations>>,
    /// The handles of the menus lsf made up that the render used, in the order it first did.
    default_menus: Mutex<Vec<String>>,
    /// The page `{% paginate %}` shows of each list that has a page parameter of its own, by
    /// that parameter: a list rebuilt at each lookup (a metafield's) is paged all the same.
    paginate_windows: Mutex<Vec<(String, PaginateWindow)>>,
    /// The handles the render looked up in each list Shopify limits (`all_products`, each
    /// metaobject type), found or not.
    handle_lookups: Mutex<HashMap<String, HashSet<String>>>,
}

/// How many unique handles a page render may look up in `all_products` and in each metaobject
/// type: https://shopify.dev/docs/api/liquid/objects/all_products, "a limit of 20 unique
/// handles per page", and https://shopify.dev/docs/apps/build/metaobjects/metaobject-limits,
/// "including handles that don't match a published entry".
const MAX_UNIQUE_HANDLES: usize = 20;

/// The items a paginated list shows: `(offset, size)`, or all of them outside `paginate`.
pub(crate) type PaginateWindow = Arc<Mutex<Option<(usize, usize)>>>;

impl Site {
    pub fn new(
        theme: Arc<Theme>,
        store: Arc<Store>,
        request: Request,
        session: Session,
        now: DateTime<Utc>,
    ) -> Site {
        // Prices are in the currency of the visitor's country, at its market's rate or fixed
        // prices, as Shopify presents a storefront to a market.
        let market = request
            .market
            .as_deref()
            .and_then(|handle| store.market_named(handle));
        let country = store
            .country_at(session.country.as_deref(), market)
            .iso_code
            .clone();
        let store = store.presented_for(&country);
        Site {
            theme,
            store,
            request,
            session,
            now,
            cart_transforms: Vec::new(),
            translations: OnceLock::new(),
            schema_translations: OnceLock::new(),
            default_menus: Mutex::new(Vec::new()),
            paginate_windows: Mutex::new(Vec::new()),
            handle_lookups: Mutex::new(HashMap::new()),
        }
    }

    /// Counts a lookup of `handle` in `list` (`all_products`, a metaobject type). Past
    /// [`MAX_UNIQUE_HANDLES`] unique handles, this lookup and every later one in the list is
    /// the error Shopify renders in place of the entry.
    pub(crate) fn count_handle_lookup(&self, list: &str, handle: &str) -> lsf_liquid::Result<()> {
        let mut lookups = self.handle_lookups.lock().expect("lookups poisoned");
        let handles = lookups.entry(list.to_string()).or_default();
        if !handles.contains(handle) {
            handles.insert(handle.to_string());
        }
        if handles.len() > MAX_UNIQUE_HANDLES {
            return Err(lsf_liquid::Error::standard(format!(
                "Exceeded maximum number of unique handles for {list}."
            )));
        }
        Ok(())
    }

    /// The window of the lists of a page parameter, shared by every lookup of them.
    pub(crate) fn paginate_window(&self, param: &str) -> PaginateWindow {
        let mut windows = self.paginate_windows.lock().expect("windows poisoned");
        if let Some((_, window)) = windows.iter().find(|(known, _)| known == param) {
            return window.clone();
        }
        let window = PaginateWindow::default();
        windows.push((param.to_string(), window.clone()));
        window
    }

    /// Notes that the render uses a menu lsf made up ([`lsf_core::store::Menu::supplied_by_lsf`]).
    pub(crate) fn note_default_menu(&self, handle: &str) {
        let mut handles = self.default_menus.lock().expect("menus poisoned");
        if !handles.iter().any(|known| known == handle) {
            handles.push(handle.to_string());
        }
    }

    /// The handles of the menus lsf made up that the render used, in the order it first did.
    pub fn default_menus(&self) -> Vec<String> {
        self.default_menus.lock().expect("menus poisoned").clone()
    }

    /// The storefront translations a key is looked up in, in order: those of the request's
    /// locale, then those of the theme's default locale. Each comes with its locale.
    pub fn translations(&self) -> &[(String, Arc<Translations>)] {
        self.translations.get_or_init(|| {
            [self.request.locale.clone(), self.theme.default_locale()].map(|locale| {
                let translations = self.theme.translations(&locale);
                (locale, translations)
            })
        })
    }

    /// Translations for the `t:` keys used in schemas, in the request's locale.
    pub fn schema_translations(&self) -> &Translations {
        self.schema_translations
            .get_or_init(|| self.theme.schema_translations(&self.request.locale))
    }

    /// The country the visitor shops in: the one they selected, when the web presence of the
    /// URL serves it, else the presence's default ([`lsf_core::Store::country_at`]): the
    /// store's default country at `/`, the one the checkout opens in.
    pub fn country(&self) -> &lsf_core::store::Country {
        self.store
            .country_at(self.session.country.as_deref(), self.market())
    }

    /// The market whose subfolders the page is under (`/fr-ca/...`), if it is.
    pub fn market(&self) -> Option<&lsf_core::store::Market> {
        self.request
            .market
            .as_deref()
            .and_then(|handle| self.store.market_named(handle))
    }

    /// Who the page is for, which picks the contextual templates and section groups: the
    /// visitor's market (`localization.market`, the market of their country: the market of
    /// the subfolders the page is under, `/en-be/`) and whether they buy for a company
    /// (`customer.b2b?`).
    pub fn buyer_context(&self) -> BuyerContext {
        BuyerContext {
            market: Some(self.store.market_for(&self.country().iso_code).handle),
            b2b: self.customer().is_some_and(|customer| {
                customer
                    .current_location(self.session.company_location, &self.store)
                    .is_some()
            }),
        }
    }

    /// A JSON template or a section group of the theme as the visitor sees it: with the
    /// overrides of its contextual files for their market or for B2B buyers.
    pub fn template_json(&self, path: &str) -> lsf_core::Result<Option<TemplateJson>> {
        self.theme.template_json_for(path, &self.buyer_context())
    }

    /// The prefix of a language's URLs on the web presence of the page: `/fr`, or `/fr-ca`
    /// under the subfolders of a market. `/` for the primary language at the root.
    pub fn root_url_of(&self, language: &lsf_core::store::Language) -> String {
        let root = self.store.locale_root(language, self.market());
        if root.is_empty() {
            "/".to_string()
        } else {
            root
        }
    }

    /// The currency prices are displayed in: the one of the visitor's country.
    pub fn currency(&self) -> &str {
        self.store.currency()
    }

    pub fn language(&self) -> &lsf_core::store::Language {
        self.store
            .language(&self.request.locale)
            .unwrap_or_else(|| self.store.primary_language())
    }

    pub fn customer(&self) -> Option<&lsf_core::store::Customer> {
        self.session
            .customer_id
            .and_then(|id| self.store.customer_by_id(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_path_splits_and_decodes_query() {
        let req = Request::from_path("shop.test", "/search?q=organic+cotton&tag=caf%C3%A9&flag");
        assert_eq!(req.host, "shop.test");
        assert_eq!(req.path, "/search");
        assert_eq!(req.param("q"), Some("organic cotton"));
        assert_eq!(req.param("tag"), Some("café"));
        assert_eq!(req.param("flag"), Some(""));

        let root = Request::from_path("shop.test", "");
        assert_eq!(root.path, "/");
        assert!(root.query.is_empty());

        let normalized = Request::get("products/shirt?variant=42");
        assert_eq!(normalized.host, DEFAULT_HOST);
        assert_eq!(normalized.path, "/products/shirt");
        assert_eq!(normalized.param("variant"), Some("42"));

        let decoded = Request::get("/products/organic%2Dcotton%2Dt%2Dshirt");
        assert_eq!(decoded.path, "/products/organic-cotton-t-shirt");
        assert!(decoded.query.is_empty());

        let with_fragment = Request::get("/products/x#reviews");
        assert_eq!(with_fragment.path, "/products/x");
        assert!(with_fragment.query.is_empty());

        let query_and_fragment = Request::get("?q=a#top");
        assert_eq!(query_and_fragment.path, "/");
        assert_eq!(query_and_fragment.param("q"), Some("a"));
    }

    #[test]
    fn for_store_resolves_locale_prefix() {
        let options = lsf_core::LoadOptions {
            theme_locales: vec!["en".to_string(), "fr".to_string()],
            ..Default::default()
        };
        let (store, _) = Store::load(&lsf_core::DataSource::Demo, &options);
        let req = Request::from_path("shop.test", "/fr/products/shirt?view=alt").for_store(&store);
        assert_eq!(req.locale, "fr");
        assert_eq!(req.root, "/fr");
        assert_eq!(req.path, "/products/shirt");
        assert_eq!(req.param("view"), Some("alt"));
    }
}
