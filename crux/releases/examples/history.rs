//! How much a project's logs have added to its repository's history (crux#813). git keeps every clip that was ever
//! committed, and those that a release took away are still in each clone. So each run that writes a release asks this, and it says when
//! the clips are due a bucket. `GUIDE.md` says what to do then: **Write a release**.
//!
//! `cargo run -q -p releases --example history`, from the repository's root, or with the folder of its logs after `--`.
//!
//! It is an example, and not a call of the library, as a server has no history to ask.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// From how many bytes the clips are due a bucket: 150 MB.
pub const DUE: u64 = 150_000_000;

/// What `folder`, a project's `releases`, has added to the history of its repository, in bytes as git keeps them: each file
/// that a commit on the way to this one put there, in each of its forms, those that were taken away since among them.
pub fn added(folder: &Path) -> Result<u64, String> {
    let git = |args: &[&str], input: &[u8]| -> Result<Vec<u8>, String> {
        let cannot = |err: &dyn std::fmt::Display| {
            format!("the history of {} can't be read: {err}", folder.display())
        };
        let mut child = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| cannot(&err))?;
        // Written beside the reading, as git answers while it is still told more, and either pipe can fill.
        let mut stdin = child.stdin.take().expect("it is piped");
        let output = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(input));
            child.wait_with_output()
        });
        let output = output.map_err(|err| cannot(&err))?;
        if !output.status.success() {
            return Err(cannot(&String::from_utf8_lossy(&output.stderr).trim()));
        }
        Ok(output.stdout)
    };
    let shallow = git(&["rev-parse", "--is-shallow-repository"], b"")?;
    if shallow.starts_with(b"true") {
        return Err(
            "this clone has only the newest of its history, so what the clips added to it can't be counted: run git \
             fetch --unshallow"
                .to_string(),
        );
    }
    // --full-history, as git else leaves out a branch whose clips were taken away before it was merged.
    let mut named = git(
        &["rev-list", "--objects", "--full-history", "HEAD", "--", "."],
        b"",
    )?;
    // Each line is an object, then where it was: what is asked for next is the object alone.
    named = named
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .flat_map(|line| {
            let object = line.split(|&b| b == b' ').next().unwrap_or_default();
            object.iter().copied().chain(*b"\n")
        })
        .collect();
    let sizes = git(
        &["cat-file", "--batch-check=%(objecttype) %(objectsize:disk)"],
        &named,
    )?;
    let sizes = String::from_utf8_lossy(&sizes);
    let files = sizes.lines().filter_map(|line| line.strip_prefix("blob "));
    files
        .map(|size| size.parse::<u64>().map_err(|err| format!("{size}: {err}")))
        .sum()
}

/// What to say of so many bytes.
pub fn said(bytes: u64) -> String {
    let mb = |bytes: u64| bytes.div_ceil(1_000_000);
    let added = format!(
        "releases/ has added {} MB to the repository's history, with the clips that were taken away",
        mb(bytes)
    );
    if bytes < DUE {
        return format!("{added}: the clips are due a bucket from {} MB", mb(DUE));
    }
    format!(
        "{added}, where {} MB is the most: the clips are due a bucket, as crux/releases/GUIDE.md says in Write a release",
        mb(DUE)
    )
}

fn main() {
    let folder = std::env::args_os()
        .nth(1)
        .unwrap_or_else(|| "releases".into());
    match added(Path::new(&folder)) {
        Ok(bytes) => println!("{}", said(bytes)),
        Err(wrong) => {
            eprintln!("{wrong}");
            std::process::exit(1);
        }
    }
}
