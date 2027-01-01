//! What a project's logs added to its history, examples/history.rs, counted in repositories that this makes: the clips
//! that were taken away since are counted, and those of a branch that was merged; nothing outside the folder is; and past
//! the limit it says that the clips are due a bucket.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../examples/history.rs"]
#[allow(dead_code)]
mod history;

use history::{added, said, DUE};

/// A repository of the test's own, gone with it.
struct Repository(PathBuf);

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repository {
    fn new(name: &str) -> Repository {
        let at = std::env::temp_dir().join(format!("crux-history-{name}-{}", std::process::id()));
        std::fs::create_dir_all(at.join("releases/dusk")).unwrap();
        let repository = Repository(at);
        repository.git(&["init", "-q", "-b", "main"]);
        repository
    }

    /// git as no one's settings change it.
    fn git(&self, args: &[&str]) {
        let ran = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(["-c", "user.name=Test", "-c", "user.email=test@crux.test"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "git {args:?}: {said}");
    }

    /// Writes a file of so many bytes, which nothing makes smaller, as a film is, and commits it.
    fn adds(&self, file: &str, bytes: usize, seed: u64) {
        let mut state = seed;
        let noise = std::iter::repeat_with(|| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 56) as u8
        });
        std::fs::write(self.0.join(file), noise.take(bytes).collect::<Vec<u8>>()).unwrap();
        self.commits();
    }

    fn removes(&self, file: &str) {
        std::fs::remove_file(self.0.join(file)).unwrap();
        self.commits();
    }

    fn commits(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "a release"]);
    }

    fn releases(&self) -> PathBuf {
        self.0.join("releases")
    }

    /// What its logs added, which is about so many KB.
    #[track_caller]
    fn added(&self, about: u64) {
        let is = added(&self.releases()).unwrap();
        let most = about * 1000 + about * 20 + 2000;
        assert!(
            (about * 1000..most).contains(&is),
            "{is}, not about {about} KB"
        );
    }
}

#[test]
fn clips_that_were_taken_away_are_counted_and_nothing_outside_the_folder_is() {
    let repository = Repository::new("cleared");
    repository.adds("sound.wav", 900_000, 1);
    repository.adds("releases/dusk/keys.mp4", 300_000, 2);
    repository.added(300);
    // Filmed again, and then taken away.
    repository.adds("releases/dusk/keys.mp4", 200_000, 3);
    repository.adds("releases/dusk/video.mp4", 100_000, 4);
    repository.removes("releases/dusk/keys.mp4");
    repository.added(600);
    // Not committed, it is in no history.
    std::fs::write(repository.releases().join("dusk/new.mp4"), [7; 50_000]).unwrap();
    repository.added(600);
    // Packed, as git does by itself now and then.
    repository.git(&["gc", "-q"]);
    repository.added(600);
}

#[test]
fn clips_of_a_merged_branch_are_counted_though_it_took_them_away() {
    let repository = Repository::new("merged");
    repository.adds("releases/dusk/keys.mp4", 100_000, 1);
    repository.git(&["checkout", "-q", "-b", "side"]);
    repository.adds("releases/dusk/side.mp4", 200_000, 2);
    repository.removes("releases/dusk/side.mp4");
    repository.git(&["checkout", "-q", "main"]);
    repository.adds("sound.wav", 1000, 3);
    repository.git(&["merge", "-q", "--no-ff", "-m", "merged", "side"]);
    repository.added(300);
}

#[test]
fn past_the_limit_the_clips_are_due_a_bucket() {
    assert_eq!(
        said(1),
        "releases/ has added 1 MB to the repository's history, with the clips that were taken away: the clips are due a \
         bucket from 150 MB"
    );
    assert!(said(DUE - 1).ends_with("the clips are due a bucket from 150 MB"));
    assert_eq!(
        said(DUE),
        "releases/ has added 150 MB to the repository's history, with the clips that were taken away, where 150 MB is \
         the most: the clips are due a bucket, as crux/releases/GUIDE.md says in Write a release"
    );
}

#[test]
fn what_can_not_be_counted_is_an_error() {
    let repository = Repository::new("shallow");
    let nowhere = added(Path::new("/nowhere/releases")).unwrap_err();
    assert!(
        nowhere.starts_with("the history of /nowhere/releases can't be read: "),
        "{nowhere}"
    );
    // No commit yet.
    assert!(added(&repository.releases()).is_err());
    repository.adds("releases/dusk/keys.mp4", 1000, 1);
    repository.removes("releases/dusk/keys.mp4");
    std::fs::create_dir_all(repository.releases()).unwrap();
    let origin = format!("file://{}", repository.0.display());
    repository.git(&["clone", "-q", "--depth", "1", &origin, "shallow"]);
    let shallow = added(&repository.0.join("shallow")).unwrap_err();
    assert!(shallow.contains("git fetch --unshallow"), "{shallow}");
}
