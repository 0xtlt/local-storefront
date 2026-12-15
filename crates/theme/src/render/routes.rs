//! Maps a URL to the template that renders it and the resource it is about.

use lsf_core::store::{Metafields, Store};
use lsf_core::urls::encode_component;
use lsf_core::util::handleize;

use super::globals::meta_description;
use super::page::{Page, Resource};
use crate::drops::collection::CollectionScope;
use crate::drops::request::TemplateName;
use crate::filters::shopify_text;
use crate::site::Site;
use crate::theme::Theme;

/// A contextual file (`index.context.europe.json`) is no template: it holds overrides of its
/// parent, so `?view=context.europe` does not name it.
fn template_exists(theme: &Theme, name: &TemplateName) -> bool {
    let path = format!("templates/{}", name.full());
    let json = format!("{path}.json");
    (theme.files().exists(&json) && !crate::theme::template_json::is_contextual(&json))
        || theme.files().exists(&format!("{path}.liquid"))
}

/// The template of the pages of a metaobject type: `templates/metaobject/<type>`.
fn metaobject_template(kind: &str) -> TemplateName {
    let mut name = TemplateName::new(kind);
    name.directory = Some("metaobject".to_string());
    name
}

/// Whether the entries of a metaobject type have a page: on Shopify, when the definition has
/// the "online store" capability, which is what a theme's `templates/metaobject/<type>.json`
/// is for. <https://shopify.dev/docs/storefronts/themes/architecture/templates/metaobject>
pub fn has_metaobject_page(theme: &Theme, kind: &str) -> bool {
    template_exists(theme, &metaobject_template(kind))
}

/// The tag a `/collections/<handle>/<tag>` URL names, as the collection's products write it
/// (`snow` is `Snow`), which `current_tags` holds on Shopify; the URL's own when none has it.
fn tag_as_written(store: &Store, collection: usize, tag: &str) -> String {
    let handle = handleize(tag);
    store.collections[collection]
        .products
        .iter()
        .flat_map(|&product| &store.products[product].tags)
        .find(|written| handleize(written) == handle)
        .map_or_else(|| tag.to_string(), String::clone)
}

/// Sets the page's title and description to those of the resource's search engine listing,
/// which Shopify keeps in the metafields `global.title_tag` and `global.description_tag`
/// (https://shopify.dev/docs/apps/build/marketing-analytics/optimize-storefront-seo), or else to
/// `title` and the meta description of `html`.
fn set_listing(page: &mut Page, metafields: &Metafields, title: &str, html: &str) {
    let tag = |key: &str| {
        metafields
            .get("global")
            .and_then(|global| global.get(key))
            .and_then(|metafield| metafield.value.as_str())
            .filter(|value| !value.trim().is_empty())
    };
    page.title = tag("title_tag").unwrap_or(title).to_string();
    page.description = meta_description(tag("description_tag").unwrap_or(html));
}

/// The canonical path of a collection page, as Shopify writes it: a tag page is its own
/// (`/collections/things/premium+snow`), a vendor or type page keeps its `q`, lower-cased
/// (`/collections/vendors?q=snowboard+vendor`). Sorting and filters are left out.
fn collection_canonical_path(handle: &str, scope: &CollectionScope) -> String {
    let mut path = format!("/collections/{handle}");
    if !scope.tags.is_empty() {
        let tags: Vec<String> = scope.tags.iter().map(|tag| handleize(tag)).collect();
        path = format!("{path}/{}", tags.join("+"));
    }
    if let Some(query) = scope
        .vendor
        .as_ref()
        .or(scope.product_type.as_ref())
        .filter(|query| !query.is_empty())
    {
        path = format!("{path}?q={}", encode_component(&query.to_lowercase()));
    }
    path
}

/// Applies an alternate template (`?view=` or the resource's `template_suffix`) when the theme
/// has it.
fn with_suffix(theme: &Theme, mut name: TemplateName, suffix: Option<&str>) -> TemplateName {
    if let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) {
        name.suffix = Some(suffix.to_string());
        if !template_exists(theme, &name) {
            name.suffix = None;
        }
    }
    name
}

/// The 404 page, with what is missing (shown in the server's log and its `x-lsf-not-found`
/// header).
fn not_found(reason: String) -> Page {
    let mut page = Page::new("404", Resource::NotFound(reason));
    page.status = 404;
    page.title = "404 Not Found".to_string();
    page
}

