//! The check of a list, each rule of it broken, and which product a page is of.

use super::*;
use serde_json::{json, Value};

/// What is wrong with a list, a line each, without the first, which says where the guide is.
fn wrong(list: &str) -> Vec<String> {
    let wrong = read(list).expect_err("nothing is wrong");
    let mut lines = wrong.lines();
    assert!(lines.next().unwrap().contains("crux/product/GUIDE.md"));
    let lines = lines.map(|line| line.strip_prefix("- ").expect(line).to_string());
    lines.collect()
}

fn list(products: Value) -> String {
    json!({ "products": products }).to_string()
}

fn dusk() -> Value {
    json!({ "id": "dusk", "name": "Dusk", "page": "/dusk/", "signin": false, "log": true })
}

/// Dusk with these fields in place of its own, `null` a field that it has.
fn changed(change: &Value) -> String {
    let mut product = dusk();
    for (key, value) in change.as_object().unwrap() {
        product[key] = value.clone();
    }
    list(json!([product]))
}

/// The cases that nerd's own reading of a page is held to as well (s-pages-in-go), each list one that the check passes.
#[test]
fn a_page_is_of_the_product_whose_page_is_its_longest_start() {
    let file: Value = serde_json::from_str(include_str!("../product-pages.json")).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert!(cases.len() >= 4, "there are {} cases", cases.len());
    for case in cases {
        let products = read(&list(case["products"].clone())).unwrap();
        let pages = case["pages"].as_array().unwrap();
        assert!(!pages.is_empty(), "{}", case["name"]);
        for page in pages {
            let [path, id] = [0, 1].map(|at| page[at].as_str().unwrap());
            let of = products.of(path);
            assert_eq!(
                of.as_deref().unwrap_or_default(),
                id,
                "{}: {path}",
                case["name"]
            );
        }
    }
}

