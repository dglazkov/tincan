//! The example, examples/releases_page.rs, asked over HTTP as a stranger and as someone signed in: who is answered which
//! log, its newest date and its clips, how each is kept, and that the server doesn't start where its code and its list
//! disagree.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

#[path = "../examples/releases_page.rs"]
#[allow(dead_code)]
mod example;

const SIGNED_IN: (&str, &str) = ("Cookie", "theme=dark; stand-in=signed-in");

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/releases")
}

/// The example's server, on a port of its own.
fn start() -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async move {
            let app = example::app(example::PRODUCTS, &folder()).unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(listener.local_addr().unwrap().to_string()).unwrap();
            server::serve_on(listener, app).await.unwrap();
        });
    });
    rx.recv().unwrap()
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        let mut named = self.headers.iter().filter(|(n, _)| n == name);
        let value = named.next().map(|(_, value)| value.as_str());
        assert!(named.next().is_none(), "{name} is there twice");
        value
    }

    fn json(&self) -> Value {
        assert_eq!(self.header("content-type"), Some("application/json"));
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// `path` as it is on the wire, not made over by a client.
fn asked(addr: &str, method: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let headers: String = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: crux.test\r\nConnection: close\r\n{headers}\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line.split(' ').nth(1).unwrap().parse().unwrap();
    let mut headers = Vec::new();
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_lowercase(), value.trim().to_string()));
    }
    let mut body = Vec::new();
    reader.read_to_end(&mut body).unwrap();
    Reply {
        status,
        headers,
        body,
    }
}

fn get(addr: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
    asked(addr, "GET", path, headers)
}

/// The clip of the newest release's first feature, as its log names it, and as it is in the project.
fn clip(log: &Value, id: &str, name: &str) -> (String, Vec<u8>) {
    let clip = log["releases"][0]["features"][0]["clip"].as_str().unwrap();
    assert!(clip.starts_with(&format!("{name}-")), "{clip}");
    let bytes = std::fs::read(folder().join(format!("{id}/{name}.mp4"))).unwrap();
    (format!("/nerd/releases/{id}/{clip}"), bytes)
}

#[test]
fn a_stranger_is_answered_the_public_log_its_newest_date_and_a_range_of_a_clip() {
    let addr = start();
    let log = get(&addr, "/nerd/releases/dusk.json", &[]);
    assert_eq!(
        (log.status, log.header("cache-control")),
        (200, Some("no-cache"))
    );
    let log = log.json();
    assert_eq!(log["name"], "Dusk");
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(folder().join("dusk.json")).unwrap())
            .unwrap();
    let (served, written) = (&log["releases"], &written["releases"]);
    assert_eq!(served[0]["also"], written[0]["also"]);
    assert_eq!(
        served[0]["features"][1]["words"],
        written[0]["features"][1]["words"]
    );
    // A feature with no clip says none, and a list that was left out is there, empty.
    assert_eq!(served[0]["features"][2], written[0]["features"][2]);
    // What was asked for has the ids of its notes, and nothing else does. A fix is its words, with the ids beside the list.
    let (fixes, kept) = (&written[0]["fixes"], &written[0]["fixes"][1]);
    assert_eq!(served[0]["features"][2]["asked"], json!(["2v6hq0t9wd1xk"]));
    assert_eq!(served[0]["features"][1].get("asked"), None);
    assert_eq!(
        served[0]["fixes"],
        json!([fixes[0], kept["words"], fixes[2]])
    );
    assert_eq!(served[0]["fixesAsked"], json!([[], kept["asked"], []]));
    assert_eq!(served[1].get("fixesAsked"), None);
    assert_eq!(
        (&served[1]["also"], &served[1]["fixes"]),
        (&json!([]), &json!([]))
    );

    let newest = get(&addr, "/nerd/releases/dusk/newest.json", &[]);
    assert_eq!(
        (newest.status, newest.header("cache-control")),
        (200, Some("no-cache"))
    );
    assert_eq!(newest.json(), json!({ "date": "2026-12-26" }));

    let (at, bytes) = clip(&log, "dusk", "keys");
    let forever = Some("public, max-age=31536000, immutable");
    let whole = get(&addr, &format!("{at}.mp4"), &[]);
    assert_eq!(
        (whole.status, whole.header("cache-control")),
        (200, forever)
    );
    assert_eq!(whole.header("content-type"), Some("video/mp4"));
    assert_eq!(whole.header("accept-ranges"), Some("bytes"));
    assert!(whole.body == bytes);
    let part = get(&addr, &format!("{at}.mp4"), &[("Range", "bytes=100-299")]);
    assert_eq!((part.status, part.header("cache-control")), (206, forever));
    let range = format!("bytes 100-299/{}", bytes.len());
    assert_eq!(part.header("content-range"), Some(range.as_str()));
    assert!(part.body == bytes[100..300]);
    let picture = get(&addr, &format!("{at}.jpg"), &[]);
    assert_eq!(
        (picture.status, picture.header("cache-control")),
        (200, forever)
    );
    assert_eq!(picture.header("content-type"), Some("image/jpeg"));

    let script = get(&addr, "/nerd-releases.js", &[]);
    assert_eq!(script.status, 200);
    let kind = script.header("content-type");
    assert_eq!(kind, Some("text/javascript; charset=utf-8"));
}

