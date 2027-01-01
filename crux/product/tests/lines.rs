//! What a server's lines say of their product, over HTTP: a server of each of three projects' own products, Music Lab's,
//! Reverie's and the blog's, with the part telemetry's layer around it, asked as a browser asks. Its lines are read where
//! nerd's come from, its standard output and its standard error.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::routing::post;
use axum::Router;
use serde_json::Value;
use tokio::sync::Barrier;

/// What names the server's project, by its place in the cases, where this program is started as the server.
const PROJECT: &str = "PRODUCT_TEST_SERVER";

const MUSIC_LAB: usize = 0;
const REVERIE: usize = 1;
const BLOG: usize = 2;

/// The project's `products.json`, as the cases have it.
fn list(project: usize) -> String {
    let file: Value = serde_json::from_str(include_str!("../product-pages.json")).unwrap();
    let case = &file["cases"][project];
    let named = ["Music Lab", "Reverie", "The blog"][project];
    assert!(case["name"].as_str().unwrap().starts_with(named));
    serde_json::json!({ "products": case["products"] }).to_string()
}

/// The server, as this same program started again with `PROJECT` set: a page at any path, which prints an event as it is
/// made, and fails where its path ends in `broken`; and three things for a page to ask for.
#[test]
#[ignore = "it is the server that the other tests start"]
fn server() {
    let Some(project) = std::env::var_os(PROJECT) else {
        return;
    };
    telemetry::panics();
    let products = product::read(&list(project.to_str().unwrap().parse().unwrap())).unwrap();
    // One thread for every request, so that two in flight at once are run on it in turn.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let both = Arc::new(Barrier::new(2));
    let app = Router::new()
        .route(
            "/api/make",
            post(|| async { telemetry::Event::new("song.made").kind("drums").print() }),
        )
        .route(
            "/api/together",
            post(move |request: Request| async move {
                let kind = request.uri().query().unwrap_or_default().to_string();
                telemetry::Event::new("together.asked")
                    .kind(kind.clone())
                    .print();
                both.wait().await;
                telemetry::Event::new("together.done").kind(kind).print();
            }),
        )
        .route("/api/panics", post(sings))
        .fallback(|request: Request| async move {
            if request.uri().path().ends_with("broken") {
                return Err(telemetry::Error::msg("the page can't be made"));
            }
            telemetry::Event::new("page.made").print();
            Ok("a page")
        })
        .merge(telemetry::routes())
        .layer(telemetry::product(move |path| products.of(path)));
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        println!("listening on {}", listener.local_addr().unwrap());
        axum::serve(listener, app).await.unwrap();
    });
}

async fn sings() {
    panic!("no such song")
}

/// A project's server, stopped with it, and the lines that it prints.
struct Server {
    child: Child,
    addr: String,
    lines: Receiver<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn hear(from: impl Read + Send + 'static, to: Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if to.send(line).is_err() {
                return;
            }
        }
    });
}

