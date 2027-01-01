//! A product's release log, **What's new**, served by the part `server` (crux#811). `GUIDE.md`, beside this directory's
//! `Cargo.toml`, says how a project uses it: read it before writing a list or a log.
//!
//! It reads `releases/`, a log for each product that has one, with its clips, by the project's list of products,
//! `products.json`, which the part `product` reads. It checks them all, and gives the server its files:
//!
//! ```text
//! const PRODUCTS: &str = include_str!("../../products.json");
//! let served = releases::of("synth-exp", PRODUCTS, "releases")
//!     .public(&["dusk"])       // served to anyone
//!     .private(&["desk"])      // served by what the product puts behind its own sign-in
//!     .serve()?;
//! files.extend(served.files);  // into the server's table
//! served.private               // answers a request that the product has let in
//! ```
//!
//! [`Releases::serve`] is the one way to a file of a log, and it gives none where anything is wrong: so a server that
//! stops on its error serves no log where the list and the code disagree on who may read it. It says all that is wrong
//! at once, a line each.
//!
//! What is served, all under [`UNDER`] but the script:
//!
//! - [`PATH`], the script, which a page loads once it has loaded.
//! - `ID.json`, the log: `{"name":"Dusk","releases":[{"date","features":[{"title","words","clip","alt"}],"also":[],
//!   "fixes":[]}]}`, the newest first, each list there though it is empty, `clip` and `alt` only on a feature with a clip.
//!   What people asked for has the ids of their notes too: a feature in `asked`, and the fixes in `fixesAsked` beside them,
//!   a list for each fix.
//! - `ID/newest.json`, the newest date alone: `{"date":"2026-12-26"}`.
//! - `ID/CLIP.mp4` and `ID/CLIP.jpg`, a clip and its first picture, CLIP being the log's `clip` as it is served: its name
//!   in the project, a dash, and a hash of both files, so that a browser may keep it for good.
//!
//! A product with no log, or with its log off, answers the first with no releases and the second with `null`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, Method, Response, Uri};
use serde_json::json;
use server::{header, Bytes, File, Site, Table, Unread};

mod clip;
mod log;
mod words;

use log::Log;
use product::{Product, Products};

/// Where the script is served, for a page that loads it as a file.
pub const PATH: &str = "/nerd-releases.js";

/// What the script is served as.
pub const CONTENT_TYPE: &str = "text/javascript; charset=utf-8";

/// Where every log is served.
pub const UNDER: &str = "/nerd/releases/";

/// The most releases a log may have: a busy season of daily ones (nerd#2995). The plain card draws a log this long as fast
/// as one of a few, as it leaves out what is far from the view (`releases.ts`).
pub const RELEASES: usize = 100;
/// The most features of a log that may have a clip.
pub const CLIPS: usize = 24;
/// The most features a release may have.
pub const FEATURES: usize = 5;
/// The most features of a release that may have a clip.
pub const FEATURE_CLIPS: usize = 2;
/// The most lines a release may have of what is also new, and the most of fixes.
pub const LINES: usize = 8;
/// The most characters in a feature's title.
pub const TITLE: usize = 60;
/// The most characters in a feature's words.
pub const WORDS: usize = 300;
/// The most characters in a line of what is also new, in a fix, and in what a clip's `alt` says.
pub const LINE: usize = 140;
/// The most feedback notes that a feature or a fix may say asked for it (crux#827).
pub const NOTES: usize = 20;
/// How few characters a note's id may have, and how many: nerd's own limits, which the part `telemetry` holds it to.
pub const NOTE_ID: std::ops::RangeInclusive<usize> = 8..=64;
/// The most bytes in a clip: 500 KB.
pub const CLIP_BYTES: usize = 500_000;
/// The most seconds a clip may last.
pub const CLIP_SECONDS: u64 = 10;
/// The most bytes in a clip's first picture: 100 KB.
pub const PICTURE_BYTES: usize = 100_000;

/// How a browser keeps a public log and its newest date: it asks each time whether they changed, so that the two agree,
/// and name only clips that are there.
const ASKED: &str = "no-cache";

/// How anything of a private log is sent: kept nowhere.
const UNKEPT: &str = "private, no-store";

const SCRIPT: &[u8] = include_bytes!("../nerd-releases.js");