#[test]
fn a_private_log_answers_who_is_signed_in_and_no_stranger() {
    let addr = start();
    let log = get(&addr, "/nerd/releases/desk.json", &[SIGNED_IN]);
    assert_eq!(
        (log.status, &log.json()["name"]),
        (200, &json!("Private page"))
    );
    let (at, bytes) = clip(&log.json(), "desk", "search");
    let film = format!("{at}.mp4");
    let picture = format!("{at}.jpg");

    let unkept = Some("private, no-store");
    let paths = [
        "/nerd/releases/desk.json",
        "/nerd/releases/desk/newest.json",
        &film,
        &picture,
    ];
    let spelled = [
        "/nerd/releases/%64esk.json",
        "/nerd/releases/desk.json?x=1",
        "/nerd/releases/desk.json/",
        "/nerd/releases/desk",
        "/nerd/releases/desk/none.mp4",
        "/nerd%2freleases%2fdesk.json",
    ];
    for path in paths.iter().chain(&spelled) {
        for method in ["GET", "HEAD", "POST"] {
            for headers in [
                &[][..],
                &[("Range", "bytes=0-9")],
                &[("If-None-Match", "*")],
                &[("Cookie", "stand-in=no")],
            ] {
                let told = asked(&addr, method, path, headers);
                assert_eq!(told.status, 401, "{method} {path} {headers:?}");
                assert_eq!(told.header("cache-control"), unkept, "{path}");
                assert!(told.body.is_empty(), "{path}");
            }
        }
        // Whatever it is told once signed in, nothing keeps it: a file, a 404, or the way to the path without a slash.
        for method in ["GET", "HEAD", "POST"] {
            let told = asked(&addr, method, path, &[SIGNED_IN]);
            assert_eq!(told.header("cache-control"), unkept, "{method} {path}");
        }
    }
    for path in paths {
        assert_eq!(get(&addr, path, &[SIGNED_IN]).status, 200, "{path}");
    }
    let newest = get(&addr, "/nerd/releases/desk/newest.json", &[SIGNED_IN]);
    assert_eq!(newest.json(), json!({ "date": "2026-12-24" }));
    assert!(get(&addr, &film, &[SIGNED_IN]).body == bytes);
    let part = get(&addr, &film, &[SIGNED_IN, ("Range", "bytes=-10")]);
    assert_eq!((part.status, part.header("cache-control")), (206, unkept));
    assert!(part.body == bytes[bytes.len() - 10..]);
    let past = get(&addr, &film, &[SIGNED_IN, ("Range", "bytes=999999-")]);
    assert_eq!((past.status, past.header("cache-control")), (416, unkept));

    // Signing in, as the page does it, and out.
    let signed = get(&addr, "/signin", &[]);
    let cookie = signed.header("set-cookie").unwrap().split(';').next();
    let mine = [("Cookie", cookie.unwrap())];
    assert_eq!(get(&addr, paths[0], &mine).status, 200);
    let out = get(&addr, "/signout", &mine);
    assert!(out.header("set-cookie").unwrap().ends_with("Max-Age=0"));
}

