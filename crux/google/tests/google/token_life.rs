//! A token is held no longer than its source promises it lives (crux#629).
//!
//! Plain `gcloud auth print-access-token` prints the token in `gcloud`'s own cache, which it
//! refreshes only once that token ends within 5 minutes, so a printed token may have only 5
//! minutes left. An impersonated token is minted afresh on each call, and keeps its hour.
//!
//! Each test gives `TokenProvider` a stand-in `gcloud` that counts its starts and prints a new
//! token each time, and moves tokio's paused clock rather than waiting. Each fetch runs on the
//! wall clock (`token`): a paused one would reach a running `gcloud`'s deadline (crux#639) at once.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use google::auth::{TokenProvider, TokenSource};

const MINUTE: Duration = Duration::from_secs(60);

/// A directory holding a stand-in `gcloud` that appends a line to `starts` each time it starts
/// and prints `tok-N`, N its own start's number.
struct StandIn {
    dir: PathBuf,
}

impl StandIn {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "crux-google-token-life-{prefix}-{}-{}",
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
                 echo \"$*\" >> \"$d/starts\"\n\
                 n=$(wc -l < \"$d/starts\" | tr -d ' ')\n\
                 printf 'tok-%s\\n' \"$n\"\n",
                dir.display()
            ),
        );
        Self { dir }
    }

    /// A provider for `source` that reaches only the stand-in.
    fn provider(&self, source: TokenSource, metadata_base: &str) -> TokenProvider {
        TokenProvider::new(source)
            .with_adc_files(false)
            .with_metadata_base(metadata_base)
            .with_gcloud_bin(self.dir.join("gcloud"))
            .with_gcloud_config_dir(&self.dir)
            .with_gcloud_active_config(None)
    }

    /// The arguments of each start, in order.
    fn starts(&self) -> Vec<String> {
        match std::fs::read_to_string(self.dir.join("starts")) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => panic!("read starts: {e}"),
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Asks `provider` for a token with the clock running, and pauses it again.
async fn token(provider: &TokenProvider) -> String {
    tokio::time::resume();
    let token = provider.bearer_token().await;
    tokio::time::pause();
    token.unwrap()
}

/// A metadata server address that refuses every connection: a port bound and let go.
async fn no_metadata_server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{addr}/computeMetadata/v1/")
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_token_printed_by_plain_gcloud_is_held_under_five_minutes() {
    let stand_in = StandIn::new("adc");
    let provider = stand_in.provider(TokenSource::Adc, &no_metadata_server().await);

    assert_eq!(token(&provider).await, "tok-1");
    assert_eq!(
        stand_in.starts(),
        ["auth print-access-token --quiet"],
        "with no ADC file and no metadata server, ADC asks plain gcloud"
    );

    tokio::time::advance(3 * MINUTE).await;
    assert_eq!(token(&provider).await, "tok-1");
    assert_eq!(
        stand_in.starts().len(),
        1,
        "a printed token is held a while: one gcloud start serves every ask in it"
    );

    // gcloud promises a printed token 5 minutes at the least: it is fetched again before then.
    tokio::time::advance(MINUTE + MINUTE / 2).await;
    assert_eq!(token(&provider).await, "tok-2");
    assert_eq!(
        stand_in.starts().len(),
        2,
        "an ask 4.5 minutes after the first starts gcloud again"
    );

    tokio::time::advance(MINUTE + MINUTE / 2).await;
    assert_eq!(token(&provider).await, "tok-2");
    assert_eq!(stand_in.starts().len(), 2, "the new token is held in turn");
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_impersonated_token_is_held_45_minutes() {
    let stand_in = StandIn::new("impersonate");
    let account = "sa@proj.iam.gserviceaccount.com";
    let provider = stand_in.provider(
        TokenSource::Impersonate {
            account: account.into(),
        },
        &no_metadata_server().await,
    );

    assert_eq!(token(&provider).await, "tok-1");
    assert_eq!(
        stand_in.starts(),
        [format!(
            "auth print-access-token --impersonate-service-account={account} --quiet"
        )]
    );

    tokio::time::advance(6 * MINUTE).await;
    assert_eq!(token(&provider).await, "tok-1");
    assert_eq!(
        stand_in.starts().len(),
        1,
        "gcloud mints an impersonated token afresh: 6 minutes on, it is still held"
    );

    tokio::time::advance(40 * MINUTE).await;
    assert_eq!(token(&provider).await, "tok-2");
    assert_eq!(
        stand_in.starts().len(),
        2,
        "46 minutes on, it is fetched again"
    );
}

#[tokio::test]
async fn the_ttl_said_for_a_printed_token_is_what_gcloud_promises() {
    let stand_in = StandIn::new("ttl");
    let base = no_metadata_server().await;
    let provider = stand_in.provider(TokenSource::Adc, &base);

    let (token, ttl) = provider.gcloud_token().await.unwrap();
    assert_eq!((token.as_str(), ttl), ("tok-1", Duration::from_secs(300)));
    let (token, ttl) = provider.adc_token().await.unwrap();
    assert_eq!((token.as_str(), ttl), ("tok-2", Duration::from_secs(300)));
}
