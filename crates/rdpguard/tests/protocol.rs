//! The request shapes ui/app.js sends must deserialize into the core protocol.
//! Run unelevated with `RDPGUARD_NO_ELEVATE=1 cargo test -p rdpguard` (see build.rs).

use rdpguard_core::ipc::Request;

/// Every request shape ui/app.js builds must deserialize into the core protocol.
#[test]
fn frontend_request_shapes_parse() {
    let shapes = [
        r#"{"cmd":"Status"}"#,
        r#"{"cmd":"Open","args":{"scope":"WhiteList","minutes":30,"start":null}}"#,
        r#"{"cmd":"Open","args":{"scope":"RemoteSystems","minutes":1,"start":"2026-12-17T12:34:00.000Z"}}"#,
        r#"{"cmd":"SkipCountdown"}"#,
        r#"{"cmd":"CancelTask","args":{"id":"0123abcd"}}"#,
        r#"{"cmd":"Lockdown"}"#,
        r#"{"cmd":"ApplyDefaultNow"}"#,
        r#"{"cmd":"GetLists"}"#,
        r#"{"cmd":"SetWhiteList","args":[{"Address":"1.2.3.4","Name":"x","IsOpen":false}]}"#,
        r#"{"cmd":"SetAlwaysOn","args":[{"Address":"1.2.3.4","Name":"","IsOpen":true}]}"#,
        r#"{"cmd":"GetSettings"}"#,
        r#"{"cmd":"SetSettings","args":{"Language":"en","DefaultState":"CloseRdp","SuppressInternetWarning":true,
            "LocalNetworkRange":"10.0.0.0/8",
            "BruteForce":{"enabled":true,"threshold":5,"window_minutes":10,"ban_minutes":0},
            "Telegram":{"enabled":false,"bot_token":"","allowed_chat_ids":[-1001234567890,42],
                        "notify_sessions":true,"notify_bans":false}}}"#,
        r#"{"cmd":"Diagnostics"}"#,
        r#"{"cmd":"Sessions"}"#,
        r#"{"cmd":"Kick","args":{"id":2,"logoff":true}}"#,
        r#"{"cmd":"Bans"}"#,
        r#"{"cmd":"Ban","args":{"ip":"203.0.113.7"}}"#,
        r#"{"cmd":"Unban","args":{"ip":"203.0.113.7"}}"#,
        r#"{"cmd":"Logs","args":{"lines":300}}"#,
    ];
    for s in shapes {
        serde_json::from_str::<Request>(s).unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

#[test]
fn settings_fields_round_trip_from_ui() {
    let json = r#"{"cmd":"SetSettings","args":{"Language":"en","BruteForce":{"enabled":false,"threshold":9,"window_minutes":3,"ban_minutes":0},"Telegram":{"allowed_chat_ids":[7]}}}"#;
    let Request::SetSettings(s) = serde_json::from_str(json).unwrap() else { panic!("wrong variant") };
    assert_eq!(s.language, "en");
    assert!(!s.brute_force.enabled);
    assert_eq!(s.brute_force.threshold, 9);
    assert_eq!(s.telegram.allowed_chat_ids, vec![7]);
}
