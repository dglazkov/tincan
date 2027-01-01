//! The check of a list, its logs and their clips, on a project of each test's own, and what is served of one. What a
//! server answers over HTTP is tests/example.rs's.

use super::*;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};

const PRODUCTS: &str = include_str!("../examples/products.json");
const DUSK: &str = include_str!("../examples/releases/dusk.json");

/// A project's list and its folder of logs, gone once the test is over.
struct Project {
    list: Value,
    dusk: Value,
    folder: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Project {
    /// One product, Dusk, with the sample of its log and its two clips.
    fn new() -> Project {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let of = (std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(format!("crux-releases-{}-{}", of.0, of.1));
        std::fs::create_dir_all(folder.join("dusk")).unwrap();
        let project = Project {
            list: json!({ "products": [
                { "id": "dusk", "name": "Dusk", "page": "/dusk/", "signin": false, "log": true }
            ] }),
            dusk: serde_json::from_str(DUSK).unwrap(),
            folder,
        };
        for clip in ["keys", "video"] {
            project.clip(clip);
        }
        project
    }

    fn write(&self, file: &str, bytes: impl AsRef<[u8]>) {
        let path = self.folder.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn remove(&self, file: &str) {
        std::fs::remove_file(self.folder.join(file)).unwrap();
    }

    fn clip(&self, name: &str) {
        self.write(&format!("dusk/{name}.mp4"), film(24, 48, false, 900));
        self.write(&format!("dusk/{name}.jpg"), picture(900));
    }

    fn product(&mut self) -> &mut Value {
        &mut self.list["products"][0]
    }

    /// The newest release.
    fn release(&mut self) -> &mut Value {
        &mut self.dusk["releases"][0]
    }

    fn feature(&mut self) -> &mut Value {
        &mut self.release()["features"][0]
    }

    fn check(&self) -> Result<(), String> {
        self.write("dusk.json", self.dusk.to_string());
        check("synth-exp", &self.list.to_string(), &self.folder)
    }

    /// What is wrong, a line each, without the first, which says where the guide is.
    fn wrong(&self) -> Vec<String> {
        let wrong = self.check().expect_err("nothing is wrong");
        lines(&wrong)
    }
}

fn lines(wrong: &str) -> Vec<String> {
    let mut lines = wrong.lines();
    assert!(lines.next().unwrap().contains("crux/releases/GUIDE.md"));
    let lines = lines.map(|line| line.strip_prefix("- ").expect(line).to_string());
    lines.collect()
}

/// A project changed so is refused with this alone.
#[track_caller]
fn refused(change: impl FnOnce(&mut Project), why: &str) {
    let mut project = Project::new();
    change(&mut project);
    assert_eq!(project.wrong(), [why]);
}

#[track_caller]
fn passes(change: impl FnOnce(&mut Project)) {
    let mut project = Project::new();
    change(&mut project);
    assert_eq!(project.check(), Ok(()));
}

/// A box of an MP4: its size, its kind and what is in it.
fn boxed(kind: &str, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 8).to_be_bytes();
    [&size, kind.as_bytes(), body].concat()
}

/// An MP4 of this many bytes, that says it lasts `length` of which there are `scale` a second.
fn film(scale: u32, length: u32, sound: bool, bytes: usize) -> Vec<u8> {
    let header = [&[0; 12][..], &scale.to_be_bytes(), &length.to_be_bytes()].concat();
    let track = |kind: &[u8]| {
        let handler = boxed("hdlr", &[&[0; 8], kind].concat());
        boxed("trak", &boxed("mdia", &handler))
    };
    let mut moov = [boxed("mvhd", &header), track(b"vide")].concat();
    if sound {
        moov.extend(track(b"soun"));
    }
    let start = [boxed("ftyp", b"isom"), boxed("moov", &moov)].concat();
    let rest = boxed("mdat", &vec![7; bytes - start.len() - 8]);
    [start, rest].concat()
}

fn picture(bytes: usize) -> Vec<u8> {
    let mut picture = vec![7; bytes];
    picture[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    picture
}

#[test]
fn the_examples_and_the_guides_own_log_pass() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/releases");
    assert_eq!(check("things", PRODUCTS, examples), Ok(()));
    passes(|_| {});
    let blocks: Vec<&str> = include_str!("../GUIDE.md")
        .split("```json\n")
        .skip(1)
        .map(|after| after.split_once("\n```").expect("it ends").0)
        .collect();
    let [log] = blocks[..] else {
        panic!("the guide has {} blocks of JSON, not a log", blocks.len());
    };
    let project = Project::new();
    project.remove("dusk/video.mp4");
    project.remove("dusk/video.jpg");
    project.write("dusk.json", log);
    assert_eq!(
        check("synth-exp", &project.list.to_string(), &project.folder),
        Ok(())
    );
}

/// A week of a stand-in project, whose ten announcements a robot made into a release by the guide alone (crux#813): the
/// release passes the check, and has nothing of what the guide says to leave out. Its verbs are today's (crux#822).
#[test]
fn a_release_written_by_the_guide_alone_passes() {
    let week = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/week");
    let read = |file: &str| std::fs::read_to_string(week.join(file)).unwrap();
    let announced: Value = serde_json::from_str(&read("announcements.json")).unwrap();
    assert_eq!(announced.as_array().unwrap().len(), 10);
    let products = read("products.json");
    assert_eq!(check("allotment", &products, week.join("releases")), Ok(()));

    let log: Value = serde_json::from_str(&read("releases/plot.json")).unwrap();
    let release = &log["releases"][0];
    assert_eq!(release["date"], "2026-12-25");
    let says = release.to_string().to_lowercase();
    // Two announcements of one thing are one feature.
    let features = release["features"].as_array().unwrap();
    let beds = features.iter().filter(|f| f.to_string().contains("drag"));
    assert_eq!(beds.count(), 1);
    // What only its makers see, what no one can use yet, the private product, how a fault could be used, and jargon.
    for left_out in [
        "test",
        "harvest",
        "shed",
        "barcode",
        "script",
        "xss",
        "title can",
        "firestore",
        "indexeddb",
        "lcp",
        "snapshot",
        "graph",
        "canvas",
        "paginator",
        "worker",
    ] {
        assert!(!says.contains(left_out), "it has {left_out:?}: {says}");
    }
}

/// The sample logs, which a robot may write by, use the guide's one verb for a control: select (crux#822).
#[test]
fn the_sample_logs_say_select_for_a_control() {
    let part = Path::new(env!("CARGO_MANIFEST_DIR"));
    for log in [
        "examples/releases/dusk.json",
        "examples/releases/desk.json",
        "tests/week/releases/plot.json",
    ] {
        let says = std::fs::read_to_string(part.join(log))
            .unwrap()
            .to_lowercase();
        assert!(says.contains("select **"), "{log} names no control");
        for verb in ["click", "tap", "choose", "pick", "hit"] {
            assert!(!says.contains(&format!("{verb} **")), "{log} says {verb}");
        }
    }
}

/// The guide says each limit as the check holds it.
#[test]
fn the_guide_says_the_limits() {
    let guide = include_str!("../GUIDE.md");
    let guide = guide.split_whitespace().collect::<Vec<_>>().join(" ");
    for said in [
        format!("{RELEASES} releases and {CLIPS} clips"),
        format!("{FEATURES} features, {FEATURE_CLIPS} of them with a clip"),
        format!("{LINES} lines of what is also new and {LINES} fixes"),
        format!("{NOTES} notes that asked for it"),
        format!(
            "{TITLE} characters in a title, {WORDS} in a feature's words, and {LINE} in a line"
        ),
        format!("{} KB and {CLIP_SECONDS} seconds", CLIP_BYTES / 1000),
        format!("{} KB in its picture", PICTURE_BYTES / 1000),
    ] {
        assert!(guide.contains(&said), "the guide doesn't say {said:?}");
    }
}

/// The guide's trigger is daily, and so is the one it changes a weekly one to (nerd#2995).
#[test]
fn the_guides_trigger_goes_each_day() {
    let blocks: Vec<&str> = include_str!("../GUIDE.md")
        .split("```sh\n")
        .filter(|after| after.starts_with("nerd robot triggers "))
        .map(|after| after.split_once("\n```").expect("it ends").0)
        .collect();
    let [add, change] = blocks[..] else {
        panic!("the guide has {} commands of a trigger", blocks.len());
    };
    for (command, begins) in [
        (add, "nerd robot triggers add "),
        (change, "nerd robot triggers change ID "),
    ] {
        assert!(command.starts_with(begins), "{command}");
        assert!(command.contains(" --every day --at 05:00 "), "{command}");
        assert!(!command.contains("--days"), "{command}");
        assert!(!command.contains("week"), "{command}");
    }
    assert!(add.contains(" --check new-commits "), "{add}");
    // One release of all that is new, none where nothing is, and none for a product that was removed (crux#822).
    for said in [
        "since the last release",
        "into one release, the best first",
        "leave its log as it is",
        "less those with \"listed\": false",
    ] {
        assert!(add.contains(said), "it doesn't say {said:?}: {add}");
    }
}

/// The last word the guide shows announces nothing: `New:` and `Try:` would put each release in the Inbox (crux#843).
#[test]
fn the_guides_last_word_announces_nothing() {
    let (_, section) = include_str!("../GUIDE.md")
        .split_once("\n### Your last word\n")
        .expect("the guide has the section");
    let (section, _) = section.split_once("\n## ").expect("it ends");
    assert!(section.contains("leave out `New:` and `Try:`"), "{section}");
    let (_, shown) = section.split_once("```text\n").expect("it shows one");
    let (shown, _) = shown.split_once("\n```").expect("it ends");
    for line in shown.lines() {
        assert!(!line.starts_with("New:"), "{line}");
        assert!(!line.starts_with("Try:"), "{line}");
    }
}

#[test]
fn a_product_as_the_list_may_have_it_passes() {
    for change in [
        json!({ "held": ["log"] }),
        json!({ "held": ["name", "page", "signin", "log"] }),
        json!({ "listed": true, "held": ["listed"] }),
        json!({ "listed": false, "held": ["listed"] }),
        json!({ "log": false }),
        json!({ "signin": true }),
        json!({ "page": "/" }),
    ] {
        passes(|project| merge(project.product(), &change));
    }
    // A log not there yet, and a project of nothing.
    let folder = Path::new("/nowhere/releases");
    let one = json!({ "id": "2-a", "name": "A", "page": "/a", "signin": true });
    let list = json!({ "products": [one] }).to_string();
    assert_eq!(check("things", &list, folder), Ok(()));
    assert_eq!(check("things", r#"{ "products": [] }"#, folder), Ok(()));
}

fn merge(into: &mut Value, change: &Value) {
    for (key, value) in change.as_object().unwrap() {
        into[key] = value.clone();
    }
}

/// The list is the part product's to check, and what is wrong with it is said with the logs' own, all at once.
#[test]
fn a_list_that_is_wrong_is_refused_with_what_is_wrong_in_its_logs() {
    let mut project = Project::new();
    project.product()["name"] = json!(" ");
    project.release()["fixes"] = json!(["Fixes #811."]);
    let wrong = project.check().unwrap_err();
    let first = wrong.lines().next().unwrap();
    assert!(
        first.starts_with("products.json is wrong, and crux/product/GUIDE.md says how to write it")
    );
    assert_eq!(
        lines(&wrong),
        [
            "product \"dusk\" has no name, which people call it by",
            "product \"dusk\", release 2026-12-26, fix 1: it has an issue number, #811",
        ]
    );
    // Where the logs alone are wrong, it says so.
    project.product()["name"] = json!("Dusk");
    let wrong = project.check().unwrap_err();
    assert!(wrong.starts_with("the release logs are wrong, and crux/releases/GUIDE.md says"));
}

#[test]
fn a_repositorys_name_is_one_word() {
    let nowhere = Path::new("/nowhere/releases");
    for name in ["", "dglazkov/things", "my things"] {
        let wrong = lines(&check(name, r#"{ "products": [] }"#, nowhere).unwrap_err());
        let why = "for the repository's name, which is one word, as synth-exp";
        assert_eq!(wrong, [format!("the server's code gives {name:?} {why}")]);
    }
}

/// The sample of Dusk's, each thing in it as many, as long and as large as it may be.
fn at_its_limits(project: &mut Project) {
    let filled = |text: &Value, most: usize| {
        let text = text.as_str().unwrap();
        // Not a byte each: a limit is of characters.
        json!(format!("{text}{}", "…".repeat(most - text.chars().count())))
    };
    let asked = vec!["f".repeat(*NOTE_ID.end()); NOTES];
    let mut whole = project.release().clone();
    let features = whole["features"].as_array_mut().unwrap();
    let more = features[2].clone();
    features.extend([more.clone(), more]);
    for feature in features {
        feature["title"] = filled(&feature["title"], TITLE);
        feature["words"] = filled(&feature["words"], WORDS);
        feature["asked"] = json!(asked);
        if feature.get("clip").is_some() {
            feature["alt"] = filled(&feature["alt"], LINE);
        }
    }
    for key in ["also", "fixes"] {
        let lines: Vec<Value> = whole[key]
            .as_array()
            .unwrap()
            .iter()
            .cycle()
            .take(LINES)
            .cloned()
            .collect();
        let longest = |line: &Value| match line.get("words") {
            Some(words) => json!({ "words": filled(words, LINE), "asked": asked }),
            None => filled(line, LINE),
        };
        whole[key] = lines.iter().map(longest).collect();
    }
    let releases = (0..RELEASES).map(|at| {
        let mut release = whole.clone();
        release["date"] = json!(format!("2026-{:02}-{:02}", 12 - at / 28, 28 - at % 28));
        for (n, feature) in release["features"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
            .take(2)
        {
            if at < CLIPS / 2 {
                let name = format!("clip-{at}-{n}");
                project.write(
                    &format!("dusk/{name}.mp4"),
                    film(24, 240, false, CLIP_BYTES),
                );
                project.write(&format!("dusk/{name}.jpg"), picture(PICTURE_BYTES));
                feature["clip"] = json!(name);
            } else {
                let feature = feature.as_object_mut().unwrap();
                feature.remove("clip");
                feature.remove("alt");
            }
        }
        release
    });
    project.dusk = json!({ "releases": releases.collect::<Vec<_>>() });
    for clip in ["keys", "video"] {
        project.remove(&format!("dusk/{clip}.mp4"));
        project.remove(&format!("dusk/{clip}.jpg"));
    }
}

#[test]
fn a_log_at_its_limits_passes_and_one_past_any_is_refused_for_it() {
    passes(at_its_limits);
    let past = |change: &dyn Fn(&mut Project), why: &str| {
        refused(
            |project| {
                at_its_limits(project);
                change(project);
            },
            why,
        );
    };
    let release = "product \"dusk\", release 2026-12-28";
    let more = |list: &mut Value| {
        let last = list.as_array().unwrap().last().unwrap().clone();
        list.as_array_mut().unwrap().push(last);
    };
    past(
        &|project| {
            more(&mut project.dusk["releases"]);
            project.dusk["releases"][RELEASES]["date"] = json!("2026-01-01");
        },
        "product \"dusk\" has 101 releases, where 100 is the most",
    );
    past(
        &|project| {
            let first = project.release()["features"][0].clone();
            project.dusk["releases"][20]["features"][0] = first;
        },
        "product \"dusk\" has 25 clips, where 24 is the most",
    );
    past(
        &|project| more(&mut project.release()["features"]),
        &format!("{release} has 6 features, where 5 is the most"),
    );
    past(
        &|project| {
            // One of another release's, which gives its own up.
            let third = project.dusk["releases"][1]["features"][0].clone();
            project.release()["features"][2] = third;
            let words = project.release()["features"][4].clone();
            project.dusk["releases"][1]["features"][0] = words;
        },
        &format!("{release} has 3 features with a clip, where 2 is the most"),
    );
    past(
        &|project| more(&mut project.release()["also"]),
        &format!("{release} has 9 also new lines, where 8 is the most"),
    );
    past(
        &|project| more(&mut project.release()["fixes"]),
        &format!("{release} has 9 fixes, where 8 is the most"),
    );
    let longer = |text: &mut Value| *text = json!(format!("{}…", text.as_str().unwrap()));
    past(
        &|project| longer(&mut project.feature()["title"]),
        &format!("{release}, feature 1, title: it has 61 characters, where 60 is the most"),
    );
    past(
        &|project| longer(&mut project.feature()["words"]),
        &format!("{release}, feature 1, words: it has 301 characters, where 300 is the most"),
    );
    past(
        &|project| longer(&mut project.feature()["alt"]),
        &format!("{release}, feature 1, alt: it has 141 characters, where 140 is the most"),
    );
    past(
        &|project| longer(&mut project.release()["also"][3]),
        &format!("{release}, also new line 4: it has 141 characters, where 140 is the most"),
    );
    past(
        &|project| longer(&mut project.release()["fixes"][7]["words"]),
        &format!("{release}, fix 8: it has 141 characters, where 140 is the most"),
    );
    let clip = format!("{release}, feature 1: releases/dusk/clip-0-0");
    past(
        &|project| project.write("dusk/clip-0-0.mp4", film(24, 240, false, CLIP_BYTES + 1)),
        &format!("{clip}.mp4 is 500001 bytes, where 500000 is the most"),
    );
    past(
        &|project| project.write("dusk/clip-0-0.jpg", picture(PICTURE_BYTES + 1)),
        &format!("{clip}.jpg is 100001 bytes, where 100000 is the most"),
    );
    past(
        &|project| project.write("dusk/clip-0-0.mp4", film(24, 241, false, 900)),
        &format!("{clip}.mp4 is 10.1 seconds long, where 10 is the most"),
    );
}

#[test]
fn a_log_that_is_not_as_one_is_written_is_refused() {
    let release = "product \"dusk\", release 2026-12-26";
    let feature = format!("{release}, feature 1");
    let unnamed = "product \"dusk\", release number 1 has no date, as 2026-12-26 is one";
    for day in [
        "Dec 26",
        "2026-2-26",
        "2026-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-04-31",
        "2026-12-00",
        "",
    ] {
        refused(|project| project.release()["date"] = json!(day), unnamed);
    }
    passes(|project| project.release()["date"] = json!("2028-02-29"));
    let next = "product \"dusk\", release 2026-12-23";
    for (day, why) in [
        (
            "2026-12-23",
            "is there twice: a day has one release, so gather the two into one",
        ),
        (
            "2026-12-22",
            "comes after release 2026-12-22: the newest is first",
        ),
    ] {
        refused(
            |project| project.release()["date"] = json!(day),
            &format!("{next} {why}"),
        );
    }
    refused(
        |project| {
            // Its features go to the older release, so that their clips are still named.
            project.dusk["releases"][1]["features"] = project.release()["features"].take();
            *project.release() = json!({ "date": "2026-12-26", "also": [] });
        },
        &format!("{release} says nothing"),
    );
    for (change, why) in [
        (
            json!({ "feature": [] }),
            format!("{release} has a \"feature\", where it may have date, features, also, fixes"),
        ),
        (
            json!({ "also": "Things." }),
            format!("{release}'s also is not a list"),
        ),
        (
            json!({ "fixes": [""] }),
            format!("{release}, fix 1: it has no words"),
        ),
        (
            json!({ "fixes": [4] }),
            format!("{release}, fix 1: it has no words"),
        ),
        (
            json!({ "fixes": [{ "asked": ["2v6hq0t9wd1xk"] }] }),
            format!("{release}, fix 1: it has no words"),
        ),
        (
            json!({ "fixes": [{ "words": "It works, #4." }] }),
            format!("{release}, fix 1: it has an issue number, #4"),
        ),
        (
            json!({ "fixes": [{ "title": "Sound", "words": "It works." }] }),
            format!("{release}, fix 1 has a \"title\", where it may have words, asked"),
        ),
        (
            json!({ "also": [{ "words": "It works." }] }),
            format!("{release}, also new line 1: it has no words"),
        ),
    ] {
        refused(|project| merge(project.release(), &change), &why);
    }
    for (change, why) in [
        (json!({ "title": " " }), format!("{feature}, title: it has no words")),
        (json!({ "words": null }), format!("{feature}, words: it has no words")),
        (json!({ "alt": "" }), format!("{feature}, alt: it has no words")),
        (json!({ "link": "/" }), format!("{feature} has a \"link\", where it may have title, words, clip, alt, asked")),
        (
            json!({ "title": "Press **Shift**" }),
            format!("{feature}, title: it has **, which only a feature's words, an also new line and a fix may have"),
        ),
        (
            json!({ "alt": "**Shift** pressed" }),
            format!("{feature}, alt: it has **, which only a feature's words, an also new line and a fix may have"),
        ),
        (json!({ "words": "Press **Shift." }), format!("{feature}, words: it has a ** that no other closes")),
        (json!({ "words": "Press **** now." }), format!("{feature}, words: it has ** with no name between")),
    ] {
        refused(|project| merge(project.feature(), &change), &why);
    }
    refused(
        |project| project.release()["features"][2]["alt"] = json!("A thing"),
        &format!("{release}, feature 3 has an alt, which says what a clip shows, and no clip"),
    );
    refused(
        |project| project.release()["features"][2] = json!("Play"),
        &format!("{release}, feature 3 is not an object"),
    );
    refused(
        |project| project.dusk["releases"][1] = json!("2026-12-23"),
        "product \"dusk\", release number 2 is not an object",
    );
    refused(
        |project| project.dusk["release"] = json!(1),
        "releases/dusk.json has a \"release\", where it may have releases",
    );
    let project = Project::new();
    let list = project.list.to_string();
    for (log, why) in [
        (
            "[]",
            "releases/dusk.json is not an object with a list of releases",
        ),
        ("{}", "releases/dusk.json has no list of releases"),
        (
            "{",
            "releases/dusk.json is not JSON: EOF while parsing an object at line 1 column 1",
        ),
    ] {
        project.write("dusk.json", log);
        assert_eq!(
            lines(&check("synth-exp", &list, &project.folder).unwrap_err()),
            [why]
        );
    }
    // A new project's, before its first release.
    std::fs::remove_dir_all(project.folder.join("dusk")).unwrap();
    project.write("dusk.json", r#"{ "releases": [] }"#);
    assert_eq!(check("synth-exp", &list, &project.folder), Ok(()));
}

/// The ids of the notes that asked for a feature or a fix (crux#827): their shape and their number.
#[test]
fn the_notes_that_asked_for_a_feature_or_a_fix_are_ids() {
    let release = "product \"dusk\", release 2026-12-26";
    let ids = |count: usize| json!(vec!["2v6hq0t9wd1xk"; count]);
    let feature = |asked: &Value| {
        let asked = asked.clone();
        move |project: &mut Project| project.feature()["asked"] = asked
    };
    let fix = |asked: &Value| {
        let fix = json!({ "words": "The list opens.", "asked": asked });
        move |project: &mut Project| project.release()["fixes"][1] = fix
    };
    for good in [
        ids(NOTES),
        ids(0),
        json!(["q3VbZx81_mNc"]),
        json!(["12345678"]),
        json!(["-".repeat(64)]),
    ] {
        passes(feature(&good));
        passes(fix(&good));
    }
    let shape = "which is no note's id: 8 to 64 letters, digits, dashes and underscores";
    for (bad, why) in [
        (
            json!("2v6hq0t9wd1xk"),
            "'s asked is not a list of notes' ids".to_string(),
        ),
        (
            ids(NOTES + 1),
            " has 21 notes in asked, where 20 is the most".to_string(),
        ),
        (
            json!(["1234567"]),
            format!(": its asked has \"1234567\", {shape}"),
        ),
        (
            json!(["a".repeat(65)]),
            format!(": its asked has \"{}\", {shape}", "a".repeat(65)),
        ),
        (
            json!(["id: q3VbZx81"]),
            format!(": its asked has \"id: q3VbZx81\", {shape}"),
        ),
        (
            json!(["ééééé"]),
            format!(": its asked has \"ééééé\", {shape}"),
        ),
        (json!([827]), format!(": its asked has 827, {shape}")),
    ] {
        refused(feature(&bad), &format!("{release}, feature 1{why}"));
        refused(fix(&bad), &format!("{release}, fix 2{why}"));
    }
}

#[test]
fn a_file_that_is_named_and_not_there_is_refused_and_so_is_one_that_nothing_names() {
    let clip = "product \"dusk\", release 2026-12-26, feature 1: releases/dusk/keys";
    refused(
        |project| project.remove("dusk/keys.mp4"),
        &format!("{clip}.mp4 isn't there"),
    );
    refused(
        |project| project.remove("dusk/keys.jpg"),
        &format!("{clip}.jpg isn't there"),
    );
    refused(
        |project| project.write("dusk/old.jpg", picture(9)),
        "releases/dusk/old.jpg is there, and no feature in releases/dusk.json has it for a clip",
    );
    refused(
        |project| project.write("dawn.json", "{}"),
        "releases/dawn.json is there, and is no product's log: products.json has none of that id",
    );
    refused(
        |project| project.write("dawn/keys.mp4", "x"),
        "releases/dawn/ is there, and is no product's clips: products.json has none of that id",
    );
    refused(
        |project| drop(project.product().as_object_mut().unwrap().remove("log")),
        "releases/dusk.json is there, and products.json doesn't say that product \"dusk\" has a log: say log true, or \
         false where it was turned off",
    );
    passes(|project| project.write("dusk/.gitkeep", ""));
    for name in ["Keys", "../keys", "keys.mp4", ""] {
        let mut project = Project::new();
        project.feature()["clip"] = json!(name);
        let why = "product \"dusk\", release 2026-12-26, feature 1's clip is not a name: lower-case letters, digits \
                   and dashes, 64 at most, as keys for keys.mp4";
        assert_eq!(project.wrong()[0], why);
    }
    let project = Project::new();
    let missing = check("synth-exp", &project.list.to_string(), &project.folder).unwrap_err();
    assert_eq!(
        lines(&missing),
        ["product \"dusk\" has its log on in products.json, and releases/dusk.json isn't there"]
    );
    let mut none = project.list.clone();
    none["products"][0].as_object_mut().unwrap().remove("log");
    let left = lines(&check("synth-exp", &none.to_string(), &project.folder).unwrap_err());
    let first =
        "releases/dusk/keys.jpg is there, and no feature in releases/dusk.json has it for a clip";
    assert_eq!((left.len(), left[0].as_str()), (4, first));
    // One turned off, or no product, is held to the same: it may be turned on again.
    for off in [json!({ "log": false }), json!({ "listed": false })] {
        let why = format!("{clip}.mp4 isn't there");
        refused(
            |project| {
                merge(project.product(), &off);
                project.remove("dusk/keys.mp4");
            },
            &why,
        );
    }
}

#[test]
fn a_clip_is_a_silent_film_that_says_its_length() {
    let at = "product \"dusk\", release 2026-12-26, feature 1: releases/dusk/keys";
    let clip = |film: Vec<u8>| move |project: &mut Project| project.write("dusk/keys.mp4", film);
    let none = format!("{at}.mp4 is not an MP4 that says how long it is and has a picture");
    refused(
        clip(film(24, 48, true, 900)),
        &format!("{at}.mp4 has sound, and a clip has none"),
    );
    refused(clip(film(24, 0, false, 900)), &none);
    refused(clip(film(0, 48, false, 900)), &none);
    refused(clip(b"not a film".to_vec()), &none);
    refused(clip(Vec::new()), &none);
    // Cut short in its header.
    refused(clip(film(24, 48, false, 900)[..60].to_vec()), &none);
    refused(
        |project| project.write("dusk/keys.jpg", "a picture"),
        &format!("{at}.jpg is not a JPEG"),
    );
    // Made by ffmpeg: 3 seconds, as ffprobe says of it.
    let made = include_bytes!("../examples/releases/dusk/keys.mp4");
    let made = clip::film(made).unwrap();
    assert_eq!((made.seconds(), made.sound), (3.0, false));
    // The header's longer form, a number of 8 bytes.
    let long = [
        &[1][..],
        &[0; 19],
        &1000u32.to_be_bytes(),
        &7500u64.to_be_bytes(),
    ]
    .concat();
    let video = boxed(
        "trak",
        &boxed("mdia", &boxed("hdlr", b"\0\0\0\0\0\0\0\0vide")),
    );
    let long = boxed("moov", &[boxed("mvhd", &long), video].concat());
    assert_eq!(clip::film(&long).unwrap().seconds(), 7.5);
}

#[test]
fn words_that_are_not_for_the_people_who_use_it_are_refused_wherever_they_are() {
    let release = "product \"dusk\", release 2026-12-26";
    let said = "Play a chord!";
    let why = "it has an exclamation mark";
    for (field, at) in [("title", "title"), ("words", "words"), ("alt", "alt")] {
        refused(
            |project| project.feature()[field] = json!(said),
            &format!("{release}, feature 1, {at}: {why}"),
        );
    }
    refused(
        |project| project.release()["also"][1] = json!(said),
        &format!("{release}, also new line 2: {why}"),
    );
    refused(
        |project| project.release()["fixes"][2] = json!(said),
        &format!("{release}, fix 3: {why}"),
    );
    let wrong = |text: &str| words::Words::new("synth-exp", &["Dusk", "Private page"]).wrong(text);
    for (text, why) in [
        ("Play!", "it has an exclamation mark"),
        ("Play！", "it has an exclamation mark"),
        ("Loops end on time (#811).", "it has an issue number, #811"),
        (
            "Loops end on time, as in dawn#7.",
            "it has an issue number, dawn#7",
        ),
        ("Loops end on time, C#41.", "it has an issue number, C#41"),
        ("Fixes issue 811.", "it has an issue number, issue 811"),
        ("See PR 12.", "it has an issue number, PR 12"),
        ("See pull/12.", "it has an issue number, pull/12"),
        (
            "Loops end on time since 83376e8.",
            "it has a commit's hash, 83376e8",
        ),
        (
            "Since 18f9d1aa0c4be1e79b6a7a86ffb1a7b0d62e36c0.",
            "it has a commit's hash, 18f9d1aa0c4be1e79b6a7a86ffb1a7b0d62e36c0",
        ),
        (
            "The card is crux's now.",
            "it has a repository's name, crux",
        ),
        ("Nerd draws it.", "it has a repository's name, Nerd"),
        ("New in synth-exp.", "it has a repository's name, synth-exp"),
        (
            "See github.com for more.",
            "it has a repository's name, github.com",
        ),
    ] {
        assert_eq!(wrong(text), [why], "{text}");
    }
    for text in [
        "Play C#4 and F#3 at once.",
        "Record for 1000000 bars at 48000 Hz.",
        "The defaced and effaced facade.",
        "Keep 3 issues of it open.",
        "Pull 3 threads.",
        "The crucial thing, for nerds.",
        "Pick a color as #ffeedd or ff8800.",
        "Synth, exp and Dusk.",
    ] {
        assert_eq!(wrong(text), [""; 0], "{text}");
    }
    // A repository whose name may be a plain word is refused with its owner alone, and a product may say its own name.
    let photo = words::Words::new("photo", &["Photo"]);
    assert_eq!(photo.wrong("Choose a photo."), [""; 0]);
    assert_eq!(
        photo.wrong("New in someone/photo."),
        ["it has a repository's name, photo"]
    );
    let photo = words::Words::new("photo", &["Albums"]);
    assert_eq!(photo.wrong("Choose a photo."), [""; 0]);
    let named = words::Words::new("control6", &["Control6"]);
    assert_eq!(named.wrong("Control6 is quicker."), [""; 0]);
}

/// Everything wrong is said at once, in the list, the logs and the files.
#[test]
fn all_that_is_wrong_is_said_at_once() {
    let mut project = Project::new();
    project.product()["name"] = json!("");
    project.feature()["title"] = json!("Play! #4");
    project.remove("dusk/video.jpg");
    assert_eq!(project.wrong().len(), 4, "{:?}", project.wrong());
}

#[test]
fn a_server_is_given_nothing_where_who_reads_a_log_is_not_agreed() {
    let project = Project::new();
    project.write("dusk.json", DUSK);
    let of = |list: &Value| of("synth-exp", &list.to_string(), &project.folder);
    let why = |served: Releases| lines(&served.serve().unwrap_err());
    let named = |id: &str, call: &str| {
        format!("the server's code names product {id:?} in {call}, and products.json has none")
    };
    let dusk = &["dusk"];
    assert_eq!(
        why(of(&project.list).public(&["dusk", "jam"])),
        [named("jam", "public")]
    );
    assert_eq!(
        why(of(&project.list).public(dusk).private(&["jam"])),
        [named("jam", "private")]
    );
    // Named in both: one of the two is wrong, whichever the list says.
    for signin in [true, false] {
        let mut list = project.list.clone();
        list["products"][0]["signin"] = json!(signin);
        assert_eq!(why(of(&list).public(dusk).private(dusk)).len(), 1);
    }
    let mut removed = project.list.clone();
    removed["products"][0]["listed"] = json!(false);
    assert_eq!(
        why(of(&removed).public(dusk)),
        ["the server's code names product \"dusk\" in public, and products.json says listed false of it"]
    );
    // It is then no one's, and its log is served to no one though its log is on.
    let served = of(&removed).serve().unwrap();
    assert_eq!(served.files.len(), 1);
    assert_eq!(served.files[0].path, PATH);
    // A wrong file stops it too.
    project.write("dusk.json", "{}");
    assert_eq!(
        why(of(&project.list).public(dusk)),
        ["releases/dusk.json has no list of releases"]
    );
}

/// A name stands for what is in both of a clip's files, and what is answered is what was checked.
#[test]
fn a_clip_changed_has_another_name_and_one_changed_since_the_start_is_not_answered() {
    let project = Project::new();
    project.write("dusk.json", DUSK);
    let served = || {
        let list = project.list.to_string();
        let served = of("synth-exp", &list, &project.folder).public(&["dusk"]);
        served.serve().unwrap().files
    };
    let paths = |files: &[File]| -> Vec<String> {
        let clips = files.iter().filter(|file| file.unread.is_some());
        clips.map(|file| file.path.clone()).collect()
    };
    let before = served();
    assert_eq!(paths(&before).len(), 4);
    assert_eq!(paths(&before), paths(&served()));
    let film = before
        .iter()
        .find(|file| file.path.contains("/keys-") && file.path.ends_with(".mp4"));
    let film = film.unwrap().unread.clone().unwrap();
    // Read from the disk as it is asked for, and not kept from the check.
    assert!(film.read().is_ok());
    project.remove("dusk/keys.mp4");
    assert_eq!(
        film.read().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    project.write("dusk/keys.mp4", self::film(24, 48, false, 901));
    assert_eq!(
        film.read().unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    let after = paths(&served());
    let same = |name: &str| {
        let of = |paths: &[String]| {
            paths
                .iter()
                .filter(|path| path.contains(name))
                .cloned()
                .collect::<Vec<_>>()
        };
        of(&paths(&before)) == of(&after)
    };
    assert!(same("/video-") && !same("/keys-"));
}
