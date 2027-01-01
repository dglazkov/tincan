//! `releases/`: each product's log, `ID.json`, and its clips, in `ID/`.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::words::Words;
use crate::{
    clip, CLIPS, CLIP_BYTES, CLIP_SECONDS, FEATURES, FEATURE_CLIPS, LINE, LINES, NOTES, NOTE_ID,
    PICTURE_BYTES, RELEASES, TITLE, WORDS,
};
use product::{known, named, Product};

/// A product's log, checked, as it is served.
#[derive(Default)]
pub struct Log {
    /// Its releases, each clip in them by the name it is served by.
    pub releases: Vec<Value>,
    /// The newest one's date.
    pub newest: Option<String>,
    pub files: Vec<ClipFile>,
}

/// A clip or its first picture, on the disk.
pub struct ClipFile {
    /// Its name as it is served, which stands for what is in it.
    pub served: String,
    pub bytes: u64,
    path: PathBuf,
    digest: Vec<u8>,
}

impl ClipFile {
    /// Its bytes, read now, and only as they were when they were checked.
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let bytes = std::fs::read(&self.path)
            .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", self.path.display())))?;
        if digest(&[&bytes]) != self.digest {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} changed since the server started", self.path.display()),
            ));
        }
        Ok(bytes)
    }
}

/// SHA-256 of each of these after its length, so that no two sets of them have the same.
fn digest(of: &[&[u8]]) -> Vec<u8> {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    for bytes in of {
        context.update(&(bytes.len() as u64).to_be_bytes());
        context.update(bytes);
    }
    context.finish().as_ref().to_vec()
}

/// Each log in `folder`, by its product's `id`, those turned off among them, saying all that is wrong with them, and
/// each file there that no product or feature names.
pub fn read(
    folder: &Path,
    products: &[Product],
    words: &Words,
    wrong: &mut Vec<String>,
) -> BTreeMap<String, Log> {
    let mut logs = BTreeMap::new();
    // What is named in the folder, a file in a product's own folder as ID/NAME.
    let mut named = BTreeSet::new();
    // Whose log should be there and can't be read: what its clips are for is then not known, and not said to be nothing.
    let mut unread = BTreeSet::new();
    for product in products {
        let id = &product.id;
        let file = format!("{id}.json");
        let text = match std::fs::read_to_string(folder.join(&file)) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if product.has_log() {
                    wrong.push(format!(
                        "product {id:?} has its log on in products.json, and releases/{file} isn't there"
                    ));
                    unread.insert(id.as_str());
                }
                continue;
            }
            Err(err) => {
                wrong.push(format!("releases/{file} can't be read: {err}"));
                named.insert(file);
                unread.insert(id);
                continue;
            }
        };
        if product.log.is_none() && product.listed {
            wrong.push(format!(
                "releases/{file} is there, and products.json doesn't say that product {id:?} has a log: say log true, or \
                 false where it was turned off"
            ));
        }
        named.insert(file);
        let mut reading = Reading {
            who: format!("product {id:?}"),
            id,
            folder,
            words,
            wrong,
            named: &mut named,
            clips: BTreeMap::new(),
        };
        if let Some(log) = reading.log(&text) {
            logs.insert(id.clone(), log);
        } else {
            unread.insert(id);
        }
    }
    if let Err(err) = unnamed(folder, products, &named, &unread, wrong) {
        wrong.push(format!(
            "the folder {} can't be read: {err}",
            folder.display()
        ));
    }
    logs
}

/// Says each file in the folder that nothing names. One whose name begins with a dot is no one's, as `.gitkeep`.
fn unnamed(
    folder: &Path,
    products: &[Product],
    named: &BTreeSet<String>,
    unread: &BTreeSet<&str>,
    wrong: &mut Vec<String>,
) -> io::Result<()> {
    let there = |folder: &Path| -> io::Result<Vec<(String, bool)>> {
        let entries = match std::fs::read_dir(folder) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut there = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                there.push((name, entry.path().is_dir()));
            }
        }
        there.sort();
        Ok(there)
    };
    for (name, is_folder) in there(folder)? {
        if !is_folder {
            if !named.contains(&name) {
                wrong.push(format!(
                    "releases/{name} is there, and is no product's log: products.json has none of that id"
                ));
            }
            continue;
        }
        if !products.iter().any(|product| product.id == name) {
            wrong.push(format!(
                "releases/{name}/ is there, and is no product's clips: products.json has none of that id"
            ));
            continue;
        }
        if unread.contains(name.as_str()) {
            continue;
        }
        for (file, _) in there(&folder.join(&name))? {
            let file = format!("{name}/{file}");
            if !named.contains(&file) {
                wrong.push(format!(
                    "releases/{file} is there, and no feature in releases/{name}.json has it for a clip"
                ));
            }
        }
    }
    Ok(())
}

