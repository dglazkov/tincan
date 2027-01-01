//! `products.json`, a project's list of its products: what it may say, and which product a page is of.

use serde_json::{Map, Value};

/// A product, as the list has it.
#[derive(Clone, Debug)]
pub struct Product {
    pub id: String,
    pub name: String,
    /// The start of its pages' path, as `/dusk/`.
    pub page: String,
    /// Whether it asks for sign-in.
    pub signin: bool,
    /// Whether it has a log: none where it has had none yet, false where it was turned off.
    pub log: Option<bool>,
    /// Whether it is a product at all. A page of one that isn't is of none.
    pub listed: bool,
}

impl Product {
    /// Whether a log of it is to be served.
    pub fn has_log(&self) -> bool {
        self.listed && self.log == Some(true)
    }
}

/// A project's products, as its list has them: those listed as no product too.
#[derive(Clone, Debug, Default)]
pub struct Products(Vec<Product>);

impl Products {
    /// Every entry of the list, in its order.
    pub fn all(&self) -> &[Product] {
        &self.0
    }

    /// The ids of the products, in the list's order, without those that are listed as no product.
    pub fn ids(&self) -> Vec<&str> {
        let products = self.0.iter().filter(|product| product.listed);
        products.map(|product| product.id.as_str()).collect()
    }

    /// The id of the product that a page is of, by its path: the one whose own page is the longest start of it, or none
    /// where that is a page listed as no product, or no page is. A start is of whole steps: `/artifacts` has
    /// `/artifacts/12`, and not `/artifacts-old`. `/dusk` and `/dusk/` are the same, on the list and as asked, so a
    /// product at `/` has every page that no other has. Of two at one page, it is the first.
    ///
    /// The path is as an address has it: with nothing decoded, and no query.
    pub fn of(&self, path: &str) -> Option<String> {
        if !path.starts_with('/') {
            return None;
        }
        let mut of: Option<(&str, &Product)> = None;
        for product in &self.0 {
            let start = product.page.trim_end_matches('/');
            let rest = path.trim_end_matches('/').strip_prefix(start);
            let within = rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            if within && of.is_none_or(|(longest, _)| start.len() > longest.len()) {
                of = Some((start, product));
            }
        }
        let (_, product) = of?;
        product.listed.then(|| product.id.clone())
    }
}

/// What a product may have, each of which but its `id` and `held` itself may be held.
const FIELDS: [&str; 7] = ["id", "name", "page", "signin", "log", "listed", "held"];

/// The project's products, from the text of its `products.json`; or all that is wrong with it, a line each.
pub fn read(list: &str) -> Result<Products, String> {
    let mut wrong = Vec::new();
    match checked(list, &mut wrong) {
        Some(products) if wrong.is_empty() => Ok(products),
        _ => Err(format!(
            "products.json is wrong, and crux/product/GUIDE.md says how to write it:\n- {}",
            wrong.join("\n- ")
        )),
    }
}

/// The list's products, or none where the list itself can't be read, adding all that is wrong with it to `wrong`: for a
/// part that has more to check, as `releases` has the logs, and says all of it at once. What it gives is right only where
/// it added nothing.
pub fn checked(list: &str, wrong: &mut Vec<String>) -> Option<Products> {
    let list = match serde_json::from_str(list) {
        Ok(Value::Object(list)) => list,
        Ok(_) => {
            wrong.push("products.json is not an object with a list of products".to_string());
            return None;
        }
        Err(err) => {
            wrong.push(format!("products.json is not JSON: {err}"));
            return None;
        }
    };
    known(&list, "products.json", &["products"], wrong);
    let Some(given) = list.get("products").and_then(Value::as_array) else {
        wrong.push("products.json has no list of products".to_string());
        return None;
    };
    let mut products: Vec<Product> = Vec::new();
    for (at, product) in given.iter().enumerate() {
        let id = product.get("id").and_then(Value::as_str);
        let who = match id {
            Some(id) if !id.is_empty() => format!("product {id:?}"),
            _ => format!("product number {}", at + 1),
        };
        let Value::Object(product) = product else {
            wrong.push(format!("{who} is not an object"));
            continue;
        };
        let read = one(product, &who, wrong);
        if products.iter().any(|other| Some(other.id.as_str()) == id) {
            wrong.push(format!("{who} is there twice"));
        }
        products.extend(read);
    }
    Some(Products(products))
}

