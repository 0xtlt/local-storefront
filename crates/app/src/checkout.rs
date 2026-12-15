//! A local Shopify checkout: loads a Shopify app, runs its Functions against the cart of a
//! session and describes the checkout the buyer sees, with the checkout UI extensions to show.
//!
//! The flow: [`config::load`](crate::config::load) reads the app, [`pipeline::compute`] builds
//! each Function's input ([`input`]), runs it ([`runner`]) and applies its output to the checkout.

pub mod app_metafields;
pub mod assets;
mod bridge;
pub mod expect;
pub mod fetch;
pub mod input;
pub mod javascript;
pub mod pipeline;
pub mod placement;
pub mod providers;
pub mod runner;
pub mod schema;
pub mod storefront;
pub mod trampoline;
pub mod types;

pub use types::*;
