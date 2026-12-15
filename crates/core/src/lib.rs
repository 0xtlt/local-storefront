//! The store data of a local Shopify store, and what the storefront and the app around it both
//! need of it: lsf-theme renders a theme with it, lsf-app runs an app against it. Nothing here
//! renders Liquid.
//!
//! - [`store`] loads and validates the store data (products, collections, customers, ...).
//! - [`session`] is a visitor's state, and [`cart`] resolves its cart lines against the store.
//! - [`theme`] is a theme as files on disk, which the storefront serves and the Admin API edits.
//! - [`color`], [`money`] and [`urls`] are the values both sides print.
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
pub use store::load::{DataSource, LoadOptions, Overlay, SourceData, load};
pub use theme::Revalidate;
pub use util::plain_text;
