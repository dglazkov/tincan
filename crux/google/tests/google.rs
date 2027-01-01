//! google's one integration test program (crux#647): each topic is a module of it, under
//! tests/google/, so a product taking the part links one test binary, not one per file. A file
//! put straight in tests/ is a program of its own: put a new topic under tests/google/ instead.
//! The part's manifest names no test, so a product's image copies none (blog's crux#42 check).

#[path = "google/auth_and_retry.rs"]
mod auth_and_retry;
#[path = "google/executable.rs"]
mod executable;
#[path = "google/gcloud_deadline.rs"]
mod gcloud_deadline;
#[path = "google/kinds.rs"]
mod kinds;
#[path = "google/one_fetch.rs"]
mod one_fetch;
#[cfg(feature = "replay")]
#[path = "google/replay.rs"]
mod replay;
#[path = "google/token_life.rs"]
mod token_life;
