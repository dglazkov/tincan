//! The token check against a stand-in of Firebase's keys, and the session's cookie, as blog's
//! private page asked them (blog's `admin` test, lifted with it).
//!
//! The stand-in's shapes are from Google's references: the keys are JWKs (`kid`, `n`, `e`) under
//! `keys`, and an ID token's claims are Firebase's (`aud` the project, `iss`
//! `https://securetoken.google.com/PROJECT`, `email`, `email_verified`,
//! `firebase.sign_in_provider`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::traits::PublicKeyParts;

use super::*;

const PROJECT: &str = "crux-test";
const ADDRESS: &str = "someone@example.com";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// An RSA key, to sign with and to publish as a JWK.
struct Key {
    signs: jsonwebtoken::EncodingKey,
    n: String,
    e: String,
}

impl Key {
    fn from_rsa(k: &rsa::RsaPrivateKey) -> Self {
        Key {
            signs: jsonwebtoken::EncodingKey::from_rsa_der(k.to_pkcs1_der().unwrap().as_bytes()),
            n: b64(&k.n().to_bytes_be()),
            e: b64(&k.e().to_bytes_be()),
        }
    }
}

fn cached_rsa(
    slot: &'static std::sync::OnceLock<rsa::RsaPrivateKey>,
) -> &'static rsa::RsaPrivateKey {
    slot.get_or_init(|| rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap())
}

fn key() -> Key {
    static PRIMARY: std::sync::OnceLock<rsa::RsaPrivateKey> = std::sync::OnceLock::new();
    Key::from_rsa(cached_rsa(&PRIMARY))
}

fn other_key() -> Key {
    static SECONDARY: std::sync::OnceLock<rsa::RsaPrivateKey> = std::sync::OnceLock::new();
    Key::from_rsa(cached_rsa(&SECONDARY))
}

/// The keys the stand-in publishes, by kid.
fn jwks(keys: &[(&str, &Key)]) -> String {
    let keys: Vec<_> = keys
        .iter()
        .map(|(kid, k)| {
            serde_json::json!({"kid": kid, "alg": "RS256", "kty": "RSA", "use": "sig", "n": k.n, "e": k.e})
        })
        .collect();
    serde_json::json!({ "keys": keys }).to_string()
}

/// The stand-in of Firebase's keys: what it publishes, and how often it was asked.
struct Firebase {
    url: String,
    jwks: Arc<Mutex<String>>,
    status: Arc<Mutex<&'static str>>,
    asked: Arc<AtomicUsize>,
    /// While it is set, a request is counted and not answered.
    held: Arc<AtomicBool>,
}

