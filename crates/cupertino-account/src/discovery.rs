//! Read-only status probes. Never open a vault, Lyra credentials or the FUSE mount.
use super::*;
use crate::registry::{self, UNITS};
use serde_json::Value;
use std::os::unix::fs::FileTypeExt;

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct AppStatus {
    pub installed: bool,
    pub connected: bool,
    pub detail: String,
    pub email: Option<String>,
}
impl AppStatus {
    pub fn matches(&self, account: &Account) -> bool {
        self.connected
            && account.signed_in
            && self
                .email
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&account.apple_id))
    }
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Ecosystem {
    pub apps: BTreeMap<Service, AppStatus>,
    pub units: BTreeMap<String, String>,
    pub drive: Option<drive::Status>,
    pub drive_error: Option<String>,
    pub signer: bool,
}
impl Ecosystem {
    pub fn links(&self, account: &Account) -> BTreeMap<Service, bool> {
        self.apps
            .iter()
            .map(|(&s, a)| (s, a.matches(account)))
            .collect()
    }
    pub fn mock() -> Self {
        let mut e = Self {
            drive: Some(drive::Status::mock()),
            signer: true,
            ..Self::default()
        };
        for (s, detail) in Service::ALL.into_iter().zip([
            "184 items · Unlocked · Browser ready",
            "iMessage · SEP signer available",
            "Playing · 1,284 songs in Library",
            "~/iCloud · 42.8 GB used",
        ]) {
            e.apps.insert(
                s,
                AppStatus {
                    installed: true,
                    connected: true,
                    detail: detail.into(),
                    email: Some("sam@example.com".into()),
                },
            );
        }
        for u in UNITS {
            e.units.insert(u.into(), "active".into());
        }
        e
    }
}
fn email(v: &Value) -> Option<String> {
    ["account_email", "apple_id", "email"]
        .iter()
        .find_map(|k| v[k].as_str())
        .filter(|s| s.contains('@'))
        .map(str::to_owned)
}
fn snapshot(base: &Path, app: &str) -> Value {
    load(
        &base
            .join(".local/state")
            .join(app)
            .join("ecosystem-status.json"),
    )
    .unwrap_or_default()
}
fn passwords(v: Value, vault: bool, browser: bool, active: bool) -> AppStatus {
    let connected = v["signed_in"] == true && v["octagon_enrolled"] == true;
    let vault = if !active {
        "Daemon offline".into()
    } else if v["vault_unlocked"] == true {
        format!("{} items · Unlocked", v["item_count"].as_u64().unwrap_or(0))
    } else if connected {
        "Vault locked".into()
    } else if vault {
        "Vault found".into()
    } else {
        "Set up Keychain".into()
    };
    AppStatus {
        connected,
        email: email(&v),
        detail: format!(
            "{vault} · Browser {}",
            if browser { "ready" } else { "setup" }
        ),
        ..Default::default()
    }
}
fn music(v: Value, credentials: bool) -> AppStatus {
    let connected = v["signed_in"] == true || v["authenticated"] == true;
    if v["playback_ready"].is_boolean() || v["library_ready"].is_boolean() {
        let play = if v["playback_ready"] == true {
            "Playback ready"
        } else {
            "Playback setup"
        };
        let library = if v["library_ready"] == true {
            "Library ready"
        } else {
            "Library setup"
        };
        return AppStatus {
            connected,
            email: email(&v),
            detail: format!("{play} · {library}"),
            ..Default::default()
        };
    }
    let play = if v["playing"] == true || v["is_playing"] == true {
        "Playing"
    } else {
        v["playback_state"].as_str().unwrap_or(if connected {
            "Authorized"
        } else if credentials {
            "Credentials found"
        } else {
            "Sign in to Lyra"
        })
    };
    let count = [
        "library_count",
        "library_songs",
        "library_tracks",
        "library_song_count",
    ]
    .iter()
    .find_map(|k| v[k].as_u64());
    AppStatus {
        connected,
        email: email(&v),
        detail: count.map_or_else(|| play.to_string(), |n| format!("{play} · {n} songs")),
        ..Default::default()
    }
}
fn messages(v: Value, arch: &str, signer: bool, state: bool, active: bool) -> AppStatus {
    let hardware = match (arch, signer) {
        ("aarch64", true) => "SEP signer present",
        ("aarch64", false) => "SEP signer missing",
        (_, true) => "BAA socket · no local SEP",
        _ => "No local SEP",
    };
    let mode = if active {
        "Daemon active"
    } else if state {
        "State found · offline"
    } else {
        "Set up iMessage"
    };
    AppStatus {
        connected: v["signed_in"] == true && v["registered"] == true,
        detail: format!("{mode} · {hardware}"),
        email: email(&v),
        ..Default::default()
    }
}
pub async fn discover() -> Ecosystem {
    let home = home();
    let (drive, a, p, i, m, c) = tokio::join!(
        drive::status(),
        registry::systemctl(UNITS[0], "is-active"),
        registry::systemctl(UNITS[1], "is-active"),
        registry::systemctl(UNITS[2], "is-active"),
        registry::systemctl(UNITS[3], "is-active"),
        registry::systemctl(UNITS[4], "is-active")
    );
    let units: BTreeMap<_, _> = UNITS
        .into_iter()
        .zip([a, p, i, m, c])
        .map(|(key, out)| (key.to_string(), out.unwrap_or_else(|_| "unknown".into())))
        .collect();
    let signer =
        fs::metadata("/run/aurora-baa-signer/sock").is_ok_and(|m| m.file_type().is_socket());
    let browser = [
        ".config/google-chrome/NativeMessagingHosts",
        ".config/chromium/NativeMessagingHosts",
        ".mozilla/native-messaging-hosts",
        ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
        ".zen/native-messaging-hosts",
    ]
    .iter()
    .any(|p| {
        home.join(p)
            .join("org.aurorasilicon.passwords.json")
            .is_file()
    });
    let vault = home.join(".config/icp").is_dir() || home.join(".local/share/passwords").is_dir();
    let msg_state = [".local/state", ".local/share", ".config"]
        .iter()
        .any(|p| home.join(p).join("enclave-messages").is_dir());
    let mut apps = BTreeMap::new();
    apps.insert(
        Service::Passwords,
        passwords(
            snapshot(&home, "passwords"),
            vault,
            browser,
            units[UNITS[1]] == "active",
        ),
    );
    apps.insert(
        Service::Messages,
        messages(
            snapshot(&home, "enclave-messages"),
            std::env::consts::ARCH,
            signer,
            msg_state,
            units[UNITS[3]] == "active",
        ),
    );
    apps.insert(
        Service::Music,
        music(
            snapshot(&home, "lyra"),
            home.join(".config/lyra/credentials.json").is_file(),
        ),
    );
    let mut status = AppStatus::default();
    match &drive {
        Ok(d) => {
            let path = d
                .mount_path
                .strip_prefix(&*home.to_string_lossy())
                .map(|s| format!("~{s}"))
                .unwrap_or_else(|| d.mount_path.clone());
            status.email = d.apple_id.clone();
            status.connected = d.auth_state == drive::Auth::Authenticated;
            status.detail = format!(
                "{path} · {}",
                d.storage_used_bytes.map_or_else(
                    || d.auth_state.label().into(),
                    |n| format!("{:.1} GB used", n as f64 / 1e9)
                )
            );
        }
        Err(e) => status.detail = e.clone(),
    }
    apps.insert(Service::Drive, status);
    for (&service, app) in &mut apps {
        app.installed = registry::binary(&home, service).is_some()
    }
    Ecosystem {
        apps,
        units,
        signer,
        drive_error: drive.as_ref().err().cloned(),
        drive: drive.ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn credentials_and_vault_do_not_imply_login() {
        assert!(!passwords(Value::Null, true, true, true).connected);
        assert!(!music(Value::Null, true).connected);
        assert!(!messages(Value::Null, "x86_64", true, true, true).connected);
    }
    #[test]
    fn account_identity_must_match() {
        let mut p = passwords(
            json!({"signed_in":true,"vault_unlocked":true,"octagon_enrolled":true,"item_count":12,"account_email":"Sam@example.com"}),
            true,
            true,
            true,
        );
        assert!(p.detail.contains("12 items"));
        assert!(p.matches(&Account::mock()));
        p.email = Some("other@example.com".into());
        assert!(!p.matches(&Account::mock()));
        p.email = None;
        assert!(!p.matches(&Account::mock()))
    }
    #[test]
    fn signer_is_not_local_sep_on_x86() {
        assert!(
            messages(Value::Null, "x86_64", true, true, true)
                .detail
                .contains("no local SEP")
        );
        assert!(
            messages(Value::Null, "aarch64", true, true, true)
                .detail
                .contains("signer present")
        );
        assert!(
            messages(Value::Null, "aarch64", false, true, false)
                .detail
                .contains("missing")
        );
    }
    #[test]
    fn lyra_readiness_is_independent() {
        let m = music(
            json!({"signed_in":true,"playback_ready":true,"library_ready":false,"account_hint":null,"storefront":"ca"}),
            false,
        );
        assert!(m.connected);
        assert!(!m.matches(&Account::mock()));
        assert_eq!(m.detail, "Playback ready · Library setup")
    }
}