#[test]
fn a_log_that_is_off_and_one_that_is_not_there_yet_answer_with_none() {
    let addr = start();
    for (id, name) in [("dawn", "Dawn"), ("jam", "Jam")] {
        let log = get(&addr, &format!("/nerd/releases/{id}.json"), &[]);
        assert_eq!(log.status, 200);
        assert_eq!(log.json(), json!({ "name": name, "releases": [] }));
        let newest = get(&addr, &format!("/nerd/releases/{id}/newest.json"), &[]);
        assert_eq!(newest.status, 200);
        assert_eq!(newest.json(), json!({ "date": null }));
    }
}

/// What the guide has a page do is what the example's pages do, which releases.test.mts opens in Chrome.
#[test]
fn the_guide_shows_the_lines_that_the_example_runs() {
    let guide = include_str!("../GUIDE.md");
    for (language, lines) in [("html", example::LINE), ("js", example::OWN)] {
        let block = format!("```{language}\n{lines}\n```");
        assert!(guide.contains(&block), "the guide doesn't have {block}");
    }
}

/// The public files are all of the table: neither a path nor a byte of one names what is private.
#[test]
fn nothing_public_names_a_private_product_or_its_log() {
    let served = releases::of("things", example::PRODUCTS, folder())
        .public(example::PUBLIC)
        .private(example::PRIVATE)
        .serve()
        .unwrap();
    let mut paths: Vec<&str> = served.files.iter().map(|file| file.path.as_str()).collect();
    paths.sort();
    assert_eq!(paths.len(), 1 + 3 * 2 + 4, "{paths:?}");
    for file in &served.files {
        let read = file.unread.as_ref().map(|unread| unread.read().unwrap());
        let body = read.map_or(file.body.clone(), |read| read.body);
        let body = String::from_utf8_lossy(&body).to_lowercase();
        for private in ["desk", "private", "draft", "search"] {
            assert!(!file.path.contains(private), "{}", file.path);
            assert!(!body.contains(private), "{} has {private}", file.path);
        }
    }
}

/// The example with its list changed so doesn't start, and says why.
#[test]
fn the_server_does_not_start_where_its_code_and_its_list_disagree() {
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut list: Value = serde_json::from_str(example::PRODUCTS).unwrap();
        change(&mut list["products"]);
        let wrong = example::app(&list.to_string(), &folder()).expect_err("it started");
        let wrong: Vec<String> = wrong.lines().skip(1).map(str::to_string).collect();
        wrong
    };
    assert_eq!(
        changed(&|list| list[1]["signin"] = json!(false)),
        ["- product \"desk\" is open to anyone, as products.json says, and the server's code keeps its log behind \
          sign-in: name it in public, not in private"]
    );
    assert_eq!(
        changed(&|list| list[0]["signin"] = json!(true)),
        ["- product \"dusk\" asks for sign-in, as products.json says, and the server's code serves its log to anyone: \
          name it in private, not in public"]
    );
    for (signin, call) in [(false, "public"), (true, "private")] {
        let wrong = changed(&|list| {
            list[2]["log"] = json!(true);
            list[2]["signin"] = json!(signin);
        });
        let why = format!(
            "- product \"dawn\" has its log on, as products.json says, and the server's code doesn't serve it: name it \
             in {call}"
        );
        assert_eq!(wrong, [why]);
    }
    let left_out = changed(&|list| drop(list[1].as_object_mut().unwrap().remove("signin")));
    assert_eq!(
        left_out,
        ["- product \"desk\" doesn't say whether it asks for sign-in: signin is true where it does, and false where \
          anyone can open it"]
    );
}
