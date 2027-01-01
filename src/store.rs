// arch: layer server
//! Single-home store accessors for the server layer, checked by `nerd project arch`.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::Value;
use store::{
    new_sandbox_pass_name, Document, Error, Firestore, Precondition, SandboxConfig, Storage,
    WriteOptions,
};

/// Firestore collection holding short-lived `/v/{pass}/*` HTML artifact passes.
pub const PASSES_COLLECTION: &str = "sandbox_passes";

/// Document path for one sandbox pass under [`PASSES_COLLECTION`].
///
/// `pass` must be a single URL-safe document ID matching `[A-Za-z0-9_-]{1,128}` so it cannot
/// traverse into subcollections.
#[allow(dead_code)]
pub fn pass_path(pass: &str) -> String {
    checked_pass_path(pass).expect("pass_path requires a single URL-safe pass ID")
}

fn is_valid_pass_id(pass: &str) -> bool {
    !pass.is_empty()
        && pass.len() <= 128
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn checked_pass_path(pass: &str) -> Result<String, Error> {
    if !is_valid_pass_id(pass) {
        return Err(Error::Said(
            400,
            format!("invalid sandbox pass id: {pass:?}"),
        ));
    }
    Ok(format!("{PASSES_COLLECTION}/{pass}"))
}

fn is_valid_sha256(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Reads a sandbox pass document from Firestore.
// arch: reads sandbox-pass at sandbox_passes/{pass}
#[allow(dead_code)]
pub async fn get_sandbox_pass(
    firestore: &Firestore,
    pass: &str,
) -> Result<Option<Document>, Error> {
    let path = checked_pass_path(pass)?;
    firestore.get_raw(&path).await
}

/// Creates a short-lived sandbox pass document in Firestore, its `expiresAt` a timestamp, and returns its name with it.
///
/// The name is the only key to the pass's page at `/v/{pass}`: it is made here from 128 bits of system randomness,
/// and never taken from the caller.
///
/// `firestore.rules` holds it to 12 hours where `firestore` is signed in as the custom user `server`. A service
/// account skips the rules; `sandbox_router` refuses a pass of more than 12 hours whoever wrote it.
// arch: writes sandbox-pass at sandbox_passes/{pass}
#[allow(dead_code)]
pub async fn create_sandbox_pass(
    firestore: &Firestore,
    sha256: &str,
    expires_at: SystemTime,
) -> Result<(String, Document), Error> {
    if !is_valid_sha256(sha256) {
        return Err(Error::Said(400, format!("not a SHA-256 hash: {sha256:?}")));
    }
    let pass = new_sandbox_pass_name()?;
    let path = checked_pass_path(&pass)?;
    let mut fields = serde_json::Map::new();
    fields.insert("sha256".to_string(), Value::String(sha256.to_string()));
    let doc = firestore
        .patch_with_timestamps(
            &path,
            fields,
            vec![("expiresAt".to_string(), expires_at)],
            WriteOptions {
                precondition: Some(Precondition::Exists(false)),
                server_timestamps: vec!["createdAt".to_string()],
                ..Default::default()
            },
        )
        .await?;
    Ok((pass, doc))
}

/// Builds the `Host`-verified `/v/{pass}/{*file}` router for untrusted HTML artifacts.
#[allow(dead_code)]
pub fn sandbox_router(
    sandbox_host: impl Into<String>,
    app_origins: Vec<String>,
    firestore: Arc<Firestore>,
    storage: Arc<Storage>,
) -> server::Router {
    store::sandbox_router(SandboxConfig::new(
        sandbox_host,
        app_origins,
        firestore,
        storage,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_path_uses_sandbox_passes_collection() {
        assert_eq!(pass_path("demo-pass"), "sandbox_passes/demo-pass");
    }

    #[test]
    #[should_panic(expected = "invalid sandbox pass id")]
    fn pass_path_rejects_subcollection_traversal() {
        let _ = pass_path("a/subcol/b");
    }

    #[test]
    #[should_panic(expected = "invalid sandbox pass id")]
    fn pass_path_rejects_empty_pass() {
        let _ = pass_path("");
    }

    #[test]
    fn sandbox_router_constructs() {
        let firestore = Arc::new(Firestore::emulator("127.0.0.1:8080", "demo-project"));
        let storage = Arc::new(Storage::emulator(
            "127.0.0.1:8080",
            "demo-project.appspot.com",
        ));
        let _router = sandbox_router(
            "demo-project-content.web.app",
            vec!["https://demo-project.web.app".to_string()],
            firestore,
            storage,
        );
    }
}
