use super::*;
use serde_json::Value;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Authenticated,
    #[serde(rename = "needs_2fa")]
    Needs2fa,
    NeedsWebApproval,
    #[default]
    SignedOut,
    Expired,
    Error,
}
impl Auth {
    pub fn label(self) -> &'static str {
        match self {
            Self::Authenticated => "Signed in",
            Self::Needs2fa => "Verification required",
            Self::NeedsWebApproval => "Approve web access",
            Self::SignedOut => "Signed out",
            Self::Expired => "Session expired",
            Self::Error => "Check account",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sync {
    #[default]
    Idle,
    Syncing,
    Paused,
    Error,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub apple_id: Option<String>,
    pub mount_path: String,
    pub selective_exclusions: Vec<String>,
    pub offline_pins: Vec<String>,
    pub battery_saver: bool,
    pub autostart_enabled: bool,
    pub mounted: bool,
    pub auth_state: Auth,
    pub sync_state: Sync,
    pub last_sync_ts: Option<f64>,
    pub last_error: Option<String>,
    pub pending_uploads: u64,
    pub conflicts: Vec<String>,
    pub cache_bytes: u64,
    pub storage_used_bytes: Option<u64>,
    pub storage_total_bytes: Option<u64>,
}
impl Status {
    pub fn mock() -> Self {
        Self {
            apple_id: Some("sam@example.com".into()),
            mount_path: "~/iCloud".into(),
            selective_exclusions: vec![
                "/Archives".into(),
                "/Video/Raw".into(),
                "/Projects/Builds".into(),
            ],
            offline_pins: vec!["/Documents".into(), "/Travel".into()],
            battery_saver: true,
            autostart_enabled: true,
            mounted: true,
            auth_state: Auth::Authenticated,
            sync_state: Sync::Idle,
            last_sync_ts: Some(now() as f64 - 94.),
            last_error: None,
            pending_uploads: 0,
            conflicts: vec!["/Documents/Budget.local-conflict-2026-12-27.numbers".into()],
            cache_bytes: 2_370_000_000,
            storage_used_bytes: Some(42_800_000_000),
            storage_total_bytes: Some(200_000_000_000),
        }
    }
    pub fn health(&self) -> &'static str {
        if !self.mounted {
            return "Unmounted";
        }
        match self.sync_state {
            Sync::Paused => "Paused",
            Sync::Syncing => "Syncing",
            Sync::Error => "Sync error",
            Sync::Idle if self.last_error.is_some() => "Check activity",
            Sync::Idle if self.pending_uploads > 0 => "Pending",
            Sync::Idle if self.auth_state == Auth::Authenticated && self.last_sync_ts.is_some() => {
                "Synced"
            }
            Sync::Idle => "Idle",
        }
    }
    pub fn quota(&self) -> String {
        match (self.storage_used_bytes, self.storage_total_bytes) {
            (Some(u), Some(t)) if t > 0 => {
                format!("{:.1} GB of {:.0} GB used", u as f64 / 1e9, t as f64 / 1e9)
            }
            _ => "Storage unavailable".into(),
        }
    }
}
pub fn legacy_at(file: &Path) -> bool {
    // Deserialize only the presence/value type of the legacy key. Never log YAML.
    #[derive(Deserialize)]
    struct Legacy {
        password: Option<ZeroPassword>,
    }
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct ZeroPassword(String);
    impl Drop for ZeroPassword {
        fn drop(&mut self) {
            use zeroize::Zeroize;
            self.0.zeroize()
        }
    }
    fs::File::open(file)
        .and_then(|f| serde_yaml::from_reader::<_, Legacy>(f).map_err(io::Error::other))
        .ok()
        .and_then(|x| x.password)
        .is_some_and(|p| !p.0.is_empty() && p.0 != "your_apple_id_password")
}
pub fn parse(success: bool, bytes: &[u8]) -> Result<Value> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid icloudctl JSON")?;
    if !data.is_object() {
        return Err("Invalid icloudctl response".into());
    }
    if !success || data["ok"] == false {
        let error = data["error"]
            .as_str()
            .filter(|e| e.len() < 90 && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or("command_failed");
        return Err(format!("iCloud Drive · {}", error.replace('_', " ")));
    }
    Ok(data)
}
pub async fn call(args: &[String], password: Option<&str>) -> Result<Value> {
    let cli = home().join(".local/bin/icloudctl");
    let mut cmd = Command::new(if cli.is_file() {
        cli
    } else {
        "icloudctl".into()
    });
    cmd.args(args).arg("--json");
    let secs = match args.first().map(String::as_str) {
        Some("status" | "conflicts") => 5,
        Some("sync") => 915,
        Some("sign-in" | "verify-2fa") => 150,
        _ => 60,
    };
    if password.is_some_and(|p| p.contains(['\n', '\r'])) {
        return Err("Password must be a single line".into());
    }
    let input = password.map(|p| Zeroizing::new(format!("{p}\n")));
    let resp = output(cmd, input.as_ref().map(|s| s.as_bytes()), secs)
        .await
        .map_err(|e| format!("icloudctl · {e}"))?;
    parse(resp.status.success(), &resp.stdout)
}
pub async fn status() -> Result<Status> {
    serde_json::from_value(call(&["status".into()], None).await?)
        .map_err(|_| "Incomplete icloudctl status".into())
}
pub async fn conflicts() -> Result<Vec<String>> {
    serde_json::from_value(call(&["conflicts".into()], None).await?["conflicts"].take())
        .map_err(|_| "Missing conflict list".into())
}
pub async fn sign_in(id: &str, password: &str) -> Result<Auth> {
    let result = call(
        &["sign-in".into(), "--apple-id".into(), id.into()],
        Some(password),
    )
    .await?;
    serde_json::from_value(result["auth_state"].clone())
        .map_err(|_| "Missing Drive authentication state".into())
}
pub fn expand(s: &str) -> PathBuf {
    match s.strip_prefix("~/") {
        Some(path) => home().join(path),
        None => PathBuf::from(s),
    }
}
pub fn local_path(mount: &str, path: &str) -> Result<PathBuf> {
    use std::path::Component;
    let relative = Path::new(path.trim_start_matches('/'));
    let base = expand(mount);
    if !base.is_absolute()
        || !path.starts_with('/')
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Invalid Drive path".into());
    }
    Ok(base.join(relative))
}
