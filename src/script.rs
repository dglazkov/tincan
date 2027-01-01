//! Helper script version constant and router middleware stamping `X-TinCan-Script-Version`.
//!
//! Task `#17` expands this module with the served POSIX shell script and changelog.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, Response};
use axum::middleware::Next;

/// Canonical version of Tin Can's helper script (`tincan.sh`), stamped on every HTTP response.
pub const SCRIPT_VERSION: &str = "2027-01-01.1";

/// HTTP header name carrying [`SCRIPT_VERSION`].
pub const SCRIPT_VERSION_HEADER: HeaderName = HeaderName::from_static("x-tincan-script-version");

/// Outer router middleware stamping `X-TinCan-Script-Version` on every Tin Can response,
/// including HTML pages, Markdown guides, JSON API calls, and error responses.
pub async fn stamp_version(req: Request, next: Next) -> Response<Body> {
    let mut resp = next.run(req).await;
    resp.headers_mut()
        .insert(SCRIPT_VERSION_HEADER, HeaderValue::from_static(SCRIPT_VERSION));
    resp
}