impl Server {
    fn of(project: usize) -> Server {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["server", "--exact", "--ignored", "--nocapture"])
            .env(PROJECT, project.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, lines) = channel();
        hear(child.stdout.take().unwrap(), to.clone());
        hear(child.stderr.take().unwrap(), to);
        let mut server = Server {
            child,
            addr: String::new(),
            lines,
        };
        // The test runner's own words come first.
        while server.addr.is_empty() {
            let line = server.next();
            if let Some((_, addr)) = line.split_once("listening on ") {
                server.addr = addr.to_string();
            }
        }
        server
    }

    fn next(&self) -> String {
        let within = Duration::from_secs(20);
        self.lines.recv_timeout(within).expect("it printed no line")
    }

    /// The status of a request with these headers, as they are on the wire.
    fn asks(&self, what: &str, headers: &[(&str, &str)], body: &str) -> String {
        let mut stream = TcpStream::connect(&self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut request = format!(
            "{what} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.addr
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
        stream.write_all(request.as_bytes()).unwrap();
        let mut said = String::new();
        let _ = stream.read_to_string(&mut said);
        said.split(' ').nth(1).unwrap_or_default().to_string()
    }

    /// What a page at `page` sends, as Chrome sends it.
    fn sent_from(&self, page: &str, what: &str, body: &str) -> String {
        let from = format!("http://{}{page}", self.addr);
        let headers = [
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "empty"),
            ("Referer", &from),
        ];
        self.asks(what, &headers, body)
    }

    /// Opens the page at `to` by a link on the one at `from`, as Chrome does.
    fn opens(&self, to: &str, from: &str) -> String {
        let from = format!("http://{}{from}", self.addr);
        let headers = [
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "document"),
            ("Referer", &from),
        ];
        self.asks(&format!("GET {to}"), &headers, "")
    }

    /// The product that the next line says, as the last thing in it, once the line is as `line` without it.
    #[track_caller]
    fn says(&self, line: &str) -> Option<String> {
        let said = self.next();
        let (line, end) = (line.strip_suffix('}').unwrap(), &said[..]);
        let rest = end.strip_prefix(line).unwrap_or_else(|| panic!("{said}"));
        if rest == "}" {
            return None;
        }
        let id = rest
            .strip_prefix(r#","product":""#)
            .and_then(|id| id.strip_suffix(r#""}"#));
        Some(id.unwrap_or_else(|| panic!("{said}")).to_string())
    }

    /// The same of an error, which begins with these words and has its stack.
    #[track_caller]
    fn fails(&self, words: &str) -> Option<String> {
        let said = self.next();
        let error: Value = serde_json::from_str(&said).expect(&said);
        assert_eq!(error["severity"], "ERROR", "{said}");
        let message = error["message"].as_str().unwrap();
        assert!(message.starts_with(words), "{said}");
        assert!(message.contains("\n    at lines::"), "{said}");
        error["product"].as_str().map(str::to_string)
    }
}

const KNOB: &str = r#"{"name":"dusk.knob","kind":"filter"}"#;
const KNOB_LINE: &str = r#"{"nerd":"event","name":"dusk.knob","kind":"filter"}"#;
const LOAD: &str = r#"[{"name":"load.lcp","kind":"home.phone","ms":700}]"#;
const LOAD_LINE: &str = r#"{"nerd":"event","name":"load.lcp","kind":"home.phone","ms":700}"#;
const NOTE: &str =
    r#"{"words":"Too quiet.","page":"/","settings":"tempo=128","id":"2v6hq0t9wd1xk"}"#;
const NOTE_LINE: &str = r#"{"nerd":"feedback","words":"Too quiet.","page":"/","settings":"tempo=128","id":"2v6hq0t9wd1xk"}"#;
const MADE: &str = r#"{"nerd":"event","name":"song.made","kind":"drums"}"#;
const PAGE: &str = r#"{"nerd":"event","name":"page.made"}"#;

/// Each kind of line, from a page of each product of each project, and from one that is of none.
#[test]
fn each_line_says_the_product_of_the_page_it_came_from() {
    for (project, pages) in [
        (
            MUSIC_LAB,
            &[
                ("/", Some("dawn")),
                ("/dusk/?tempo=128", Some("dusk")),
                ("/ignition/", Some("ignition")),
                ("/jam/room/4", Some("jam")),
            ][..],
        ),
        (
            REVERIE,
            &[
                ("/", Some("reverie")),
                ("/artifacts", Some("reverie-bench")),
                ("/characters?world=2", Some("character-bench")),
                ("/banana", Some("banana-bench")),
                ("/bench.html", None),
            ],
        ),
        (
            BLOG,
            &[
                ("/", None),
                ("/2026/12/a-post/", None),
                ("/admin/", Some("private-page")),
                ("/admin/drafts", Some("private-page")),
            ],
        ),
    ] {
        let server = Server::of(project);
        for &(page, product) in pages {
            let product = product.map(str::to_string);
            assert_eq!(server.sent_from(page, "POST /nerd/event", KNOB), "204");
            assert_eq!(server.says(KNOB_LINE), product, "an event, {page}");
            assert_eq!(server.sent_from(page, "POST /nerd/event", LOAD), "204");
            assert_eq!(server.says(LOAD_LINE), product, "a load, {page}");
            assert_eq!(server.sent_from(page, "POST /nerd/feedback", NOTE), "204");
            assert_eq!(server.says(NOTE_LINE), product, "a note, {page}");
            assert_eq!(server.sent_from(page, "POST /api/make", ""), "200");
            assert_eq!(server.says(MADE), product, "a handler's event, {page}");
            assert_eq!(server.sent_from(page, "GET /api/broken", ""), "500");
            let error = server.fails("the page can't be made\n");
            assert_eq!(error, product, "an error, {page}");
            server.sent_from(page, "POST /api/panics", "");
            assert_eq!(server.fails("no such song "), product, "a panic, {page}");
        }
    }
}

#[test]
fn a_page_opened_from_another_products_is_its_own_products() {
    let server = Server::of(MUSIC_LAB);
    assert_eq!(server.opens("/dusk/", "/"), "200");
    assert_eq!(server.says(PAGE).as_deref(), Some("dusk"));
    assert_eq!(server.opens("/", "/dusk/"), "200");
    assert_eq!(server.says(PAGE).as_deref(), Some("dawn"));
    assert_eq!(server.opens("/jam/broken", "/dusk/"), "500");
    let error = server.fails("the page can't be made\n");
    assert_eq!(error.as_deref(), Some("jam"));
}

#[test]
fn a_request_with_no_page_to_go_by_has_no_product_and_no_body_says_one() {
    let server = Server::of(MUSIC_LAB);
    // No Referer.
    assert_eq!(server.asks("POST /nerd/event", &[], KNOB), "204");
    assert_eq!(server.says(KNOB_LINE), None);
    assert_eq!(server.asks("POST /nerd/feedback", &[], NOTE), "204");
    assert_eq!(server.says(NOTE_LINE), None);
    assert_eq!(server.asks("GET /dusk/broken", &[], ""), "500");
    assert_eq!(server.fails("the page can't be made\n"), None);
    // The body claims a product: of a page that is another's, and of no page.
    for page in [Some("/jam/"), None] {
        for (path, body, line) in [
            ("POST /nerd/event", KNOB, KNOB_LINE),
            ("POST /nerd/feedback", NOTE, NOTE_LINE),
        ] {
            let claims = body.replacen('{', r#"{"product":"dusk","#, 1);
            let status = match page {
                Some(page) => server.sent_from(page, path, &claims),
                None => server.asks(path, &[], &claims),
            };
            assert_eq!(status, "204");
            assert_eq!(server.says(line), page.map(|_| "jam".to_string()), "{path}");
        }
    }
}

/// Two requests in flight at once, on the server's one thread: each has its own product before it waits and after.
#[test]
fn two_requests_answered_in_turn_keep_each_its_own_product() {
    let server = Server::of(MUSIC_LAB);
    std::thread::scope(|scope| {
        for page in ["dusk", "jam"] {
            let server = (&server.addr, page);
            scope.spawn(move || {
                let (addr, page) = server;
                let from = format!("http://{addr}/{page}/");
                let mut stream = TcpStream::connect(addr).unwrap();
                let request = format!(
                    "POST /api/together?{page} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nReferer: {from}\r\n\
                     Content-Length: 0\r\n\r\n"
                );
                stream.write_all(request.as_bytes()).unwrap();
                let _ = stream.read_to_string(&mut String::new());
            });
        }
    });
    let mut lines: Vec<String> = (0..4).map(|_| server.next()).collect();
    lines.sort();
    let line = |name: &str, id: &str| {
        format!(r#"{{"nerd":"event","name":"together.{name}","kind":"{id}","product":"{id}"}}"#)
    };
    let want = [
        ("asked", "dusk"),
        ("asked", "jam"),
        ("done", "dusk"),
        ("done", "jam"),
    ];
    assert_eq!(lines, want.map(|(name, id)| line(name, id)));
    // And the thread has none of theirs once they are answered.
    assert_eq!(server.asks("POST /api/make", &[], ""), "200");
    assert_eq!(server.says(MADE), None);
}
