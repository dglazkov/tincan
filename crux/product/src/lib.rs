//! A project's products, as `products.json` at its repository's root lists them: the check of the list, and which
//! product a page is of (crux#824, of the plan nerd#2995). A product is what a person opens and calls by one name, and a
//! project has one or more. `GUIDE.md`, beside this directory's `Cargo.toml`, says how a project lists one and attaches
//! each piece to it: read it before you write a list.
//!
//! This is the one part that reads the list. Usage, speed, feedback, errors and What's new attach to it, and to no other
//! piece:
//!
//! ```text
//! const PRODUCTS: &str = include_str!("../products.json");
//! let products = product::read(PRODUCTS)?;
//! files.push(usage::of(USAGE, &products.ids(), |page| products.of(page))?.file());
//! let app = app.layer(telemetry::product(move |page| products.of(page)));
//! ```
//!
//! `usage` and `telemetry` take plain values, an id or a function, and no type of this part's, so that a project may take
//! either with no list.
//!
//! nerd says which product a page is of too, for what it counted before a line said its product.
//! `product-pages.json` is the one file of the cases that both are held to: nerd takes this part, and holds its own
//! `Products.OfPage`, in `internal/telemetry`, to the file that comes with it. So change a case here alone; where the
//! rule itself changes, change it in nerd too.

mod list;

pub use list::{checked, known, named, read, Product, Products};

#[cfg(test)]
mod tests;
