//! Storage's futures are `Send`, so a product can box them as `Pin<Box<dyn Future + Send>>`
//! behind a trait object or spawn them on a multi-threaded runtime (crux#628, dglazkov/blog#518).
//!
//! Each future is built and dropped unpolled: async fns do nothing until polled, so this checks
//! the type alone, and a regression fails to compile.

use std::collections::HashSet;
use std::future::Future;
use std::time::SystemTime;

use crate::{Expect, ObjectMeta, Storage, UploadOptions};

fn send<F: Future + Send>(_: F) {}

#[test]
fn storage_futures_are_send() {
    let storage = Storage::new("bucket");
    let live: HashSet<String> = HashSet::new();
    let meta = ObjectMeta::from_gcs_json(&serde_json::json!({}));

    send(storage.list("prefix/"));
    send(storage.list(""));
    send(storage.metadata("a"));
    send(storage.delete("a"));
    send(storage.download("a"));
    send(storage.download_with_content_type("a"));
    send(storage.download_at_generation("a", "1"));
    send(storage.download_range("a", 0..4u64));
    send(storage.download_stream("a", Some(0..4)));
    send(storage.download_range_stream("a", 0..4u64));
    send(storage.remove_download_tokens("a"));
    send(storage.verify_sha256("a", &meta, "0"));
    send(storage.upload_blob(b"x", "text/plain"));
    send(storage.upload_content_addressed("p/", b"x", UploadOptions::default()));
    send(storage.upload_file_content_addressed("p/", "/nonexistent", UploadOptions::default()));
    send(storage.upload_object("a", b"x", UploadOptions::default()));
    send(storage.upload_object_if("a", b"x", UploadOptions::default(), Expect::Nothing));
    send(storage.prune_unreferenced("p/", &live, 60));
    send(storage.prune_unreferenced_at("p/", &live, 60, SystemTime::UNIX_EPOCH));
}