/// Whether the list and the logs are as `GUIDE.md` says; where they are not, all that is wrong, a line each. It says
/// nothing of the server's code, which [`Releases::serve`] holds the list to as well.
pub fn check(repository: &str, products: &str, folder: impl AsRef<Path>) -> Result<(), String> {
    read(repository, products, folder.as_ref()).map(|_| ())
}

/// The logs of the repository called `repository`, as `synth-exp`, whose list is the text `products`, and whose logs are
/// in `folder`: for the code to say who each is served to, and then to [`Releases::serve`].
pub fn of(repository: &str, products: &str, folder: impl Into<PathBuf>) -> Releases {
    Releases {
        repository: repository.to_string(),
        products: products.to_string(),
        folder: folder.into(),
        public: Vec::new(),
        private: Vec::new(),
    }
}

/// A project's logs, and who its code says each is served to.
#[must_use = "nothing is read, checked or served before serve()"]
#[derive(Clone, Debug)]
pub struct Releases {
    repository: String,
    products: String,
    folder: PathBuf,
    public: Vec<String>,
    private: Vec<String>,
}

/// What a server serves of a project's logs.
#[derive(Debug)]
pub struct Served {
    /// For the server's table, which answers anyone: the script, and the logs of the products that anyone can open.
    pub files: Vec<File>,
    /// The logs of the products that ask for sign-in.
    pub private: Private,
}

impl Releases {
    /// Serves the logs of these products, by their `id`, to anyone. The list must say `signin` false of each.
    pub fn public(mut self, ids: &[&str]) -> Releases {
        self.public.extend(ids.iter().map(|id| id.to_string()));
        self
    }

    /// Gives the logs of these products, by their `id`, to [`Served::private`] alone. The list must say `signin` true of
    /// each.
    pub fn private(mut self, ids: &[&str]) -> Releases {
        self.private.extend(ids.iter().map(|id| id.to_string()));
        self
    }

    /// Reads and checks the list, the logs and the clips, and holds the list to who the code says each log is served to:
    /// each product named is in the list and its `signin` agrees, and each whose log is on is named. A product with no
    /// log needs no naming. Where anything is wrong, all that is, a line each.
    pub fn serve(self) -> Result<Served, String> {
        let (products, mut logs) = read(&self.repository, &self.products, &self.folder)?;
        let wrong = self.disagreements(&products);
        if !wrong.is_empty() {
            return Err(said(&wrong));
        }
        let mut files = vec![File::new(PATH, CONTENT_TYPE, Bytes::from_static(SCRIPT))];
        let (mut private, mut ids) = (Vec::new(), Vec::new());
        for product in products.all().iter().filter(|product| product.listed) {
            let log = logs.remove(&product.id).filter(|_| product.has_log());
            if product.signin {
                ids.push(product.id.clone());
                private.extend(files_of(product, log));
            } else {
                files.extend(files_of(product, log));
            }
        }
        let private = Private::new(ids, private);
        Ok(Served { files, private })
    }

    /// Each way that the list and the code disagree.
    fn disagreements(&self, products: &Products) -> Vec<String> {
        let mut wrong = Vec::new();
        for (ids, signin) in [(&self.public, false), (&self.private, true)] {
            let call = if signin { "private" } else { "public" };
            for id in ids {
                let Some(product) = products.all().iter().find(|product| product.id == *id) else {
                    wrong.push(format!(
                        "the server's code names product {id:?} in {call}, and products.json has none"
                    ));
                    continue;
                };
                if !product.listed {
                    wrong.push(format!(
                        "the server's code names product {id:?} in {call}, and products.json says listed false of it"
                    ));
                }
                if product.signin && !signin {
                    wrong.push(format!(
                        "product {id:?} asks for sign-in, as products.json says, and the server's code serves its log to \
                         anyone: name it in private, not in public"
                    ));
                }
                if !product.signin && signin {
                    wrong.push(format!(
                        "product {id:?} is open to anyone, as products.json says, and the server's code keeps its log \
                         behind sign-in: name it in public, not in private"
                    ));
                }
            }
        }
        for product in products.all().iter().filter(|product| product.has_log()) {
            if !self.public.contains(&product.id) && !self.private.contains(&product.id) {
                wrong.push(format!(
                    "product {:?} has its log on, as products.json says, and the server's code doesn't serve it: name it \
                     in {}",
                    product.id,
                    if product.signin { "private" } else { "public" }
                ));
            }
        }
        wrong
    }
}