/// The product, where it has an `id`, saying all that is wrong with it. What can't be read of it is as it does least harm,
/// for the rest to be checked by: nothing is served of a list with anything wrong.
fn one(product: &Map<String, Value>, who: &str, wrong: &mut Vec<String>) -> Option<Product> {
    known(product, who, &FIELDS, wrong);
    let id = product.get("id").and_then(Value::as_str);
    if !id.is_some_and(named) {
        wrong.push(format!(
            "{who}'s id is not one: lower-case letters, digits and dashes, the first a letter or a digit, 64 at most"
        ));
    }
    let name = product.get("name").and_then(Value::as_str);
    if name.is_none_or(|name| name.trim().is_empty()) {
        wrong.push(format!("{who} has no name, which people call it by"));
    }
    let page = product.get("page").and_then(Value::as_str);
    if !page.is_some_and(|page| page.starts_with('/') && !page.contains(['?', '#'])) {
        wrong.push(format!(
            "{who}'s page is not the start of its address, as /dusk/ is"
        ));
    }
    let signin = product.get("signin");
    let asks = signin.and_then(Value::as_bool);
    if signin.is_none() {
        wrong.push(format!(
            "{who} doesn't say whether it asks for sign-in: signin is true where it does, and false where anyone can \
             open it"
        ));
    } else if asks.is_none() {
        wrong.push(format!("{who}'s signin is not true or false"));
    }
    let mut said = |key: &str| match product.get(key) {
        None => None,
        Some(Value::Bool(said)) => Some(*said),
        Some(_) => {
            wrong.push(format!("{who}'s {key} is not true or false"));
            None
        }
    };
    let (log, listed) = (said("log"), said("listed"));
    held(product, who, wrong);
    Some(Product {
        id: id.filter(|id| named(id))?.to_string(),
        name: name.unwrap_or_default().to_string(),
        page: page.unwrap_or_default().to_string(),
        signin: asks.unwrap_or(true),
        log,
        listed: listed.unwrap_or(true),
    })
}

/// Says each way that `held`, the fields the person chose, names none.
fn held(product: &Map<String, Value>, who: &str, wrong: &mut Vec<String>) {
    let Some(held) = product.get("held") else {
        return;
    };
    let fields = held.as_array().map(Vec::as_slice).unwrap_or_default();
    if fields.is_empty() {
        wrong.push(format!(
            "{who}'s held names no field: it is a list of those that the person chose, or is left out"
        ));
    }
    for field in fields {
        let name = field.as_str().unwrap_or_default();
        if !FIELDS[1..6].contains(&name) {
            wrong.push(format!(
                "{who}'s held names {field}, where a field to hold is one of {}",
                FIELDS[1..6].join(", ")
            ));
        } else if !product.contains_key(name) {
            wrong.push(format!(
                "{who}'s held names {name}, which the product doesn't say: write what the person chose"
            ));
        }
    }
}

/// Adds to `wrong` each key of `who`'s that is none of `keys`, as a misspelt `signin` would otherwise be one left out.
pub fn known(object: &Map<String, Value>, who: &str, keys: &[&str], wrong: &mut Vec<String>) {
    for key in object.keys().filter(|key| !keys.contains(&key.as_str())) {
        wrong.push(format!(
            "{who} has a {key:?}, where it may have {}",
            keys.join(", ")
        ));
    }
}

/// Whether it is an `id`, or the name of a file that goes with one, as a clip's: `^[a-z0-9][a-z0-9-]{0,63}$`.
pub fn named(name: &str) -> bool {
    name.len() <= 64
        && !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
