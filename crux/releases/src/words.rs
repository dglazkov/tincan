//! What no words of a log may have: they are for the people who use a product, and not for those who make it.

/// The repositories whose names are no one's but a maker's, whatever the project.
const MAKERS: [&str; 2] = ["crux", "nerd"];

/// What the words of a project's logs are held to.
pub struct Words {
    repository: String,
    /// The words of its products' names, which a log may always say.
    products: Vec<String>,
}

impl Words {
    pub fn new(repository: &str, products: &[&str]) -> Words {
        let products = products.iter().flat_map(|name| split(name, in_a_name));
        Words {
            repository: repository.to_lowercase(),
            products: products.map(|(_, word)| word.to_lowercase()).collect(),
        }
    }

    /// Each thing in `text` that no words of a log may have.
    pub fn wrong(&self, text: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        if text.contains(['!', '\u{ff01}']) {
            wrong.push("it has an exclamation mark".to_string());
        }
        wrong.extend(issues(text).map(|issue| format!("it has an issue number, {issue}")));
        let words = split(text, |c| c.is_alphanumeric());
        let hashes = words.filter(|(_, word)| hash(word));
        wrong.extend(hashes.map(|(_, hash)| format!("it has a commit's hash, {hash}")));
        wrong.extend(
            self.repositories(text)
                .map(|name| format!("it has a repository's name, {name}")),
        );
        wrong
    }

    /// The repositories that `text` names: a maker's; the project's own, though one that may be a plain word, as `photo`
    /// or `blog`, only with its owner before it, `OWNER/photo`; and any on GitHub.
    fn repositories<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a str> {
        let plain = self.repository.chars().all(char::is_alphabetic);
        let named = split(text, in_a_name).filter(move |(at, word)| {
            let word = word.to_lowercase();
            let owned = text[..*at].ends_with('/');
            let known =
                MAKERS.contains(&word.as_str()) || (word == self.repository && (!plain || owned));
            known && (owned || !self.products.contains(&word))
        });
        let github = text.to_ascii_lowercase().find("github.com");
        named
            .map(|(_, word)| word)
            .chain(github.map(|at| &text[at..at + "github.com".len()]))
    }
}

/// The issues that `text` names: `#811` or `crux#811`, but not a note, `C#4`; and `issue 811`, `PR 811`, `pull/811`.
fn issues(text: &str) -> impl Iterator<Item = &str> {
    let marked = text.match_indices('#').filter_map(|(at, _)| {
        let after = &text[at + 1..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let before = text[..at].trim_end_matches(in_a_name);
        let word = &text[before.len()..at];
        let note = matches!(word.as_bytes(), [b'A'..=b'G'])
            && digits == 1
            && !after[1..].starts_with(in_a_name);
        (digits > 0 && !note).then(|| &text[before.len()..at + 1 + digits])
    });
    let words: Vec<(usize, &str)> = split(text, |c| c.is_alphanumeric()).collect();
    let told = (1..words.len()).filter_map(move |i| {
        let ((from, word), (at, number)) = (words[i - 1], words[i]);
        let between = &text[from + word.len()..at];
        let is = match word.to_lowercase().as_str() {
            "issue" | "issues" | "pr" => matches!(between, " " | "/"),
            "pull" => between == "/",
            _ => false,
        };
        (is && number.bytes().all(|b| b.is_ascii_digit())).then(|| &text[from..at + number.len()])
    });
    marked.chain(told)
}

/// Whether a word is a commit's hash, whole or short: 7 to 40 of `0-9a-f`, with a digit and a letter both, as a number
/// has none of the one and a word none of the other.
fn hash(word: &str) -> bool {
    let bytes = word.as_bytes();
    (7..=40).contains(&bytes.len())
        && bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && bytes.iter().any(u8::is_ascii_digit)
        && bytes.iter().any(u8::is_ascii_lowercase)
}

/// What a repository's name is made of.
fn in_a_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_')
}

/// Each run in `text` of what `of` takes, and where it begins.
fn split(text: &str, of: fn(char) -> bool) -> impl Iterator<Item = (usize, &str)> {
    text.split(move |c| !of(c))
        .filter(|word| !word.is_empty())
        .map(move |word| (word.as_ptr() as usize - text.as_ptr() as usize, word))
}