/// The logs of the products that ask for sign-in, for the product to answer from once it has let a request in: this
/// asks no one who they are.
///
/// Where [`Private::serves`] says that a request is for one, the product checks its own sign-in, and answers a request it
/// lets in with [`Private::answer`]. Until it does, they are nowhere: the server's table has nothing of them, and answers
/// a 404.
pub struct Private {
    ids: Vec<String>,
    site: Site,
}

impl std::fmt::Debug for Private {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Private({:?})", self.ids)
    }
}

impl Private {
    fn new(ids: Vec<String>, files: Vec<File>) -> Private {
        let not_found = File::new(
            "",
            "text/plain; charset=utf-8",
            Bytes::from_static(b"not here"),
        );
        Private {
            ids,
            site: Site::new(Table::build(files, not_found)),
        }
    }

    /// Whether a request's path is of one of these products, however it is spelled and whether or not anything is there:
    /// so that who isn't signed in is told the same of all of them.
    pub fn serves(&self, path: &str) -> bool {
        let path = server::decode(path);
        let Some(rest) = path.strip_prefix(UNDER) else {
            return false;
        };
        let first = rest.split('/').next().unwrap_or_default();
        let id = first.strip_suffix(".json").unwrap_or(first);
        self.ids.iter().any(|known| known == id)
    }

    /// The answer to a request that the product has let in, a range of a clip among them, sent so that nothing keeps it.
    pub async fn answer(&self, method: Method, uri: Uri, headers: HeaderMap) -> Response<Body> {
        let mut answer = self.site.answer(method, uri, headers).await.response();
        // On every answer, whatever the table says of it: a file, a 404, or the way to a path without its slash.
        let unkept = header::HeaderValue::from_static(UNKEPT);
        answer.headers_mut().insert(header::CACHE_CONTROL, unkept);
        answer
    }
}

/// What is served of a product, its log none where it has none, each file kept as one that anyone may have
/// ([`Private::answer`] says otherwise of those it answers with).
fn files_of(product: &Product, log: Option<Log>) -> Vec<File> {
    let log = log.unwrap_or_default();
    let at = format!("{UNDER}{}", product.id);
    let said = |path: String, body: serde_json::Value| {
        File::new(path, "application/json", Bytes::from(body.to_string()))
            .with(header::CACHE_CONTROL, ASKED)
    };
    let mut files = vec![
        said(
            format!("{at}.json"),
            json!({ "name": product.name, "releases": log.releases }),
        ),
        said(format!("{at}/newest.json"), json!({ "date": log.newest })),
    ];
    for clip in log.files {
        let path = format!("{at}/{}", clip.served);
        let content_type = server::content_type(&path);
        let served = move |path: &str, bytes: Bytes| {
            File::new(path, content_type, bytes).with(header::CACHE_CONTROL, server::IMMUTABLE)
        };
        let known = served(&path, Bytes::new());
        let unread = Unread::new(clip.bytes, move || Ok(served(&path, clip.read()?.into())));
        files.push(File {
            unread: Some(unread),
            ..known
        });
    }
    files
}

type Read = (Products, BTreeMap<String, Log>);

/// The list and each product's log, checked.
fn read(repository: &str, products: &str, folder: &Path) -> Result<Read, String> {
    let mut wrong = Vec::new();
    if repository.is_empty() || repository.contains(['/', ' ']) {
        wrong.push(format!(
            "the server's code gives {repository:?} for the repository's name, which is one word, as synth-exp"
        ));
    }
    let named = wrong.len();
    let products = product::checked(products, &mut wrong);
    let listed = wrong.len() == named;
    let mut logs = BTreeMap::new();
    if let Some(products) = &products {
        let products = products.all();
        let names: Vec<&str> = products.iter().map(|p| p.name.as_str()).collect();
        let words = words::Words::new(repository, &names);
        logs = log::read(folder, products, &words, &mut wrong);
    }
    match products {
        Some(products) if wrong.is_empty() => Ok((products, logs)),
        _ if listed => Err(said(&wrong)),
        _ => Err(format!(
            "products.json is wrong, and crux/product/GUIDE.md says how to write it, as crux/releases/GUIDE.md does the \
             logs:\n- {}",
            wrong.join("\n- ")
        )),
    }
}

fn said(wrong: &[String]) -> String {
    format!(
        "the release logs are wrong, and crux/releases/GUIDE.md says how to write them:\n- {}",
        wrong.join("\n- ")
    )
}

#[cfg(test)]
mod tests;
