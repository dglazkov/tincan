//! Attachment upload, sandbox preview, Pattern 4, and blob pruning tests.

use std::process::Command;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::build_router;
use crate::store::{
    test_support, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST, DEFAULT_SANDBOX_UPSTREAM_HOST,
};
use crate::uploads::CHANNEL_BLOB_PREFIX;

use super::{
    assert_security_headers, extract_pattern_script, make_server_state, start_router, EmulatorGuard,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attachments_sandbox_preview_pattern4_and_blob_pruning() {
    let emu = EmulatorGuard::start("tincan-cargo-files");
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let server_fs = test_support::server_firestore(&emu.host, &emu.project);
    let (state, products, site) = make_server_state(&emu);
    let uploads = state.uploads.clone();
    let srv = start_router(build_router(state, products, site)).await;
    let client = reqwest::Client::new();

    // Create channel.
    let ch: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: world inspector mock"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = ch["id"].as_str().unwrap().to_string();

    // 1. Upload HTML mock via format=json and verify d-wire-contracts fields.
    let html_bytes = b"<!doctype html><html><body><h1>Reverie World Inspector</h1><script>document.body.dataset.ran='1'</script></body></html>";
    let up_json_resp = client
        .post(format!(
            "{}/c/{ch_id}/files?filename=../dir/world-inspector.html&format=json",
            srv.base
        ))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .header("content-type", "text/html; charset=utf-8")
        .body(html_bytes.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(up_json_resp.status(), 201);
    assert_security_headers(up_json_resp.headers());
    let up_json: Value = serde_json::from_str(&up_json_resp.text().await.unwrap()).unwrap();
    let html_id = up_json["id"].as_str().unwrap().to_string();
    let html_sha = up_json["sha256"].as_str().unwrap().to_string();
    assert_eq!(up_json["filename"], "world-inspector.html");
    assert_eq!(up_json["content_type"], "text/html");
    assert_eq!(up_json["size"], html_bytes.len());
    assert_eq!(
        up_json["download_url"],
        format!("{}/c/{ch_id}/files/{html_id}", srv.base)
    );
    assert_eq!(
        up_json["preview_url"],
        format!("{}/c/{ch_id}/files/{html_id}/preview", srv.base)
    );

    // 2. Download raw HTML bytes with attachment disposition and nosniff.
    let dl_html = client
        .get(format!("{}/c/{ch_id}/files/{html_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_html.status(), 200);
    assert_security_headers(dl_html.headers());
    assert_eq!(
        dl_html.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"world-inspector.html\""
    );
    assert_eq!(dl_html.bytes().await.unwrap().as_ref(), html_bytes);

    // 3. Upload safe PNG (inline) and SVG (attachment); preview fails 400 on non-HTML.
    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png";
    let png_id = client
        .post(format!("{}/c/{ch_id}/files?filename=chunk.png&format=id", srv.base))
        .header("content-type", "image/png")
        .body(png_bytes.to_vec())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let dl_png = client
        .get(format!("{}/c/{ch_id}/files/{png_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_png.status(), 200);
    assert_security_headers(dl_png.headers());
    assert_eq!(
        dl_png.headers().get("content-disposition").unwrap(),
        "inline; filename=\"chunk.png\""
    );
    assert_eq!(
        client
            .post(format!("{}/c/{ch_id}/files/{png_id}/preview", srv.base))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );

    let svg_id = client
        .post(format!("{}/c/{ch_id}/files?filename=icon.svg&format=id", srv.base))
        .header("content-type", "image/svg+xml")
        .body("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let dl_svg = client
        .get(format!("{}/c/{ch_id}/files/{svg_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_svg.status(), 200);
    assert_eq!(
        dl_svg.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"icon.svg\""
    );

    // 4. Reject >16 MiB upload with 413 Markdown recovery guide, and empty upload with 400.
    let empty_resp = client
        .post(format!("{}/c/{ch_id}/files?filename=empty.txt", srv.base))
        .body(Vec::<u8>::new())
        .send()
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), 400);

    let too_big_out = tokio::task::spawn_blocking({
        let url = format!("{}/c/{ch_id}/files?filename=huge.bin", srv.base);
        let tmp_file = std::env::temp_dir().join(format!("tincan-huge-{}.bin", std::process::id()));
        std::fs::write(&tmp_file, vec![0u8; 16 * 1024 * 1024 + 1]).unwrap();
        move || {
            let out = Command::new("curl")
                .args([
                    "-sS",
                    "-i",
                    "-X",
                    "POST",
                    "-H",
                    "Content-Type: application/octet-stream",
                    "--data-binary",
                    &format!("@{}", tmp_file.display()),
                    &url,
                ])
                .output()
                .expect("curl huge.bin");
            let _ = std::fs::remove_file(&tmp_file);
            out
        }
    })
    .await
    .unwrap();
    let too_big_raw = String::from_utf8_lossy(&too_big_out.stdout);
    let too_big_lower = too_big_raw.to_ascii_lowercase();
    assert!(
        too_big_raw.contains(" 413 ") && too_big_lower.contains("text/markdown"),
        "expected 413 Markdown from curl (status={}): {too_big_raw}\nstderr={}",
        too_big_out.status,
        String::from_utf8_lossy(&too_big_out.stderr)
    );
    assert!(too_big_raw.contains("16 MiB"), "{too_big_raw}");
    assert!(too_big_raw.contains("cursor"), "{too_big_raw}");
    assert!(too_big_raw.contains("/feedback"), "{too_big_raw}");

    // 5. Mint sandbox preview via POST /c/{id}/files/{fileId}/preview.
    let prev_resp = client
        .post(format!("{}/c/{ch_id}/files/{html_id}/preview", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(prev_resp.status(), 200);
    assert_security_headers(prev_resp.headers());
    let prev: Value = serde_json::from_str(&prev_resp.text().await.unwrap()).unwrap();
    let preview_url = prev["url"].as_str().unwrap();
    let prefix = format!("https://{DEFAULT_SANDBOX_HOST}/v/");
    assert!(
        preview_url.starts_with(&prefix),
        "unexpected preview_url: {preview_url}"
    );
    let pass_id = preview_url.strip_prefix(&prefix).unwrap().to_string();
    assert!(prev["expires_at"].as_str().unwrap().ends_with('Z'));

    // 6. Live pass delete fails 403 under firestore.rules.
    let live_pass_del = test_support::try_delete_pass(&server_fs, &pass_id)
        .await
        .expect_err("live pass delete must fail");
    assert!(live_pass_del.is_forbidden(), "got {live_pass_del:?}");

    // 7. Serve /v/{pass} on sandboxHost -> 200 with CSP sandbox allow-scripts.
    let ok_sandbox = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    let ok_status = ok_sandbox.status();
    if ok_status != 200 {
        let body = ok_sandbox.text().await.unwrap();
        panic!("expected 200 on sandboxHost, got {ok_status}: {body}");
    }
    let csp = ok_sandbox
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("sandbox allow-scripts"), "{csp}");
    assert!(
        csp.contains(&format!("frame-ancestors {DEFAULT_APP_ORIGIN}")),
        "{csp}"
    );
    assert_eq!(
        ok_sandbox.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(ok_sandbox.bytes().await.unwrap().as_ref(), html_bytes);

    // 8. Firebase Hosting rewrite (Cloud Run Host + X-Forwarded-Host: sandboxHost) -> 200;
    // direct Cloud Run Host without X-Forwarded-Host -> 403;
    // tincan.lab.glazkov.ai (even with spoofed X-Forwarded-Host) -> 403.
    let via_hosting = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_UPSTREAM_HOST)
        .header("x-forwarded-host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(via_hosting.status(), 200);
    assert!(via_hosting
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("sandbox allow-scripts"));

    let run_host_no_xfh = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_UPSTREAM_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(run_host_no_xfh.status(), 403);

    let wrong_host = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", "tincan.lab.glazkov.ai")
        .header("x-forwarded-host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_host.status(), 403);

    // 9. Run Pattern 4 literally from GET /c/{id}/guide.md with sh + curl!
    let guide_live = client
        .get(format!("{}/c/{ch_id}/guide.md", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let p4 = extract_pattern_script(&guide_live, "## Pattern 4:");
    let tmp = std::env::temp_dir().join(format!("tincan-p4-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mock_path = tmp.join("world-inspector.html");
    std::fs::write(&mock_path, html_bytes).unwrap();
    let script_p4 = format!("set -eu\n{p4}\n");
    let tmp_p4 = tmp.clone();
    let out_p4 = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p4)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TMPDIR", &tmp_p4)
            .current_dir(&tmp_p4)
            .output()
            .expect("run Pattern 4")
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out_p4.status.success(),
        "Pattern 4 failed (status={}): {}",
        out_p4.status,
        String::from_utf8_lossy(&out_p4.stderr)
    );
    let msgs_after_p4: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let last_msg = msgs_after_p4["messages"].as_array().unwrap().last().unwrap();
    let p4_atts = last_msg["attachments"].as_array().unwrap();
    assert_eq!(p4_atts.len(), 1);
    assert_eq!(p4_atts[0]["filename"], "world-inspector.html");
    assert_eq!(p4_atts[0]["content_type"], "text/html");
    assert_eq!(p4_atts[0]["size"], html_bytes.len());

    // Confirm GET /c/{id}/messages?format=text formats attachment metadata cleanly.
    let msgs_text = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=text", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(msgs_text.contains("Attachment: world-inspector.html ("), "{msgs_text}");
    assert!(msgs_text.contains("text/html"), "{msgs_text}");

    // 10. File count cap (100 files) returns 409 Conflict.
    let full_ch = "m".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &full_ch,
        "Full files room",
        SystemTime::now() + Duration::from_secs(3600),
    )
    .await;
    test_support::set_channel_file_count(&owner, &full_ch, 100).await;
    let over_cap = client
        .post(format!("{}/c/{full_ch}/files?filename=extra.txt", srv.base))
        .body("overflow")
        .send()
        .await
        .unwrap();
    assert_eq!(over_cap.status(), 409);

    // 11. Blob pruning with grace window + keeping blobs referenced by live passes across channel expiry.
    let orphan_blob = uploads
        .upload_channel_blob(b"orphan Reverie shader cache", "application/octet-stream")
        .await
        .unwrap();
    let live_pass_only_sha = uploads
        .upload_channel_blob(b"<html><body>Live pass survives</body></html>", "text/html")
        .await
        .unwrap()
        .sha256;
    let expired_ch = "e".repeat(22);
    let real_now = SystemTime::now();
    test_support::seed_channel_with_expiry(
        &owner,
        &expired_ch,
        "Expiring with live pass",
        real_now + Duration::from_secs(168 * 3600),
    )
    .await;
    test_support::seed_file(
        &owner,
        &expired_ch,
        "f_keep",
        &live_pass_only_sha,
        "survives.html",
        "text/html",
        44,
        real_now,
    )
    .await;
    let surviving_pass = "s".repeat(22);
    test_support::seed_pass_with_expiry(
        &owner,
        &surviving_pass,
        &live_pass_only_sha,
        real_now + Duration::from_secs(175 * 3600),
    )
    .await;
    let expiring_pass = "x".repeat(22);
    test_support::seed_pass_with_expiry(
        &owner,
        &expiring_pass,
        &orphan_blob.sha256,
        real_now + Duration::from_secs(100 * 3600),
    )
    .await;

    // Inside grace window (30s after upload): orphan blob is kept even if unreferenced.
    let grace_live = std::collections::HashSet::from([html_sha.clone(), live_pass_only_sha.clone()]);
    let grace_report = uploads
        .prune_unreferenced_at(&grace_live, 3600, real_now + Duration::from_secs(30))
        .await
        .unwrap();
    assert!(grace_report.deleted.is_empty(), "{grace_report:?}");
    assert!(uploads
        .download_channel_blob(&orphan_blob.sha256)
        .await
        .unwrap()
        .is_some());

    // Advance injected clock past 168h: sweep removes expired channel, its file doc, and expiring_pass,
    // keeps surviving_pass; pruning keeps live_pass_only_sha and deletes orphan_blob!
    let future = real_now + Duration::from_secs(169 * 3600);
    let _ = crate::store::sweep_expired(&owner, future, 50).await.unwrap();
    let live_hashes = crate::store::list_live_blob_hashes(&owner, future)
        .await
        .unwrap();
    assert!(live_hashes.contains(&live_pass_only_sha));
    assert!(!live_hashes.contains(&orphan_blob.sha256));
    let prune_report = uploads
        .prune_unreferenced_at(&live_hashes, 3600, future)
        .await
        .unwrap();
    assert!(
        prune_report
            .deleted
            .contains(&format!("{CHANNEL_BLOB_PREFIX}/{}", orphan_blob.sha256)),
        "{prune_report:?}"
    );
    assert!(uploads
        .download_channel_blob(&orphan_blob.sha256)
        .await
        .unwrap()
        .is_none());
    assert!(uploads
        .download_channel_blob(&live_pass_only_sha)
        .await
        .unwrap()
        .is_some());
}