#[test]
fn what_is_no_path_is_of_no_product_and_two_at_one_page_are_the_first() {
    let at = |id: &str, page: &str| json!({ "id": id, "name": id, "page": page, "signin": false });
    let products = read(&list(json!([
        at("one", "/"),
        at("two", "/b"),
        at("three", "/b/")
    ])))
    .unwrap();
    for (path, id) in [
        ("", None),
        ("dusk", None),
        ("*", None),
        ("/b/", Some("two")),
        ("//", Some("one")),
    ] {
        assert_eq!(products.of(path).as_deref(), id, "{path:?}");
    }
    assert_eq!(read(r#"{ "products": [] }"#).unwrap().of("/"), None);
}

#[test]
fn the_products_are_those_not_listed_as_none() {
    let mut old = dusk();
    old["id"] = json!("old");
    old["listed"] = json!(false);
    let products = read(&list(json!([dusk(), old]))).unwrap();
    assert_eq!(products.ids(), ["dusk"]);
    let [dusk, old] = products.all() else {
        panic!("{products:?}")
    };
    assert_eq!(
        (
            dusk.name.as_str(),
            dusk.page.as_str(),
            dusk.signin,
            dusk.log
        ),
        ("Dusk", "/dusk/", false, Some(true))
    );
    // Its log is on, and a page that is no product has none.
    assert!(dusk.has_log() && !old.has_log() && old.log == Some(true));
}

/// The guide's own list, the first of its blocks of JSON, passes.
#[test]
fn the_guides_list_passes() {
    let guide = include_str!("../GUIDE.md");
    let (_, after) = guide.split_once("```json\n").expect("a list");
    let (sample, _) = after.split_once("\n```").expect("its end");
    assert_eq!(read(sample).unwrap().ids().len(), 4);
}

#[test]
fn a_product_as_the_list_may_have_it_passes() {
    for change in [
        json!({}),
        json!({ "held": ["log"] }),
        json!({ "held": ["name", "page", "signin", "log"] }),
        json!({ "listed": true, "held": ["listed"] }),
        json!({ "listed": false, "held": ["listed"] }),
        json!({ "log": false }),
        json!({ "signin": true }),
        json!({ "page": "/" }),
    ] {
        let read = read(&changed(&change));
        assert!(read.is_ok(), "{read:?}");
    }
    let short = json!([{ "id": "2-a", "name": "A", "page": "/a", "signin": true }]);
    assert!(read(&list(short)).is_ok());
    assert!(read(r#"{ "products": [] }"#).is_ok());
}

#[test]
fn a_list_that_is_wrong_is_refused_and_says_which_product_and_why() {
    let id = "'s id is not one: lower-case letters, digits and dashes, the first a letter or a digit, 64 at most";
    let page = "product \"dusk\"'s page is not the start of its address, as /dusk/ is";
    let held = "where a field to hold is one of name, page, signin, log, listed";
    for (change, why) in [
        (json!({ "name": " " }), "product \"dusk\" has no name, which people call it by".to_string()),
        (json!({ "name": 4 }), "product \"dusk\" has no name, which people call it by".into()),
        (json!({ "page": "dusk/" }), page.into()),
        (json!({ "page": "/dusk/?a=1" }), page.into()),
        (json!({ "page": "/#dusk" }), page.into()),
        (json!({ "signin": "no" }), "product \"dusk\"'s signin is not true or false".into()),
        (json!({ "signin": null }), "product \"dusk\"'s signin is not true or false".into()),
        (json!({ "listed": "no" }), "product \"dusk\"'s listed is not true or false".into()),
        (
            json!({ "sign-in": true }),
            "product \"dusk\" has a \"sign-in\", where it may have id, name, page, signin, log, listed, held".into(),
        ),
        (
            json!({ "held": [] }),
            "product \"dusk\"'s held names no field: it is a list of those that the person chose, or is left out".into(),
        ),
        (
            json!({ "held": "log" }),
            "product \"dusk\"'s held names no field: it is a list of those that the person chose, or is left out".into(),
        ),
        (json!({ "held": ["log", "title"] }), format!("product \"dusk\"'s held names \"title\", {held}")),
        (json!({ "held": ["held"] }), format!("product \"dusk\"'s held names \"held\", {held}")),
        (json!({ "held": ["id"] }), format!("product \"dusk\"'s held names \"id\", {held}")),
        (json!({ "held": [3] }), format!("product \"dusk\"'s held names 3, {held}")),
        (
            json!({ "held": ["listed"] }),
            "product \"dusk\"'s held names listed, which the product doesn't say: write what the person chose".into(),
        ),
    ] {
        assert_eq!(wrong(&changed(&change)), [why]);
    }
    for (key, why) in [
        ("name", "product \"dusk\" has no name, which people call it by"),
        ("page", page),
        (
            "signin",
            "product \"dusk\" doesn't say whether it asks for sign-in: signin is true where it does, and false where \
             anyone can open it",
        ),
    ] {
        let mut without = dusk();
        without.as_object_mut().unwrap().remove(key);
        assert_eq!(wrong(&list(json!([without]))), [why]);
    }
    let of = |products: Value| wrong(&list(products));
    let one = |id: Value| json!({ "id": id, "name": "A", "page": "/", "signin": true });
    for bad in ["Dusk", "-dusk", "du sk", "du_sk", "dusk/a", &"a".repeat(65)] {
        assert_eq!(
            of(json!([one(json!(bad))])),
            [format!("product {bad:?}{id}")]
        );
    }
    for none in [json!(""), json!(7)] {
        assert_eq!(of(json!([one(none)])), [format!("product number 1{id}")]);
    }
    let twice = json!([one(json!("a")), one(json!("b")), one(json!("a"))]);
    assert_eq!(of(twice), ["product \"a\" is there twice"]);
    assert_eq!(of(json!(["dusk"])), ["product number 1 is not an object"]);
    for (text, why) in [
        (
            "[]",
            "products.json is not an object with a list of products",
        ),
        ("{}", "products.json has no list of products"),
        (
            r#"{ "products": [], "product": 1 }"#,
            "products.json has a \"product\", where it may have products",
        ),
    ] {
        assert_eq!(wrong(text), [why]);
    }
    let not_json = wrong("{");
    assert!(
        not_json[0].starts_with("products.json is not JSON: "),
        "{not_json:?}"
    );
    // All that is wrong is said at once.
    let both = json!([{ "id": "a", "name": "", "page": "/", "signin": true }, 4]);
    let a = "product \"a\" has no name, which people call it by";
    assert_eq!(of(both), [a, "product number 2 is not an object"]);
}