/// The locale of the theme that the first segment of a path names when the store has no such
/// language: `/de/…` on a theme with `locales/de.json` and a store in English only.
fn missing_language(site: &Site, segment: &str) -> Option<String> {
    let store = &site.store;
    let known = |code: &str| {
        store
            .languages
            .iter()
            .any(|language| language.iso_code.eq_ignore_ascii_case(code))
    };
    if known(segment) {
        return None;
    }
    site.theme
        .locales()
        .into_iter()
        .find(|locale| locale.eq_ignore_ascii_case(segment))
}

/// Where a URL redirect of the store data sends the request, when nothing is at its path: its
/// target, in the language and market of the request when it is a path of the store
/// (`/fr/old-tee.html` → `/fr/products/tee`), with the query of the request. A redirect only
/// applies to a path that no longer exists, as on Shopify.
/// <https://help.shopify.com/en/manual/online-store/menus-and-links/url-redirect>
pub fn redirect(site: &Site) -> Option<String> {
    let redirect = site.store.redirect(&site.request.path)?;
    if resolve(site).status != 404 {
        return None;
    }
    let target = &redirect.target;
    let mut location = if target.starts_with('/') && !target.starts_with("//") {
        site.request.localized(target)
    } else {
        target.clone()
    };
    let query: Vec<String> = site
        .request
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
    if !query.is_empty() {
        location.push(if location.contains('?') { '&' } else { '?' });
        location.push_str(&query.join("&"));
    }
    Some(location)
}

