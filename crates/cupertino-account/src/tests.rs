use super::*;
use crate::drive::{Auth, Status, Sync};
use cupertino_kit::{Appearance, WindowActivity as W};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
#[test]
fn status_fixture_preserves_fractional_time_and_extensions() {
    let bytes = include_bytes!("../tests/fixtures/status.json");
    let d: Status = serde_json::from_value(drive::parse(true, bytes).unwrap()).unwrap();
    assert_eq!(d.last_sync_ts, Some(1751920203.25));
    assert_eq!(d.auth_state, Auth::Authenticated);
    assert_eq!(d.sync_state, Sync::Idle);
    assert_eq!(d.health(), "Synced");
    assert_eq!(d.quota(), "42.8 GB of 200 GB used");
    assert_eq!(d.selective_exclusions.len(), 3);
    assert_eq!(d.offline_pins.len(), 2);
}
#[test]
fn partial_and_null_status() {
    let mut v: Value =
        serde_json::from_slice(include_bytes!("../tests/fixtures/status.json")).unwrap();
    v["last_sync_ts"] = Value::Null;
    v["storage_total_bytes"] = Value::Null;
    v["last_error"] = json!("cache_unavailable");
    v["auth_state"] = json!("needs_2fa");
    let d: Status = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(d.auth_state, Auth::Needs2fa);
    assert_eq!(d.health(), "Check activity");
    assert_eq!(d.quota(), "Storage unavailable");
    v.as_object_mut().unwrap().remove("mounted");
    assert!(serde_json::from_value::<Status>(v).is_err());
}
#[test]
fn parse_cli_failures_even_on_nonzero_exit() {
    assert!(
        drive::parse(
            false,
            br#"{"ok":false,"error":"stop_service_first","other":"private"}"#
        )
        .unwrap_err()
        .ends_with("stop service first")
    );
    assert!(drive::parse(true, br#"{"ok":false,"error":"expired"}"#).is_err());
    assert!(
        !drive::parse(false, b"private malformed")
            .unwrap_err()
            .contains("private")
    );
    assert!(drive::parse(true, br#"{"ok":true,"auth_state":"needs_2fa"}"#).is_ok());
    assert!(drive::parse(true, b"[]").is_err());
}
#[test]
fn mount_paths_are_confined_lexically() {
    assert_eq!(
        drive::local_path("/sandbox", "/dir/one").unwrap(),
        Path::new("/sandbox/dir/one")
    );
    for file in ["relative", "/../outside", "//foo/../../bad"] {
        assert!(drive::local_path("/sandbox", file).is_err())
    }
}
#[test]
fn legacy_detection_ignores_comments_and_template() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("config.yaml");
    for (text, present) in [
        ("# password: old", false),
        ("password: your_apple_id_password", false),
        ("password: null", false),
        ("password: 'local-test'", true),
    ] {
        fs::write(&f, text).unwrap();
        assert_eq!(drive::legacy_at(&f), present)
    }
}
#[test]
fn summary_allowlist_and_private_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("private/account.json");
    save(&f, &Account::mock()).unwrap();
    let value: Value = load(&f).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 6);
    for k in [
        "apple_id",
        "display_name",
        "dsid",
        "updated_unix",
        "signed_in",
        "service_links",
    ] {
        assert!(value.get(k).is_some())
    }
    assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        f.parent().unwrap().metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    let prefs = Preferences {
        appearance: Appearance::Light,
        reduced_transparency: true,
        ..Default::default()
    };
    save(&f, &prefs).unwrap();
    assert_eq!(load(&f), Some(prefs))
}
#[test]
fn activity_and_power_defaults() {
    let mut c = ui::Chrome::new(true);
    assert!(c.prefs.low_power);
    c.focus(false);
    assert_eq!(c.activity, W::Unfocused);
    c.visible(false);
    c.focus(true);
    assert_eq!(c.activity, W::Hidden);
    assert!(cupertino_kit::throttled_wait(c.activity, Duration::ZERO).is_none());
    c.visible(true);
    assert_eq!(c.activity, W::Focused)
}
#[test]
fn codes_preserve_leading_zero() {
    assert!(ipc::valid_code("012345"));
    for bad in ["", "12345", "1234567", " 12345", "１２３４５６"] {
        assert!(!ipc::valid_code(bad))
    }
}
#[test]
fn ipc_round_trip() {
    for value in [
        json!("GetStatus"),
        json!("SignOut"),
        json!("Resend2fa"),
        json!("DiscoverEcosystem"),
        json!("RefreshHealth"),
        json!({"Submit2fa":{"code":"012345"}}),
        json!({"BeginSignIn":{"apple_id":"example@invalid","password":"fake"}}),
        json!({"ProvisionService":{"service":"Music"}}),
    ] {
        let req: ipc::Request = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(req).unwrap(), value)
    }
}
#[test]
fn timeout_is_bounded() {
    run(async {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("10");
        assert!(
            output(cmd, None, 0)
                .await
                .unwrap_err()
                .contains("timed out")
        )
    })
}