impl Firebase {
    fn hold(&self, held: bool) {
        self.held.store(held, Ordering::SeqCst);
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// Waits until the keys were asked for `n` times.
    async fn until_asked(&self, n: usize) {
        while self.asked() < n {
            tokio::task::yield_now().await;
        }
    }
}

fn firebase(jwks: String) -> Firebase {
    firebase_on("127.0.0.1", jwks)
}

fn firebase_on(host: &str, jwks: String) -> Firebase {
    let listener = TcpListener::bind((host, 0)).unwrap();
    let url = format!("http://{}/keys", listener.local_addr().unwrap());
    let served = Arc::new(Mutex::new(jwks));
    let status = Arc::new(Mutex::new("200 OK"));
    let asked = Arc::new(AtomicUsize::new(0));
    let held = Arc::new(AtomicBool::new(false));
    let (s, st, a, g) = (served.clone(), status.clone(), asked.clone(), held.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            a.fetch_add(1, Ordering::SeqCst);
            while g.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            let body = s.lock().unwrap().clone();
            let code = *st.lock().unwrap();
            let _ = write!(
                stream,
                "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Firebase {
        url,
        jwks: served,
        status,
        asked,
        held,
    }
}

fn test_clock() -> (Arc<Mutex<Instant>>, Clock) {
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock_now = now.clone();
    let clock: Clock = Arc::new(move || *clock_now.lock().unwrap());
    (now, clock)
}

fn config(keys_url: &str) -> Config {
    Config {
        project: PROJECT.into(),
        addresses: vec![ADDRESS.into()],
        providers: vec!["google.com".into()],
        cookie: "__Host-crux-test".into(),
        session: Duration::from_secs(3600),
        keys_url: keys_url.into(),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Claims as Firebase writes them for a Google sign-in of `email`.
fn claims(email: &str) -> serde_json::Value {
    serde_json::json!({
        "iss": format!("https://securetoken.google.com/{PROJECT}"),
        "aud": PROJECT,
        "auth_time": now() - 10,
        "user_id": "u1",
        "sub": "u1",
        "iat": now() - 10,
        "exp": now() + 3600,
        "email": email,
        "email_verified": true,
        "firebase": { "identities": { "google.com": ["1"], "email": [email] }, "sign_in_provider": "google.com" }
    })
}

fn with(f: &dyn Fn(&mut serde_json::Value)) -> serde_json::Value {
    let mut c = claims(ADDRESS);
    f(&mut c);
    c
}

fn sign(key: &Key, kid: &str, claims: &serde_json::Value) -> String {
    let mut h = jsonwebtoken::Header::new(Algorithm::RS256);
    h.kid = Some(kid.into());
    jsonwebtoken::encode(&h, claims, &key.signs).unwrap()
}

fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

#[test]
fn lets_in_the_one_address_and_refuses_every_other_way() {
    let (ours, stranger) = (key(), other_key());
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Auth::new(config(&fb.url));
    let token = |c: &serde_json::Value| sign(&ours, "k1", c);

    let mut refused: Vec<(&str, String, bool)> = Vec::new();
    let mut wrong = |what, token, invalid| refused.push((what, token, invalid));
    wrong(
        "another address",
        token(&claims("someone.else@example.com")),
        false,
    );
    wrong(
        "the same name elsewhere",
        token(&claims("someone@example.org")),
        false,
    );
    wrong(
        "an address that ends like it",
        token(&claims("x.someone@example.com")),
        false,
    );
    wrong(
        "an address not verified",
        token(&with(&|c| c["email_verified"] = false.into())),
        false,
    );
    wrong(
        "no address",
        token(&with(&|c| c["email"] = serde_json::Value::Null)),
        true,
    );
    wrong(
        "another provider",
        token(&with(&|c| {
            c["firebase"]["sign_in_provider"] = "password".into()
        })),
        false,
    );
    wrong(
        "no provider",
        token(&with(&|c| c["firebase"] = serde_json::json!({}))),
        false,
    );
    wrong(
        "for another project",
        token(&with(&|c| c["aud"] = "other-project".into())),
        true,
    );
    wrong(
        "from another issuer",
        token(&with(&|c| c["iss"] = "https://accounts.google.com".into())),
        true,
    );
    wrong(
        "lapsed",
        token(&with(&|c| c["exp"] = (now() - 3600).into())),
        true,
    );
    wrong(
        "with no expiry",
        token(&with(&|c| c["exp"] = serde_json::Value::Null)),
        true,
    );
    wrong(
        "signed by another key",
        sign(&stranger, "k1", &claims(ADDRESS)),
        true,
    );
    wrong(
        "by a key Firebase does not have",
        sign(&ours, "k9", &claims(ADDRESS)),
        true,
    );
    let good = token(&claims(ADDRESS));
    let parts: Vec<&str> = good.split('.').collect();
    let none = format!(
        "{}.{}.",
        b64(br#"{"alg":"none","typ":"JWT","kid":"k1"}"#),
        parts[1]
    );
    wrong("not signed at all", none, true);
    let hs = format!(
        "{}.{}.{}",
        b64(br#"{"alg":"HS256","typ":"JWT","kid":"k1"}"#),
        parts[1],
        parts[2]
    );
    wrong("claiming another algorithm", hs, true);
    let other = b64(claims("someone.else@example.com").to_string().as_bytes());
    wrong(
        "its claims changed after signing",
        format!("{}.{other}.{}", parts[0], parts[2]),
        true,
    );
    wrong("not a token", "nonsense".into(), true);

    run(async {
        for (what, token, invalid) in &refused {
            match auth.check(token).await {
                Err(Refused::Invalid(_)) if *invalid => {}
                Err(Refused::NotLetIn) if !*invalid => {}
                r => panic!("{what}: {r:?}"),
            }
            // verify refuses what is not Firebase's for the project, and gives the claims of
            // a good token for someone not let in.
            match auth.verify(token).await {
                Err(Refused::Invalid(_)) if *invalid => {}
                Ok(_) if !*invalid => {}
                r => panic!("{what}, verified: {r:?}"),
            }
        }
        // The one address, signed in with Google, is let in, however it is written.
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        let upper = token(&claims("Someone@Example.COM"));
        assert_eq!(auth.check(&upper).await, Ok("Someone@Example.COM".into()));
    });
}

#[test]
fn lets_in_each_address_and_provider_the_product_names() {
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Auth::new(Config {
        addresses: vec![
            " Someone@Example.com ".into(),
            "other@example.org".into(),
            "".into(),
        ],
        providers: vec!["google.com".into(), "password".into()],
        ..config(&fb.url)
    });
    let password = |email: &str| {
        let mut c = claims(email);
        c["firebase"]["sign_in_provider"] = "password".into();
        sign(&ours, "k1", &c)
    };
    run(async {
        assert_eq!(
            auth.check(&sign(&ours, "k1", &claims(ADDRESS))).await,
            Ok(ADDRESS.into())
        );
        assert_eq!(
            auth.check(&password("other@example.org")).await,
            Ok("other@example.org".into())
        );
        assert_eq!(
            auth.check(&password("third@example.org")).await,
            Err(Refused::NotLetIn)
        );
        let mut phone = claims(ADDRESS);
        phone["firebase"]["sign_in_provider"] = "phone".into();
        assert_eq!(
            auth.check(&sign(&ours, "k1", &phone)).await,
            Err(Refused::NotLetIn)
        );
    });
}

#[test]
fn lets_in_a_verified_address_of_a_domain_the_product_names() {
    // grocery-run's: anyone Google says has a verified @glazkov.com address (crux#72), beside the
    // one address listed.
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Auth::new(config(&fb.url)).with_domains([" Glazkov.COM ", ""]);
    assert_eq!(auth.domains(), ["glazkov.com"]);
    let token = |email: &str| sign(&ours, "k1", &claims(email));
    run(async {
        for email in ["dimitri@glazkov.com", "Someone.Else@GLAZKOV.com"] {
            assert_eq!(auth.check(&token(email)).await, Ok(email.into()), "{email}");
        }
        assert_eq!(
            auth.check(&token(ADDRESS)).await,
            Ok(ADDRESS.into()),
            "the listed address, still"
        );
        let mut unverified = claims("dimitri@glazkov.com");
        unverified["email_verified"] = false.into();
        let mut password = claims("dimitri@glazkov.com");
        password["firebase"]["sign_in_provider"] = "password".into();
        for (what, token) in [
            ("not verified", sign(&ours, "k1", &unverified)),
            ("another provider", sign(&ours, "k1", &password)),
            ("a name that ends like it", token("x@evilglazkov.com")),
            (
                "the domain, and another after it",
                token("x@glazkov.com.evil.com"),
            ),
            ("a domain under it", token("x@sub.glazkov.com")),
            ("the domain alone", token("@glazkov.com")),
            ("the domain, no @", token("glazkov.com")),
            ("neither listed nor of it", token("someone@example.org")),
        ] {
            assert_eq!(auth.check(&token).await, Err(Refused::NotLetIn), "{what}");
        }
    });

    // A domain alone lets in, as `@glazkov.com` too, with no address listed.
    let domain = Auth::new(Config {
        addresses: vec![],
        ..config(&fb.url)
    })
    .with_domains(vec!["@glazkov.com".to_string()]);
    run(async {
        assert_eq!(
            domain.check(&token("dimitri@glazkov.com")).await,
            Ok("dimitri@glazkov.com".into())
        );
        assert_eq!(domain.check(&token(ADDRESS)).await, Err(Refused::NotLetIn));
    });
}

#[test]
fn gives_a_checked_tokens_claims() {
    // nerd's tracker's (crux#81): the person's uid, and a machine's custom sign-in, `machine:NAME`
    // with its claim `account`, which no address lets in.
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Auth::new(config(&fb.url));
    let person = claims(ADDRESS);
    let machine = serde_json::json!({
        "iss": format!("https://securetoken.google.com/{PROJECT}"),
        "aud": PROJECT,
        "auth_time": now() - 10,
        "user_id": "machine:box",
        "sub": "machine:box",
        "iat": now() - 10,
        "exp": now() + 3600,
        "account": "u1",
        "firebase": { "identities": {}, "sign_in_provider": "custom" }
    });
    let object = |v: &serde_json::Value| v.as_object().unwrap().clone();
    run(async {
        let want = Token {
            uid: "u1".into(),
            email: ADDRESS.into(),
            email_verified: true,
            provider: "google.com".into(),
            claims: object(&person),
        };
        let token = sign(&ours, "k1", &person);
        assert_eq!(auth.verify(&token).await, Ok(want.clone()));
        assert_eq!(auth.admit(&token).await, Ok(want), "admitted, the same");

        let token = sign(&ours, "k1", &machine);
        let got = auth.verify(&token).await.unwrap();
        assert_eq!(
            got,
            Token {
                uid: "machine:box".into(),
                email: "".into(),
                email_verified: false,
                provider: "custom".into(),
                claims: object(&machine),
            }
        );
        assert_eq!(got.claims["account"], "u1");
        assert_eq!(auth.admit(&token).await, Err(Refused::NotLetIn));
        assert_eq!(auth.check(&token).await, Err(Refused::NotLetIn));

        let mut odd = person.clone();
        odd["sub"] = 7.into();
        assert!(
            matches!(
                auth.verify(&sign(&ours, "k1", &odd)).await,
                Err(Refused::Invalid(_))
            ),
            "a uid that is not a string"
        );
    });

    // With no one to let in, a token is verified still, as a machine's is; it is admitted by no one.
    let no_one = Auth::new(Config {
        addresses: vec![],
        ..config(&fb.url)
    });
    run(async {
        let token = sign(&ours, "k1", &machine);
        assert_eq!(no_one.verify(&token).await.unwrap().uid, "machine:box");
        assert!(matches!(
            no_one.admit(&token).await,
            Err(Refused::Unready(_))
        ));
    });
}

#[test]
fn reads_the_keys_again_once_per_cooldown_for_a_kid_not_yet_seen() {
    let (first, next) = (key(), other_key());
    let fb = firebase(jwks(&[("k1", &first)]));
    let (now, clock) = test_clock();
    let auth = Auth::with_clock(config(&fb.url), clock);
    run(async {
        let good = sign(&first, "k1", &claims(ADDRESS));
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert_eq!(
            fb.asked.load(Ordering::SeqCst),
            1,
            "a kid seen is not read again"
        );

        // A kid Firebase does not have is read for once, and refused.
        let unknown = sign(&next, "k2", &claims(ADDRESS));
        assert!(matches!(
            auth.check(&unknown).await,
            Err(Refused::Invalid(_))
        ));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 2);

        // Repeated unknown kids inside the cooldown window do not fetch again, even if JWKS rotates.
        *fb.jwks.lock().unwrap() = jwks(&[("k1", &first), ("k2", &next)]);
        for kid in ["k2", "k3", "k4"] {
            let forged = sign(&next, kid, &claims(ADDRESS));
            assert!(matches!(
                auth.verify(&forged).await,
                Err(Refused::Invalid(_))
            ));
        }
        assert_eq!(
            fb.asked.load(Ordering::SeqCst),
            2,
            "unknown kids inside cooldown must not re-fetch"
        );

        // Just before the cooldown ends, it still does not fetch; known kids still verify.
        *now.lock().unwrap() += UNKNOWN_KID_COOLDOWN - Duration::from_secs(1);
        assert!(matches!(
            auth.check(&unknown).await,
            Err(Refused::Invalid(_))
        ));
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 2);

        // Once the cooldown elapses, valid key rotation fetches once and succeeds.
        *now.lock().unwrap() += Duration::from_secs(1);
        assert_eq!(auth.check(&unknown).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 3);
        assert_eq!(auth.check(&unknown).await, Ok(ADDRESS.into()));
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 3);
    });
}

#[test]
fn cold_cache_rate_limits_repeated_unknown_kids_inside_cooldown() {
    let (first, next) = (key(), other_key());
    let fb = firebase(jwks(&[("k1", &first)]));
    let (now, clock) = test_clock();
    let auth = Auth::with_clock(config(&fb.url), clock);
    run(async {
        for kid in ["k2", "k3", "k4", "k2"] {
            let unknown = sign(&next, kid, &claims(ADDRESS));
            assert!(matches!(
                auth.verify(&unknown).await,
                Err(Refused::Invalid(_))
            ));
        }
        assert_eq!(
            fb.asked.load(Ordering::SeqCst),
            1,
            "cold cache fetches only once across repeated unknown kids in cooldown"
        );

        // Rotate keys and advance past the cooldown: the new key is now fetched and accepted.
        *fb.jwks.lock().unwrap() = jwks(&[("k1", &first), ("k2", &next)]);
        *now.lock().unwrap() += UNKNOWN_KID_COOLDOWN;
        let rotated = sign(&next, "k2", &claims(ADDRESS));
        assert_eq!(auth.check(&rotated).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn concurrent_and_failing_unknown_kid_refreshes_respect_cooldown() {
    let (first, next) = (key(), other_key());
    let fb = firebase(jwks(&[("k1", &first)]));
    let (now, clock) = test_clock();
    let auth = Auth::with_clock(config(&fb.url), clock);
    run(async {
        let good = sign(&first, "k1", &claims(ADDRESS));
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 1);

        // Concurrent unknown kids inside one cooldown trigger only one forced fetch.
        *fb.status.lock().unwrap() = "503 Service Unavailable";
        let u1 = sign(&next, "k2", &claims(ADDRESS));
        let u2 = sign(&next, "k3", &claims(ADDRESS));
        let u3 = sign(&next, "k4", &claims(ADDRESS));
        let (r1, r2, r3) = tokio::join!(auth.verify(&u1), auth.verify(&u2), auth.verify(&u3));
        assert!(matches!(r1, Err(Refused::Unready(_))));
        assert!(matches!(r2, Err(Refused::Invalid(_))));
        assert!(matches!(r3, Err(Refused::Invalid(_))));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 2);

        // Cached keys remain valid for known kids, and subsequent unknown kids stay cooled down.
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert!(matches!(auth.verify(&u1).await, Err(Refused::Invalid(_))));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 2);

        // After recovery and cooldown expiry, key rotation works.
        *fb.status.lock().unwrap() = "200 OK";
        *fb.jwks.lock().unwrap() = jwks(&[("k1", &first), ("k2", &next)]);
        *now.lock().unwrap() += UNKNOWN_KID_COOLDOWN;
        assert_eq!(auth.check(&u1).await, Ok(ADDRESS.into()));
        assert_eq!(fb.asked.load(Ordering::SeqCst), 3);
    });
}

/// Checks each token in a task of its own, all begun before this returns.
async fn check_all(
    auth: &Arc<Auth>,
    tokens: impl IntoIterator<Item = String>,
) -> Vec<tokio::task::JoinHandle<Result<String, Refused>>> {
    let checks: Vec<_> = tokens
        .into_iter()
        .map(|token| {
            let auth = auth.clone();
            tokio::spawn(async move { auth.check(&token).await })
        })
        .collect();
    // On the test's one thread, a yield runs every task begun up to where it waits.
    tokio::task::yield_now().await;
    checks
}

/// `n` tokens, each naming a key Firebase does not have.
fn forged(n: usize) -> Vec<String> {
    let stranger = other_key();
    (0..n)
        .map(|i| sign(&stranger, &format!("forged-{i}"), &claims(ADDRESS)))
        .collect()
}

/// crux#758: forged tokens sent at once make one fetch, with no keys yet and with keys an hour old, and a good token
/// sent among them, or while it goes, is let in by it.
#[test]
fn a_burst_with_no_keys_that_stand_makes_one_fetch_and_lets_the_good_token_in() {
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let (now, clock) = test_clock();
    let auth = Arc::new(Auth::with_clock(config(&fb.url), clock));
    let good = sign(&ours, "k1", &claims(ADDRESS));
    run(async {
        for (round, what) in [(1, "a cold cache"), (2, "an expired cache")] {
            fb.hold(true);
            // The second time a good token starts the fetch, and the forged ones wait on it.
            let first = check_all(&auth, (round == 2).then(|| good.clone())).await;
            let burst = check_all(&auth, forged(40)).await;
            fb.until_asked(round).await;
            let during = check_all(&auth, [good.clone()]).await;
            let late = check_all(&auth, forged(5)).await;
            fb.hold(false);
            for check in burst.into_iter().chain(late) {
                assert!(
                    matches!(check.await.unwrap(), Err(Refused::Invalid(_))),
                    "{what}"
                );
            }
            for check in first.into_iter().chain(during) {
                assert_eq!(check.await.unwrap(), Ok(ADDRESS.into()), "{what}");
            }
            // Those that come just after find the cooldown begun.
            for token in forged(3) {
                assert!(matches!(auth.check(&token).await, Err(Refused::Invalid(_))));
            }
            assert_eq!(fb.asked(), round, "{what}: one fetch for them all");
            *now.lock().unwrap() += KEYS_TTL;
        }
    });
}

/// crux#758: while keys stand, a fetch for a kid not seen holds up no token they check, and a token of the new key
/// that comes while it goes is let in by it, not refused by the cooldown.
#[test]
fn a_forced_refresh_holds_up_no_known_key_and_lets_the_rotated_one_in() {
    let (first, next) = (key(), other_key());
    let fb = firebase(jwks(&[("k1", &first)]));
    let (_, clock) = test_clock();
    let auth = Arc::new(Auth::with_clock(config(&fb.url), clock));
    let good = sign(&first, "k1", &claims(ADDRESS));
    let rotated = sign(&next, "k2", &claims(ADDRESS));
    run(async {
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        *fb.jwks.lock().unwrap() = jwks(&[("k1", &first), ("k2", &next)]);

        fb.hold(true);
        let forged = check_all(&auth, forged(1)).await;
        fb.until_asked(2).await;
        let rotated = check_all(&auth, [rotated]).await;
        assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()));
        assert!(!forged[0].is_finished(), "the fetch still goes");
        fb.hold(false);
        for check in forged {
            assert!(matches!(check.await.unwrap(), Err(Refused::Invalid(_))));
        }
        for check in rotated {
            assert_eq!(check.await.unwrap(), Ok(ADDRESS.into()));
        }
        assert_eq!(fb.asked(), 2);
    });
}

/// crux#758: with the keys unreadable, tokens make one fetch per [`FAILED_FETCH_BACKOFF`], 5 seconds, and a good token is let in
/// once it is over. Keys an hour old let no one in meanwhile.
#[test]
fn a_failed_fetch_is_not_tried_again_until_the_backoff_ends() {
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let (now, clock) = test_clock();
    let auth = Arc::new(Auth::with_clock(config(&fb.url), clock));
    let good = sign(&ours, "k1", &claims(ADDRESS));
    run(async {
        for (before, what) in [(0, "a cold cache"), (2, "an expired cache")] {
            *fb.status.lock().unwrap() = "503 Service Unavailable";
            let tokens = forged(20).into_iter().chain([good.clone()]);
            for check in check_all(&auth, tokens).await {
                match check.await.unwrap() {
                    Err(Refused::Unready(why)) => assert!(why.contains("503"), "{what}: {why}"),
                    r => panic!("{what}: {r:?}"),
                }
            }
            assert_eq!(fb.asked(), before + 1, "{what}: one fetch for them all");
            let kept = auth.keys.cache.lock().unwrap().wanted.len();
            assert_eq!(kept, 0, "{what}: the forged kids are not kept");

            // The keys can be read again, and are not until the backoff ends.
            *fb.status.lock().unwrap() = "200 OK";
            *now.lock().unwrap() += Duration::from_secs(4);
            assert!(matches!(auth.check(&good).await, Err(Refused::Unready(_))));
            assert_eq!(fb.asked(), before + 1, "{what}");
            *now.lock().unwrap() += Duration::from_secs(1);
            assert_eq!(auth.check(&good).await, Ok(ADDRESS.into()), "{what}");
            assert_eq!(fb.asked(), before + 2, "{what}");
            *now.lock().unwrap() += KEYS_TTL;
        }
    });
}

/// crux#758: a request dropped while its fetch goes, as when the browser hangs up, does not stop the fetch: the next
/// token waits on it and starts none.
#[test]
fn a_dropped_request_does_not_stop_the_fetch_it_started() {
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Arc::new(Auth::new(config(&fb.url)));
    let good = sign(&ours, "k1", &claims(ADDRESS));
    run(async {
        fb.hold(true);
        for check in check_all(&auth, forged(1)).await {
            fb.until_asked(1).await;
            check.abort();
            assert!(check.await.unwrap_err().is_cancelled());
        }
        let waits = check_all(&auth, [good.clone()]).await;
        fb.hold(false);
        for check in waits {
            assert_eq!(check.await.unwrap(), Ok(ADDRESS.into()));
        }
        assert_eq!(fb.asked(), 1);
    });
}

/// crux#758: a fetch that ends with the runtime it ran on leaves the next token free to start its own.
#[test]
fn a_fetch_its_runtime_ended_does_not_hold_up_the_next() {
    let ours = key();
    let fb = firebase(jwks(&[("k1", &ours)]));
    let auth = Arc::new(Auth::new(config(&fb.url)));
    let good = sign(&ours, "k1", &claims(ADDRESS));
    fb.hold(true);
    run(async {
        check_all(&auth, [good.clone()]).await;
        fb.until_asked(1).await;
    });
    fb.hold(false);
    run(async { assert_eq!(auth.check(&good).await, Ok(ADDRESS.into())) });
    assert_eq!(fb.asked(), 2);
}

#[test]
fn is_unready_with_no_one_to_let_in_or_no_keys() {
    let ours = key();
    let token = sign(&ours, "k1", &claims(ADDRESS));
    let fb = firebase(jwks(&[("k1", &ours)]));
    let no_one = Auth::new(Config {
        addresses: vec![" ".into()],
        ..config(&fb.url)
    })
    .with_domains([" ", "@"]);
    // Nothing listens where the keys are said to be.
    let gone = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let no_keys = Auth::new(config(&format!("http://{gone}/keys")));
    let not_keys = firebase("<html>not keys</html>".into());
    let unreadable = Auth::new(config(&not_keys.url));
    run(async {
        for (what, auth) in [
            ("no one", &no_one),
            ("no keys", &no_keys),
            ("not keys", &unreadable),
        ] {
            assert!(
                matches!(auth.check(&token).await, Err(Refused::Unready(_))),
                "{what}"
            );
        }
    });
    assert_eq!(
        fb.asked.load(Ordering::SeqCst),
        0,
        "with no one to let in, nothing is read"
    );
}

/// crux#748: 127.0.0.2 stands for another machine, as the guard takes only 127.0.0.1, [::1] and localhost for this one.
/// Its keys sign the token, so that the guard alone refuses it.
#[test]
fn takes_no_keys_in_clear_text_from_another_machine() {
    let theirs = key();
    let token = sign(&theirs, "k1", &claims(ADDRESS));
    let other = firebase_on("127.0.0.2", jwks(&[("k1", &theirs)]));
    let port = other.url.rsplit(':').next().unwrap();

    for url in [
        other.url.clone(),
        format!("HTTP://127.0.0.2:{port}"),
        format!(" ht\ttp:\\\\127.0.0.2:{port}"),
        format!("http://localhost@127.0.0.2:{port}"),
        format!("ws://127.0.0.2:{port}"),
    ] {
        let auth = Auth::new(config(&url));
        for answer in [
            run(auth.verify(&token)).map(|t| t.uid),
            run(auth.check(&token)),
        ] {
            let Err(Refused::Unready(why)) = answer else {
                panic!("{url:?}: {answer:?}");
            };
            assert!(
                why.starts_with("Firebase's keys: keys_url may use ")
                    && why.contains(":// only for 127.0.0.1, [::1] or localhost"),
                "{url:?}: {why}"
            );
        }
    }

    // Nor by way of this machine.
    let here = firebase(String::new());
    let elsewhere = format!("302 Found\r\nLocation: {}", other.url);
    *here.status.lock().unwrap() = Box::leak(elsewhere.into_boxed_str());
    let answer = run(Auth::new(config(&here.url)).verify(&token));
    assert!(
        matches!(&answer, Err(Refused::Unready(why)) if why.contains("302")),
        "{answer:?}"
    );
    assert_eq!(here.asked.load(Ordering::SeqCst), 1);

    assert_eq!(
        other.asked.load(Ordering::SeqCst),
        0,
        "nothing is asked of another machine in clear text"
    );
}

#[test]
fn takes_keys_over_https_and_in_clear_text_from_this_machine() {
    let ours = key();
    let token = sign(&ours, "k1", &claims(ADDRESS));
    let here = firebase(jwks(&[("k1", &ours)]));
    let port = here.url.rsplit(':').next().unwrap();
    for url in [here.url.clone(), format!("http://localhost:{port}")] {
        assert_eq!(
            run(Auth::new(config(&url)).check(&token)),
            Ok(ADDRESS.to_string()),
            "{url}"
        );
    }
    assert_eq!(here.asked.load(Ordering::SeqCst), 2);

    // Google's own address is let through, and an https:// one is asked wherever it is: its first byte begins a TLS
    // handshake, which is as far as this goes with no certificate.
    assert_eq!(clear_text::refused(KEYS), None);
    let tls = TcpListener::bind("127.0.0.2:0").unwrap();
    let url = format!("https://{}/keys", tls.local_addr().unwrap());
    let (says, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut first = [0u8; 1];
        let (mut stream, _) = tls.accept().unwrap();
        stream.read_exact(&mut first).unwrap();
        says.send(first[0]).unwrap();
    });
    let answer = run(Auth::new(config(&url)).check(&token));
    assert!(matches!(answer, Err(Refused::Unready(_))), "{answer:?}");
    assert_eq!(said.try_recv(), Ok(0x16), "{answer:?}");
}

#[test]
fn a_session_is_read_back_from_its_cookie_and_closed() {
    let auth = Auth::new(config("http://127.0.0.1:9/keys"));
    assert!(!auth.signed_in(""), "without a session");
    assert!(
        !auth.signed_in("__Host-crux-test=0123456789abcdef"),
        "a made-up session"
    );

    let id = auth.open();
    assert_eq!(id.len(), 64);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(id, auth.open(), "each session has a name of its own");

    let set = auth.set_cookie(&id);
    assert!(set.starts_with(&format!("__Host-crux-test={id};")), "{set}");
    for attr in [
        "Path=/",
        "Max-Age=3600",
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
    ] {
        assert!(set.split("; ").any(|a| a == attr), "{attr} in {set}");
    }
    assert!(
        !set.contains("Domain"),
        "a __Host- cookie names no domain: {set}"
    );

    let header = format!("theme=dark; __Host-crux-test={id}; other=1");
    assert!(auth.signed_in(&header));
    assert!(
        !auth.signed_in(&format!("__Host-other={id}")),
        "under another name"
    );
    assert!(
        !auth.signed_in(&format!("x__Host-crux-test={id}")),
        "under a name that ends like it"
    );
    assert!(!auth.signed_in("__Host-crux-test="), "empty");

    // Closing it ends it, and its Set-Cookie ends the cookie.
    auth.close(&header);
    assert!(!auth.signed_in(&header));
    let end = auth.set_cookie("");
    assert!(
        end.starts_with("__Host-crux-test=;") && end.contains("Max-Age=0"),
        "{end}"
    );

    // Another instance knows none of this one's sessions.
    let other = Auth::new(config("http://127.0.0.1:9/keys"));
    let id = auth.open();
    assert!(auth.signed_in(&format!("__Host-crux-test={id}")));
    assert!(!other.signed_in(&format!("__Host-crux-test={id}")));
}

#[test]
fn a_session_lapses_after_the_time_the_product_gives() {
    // A session of no time has lapsed as it opens; one of an hour has not.
    let lapsed = Auth::new(Config {
        session: Duration::ZERO,
        ..config("http://127.0.0.1:9/keys")
    });
    let id = lapsed.open();
    assert!(!lapsed.signed_in(&format!("__Host-crux-test={id}")));
    assert!(lapsed.set_cookie(&id).contains("Max-Age=0"));

    let auth = Auth::new(Config {
        session: Duration::from_secs(7 * 86400),
        ..config("")
    });
    let id = auth.open();
    assert!(auth.signed_in(&format!("__Host-crux-test={id}")));
    assert!(auth
        .set_cookie(&id)
        .contains(&format!("Max-Age={}", 7 * 86400)));
}

#[test]
fn a_session_keeps_the_address_it_was_opened_for_until_it_lapses() {
    let ours = key();
    let other_addr = "other@example.com";
    let fb = firebase(jwks(&[("k1", &ours)]));
    let (now, clock) = test_clock();
    let auth = Auth::with_clock(
        Config {
            addresses: vec![ADDRESS.into(), other_addr.into()],
            ..config(&fb.url)
        },
        clock,
    );

    let first_token = sign(&ours, "k1", &claims("Someone@Example.COM"));
    let second_token = sign(&ours, "k1", &claims(other_addr));
    let first_addr = run(auth.check(&first_token)).unwrap();
    let second_addr = run(auth.check(&second_token)).unwrap();

    let first = auth.open_for(&first_addr);
    let trimmed = auth.open_for("  Someone@Example.COM  ");
    let second = auth.open_for(&second_addr);
    let anon = auth.open();
    let blank = auth.open_for("   ");
    let first_cookie = format!("theme=dark; __Host-crux-test={first}");
    let trimmed_cookie = format!("__Host-crux-test={trimmed}");
    let second_cookie = format!("__Host-crux-test={second}");
    let anon_cookie = format!("__Host-crux-test={anon}");
    let blank_cookie = format!("__Host-crux-test={blank}");

    assert_eq!(auth.address(&first_cookie).as_deref(), Some(ADDRESS));
    assert_eq!(auth.address(&trimmed_cookie).as_deref(), Some(ADDRESS));
    assert_eq!(auth.address(&second_cookie).as_deref(), Some(other_addr));
    assert!(auth.signed_in(&anon_cookie));
    assert_eq!(auth.address(&anon_cookie), None);
    assert!(auth.signed_in(&blank_cookie));
    assert_eq!(auth.address(&blank_cookie), None);
    assert_eq!(auth.address(""), None);
    assert_eq!(auth.address(&format!("__Host-other={first}")), None);
    assert_eq!(auth.address("__Host-crux-test=0123456789abcdef"), None);

    // Closing one session leaves the other standing with its own address.
    auth.close(&second_cookie);
    assert_eq!(auth.address(&second_cookie), None);
    assert_eq!(auth.address(&first_cookie).as_deref(), Some(ADDRESS));

    // Still stands just before expiry; returns None once it lapses.
    *now.lock().unwrap() += Duration::from_secs(3599);
    assert_eq!(auth.address(&first_cookie).as_deref(), Some(ADDRESS));
    *now.lock().unwrap() += Duration::from_secs(1);
    assert!(!auth.signed_in(&first_cookie));
    assert_eq!(auth.address(&first_cookie), None);
}

#[test]
fn the_cookie_is_the_sites_alone() {
    for name in [
        "crux-test",
        "__Secure-crux-test",
        "__Host-",
        "__host-crux-test",
    ] {
        let made = std::panic::catch_unwind(|| {
            Auth::new(Config {
                cookie: name.into(),
                ..config("")
            })
        });
        assert!(made.is_err(), "{name} was taken");
    }
}
