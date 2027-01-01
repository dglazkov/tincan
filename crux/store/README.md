# store

Crux's Rust store client (`crux/store`, marked `// arch: client` for `nerd project arch`):

- **Firestore REST client (`Firestore`)**: typed `get`, `list`, `query`, `set`, `create`, `patch`, `delete`, and optimistic transactions (`Tx` / `run_transaction`) tracking `updateTime` preconditions with bounded retry on `ABORTED`, `FAILED_PRECONDITION`, and `ALREADY_EXISTS`. A JSON string is stored as a string: a field that is a Firestore timestamp, as rules ask for with `is timestamp`, is written with `patch_with_timestamps`, or `WriteOp::SetTimed` in a batch or transaction, and read back as its RFC 3339 string. Uses unsigned tokens (`TokenSource::Owner` / `TokenSource::emulator_user`) against `FIRESTORE_EMULATOR_HOST`, or Google ADC / `gcloud` / Cloud Run IAM custom-token sign-in (`TokenSource::IamCustomToken`) in production.
- **Cloud Storage client (`Storage`)**: SHA-256 content-addressed write-once uploads (`upload_blob` -> `blobs/{sha256}`, or `upload_content_addressed` under any prefix), authenticated download/metadata/list/delete, explicit orphan garbage collection (`prune_unreferenced(prefix, live_hashes, grace_secs)`), `remove_download_tokens(object)`, which takes from a private browser upload the permanent links Firebase gives it, and `verify_sha256(object, meta, expected_sha256)`, which streams the pinned generation to verify the stored bytes match the target hash: call both, as the server's own account, before recording the upload, as the starter's `record_upload` does.
- **V4 Signed URL minter (`SignedUrlMinter`)**: mints short-lived GCS V4 signed URLs (15-minute default, 60-minute hard cap) via Cloud Run IAM Credentials `signBlob` (no static JSON keys) in production, or emulator-verified V4 HMAC-SHA256 URLs when `FIREBASE_STORAGE_EMULATOR_HOST` is set.
- **Axum route helpers**:
  - `media_url_router` / `handle_media_url`: verifies Firebase ID tokens via `auth::Auth::verify`, invokes the caller's async ACL/Firestore check, and returns `{ "url": ..., "expiresAt": ... }`.
  - `new_sandbox_pass_name`: the name of a new sandbox pass, 128 bits of system randomness as 22 characters of base64url. The name is the only key to its page, so a server makes every one with it and takes none from a caller.
  - `sandbox_router`: serves `/v/{pass}/{*file}` only when `Host` matches `sandboxHost` by default (`403 Forbidden` on main app origins and untrusted `X-Forwarded-Host` requests), or when `X-Forwarded-Host` matches `sandboxHost` under an explicit `ForwardedHostTrust` policy (`ProxySecret` or `TrustedUpstreamHosts`), validates `sandbox_passes/{pass}` in Firestore (expiry capped at 12 hours), fetches content-hashed objects from Cloud Storage, and answers via `server::ranged` with strict `Content-Security-Policy` (`frame-ancestors`, `sandbox allow-scripts`, `X-Content-Type-Options: nosniff`).

## Tokens

- Every `Firestore` and `Storage` request takes its token by `bearer_for(url)`. It refuses clear text off loopback for all but `Owner` and `EmulatorToken` (`crux#733`).
- The IAM custom token is held in `google`'s `TokenCache`.
- `remove_download_tokens` strips Firebase's permanent links from an upload before it is recorded (`crux#382`).

## Workspace dependencies

`crates/store` depends only on workspace crates `google`, `auth`, and `server` (and crates.io dependencies already resolved by a workspace with `google`, `server`, and `auth`). Crux's own in-process emulator integration tests live outside the part in `tools/store-tests`.
