//! Unit tests for error predicates, encoding, RFC 3339 timestamps, ranges, and retry backoff.

use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Map};

use crate::{
    from_firestore_value, parse_rfc3339_unix, pct_encode, pct_encode_path, rfc3339_utc,
    to_firestore_timestamp, to_firestore_value, ByteRange, ContentRange, Error, RetryPolicy,
};

#[test]
fn error_predicates_match_conflict_forbidden_and_not_found() {
    assert!(Error::Said(409, "ABORTED".into()).lost());
    assert!(Error::Said(412, "FAILED_PRECONDITION".into()).lost());
    assert!(Error::Said(400, "ALREADY_EXISTS".into()).lost());
    assert!(!Error::Said(403, "ABORTED".into()).lost());
    assert!(!Error::Said(409, "CONFLICT".into()).lost());
    assert!(Error::Said(403, "denied".into()).is_forbidden());
    assert!(Error::Said(404, "missing".into()).is_not_found());
    assert!(Error::Said(416, "range".into()).is_range_not_satisfiable());
    assert!(!Error::Unreached("timeout".into()).lost());

    let from_said: Error = google::Error::Said(409, "ABORTED".into()).into();
    assert!(from_said.lost());
    assert!(matches!(from_said, Error::Said(409, _)));

    let from_range: Error = google::Error::Said(416, "range".into()).into();
    assert!(from_range.is_range_not_satisfiable());

    let from_unreached: Error = google::Error::Unreached("timed out".into()).into();
    assert!(!from_unreached.lost());
    assert!(matches!(from_unreached, Error::Unreached(ref msg) if msg == "timed out"));
}

#[test]
fn percent_encoding_preserves_slashes_in_object_paths() {
    assert_eq!(pct_encode("a b/c?d"), "a%20b%2Fc%3Fd");
    assert_eq!(
        pct_encode_path("/bench/a b/model.glb"),
        "bench/a%20b/model.glb"
    );
}

#[test]
fn rfc3339_utc_and_parse_roundtrip_and_reject_invalid() {
    let ts = 1_795_000_123;
    let formatted = rfc3339_utc(ts);
    assert_eq!(formatted, "2026-11-18T11:08:43Z");
    assert_eq!(parse_rfc3339_unix(&formatted), Some(ts));
    assert_eq!(
        parse_rfc3339_unix("2026-11-18T11:08:43.456+00:00"),
        Some(ts)
    );
    assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        parse_rfc3339_unix("2024-02-29T00:00:00Z"),
        Some(1_709_164_800)
    );
    assert_eq!(
        parse_rfc3339_unix("9999-12-31T23:59:59Z"),
        Some(253_402_300_799)
    );
    for invalid in [
        "999999999999-01-01T00:00:00Z",
        "10000-01-01T00:00:00Z",
        "1969-12-31T23:59:59Z",
        "+2026-01-01T00:00:00Z",
        "2026-1-01T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-02-31T00:00:00Z",
        "2026-02-29T00:00:00Z",
        "2100-02-29T00:00:00Z",
        "2026-04-31T00:00:00Z",
        "2026-01-01T00:00:00.abcZ",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00.123.456Z",
        "not-a-timestamp",
    ] {
        assert_eq!(parse_rfc3339_unix(invalid), None, "timestamp {invalid:?}");
    }
}

#[test]
fn firestore_value_roundtrips_primitives_arrays_and_maps() {
    let mut nested = Map::new();
    nested.insert("count".into(), json!(42));
    nested.insert("ratio".into(), json!(1.5));
    nested.insert("tags".into(), json!(["a", "b"]));
    nested.insert("ok".into(), json!(true));
    nested.insert("none".into(), serde_json::Value::Null);

    let orig = serde_json::Value::Object(nested);
    let encoded = to_firestore_value(&orig);
    let decoded = from_firestore_value(&encoded);
    assert_eq!(decoded, orig);
}

