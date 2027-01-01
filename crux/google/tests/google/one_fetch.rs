//! One token fetch serves every caller that waits on it (crux#626).
//!
//! Each test gives `TokenProvider` a stand-in `gcloud` that counts its starts in a file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use google::auth::{TokenProvider, TokenSource};

const CALLERS: usize = 32;

/// A directory holding a stand-in `gcloud` that appends a line to `starts` each time it starts,
/// waits for `go` while `gate` exists, fails once while `fail` exists (removing it), and
/// otherwise prints `tok-N:ARG3`, N its own start's number.
struct StandIn {
    dir: PathBuf,
}

impl StandIn {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "crux-google-one-fetch-{prefix}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("gcloud");
        crate::executable::write(
            &bin,
&format!(
                "#!/bin/sh\n\
                 d='{}'\n\
                 echo start >> \"$d/starts\"\n\
                 n=$(wc -l < \"$d/starts\" | tr -d ' ')\n\
                 if [ -e \"$d/gate\" ]; then while [ ! -e \"$d/go\" ] && [ -d \"$d\" ]; do sleep 0.01; done; fi\n\
                 sleep 0.2\n\
                 if [ -e \"$d/fail\" ]; then rm -f \"$d/fail\"; echo 'no active account' >&2; exit 1; fi\n\
                 printf 'tok-%s:%s\\n' \"$n\" \"$3\"\n",
                dir.display()
            ),
        );
        Self { dir }
    }

    fn provider(&self, account: &str) -> TokenProvider {
        TokenProvider::new(TokenSource::Impersonate {
            account: account.into(),
        })
        .with_gcloud_bin(self.dir.join("gcloud"))
        .with_gcloud_config_dir(&self.dir)
        .with_gcloud_active_config(None)
    }

    fn starts(&self) -> usize {
        match std::fs::read_to_string(self.dir.join("starts")) {
            Ok(text) => text.lines().count(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => panic!("read starts: {e}"),
        }
    }

    fn touch(&self, name: &str) {
        std::fs::write(self.dir.join(name), "").unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("go"), "");
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts `n` tasks that each ask `provider` for a token at once, and returns their answers.
async fn burst(provider: &TokenProvider, n: usize) -> Vec<Result<String, google::Error>> {
    let gate = Arc::new(tokio::sync::Barrier::new(n));
    let tasks: Vec<_> = (0..n)
        .map(|_| {
            let provider = provider.clone();
            let gate = gate.clone();
            tokio::spawn(async move {
                gate.wait().await;
                provider.bearer_token().await
            })
        })
        .collect();
    let mut answers = Vec::with_capacity(n);
    for task in tasks {
        answers.push(task.await.unwrap());
    }
    answers
}

fn all_ok(answers: &[Result<String, google::Error>]) -> Vec<String> {
    answers
        .iter()
        .map(|a| a.clone().expect("every caller gets a token"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn many_callers_at_once_start_one_gcloud() {
    let stand_in = StandIn::new("burst");
    let provider = stand_in.provider("sa@proj.iam.gserviceaccount.com");

    let tokens = all_ok(&burst(&provider, CALLERS).await);
    assert_eq!(
        stand_in.starts(),
        1,
        "{CALLERS} callers at once on an empty cache"
    );
    assert!(tokens.iter().all(|t| t == &tokens[0]), "{tokens:?}");
    assert!(tokens[0].starts_with("tok-1:"), "{}", tokens[0]);

    // A clone shares the cache: no start more.
    assert_eq!(provider.clone().bearer_token().await.unwrap(), tokens[0]);
    assert_eq!(stand_in.starts(), 1);
}

/// The clock is paused only to step past a token's life: every fetch runs on the wall clock, as
/// a paused one would reach a running `gcloud`'s deadline (crux#639) at once.
#[tokio::test(flavor = "current_thread")]
async fn a_due_token_is_fetched_again_once_for_all_callers() {
    let stand_in = StandIn::new("due");
    let provider = stand_in.provider("sa@proj.iam.gserviceaccount.com");

    let first = all_ok(&burst(&provider, CALLERS).await);
    assert_eq!(stand_in.starts(), 1);
    assert!(first.iter().all(|t| t.starts_with("tok-1:")), "{first:?}");

    // gcloud's token lives 3000 s, refreshed TOKEN_REFRESH_HEADROOM (300 s) before it ends.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2699)).await;
    let still = all_ok(&burst(&provider, CALLERS).await);
    assert_eq!(stand_in.starts(), 1, "a token not yet due is not fetched");
    assert!(still.iter().all(|t| t.starts_with("tok-1:")), "{still:?}");

    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::time::resume();
    let due = all_ok(&burst(&provider, CALLERS).await);
    assert_eq!(
        stand_in.starts(),
        2,
        "{CALLERS} callers once the token is due"
    );
    // The caller that fetches gets the new token; the rest keep the cached one meanwhile.
    let fresh = due.iter().filter(|t| t.starts_with("tok-2:")).count();
    assert_eq!(fresh, 1, "{due:?}");
    assert!(
        due.iter()
            .all(|t| t.starts_with("tok-1:") || t.starts_with("tok-2:")),
        "{due:?}"
    );
    let after = all_ok(&burst(&provider, CALLERS).await);
    assert_eq!(stand_in.starts(), 2, "the new token is cached");
    assert!(after.iter().all(|t| t.starts_with("tok-2:")), "{after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_failed_fetch_is_tried_again_by_the_next_caller() {
    let stand_in = StandIn::new("fail");
    let provider = stand_in.provider("sa@proj.iam.gserviceaccount.com");

    stand_in.touch("fail");
    let err = provider.bearer_token().await.unwrap_err();
    assert!(err.to_string().contains("no active account"), "{err}");
    assert_eq!(stand_in.starts(), 1);
    let tok = provider.bearer_token().await.unwrap();
    assert!(tok.starts_with("tok-2:"), "{tok}");
    assert_eq!(stand_in.starts(), 2, "a failure followed by a call");

    // Callers that waited on a fetch that failed get its error; the next caller fetches again.
    let stand_in = StandIn::new("fail-burst");
    let provider = stand_in.provider("sa@proj.iam.gserviceaccount.com");
    stand_in.touch("fail");
    let answers = burst(&provider, CALLERS).await;
    assert_eq!(
        stand_in.starts(),
        1,
        "{CALLERS} callers on a fetch that fails"
    );
    assert!(answers.iter().all(|a| a.is_err()), "{answers:?}");
    let tok = provider.bearer_token().await.unwrap();
    assert!(tok.starts_with("tok-2:"), "{tok}");
    assert_eq!(stand_in.starts(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn each_source_keeps_its_own_token() {
    let stand_in = StandIn::new("sources");
    let a = stand_in.provider("a@proj.iam.gserviceaccount.com");
    let b = stand_in.provider("b@proj.iam.gserviceaccount.com");

    let (from_a, from_b) = tokio::join!(burst(&a, CALLERS), burst(&b, CALLERS));
    assert_eq!(stand_in.starts(), 2, "one start for each source");
    let (from_a, from_b) = (all_ok(&from_a), all_ok(&from_b));
    assert!(
        from_a
            .iter()
            .all(|t| t.ends_with("=a@proj.iam.gserviceaccount.com")),
        "{from_a:?}"
    );
    assert!(
        from_b
            .iter()
            .all(|t| t.ends_with("=b@proj.iam.gserviceaccount.com")),
        "{from_b:?}"
    );
}

/// A caller whose fetch is dropped part way leaves no one waiting on it: the next one fetches.
#[tokio::test(flavor = "current_thread")]
async fn a_dropped_fetch_leaves_no_caller_stuck() {
    let stand_in = StandIn::new("dropped");
    let provider = stand_in.provider("sa@proj.iam.gserviceaccount.com");
    stand_in.touch("gate");

    let leader = tokio::spawn({
        let provider = provider.clone();
        async move { provider.bearer_token().await }
    });
    wait_for_starts(&stand_in.path("starts"), 1).await;
    let waiter = tokio::spawn({
        let provider = provider.clone();
        async move { provider.bearer_token().await }
    });
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    leader.abort();
    assert!(leader.await.unwrap_err().is_cancelled());
    stand_in.touch("go");

    let tok = tokio::time::timeout(Duration::from_secs(60), waiter)
        .await
        .expect("the waiter is not stuck")
        .unwrap()
        .unwrap();
    assert!(tok.starts_with("tok-2:"), "the waiter fetched again: {tok}");
    assert_eq!(stand_in.starts(), 2);
}

async fn wait_for_starts(starts: &Path, n: usize) {
    for _ in 0..6000 {
        let count = std::fs::read_to_string(starts)
            .map(|t| t.lines().count())
            .unwrap_or(0);
        if count >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the stand-in never started {n} time(s)");
}
