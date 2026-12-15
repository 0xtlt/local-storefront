//! Renders Shopify themes locally, without calling Shopify, from the store data of lsf-core.
//!
//! - [`theme`] loads a theme directory (Liquid files, JSON templates, settings, locales).
//! - [`drops`], [`filters`] and [`tags`] implement Shopify's Liquid objects, filters and tags.
//! - [`render`] ties it together: a request goes in, a page comes out.
//! - Enable the optional `image-cdn` Cargo feature to include the `images` module for local
//!   resizing, cropping, WebP/AVIF encoding, and placeholder generation.
//!
//! ## Quickstart
//!
//! Render a Shopify theme page against the built-in demo store:
//!
//! ```
//! use std::sync::Arc;
//! use lsf_core::Store;
//! use lsf_theme::{Renderer, Request, Theme};
//!
//! # let theme_dir = std::env::temp_dir().join(format!("lsf-theme-doc-{}", std::process::id()));
//! # let _ = std::fs::remove_dir_all(&theme_dir);
//! # std::fs::create_dir_all(theme_dir.join("layout"))?;
//! # std::fs::create_dir_all(theme_dir.join("templates"))?;
//! # std::fs::write(theme_dir.join("layout/theme.liquid"), "<main>{{ content_for_layout }}</main>")?;
//! # std::fs::write(theme_dir.join("templates/product.liquid"), "<h1>{{ product.title }}</h1>")?;
//! let theme = Theme::from_dir(&theme_dir)?;
//! let store = Arc::new(Store::demo());
//! let renderer = Renderer::new(theme);
//!
//! let page = renderer.render_path(&store, "/products/organic-cotton-t-shirt");
//! assert_eq!(page.status, 200);
//! assert!(page.errors.is_empty());
//! assert!(page.body.contains("Organic Cotton T-Shirt"));
//!
//! let request = Request::from_path("shop.test", "/products/organic-cotton-t-shirt?variant=1");
//! let custom = renderer.render_request(&store, request);
//! assert_eq!(custom.status, 200);
//! # let _ = std::fs::remove_dir_all(&theme_dir);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! ## Loading store data with theme options
//!
//! Pass [`Theme::load_options`] (or [`lsf_core::LoadOptions::for_theme`]) when loading store data
//! so theme locales and `config/settings_schema.json` are wired into store validation:
//!
//! ```
//! use std::sync::Arc;
//! use lsf_core::Store;
//! use lsf_theme::{Renderer, Theme};
//! use serde_json::json;
//!
//! # let theme_dir = std::env::temp_dir().join(format!("lsf-theme-doc-opts-{}", std::process::id()));
//! # let _ = std::fs::remove_dir_all(&theme_dir);
//! # std::fs::create_dir_all(theme_dir.join("layout"))?;
//! # std::fs::create_dir_all(theme_dir.join("templates"))?;
//! # std::fs::write(theme_dir.join("layout/theme.liquid"), "{{ content_for_layout }}")?;
//! # std::fs::write(theme_dir.join("templates/product.liquid"), "{{ product.title }}")?;
//! let theme = Theme::from_dir(&theme_dir)?;
//! let (store, diagnostics) = Store::from_json_with(
//!     json!({
//!         "shop": { "name": "Acme Goods", "currency": "USD" },
//!         "products": [{ "title": "Canvas Tote", "price": "24.00" }]
//!     }),
//!     &theme.load_options(),
//! );
//! assert!(!diagnostics.has_errors(), "{diagnostics}");
//!
//! let renderer = Renderer::new(theme);
//! let page = renderer.render_path(&Arc::new(store), "/products/canvas-tote");
//! assert_eq!(page.status, 200);
//! assert_eq!(page.body, "Canvas Tote");
//! # let _ = std::fs::remove_dir_all(&theme_dir);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub mod app_extensions;
pub mod drops;
pub mod filters;
pub mod fonts;
#[cfg(feature = "image-cdn")]
pub mod images;
pub mod previews;
pub mod render;
pub mod site;
pub mod tags;
pub mod theme;
pub mod urls;

pub use lsf_core::Revalidate;
pub use previews::Preview;
pub use render::{Rendered, Renderer, Target, environment, environment_with};
pub use site::{DEFAULT_HOST, Request, Site};
pub use theme::Theme;