/// Resolves the request's path. Unknown paths and missing resources give the 404 page.
pub fn resolve(site: &Site) -> Page {
    let store = &site.store;
    let theme = &site.theme;
    let request = &site.request;
    let view = request.param("view");
    let path = request.path.trim_matches('/');
    let segments: Vec<&str> = if path.is_empty() {
        Vec::new()
    } else {
        path.split('/').collect()
    };

    let mut page = match segments.as_slice() {
        [] => {
            let mut page = Page::new("index", Resource::Index);
            page.title = store.shop.name.clone();
            page.description = store.shop.description.clone();
            page
        }
        ["products", handle] | ["collections", _, "products", handle] => {
            let Some(product) = store.product_index_for_url(handle) else {
                return not_found(format!("no product with the handle \"{handle}\""));
            };
            let collection = match segments.as_slice() {
                ["collections", collection, ..] => store.collection_index(collection),
                _ => None,
            };
            let data = &store.products[product];
            let mut page = Page::new(
                "product",
                Resource::Product {
                    product,
                    collection,
                },
            );
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            set_listing(&mut page, &data.metafields, &data.title, &data.description);
            page.canonical_path = format!("/products/{}", data.handle);
            page.handle = Some(data.handle.clone());
            page
        }
        // A variant, which themes ask the Section Rendering API for to show where it can be
        // picked up. There, as on Shopify, the section has `product_variant` and nothing else:
        // no `product`, no `variant`, an empty `template.name` and `request.page_type`
        // `variants` (https://shopify.dev/docs/storefronts/themes/delivery-fulfillment/pickup-availability:
        // "You can't access the Liquid product object in the pickup availability section").
        // The page itself is the product's, with that variant as `product_variant`.
        ["variants", id] => {
            let found = id
                .parse::<u64>()
                .ok()
                .and_then(|id| store.variant_location(id));
            let Some((product, variant)) = found else {
                return not_found(format!("no variant with the id \"{id}\""));
            };
            if request.param("section_id").is_some()
                || request.param("sections").is_some()
                || request.param("sections[]").is_some()
            {
                let mut page = Page::new("", Resource::Variant { product, variant });
                page.page_type = "variants".to_string();
                page.canonical_path = format!("/variants/{id}");
                page.product_variant = Some(variant);
                return page;
            }
            let data = &store.products[product];
            let mut page = Page::new(
                "product",
                Resource::Product {
                    product,
                    collection: None,
                },
            );
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            set_listing(&mut page, &data.metafields, &data.title, &data.description);
            page.canonical_path = format!("/products/{}", data.handle);
            page.handle = Some(data.handle.clone());
            page.product_variant = Some(variant);
            page
        }
        ["collections"] => {
            let mut page = Page::new("list-collections", Resource::ListCollections);
            page.title = "Collections".to_string();
            page.canonical_path = "/collections".to_string();
            page
        }
        ["collections", handle] | ["collections", handle, _] => {
            let query = request.param("q").unwrap_or_default().to_string();
            // `/collections/vendors?q=` and `/collections/types?q=` list all products of a
            // vendor or type.
            let (collection, scope) = match *handle {
                "vendors" | "types" if store.collection_index(handle).is_none() => {
                    let scope = if *handle == "vendors" {
                        CollectionScope {
                            vendor: Some(query),
                            ..CollectionScope::default()
                        }
                    } else {
                        CollectionScope {
                            product_type: Some(query),
                            ..CollectionScope::default()
                        }
                    };
                    (store.collection_index("all"), scope)
                }
                _ => {
                    let collection = store.collection_index(handle);
                    let tags = match (collection, segments.get(2)) {
                        (Some(collection), Some(tags)) => tags
                            .split('+')
                            .map(|tag| tag_as_written(store, collection, tag))
                            .collect(),
                        _ => Vec::new(),
                    };
                    (
                        collection,
                        CollectionScope {
                            tags,
                            ..CollectionScope::default()
                        },
                    )
                }
            };
            let Some(collection) = collection else {
                return not_found(format!("no collection with the handle \"{handle}\""));
            };
            let data = &store.collections[collection];
            let mut page = Page::new(
                "collection",
                Resource::Collection {
                    collection,
                    scope: scope.clone(),
                },
            );
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            set_listing(&mut page, &data.metafields, &data.title, &data.description);
            if let Some(title) = scope.vendor.as_ref().or(scope.product_type.as_ref()) {
                page.title = title.clone();
            }
            page.canonical_path = collection_canonical_path(handle, &scope);
            page.handle = Some(data.handle.clone());
            page
        }
        ["pages", handle] => {
            let Some(index) = store.page_index(handle) else {
                return not_found(format!("no page with the handle \"{handle}\""));
            };
            let data = &store.pages[index];
            let mut page = Page::new("page", Resource::Page(index));
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            set_listing(&mut page, &data.metafields, &data.title, &data.content);
            page.canonical_path = format!("/pages/{}", data.handle);
            page.handle = Some(data.handle.clone());
            page
        }
        // The page of a metaobject entry, at the URL handle of its type, with
        // `templates/metaobject/<type>.json`. Both handles match in any case (`/pages/FAQ/ONE`),
        // as Shopify finds them.
        ["pages", url_handle, handle] => {
            let Some(index) = store.metaobjects.iter().position(|entry| {
                store
                    .metaobject_url_handle(&entry.kind)
                    .eq_ignore_ascii_case(url_handle)
                    && entry.handle.eq_ignore_ascii_case(handle)
            }) else {
                return not_found(format!(
                    "no metaobject \"{handle}\" of a type whose URL handle is \"{url_handle}\" in the store data"
                ));
            };
            let data = &store.metaobjects[index];
            let kind = data.kind.as_str();
            if !has_metaobject_page(theme, kind) {
                return not_found(format!(
                    "the theme has no templates/metaobject/{kind}.json or .liquid: the entries of \"{kind}\" have no page"
                ));
            }
            let mut page = Page::new("metaobject", Resource::Metaobject(index));
            page.template = with_suffix(
                theme,
                metaobject_template(kind),
                view.or(data.template_suffix.as_deref()),
            );
            // The entry's own name or title, in the language of the route, as the tab of a
            // browser shows.
            page.title = ["title", "name"]
                .iter()
                .find_map(|field| {
                    let field = data.field_in(field, &site.request.locale)?;
                    field.value.as_str().map(str::to_string)
                })
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| data.handle.clone());
            page.canonical_path = store.metaobject_path(data);
            page.handle = Some(data.handle.clone());
            page
        }
        ["blogs", handle] | ["blogs", handle, "tagged", _] => {
            let Some(blog) = store.blog_index(handle) else {
                return not_found(format!("no blog with the handle \"{handle}\""));
            };
            let tags = match segments.get(3) {
                Some(tags) => tags.split('+').map(str::to_string).collect(),
                None => Vec::new(),
            };
            let data = &store.blogs[blog];
            let mut page = Page::new("blog", Resource::Blog { blog, tags });
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            set_listing(&mut page, &data.metafields, &data.title, "");
            page.canonical_path = format!("/blogs/{}", data.handle);
            page.handle = Some(data.handle.clone());
            page
        }
        ["blogs", blog_handle, article_handle] => {
            let found = store
                .blog_index(blog_handle)
                .and_then(|blog| Some((blog, store.article_index(blog, article_handle)?)));
            let Some((blog, article)) = found else {
                return not_found(format!("no article \"{blog_handle}/{article_handle}\""));
            };
            let data = &store.blogs[blog].articles[article];
            let mut page = Page::new("article", Resource::Article { blog, article });
            page.template = with_suffix(
                theme,
                page.template,
                view.or(data.template_suffix.as_deref()),
            );
            let html = if data.excerpt.is_empty() {
                &data.content
            } else {
                &data.excerpt
            };
            set_listing(&mut page, &data.metafields, &data.title, html);
            page.canonical_path = format!("/blogs/{blog_handle}/{}", data.handle);
            page.handle = Some(format!("{blog_handle}/{}", data.handle));
            page
        }
        ["cart"] => {
            let mut page = Page::new("cart", Resource::Cart);
            page.title = "Your Shopping Cart".to_string();
            page.canonical_path = "/cart".to_string();
            page
        }
        ["search"] => {
            let mut page = Page::new("search", Resource::Search);
            // With terms, `page_title` counts the results: see `Globals::page_title`.
            page.title = shopify_text(site, "shopify.page_titles.search", &[]);
            page.canonical_path = match request.param("q").filter(|query| !query.is_empty()) {
                Some(query) => format!("/search?q={}", encode_component(query)),
                None => "/search".to_string(),
            };
            page
        }
        ["policies", handle] => {
            let Some(policy) = store.policy(handle) else {
                return not_found(format!("no policy with the handle \"{handle}\""));
            };
            let mut page = Page::new("policy", Resource::Policy(policy.handle.clone()));
            page.title = policy.title.clone();
            page.canonical_path = format!("/policies/{handle}");
            page.handle = Some(policy.handle.clone());
            page
        }
        ["password"] => {
            let mut page = Page::new("password", Resource::Password);
            page.title = store.shop.name.clone();
            page.canonical_path = "/password".to_string();
            page
        }
        ["gift_cards", _, token] => {
            let Some(index) = store
                .gift_cards
                .iter()
                .position(|card| card.token == *token)
            else {
                return not_found("no gift card with this token".to_string());
            };
            let card = &store.gift_cards[index];
            let mut page = Page::new("gift_card", Resource::GiftCard(index));
            page.template = with_suffix(
                theme,
                page.template,
                view.or(card.template_suffix.as_deref()),
            );
            page.title = "Gift card".to_string();
            page.canonical_path = card.path(store.shop.id);
            page
        }
        // What `Renderer::render_agents` did not render: the file Shopify serves without a
        // template, or a path under a prefix, where Shopify has none.
        [file] if super::seo::AGENT_FILES.iter().any(|(name, _)| name == file) => {
            return not_found(if request.root.is_empty() {
                format!(
                    "the theme has no template for /{file}: Shopify serves an {file} of its own \
                     there, which lsf does not have; add templates/agents.md.liquid"
                )
            } else {
                format!(
                    "/{file} is served at the bare domain only, without a locale or market prefix"
                )
            });
        }
        // Customer accounts are Shopify's new ones, which are not part of a theme: its
        // `templates/customers` are never rendered.
        ["account", ..] => {
            return not_found(format!(
                "no page at \"{}\": customer accounts are Shopify's, not the theme's",
                request.path
            ));
        }
        [first, ..] => {
            let mut reason = format!("no page at \"{}\"", request.path);
            if let Some(locale) = missing_language(site, first) {
                reason.push_str(&format!(
                    ": the theme has a {locale} locale but the store data has no {} language; add {{\"iso_code\": \"{locale}\"}} to localization.languages",
                    lsf_core::store::reference::language_name(&locale)
                ));
            }
            return not_found(reason);
        }
    };

    if let Some(view) = view
        && page.template.suffix.is_none()
    {
        page.template = with_suffix(theme, page.template, Some(view));
    }
    page
}