/// A log as it is read, and what is wrong so far.
struct Reading<'a> {
    /// What to call what is being read.
    who: String,
    id: &'a str,
    folder: &'a Path,
    words: &'a Words,
    wrong: &'a mut Vec<String>,
    named: &'a mut BTreeSet<String>,
    /// Each clip read, by its name: what it is served by, and its files.
    clips: BTreeMap<String, Option<(String, [ClipFile; 2])>>,
}

impl Reading<'_> {
    fn log(&mut self, text: &str) -> Option<Log> {
        let file = format!("releases/{}.json", self.id);
        let log = match serde_json::from_str(text) {
            Ok(Value::Object(log)) => log,
            Ok(_) => {
                self.wrong
                    .push(format!("{file} is not an object with a list of releases"));
                return None;
            }
            Err(err) => {
                self.wrong.push(format!("{file} is not JSON: {err}"));
                return None;
            }
        };
        known(&log, &file, &["releases"], self.wrong);
        let Some(given) = log.get("releases").and_then(Value::as_array) else {
            self.wrong.push(format!("{file} has no list of releases"));
            return None;
        };
        let product = self.who.clone();
        self.most(&product, given.len(), RELEASES, "releases");
        let mut clips = 0;
        let mut before: Option<&str> = None;
        let mut releases = Vec::new();
        let mut newest = None;
        for (at, release) in given.iter().enumerate() {
            let day = release.get("date").and_then(Value::as_str);
            let day = day.filter(|day| date(day));
            let who = match day {
                Some(day) => format!("{product}, release {day}"),
                None => format!("{product}, release number {}", at + 1),
            };
            let Value::Object(release) = release else {
                self.wrong.push(format!("{who} is not an object"));
                continue;
            };
            let keys = ["date", "features", "also", "fixes"];
            known(release, &who, &keys, self.wrong);
            if day.is_none() {
                let wrong = format!("{who} has no date, as 2026-12-26 is one");
                self.wrong.push(wrong);
            }
            // As text, dates written so sort as the days do.
            if let (Some(before), Some(day)) = (before, day) {
                if before == day {
                    self.wrong.push(format!(
                        "{who} is there twice: a day has one release, so gather the two into one"
                    ));
                } else if before < day {
                    self.wrong.push(format!(
                        "{who} comes after release {before}: the newest is first"
                    ));
                }
            }
            before = day.or(before);
            newest = newest.or(day.map(str::to_string));
            releases.push(self.release(release, &who, day, &mut clips));
        }
        self.most(&product, clips, CLIPS, "clips");
        let files = std::mem::take(&mut self.clips)
            .into_values()
            .flatten()
            .flat_map(|(_, files)| files)
            .collect();
        Some(Log {
            releases,
            newest,
            files,
        })
    }

    /// A release as it is served.
    fn release(
        &mut self,
        release: &Map<String, Value>,
        who: &str,
        day: Option<&str>,
        clips: &mut usize,
    ) -> Value {
        let features = self.list(release, who, "features", FEATURES);
        let with_clip = features.iter().filter(|f| f.get("clip").is_some()).count();
        self.most(who, with_clip, FEATURE_CLIPS, "features with a clip");
        *clips += with_clip;
        let features: Vec<Value> = features
            .iter()
            .enumerate()
            .map(|(at, feature)| self.feature(feature, &format!("{who}, feature {}", at + 1)))
            .collect();
        let also = self.list(release, who, "also", LINES);
        for (at, line) in also.iter().enumerate() {
            let who = format!("{who}, also new line {}", at + 1);
            self.text(line.as_str(), &who, LINE, true);
        }
        let fixes = self.list(release, who, "fixes", LINES);
        let fixes = fixes.iter().enumerate();
        let (fixes, asked): (Vec<Value>, Vec<Vec<Value>>) = fixes
            .map(|(at, fix)| self.fix(fix, &format!("{who}, fix {}", at + 1)))
            .unzip();
        if features.is_empty() && also.is_empty() && fixes.is_empty() {
            self.wrong.push(format!("{who} says nothing"));
        }
        let mut served = json!({ "date": day, "features": features, "also": also, "fixes": fixes });
        // Beside the fixes, and not in them: a page opened before a log had any still reads each fix as its words.
        if asked.iter().any(|ids| !ids.is_empty()) {
            served["fixesAsked"] = json!(asked);
        }
        served
    }

    /// A fix's words as they are served, and the notes that asked for it: it is its words alone, or an object of both.
    fn fix(&mut self, fix: &Value, who: &str) -> (Value, Vec<Value>) {
        let (words, asked) = match fix {
            Value::Object(fix) => {
                known(fix, who, &["words", "asked"], self.wrong);
                (fix.get("words"), self.asked(fix, who))
            }
            words => (Some(words), Vec::new()),
        };
        let words = words.and_then(Value::as_str);
        self.text(words, who, LINE, true);
        (json!(words), asked)
    }

    /// The ids of the notes that asked for a feature or a fix (crux#827), none where it says none.
    fn asked(&mut self, of: &Map<String, Value>, who: &str) -> Vec<Value> {
        let Some(asked) = of.get("asked") else {
            return Vec::new();
        };
        let Some(ids) = asked.as_array() else {
            let wrong = format!("{who}'s asked is not a list of notes' ids");
            self.wrong.push(wrong);
            return Vec::new();
        };
        self.most(who, ids.len(), NOTES, "notes in asked");
        for id in ids {
            if !id.as_str().is_some_and(note) {
                self.wrong.push(format!(
                    "{who}: its asked has {id}, which is no note's id: {} to {} letters, digits, dashes and underscores",
                    NOTE_ID.start(),
                    NOTE_ID.end()
                ));
            }
        }
        ids.clone()
    }

    /// A feature as it is served.
    fn feature(&mut self, feature: &Value, who: &str) -> Value {
        let Value::Object(feature) = feature else {
            self.wrong.push(format!("{who} is not an object"));
            return Value::Null;
        };
        known(
            feature,
            who,
            &["title", "words", "clip", "alt", "asked"],
            self.wrong,
        );
        let mut served = Map::new();
        for (key, most, marked) in [("title", TITLE, false), ("words", WORDS, true)] {
            let text = feature.get(key).and_then(Value::as_str);
            self.text(text, &format!("{who}, {key}"), most, marked);
            served.insert(key.into(), json!(text));
        }
        let asked = self.asked(feature, who);
        if !asked.is_empty() {
            served.insert("asked".into(), json!(asked));
        }
        let Some(clip) = feature.get("clip") else {
            if feature.contains_key("alt") {
                self.wrong.push(format!(
                    "{who} has an alt, which says what a clip shows, and no clip"
                ));
            }
            return Value::Object(served);
        };
        let alt = feature.get("alt").and_then(Value::as_str);
        let at = format!("{who}, alt");
        self.text(alt, &at, LINE, false);
        served.insert("alt".into(), json!(alt));
        match clip.as_str().filter(|name| named(name)) {
            Some(name) => {
                served.insert("clip".into(), json!(self.clip(name, who)));
            }
            None => self.wrong.push(format!(
                "{who}'s clip is not a name: lower-case letters, digits and dashes, 64 at most, as keys for keys.mp4"
            )),
        }
        Value::Object(served)
    }

    /// The name that a clip is served by, where it and its first picture are as they should be.
    fn clip(&mut self, name: &str, who: &str) -> Option<String> {
        if let Some(read) = self.clips.get(name) {
            return read.as_ref().map(|(served, _)| served.clone());
        }
        let wrong_before = self.wrong.len();
        let film = self.clip_file(&format!("{name}.mp4"), who, CLIP_BYTES);
        let picture = self.clip_file(&format!("{name}.jpg"), who, PICTURE_BYTES);
        if let Some((_, film)) = &film {
            let file = format!("{who}: releases/{}/{name}.mp4", self.id);
            match clip::film(film) {
                None => self.wrong.push(format!(
                    "{file} is not an MP4 that says how long it is and has a picture"
                )),
                Some(film) => {
                    if film.over(CLIP_SECONDS) {
                        self.wrong.push(format!(
                            "{file} is {} seconds long, where {CLIP_SECONDS} is the most",
                            film.seconds()
                        ));
                    }
                    if film.sound {
                        self.wrong
                            .push(format!("{file} has sound, and a clip has none"));
                    }
                }
            }
        }
        if let Some((_, picture)) = &picture {
            if !picture.starts_with(&[0xff, 0xd8, 0xff]) {
                self.wrong.push(format!(
                    "{who}: releases/{}/{name}.jpg is not a JPEG",
                    self.id
                ));
            }
        }
        let read = film
            .zip(picture)
            .filter(|_| self.wrong.len() == wrong_before);
        let read = read.map(|((film_at, film), (picture_at, picture))| {
            let both = digest(&[&film, &picture]);
            let hash: String = both[..8].iter().map(|b| format!("{b:02x}")).collect();
            let served = format!("{name}-{hash}");
            let file = |end: &str, path: PathBuf, bytes: &[u8]| ClipFile {
                served: format!("{served}.{end}"),
                bytes: bytes.len() as u64,
                path,
                digest: digest(&[bytes]),
            };
            let files = [
                file("mp4", film_at, &film),
                file("jpg", picture_at, &picture),
            ];
            (served, files)
        });
        let served = read.as_ref().map(|(served, _)| served.clone());
        self.clips.insert(name.to_string(), read);
        served
    }

    /// A clip's file, and where it is, where it is there and no larger than it may be.
    fn clip_file(&mut self, file: &str, who: &str, most: usize) -> Option<(PathBuf, Vec<u8>)> {
        let file = format!("{}/{file}", self.id);
        let path = self.folder.join(&file);
        let read = std::fs::read(&path);
        let wrong = match read {
            Err(err) if err.kind() == io::ErrorKind::NotFound => "isn't there".to_string(),
            Err(err) => format!("can't be read: {err}"),
            Ok(bytes) if bytes.len() > most => {
                format!("is {} bytes, where {most} is the most", bytes.len())
            }
            Ok(bytes) => {
                self.named.insert(file);
                return Some((path, bytes));
            }
        };
        self.wrong.push(format!("{who}: releases/{file} {wrong}"));
        self.named.insert(file);
        None
    }

    /// What a release has under `key`, none where it is left out.
    fn list(
        &mut self,
        release: &Map<String, Value>,
        who: &str,
        key: &str,
        most: usize,
    ) -> Vec<Value> {
        match release.get(key) {
            None => Vec::new(),
            Some(Value::Array(list)) => {
                let what = if key == "also" { "also new lines" } else { key };
                self.most(who, list.len(), most, what);
                list.clone()
            }
            Some(_) => {
                self.wrong.push(format!("{who}'s {key} is not a list"));
                Vec::new()
            }
        }
    }

    fn most(&mut self, who: &str, has: usize, most: usize, what: &str) {
        if has > most {
            self.wrong
                .push(format!("{who} has {has} {what}, where {most} is the most"));
        }
    }

    /// Says what is wrong with words of the log. `marked` is whether a control's name may be in `**` there.
    fn text(&mut self, text: Option<&str>, who: &str, most: usize, marked: bool) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return self.wrong.push(format!("{who}: it has no words"));
        };
        let long = text.chars().count();
        if long > most {
            self.wrong.push(format!(
                "{who}: it has {long} characters, where {most} is the most"
            ));
        }
        let marks: Vec<&str> = text.split("**").collect();
        if marks.len() > 1 && !marked {
            self.wrong.push(format!(
                "{who}: it has **, which only a feature's words, an also new line and a fix may have"
            ));
        } else if marks.len().is_multiple_of(2) {
            self.wrong
                .push(format!("{who}: it has a ** that no other closes"));
        } else if marks
            .iter()
            .skip(1)
            .step_by(2)
            .any(|name| name.trim().is_empty())
        {
            self.wrong
                .push(format!("{who}: it has ** with no name between"));
        }
        let wrong = self.words.wrong(text);
        self.wrong
            .extend(wrong.iter().map(|wrong| format!("{who}: {wrong}")));
    }
}

/// Whether it has the shape of a feedback note's id, as the part `telemetry` prints one.
fn note(id: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    NOTE_ID.contains(&id.len()) && id.bytes().all(plain)
}

/// Whether it is a day, written as `2026-12-26`.
fn date(day: &str) -> bool {
    let bytes = day.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, b)| match at {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        });
    if !shaped {
        return false;
    }
    let number = |from: usize, to: usize| day[from..to].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year > 0 && (1..=days).contains(&day)
}
