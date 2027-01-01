//! Each `gcloud` run has a deadline of its own, and a stalled refresh holds up only the caller
//! that runs it (crux#639).
//!
//! The stand-in `gcloud` writes its pid, counts its starts, and hangs while `gate` exists until
//! `go` does, as one waiting on a stalled network or a reauth prompt would. The tests run in
//! tokio's paused clock: a hung run's deadline comes as soon as nothing else is left to do, so
//! no test waits for it on the wall clock.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use google::auth::{TokenProvider, TokenSource, DEFAULT_GCLOUD_DEADLINE};
use tokio::time::Instant;

const ACCOUNT: &str = "sa@proj.iam.gserviceaccount.com";
/// Longer than any deadline here: an answer later than this was never coming.
const NEVER: Duration = Duration::from_secs(24 * 3600);

struct StandIn {
    dir: PathBuf,
}

impl StandIn {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "crux-google-deadline-{prefix}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // A `config_agent` the provider could fall back to: a hung run must not try it.
        std::fs::create_dir_all(dir.join("configurations")).unwrap();
        std::fs::write(dir.join("configurations").join("config_agent"), "").unwrap();
        let bin = dir.join("gcloud");
        crate::executable::write(
            &bin,
&format!(
                "#!/bin/sh\n\
                 d='{}'\n\
                 echo \"$$\" >> \"$d/starts\"\n\
                 n=$(wc -l < \"$d/starts\" | tr -d ' ')\n\
                 if [ -e \"$d/gate\" ]; then while [ ! -e \"$d/go\" ] && [ -d \"$d\" ]; do sleep 0.01; done; fi\n\
                 printf 'tok-%s\\n' \"$n\"\n",
                dir.display()
            ),
        );
        Self { dir }
    }

    fn provider(&self) -> TokenProvider {
        TokenProvider::new(TokenSource::Impersonate {
            account: ACCOUNT.into(),
        })
        .with_gcloud_bin(self.dir.join("gcloud"))
        .with_gcloud_config_dir(&self.dir)
        .with_gcloud_active_config(None)
    }

    fn touch(&self, name: &str) {
        std::fs::write(self.dir.join(name), "").unwrap();
    }

    /// The pids of the stand-in's starts so far.
    fn starts(&self) -> Vec<u32> {
        match std::fs::read_to_string(self.dir.join("starts")) {
            Ok(text) => text.lines().map(|l| l.trim().parse().unwrap()).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => panic!("read starts: {e}"),
        }
    }

    /// Waits, blocking the runtime so its paused clock stands still, until the stand-in has
    /// started `n` times, and returns their pids.
    fn wait_for_starts(&self, n: usize) -> Vec<u32> {
        for _ in 0..6000 {
            let starts = self.starts();
            if starts.len() >= n {
                return starts;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the stand-in never started {n} time(s)");
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("go"), "");
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Whether `pid` still runs: neither gone nor a zombie waiting to be reaped.
fn runs(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // The state follows the command's closing parenthesis.
        Ok(stat) => !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with(['Z', 'X'])),
        Err(_) => false,
    }
}

fn assert_killed(pid: u32) {
    for _ in 0..6000 {
        if !runs(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the hung gcloud {pid} still runs");
}

/// Asks `provider` for a token in a task of its own; a current-thread runtime polls it only
/// once the test yields.
fn ask(provider: &TokenProvider) -> tokio::task::JoinHandle<Result<String, google::Error>> {
    let provider = provider.clone();
    tokio::spawn(async move { provider.bearer_token().await })
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_hung_gcloud_is_killed_at_its_deadline() {
    let stand_in = StandIn::new("hung");
    stand_in.touch("gate");
    let provider = stand_in.provider();

    let began = Instant::now();
    let task = ask(&provider);
    tokio::task::yield_now().await;
    let pid = stand_in.wait_for_starts(1)[0];
    assert!(runs(pid), "the stand-in runs while the fetch waits on it");

    let answer = tokio::time::timeout(NEVER, task)
        .await
        .expect("the fetch answers at its deadline")
        .unwrap();
    let err = answer.expect_err("a hung gcloud gives no token");
    assert!(err.is_timeout(), "{err}");
    let err = err.to_string();
    assert!(err.contains("gave no token within 30 s"), "{err}");
    assert_eq!(
        began.elapsed(),
        DEFAULT_GCLOUD_DEADLINE,
        "it answers at the deadline"
    );
    assert_killed(pid);
    assert_eq!(
        stand_in.starts().len(),
        1,
        "no fallback to config_agent after a run that hung"
    );
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn every_waiting_caller_hears_of_the_deadline_at_once() {
    let stand_in = StandIn::new("waiters");
    stand_in.touch("gate");
    let provider = stand_in
        .provider()
        .with_gcloud_deadline(Duration::from_secs(5));

    let began = Instant::now();
    let gate = Arc::new(tokio::sync::Barrier::new(8));
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let provider = provider.clone();
            let gate = gate.clone();
            tokio::spawn(async move {
                gate.wait().await;
                let answer = provider.bearer_token().await;
                (answer, Instant::now())
            })
        })
        .collect();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let pid = stand_in.wait_for_starts(1)[0];

    for task in tasks {
        let (answer, at) = tokio::time::timeout(NEVER, task)
            .await
            .expect("every caller answers at the deadline")
            .unwrap();
        let err = answer.expect_err("no token").to_string();
        assert!(err.contains("gave no token within 5 s"), "{err}");
        assert_eq!(at - began, Duration::from_secs(5), "its own deadline");
    }
    assert_killed(pid);
    assert_eq!(stand_in.starts().len(), 1, "one gcloud for all 8 callers");
}

/// While a fetch of a due token goes, waiting callers are served the cached one until half its
/// headroom is left; past that, they wait for the fetch.
#[tokio::test(flavor = "current_thread")]
async fn callers_keep_the_cached_token_while_a_refresh_stalls() {
    let stand_in = StandIn::new("stale");
    let provider = stand_in
        .provider()
        .with_gcloud_deadline(Duration::from_secs(3600));
    // Fetched on the wall clock: the stand-in answers at once without `gate`.
    assert_eq!(provider.bearer_token().await.unwrap(), "tok-1");

    // An impersonated token lives 3000 s, is due at 2700 s, and is served until 2850 s.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2750)).await;
    stand_in.touch("gate");
    let leader = ask(&provider);
    tokio::task::yield_now().await;
    stand_in.wait_for_starts(2);

    for _ in 0..3 {
        let served = tokio::time::timeout(Duration::from_secs(1), provider.bearer_token())
            .await
            .expect("a waiting caller is served at once while the refresh goes")
            .unwrap();
        assert_eq!(served, "tok-1");
    }

    tokio::time::advance(Duration::from_secs(100)).await;
    assert!(
        tokio::time::timeout(Duration::from_secs(1), provider.bearer_token())
            .await
            .is_err(),
        "a token with less than half its headroom left is no longer served"
    );
    assert!(!leader.is_finished(), "the refresh still goes");
    assert_eq!(stand_in.starts().len(), 2, "one refresh for every caller");
    leader.abort();
}
