//! The store data of a local Shopify store, and what the storefront and the app around it both
//! need of it: lsf-theme renders a theme with it, lsf-app runs an app against it. Nothing here
//! renders Liquid.
//!
//! - [`store`] loads and validates the store data (products, collections, customers, ...).
//! - [`session`] is a visitor's state, and [`cart`] resolves its cart lines against the store.
//! - [`theme`] is a theme as files on disk, which the storefront serves and the Admin API edits.
//! - [`color`], [`money`] and [`urls`] are the values both sides print.
//!
//! ## Cargo Features
//!
//! - `validation` (default): enables structural JSON Schema validation (`schemars` + `jsonschema`),
//!   schema generation (`store::validate::schema`), and JSON metafield definition `schema` checks.
//!   When disabled, [`Store::from_json`] (and other store loaders) and JSON metafield definition
//!   `schema` checks skip JSON Schema validation: this assumes trusted valid JSON, where valid
//!   fixtures produce identical stores and deterministic IDs, whereas invalid or unknown nested
//!   fields fail serde deserialization without per-field salvage diagnostics.
//! - `image-probe` (default): reads image pixel dimensions from file headers in `files/` (`image`).
//!
//! Lightweight in-memory embedders can disable default features (`default-features = false`) or
//! call [`Store::from_json_unchecked`] / [`Store::load_unchecked`] / [`load_unchecked`] to skip
//! first-call JSON Schema validator compilation for trusted valid JSON even when `validation` is
//! enabled.
//!
//! ## Quickstart
//!
//! Load the built-in demo store or construct one in memory from JSON:
//!
//! ```
//! use lsf_core::Store;
//! use serde_json::json;
//!
//! let demo = Store::demo();
//! assert!(demo.product_by_handle("organic-cotton-t-shirt").is_some());
//!
//! let (store, diagnostics) = Store::from_json(json!({
//!     "shop": { "name": "Acme Goods", "currency": "USD" },
//!     "products": [
//!         { "title": "Canvas Tote", "price": "24.00" }
//!     ]
//! }));
//! assert!(!diagnostics.has_errors(), "{diagnostics}");
//! let tote = store.product_by_handle("canvas-tote").unwrap();
//! assert_eq!(tote.price_min(), 2400);
//! ```

pub mod cart;
pub mod color;
pub mod diagnostics;
pub mod error;
pub mod json;
pub mod money;
pub mod session;
pub mod store;
pub mod theme;
pub mod urls;
pub mod util;

pub use diagnostics::{Diagnostic, Diagnostics, Severity};
pub use error::{Error, Result};
pub use session::Session;
pub use store::Store;
pub use store::load::{DataSource, LoadOptions, Overlay, SourceData, load, load_unchecked};
pub use theme::Revalidate;
pub use util::plain_text;
