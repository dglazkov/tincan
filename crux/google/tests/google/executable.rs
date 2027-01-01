//! Stand-in programs written so no other test's spawn can hold them open (crux#647).
//!
//! Every test of the part runs in one process. A file this process opens for writing is open, for
//! a moment, in every child forked meanwhile, until that child runs its own program: running the
//! file then fails with "Text file busy". So a stand-in is written by `sh` and `cat`, a process of
//! its own, whose open file no fork of this one inherits.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `text` to `path` as a program anyone may run (`0755`), in a process of its own.
pub fn write(path: &Path, text: &str) {
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn sh to write a stand-in");
    child
        .stdin
        .take()
        .expect("sh's stdin")
        .write_all(text.as_bytes())
        .expect("write a stand-in to sh");
    let status = child.wait().expect("wait for sh writing a stand-in");
    assert!(
        status.success(),
        "writing {} failed: {status}",
        path.display()
    );
}