#[test]
fn firestore_double_value_decodes_whole_numbers_as_floats_and_keeps_special_strings() {
    for (raw, expected) in [
        (r#"{"doubleValue":0}"#, 0.0_f64),
        (r#"{"doubleValue":5}"#, 5.0_f64),
        (r#"{"doubleValue":-5}"#, -5.0_f64),
        (r#"{"doubleValue":-0.0}"#, -0.0_f64),
        (r#"{"doubleValue":1.5}"#, 1.5_f64),
    ] {
        let input: serde_json::Value = serde_json::from_str(raw).unwrap();
        let decoded = from_firestore_value(&input);
        assert!(decoded.is_f64(), "{raw} decoded as {decoded:?}");
        assert_eq!(decoded.as_i64(), None, "{raw} decoded as {decoded:?}");
        assert_eq!(decoded.as_u64(), None, "{raw} decoded as {decoded:?}");
        let got = decoded.as_f64().unwrap();
        assert_eq!(got.to_bits(), expected.to_bits(), "{raw}");

        let roundtripped = to_firestore_value(&decoded);
        let rt_double = roundtripped
            .get("doubleValue")
            .unwrap_or_else(|| panic!("{raw} round-tripped to {roundtripped}"));
        assert!(rt_double.is_f64(), "{raw} round-tripped to {roundtripped}");
        assert_eq!(
            rt_double.as_f64().unwrap().to_bits(),
            expected.to_bits(),
            "{raw}"
        );
    }

    for special in ["NaN", "Infinity", "-Infinity"] {
        let input = json!({ "doubleValue": special });
        assert_eq!(from_firestore_value(&input), json!(special));
    }
}

#[test]
fn firestore_timestamps_encode_to_the_microsecond_and_refuse_what_firestore_has_not() {
    let at = |secs, nanos| UNIX_EPOCH + Duration::new(secs, nanos);
    for (when, said) in [
        (UNIX_EPOCH, "1970-01-01T00:00:00Z"),
        (at(1_795_000_123, 0), "2026-11-18T11:08:43Z"),
        (at(1_795_000_123, 999), "2026-11-18T11:08:43Z"),
        (at(1_795_000_123, 4_005_999), "2026-11-18T11:08:43.004005Z"),
        (at(253_402_300_799, 0), "9999-12-31T23:59:59Z"),
    ] {
        let value = to_firestore_timestamp(when).unwrap();
        assert_eq!(value, json!({ "timestampValue": said }));
        assert_eq!(from_firestore_value(&value), json!(said));
    }
    assert!(to_firestore_timestamp(UNIX_EPOCH - Duration::from_secs(1)).is_err());
    assert!(to_firestore_timestamp(at(253_402_300_800, 0)).is_err());
    // A map of a caller's JSON in a timestamp's wire shape is a map.
    assert_eq!(
        to_firestore_value(&json!({ "timestampValue": "2026-11-18T11:08:43Z" })),
        json!({ "mapValue": { "fields": { "timestampValue": { "stringValue": "2026-11-18T11:08:43Z" } } } })
    );
}

#[test]
fn byte_range_and_content_range_parsing() {
    assert_eq!(
        ByteRange::inclusive(0, 99).to_header_value().unwrap(),
        "bytes=0-99"
    );
    assert_eq!(
        ByteRange::offset_len(10, 20)
            .unwrap()
            .to_header_value()
            .unwrap(),
        "bytes=10-29"
    );
    assert!(ByteRange::offset_len(0, 0).is_err());
    assert!(ByteRange::inclusive(10, 5).to_header_value().is_err());
    assert_eq!(ByteRange::from(42).to_header_value().unwrap(), "bytes=42-");
    assert_eq!(
        ByteRange::suffix(512).to_header_value().unwrap(),
        "bytes=-512"
    );
    assert!(ByteRange::suffix(0).to_header_value().is_err());

    assert_eq!(
        ContentRange::parse("bytes 0-99/1000"),
        Some(ContentRange {
            start: Some(0),
            end: Some(99),
            total_size: Some(1000),
        })
    );
    assert_eq!(
        ContentRange::parse("Bytes 10-19/*"),
        Some(ContentRange {
            start: Some(10),
            end: Some(19),
            total_size: None,
        })
    );
    assert_eq!(
        ContentRange::parse("bytes */2048"),
        Some(ContentRange {
            start: None,
            end: None,
            total_size: Some(2048),
        })
    );
    assert_eq!(ContentRange::parse("bytes 10-5/100"), None);
    assert_eq!(ContentRange::parse("items 0-5/100"), None);
}

#[test]
fn retry_policy_backoff_is_bounded_and_respects_retry_after() {
    let policy = RetryPolicy::new(4, Duration::from_millis(20), Duration::from_millis(50))
        .with_jitter(false);
    assert_eq!(policy.delay_for(0, None), Duration::from_millis(20));
    assert_eq!(policy.delay_for(1, None), Duration::from_millis(40));
    assert_eq!(policy.delay_for(2, None), Duration::from_millis(50));
    assert_eq!(
        policy.delay_for(0, Some(Duration::from_secs(60))),
        Duration::from_millis(50)
    );

    let jittered = RetryPolicy::new(4, Duration::from_millis(20), Duration::from_millis(100));
    for _ in 0..16 {
        let d = jittered.delay_for(1, None);
        assert!(d >= Duration::from_millis(20) && d <= Duration::from_millis(40));
    }
}
