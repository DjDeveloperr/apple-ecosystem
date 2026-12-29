use cupertino_account::{
    Account, Result,
    drive::{self, Auth, Status, Sync},
    home, now, registry,
    ui::Input,
};
use std::{path::Path, time::Duration};

pub enum Job {
    Refresh,
    Command(Vec<String>),
    Login(Input),
    Open(String, bool),
}
impl Job {
    pub fn command(name: &str) -> Self {
        Self::Command(vec![name.into()])
    }
    pub fn config(flag: &str, value: impl ToString) -> Self {
        Self::Command(vec![
            "config".into(),
            "set".into(),
            flag.into(),
            value.to_string(),
        ])
    }
    pub fn is_refresh(&self) -> bool {
        matches!(self, Self::Refresh)
    }
}
pub fn path(raw: &str) -> Result<String> {
    let raw = raw.trim();
    if raw.chars().any(char::is_control)
        || !raw.starts_with('/')
        || raw.split('/').any(|s| s == ".." || s == ".")
    {
        return Err("Enter a Drive path such as /Documents".into());
    }
    let path = raw.trim_end_matches('/');
    if path.is_empty() {
        return Err("Choose a folder inside Drive".into());
    }
    Ok(path.to_owned())
}
pub fn exclusions(old: &[String], value: &str, add: bool) -> Result<Job> {
    let entry = path(value)?;
    let mut args = vec!["config".into(), "set".into()];
    for item in old
        .iter()
        .filter(|s| **s != entry)
        .chain(add.then_some(&entry))
    {
        args.extend(["--exclude".into(), item.clone()]);
    }
    if args.len() == 2 {
        args.push("--clear-exclusions".into())
    }
    Ok(Job::Command(args))
}
pub struct Snapshot {
    pub status: Status,
    pub legacy: bool,
    pub account: String,
    pub message: String,
}
async fn execute(job: Job, current: &Status) -> Result<String> {
    match job {
        Job::Refresh => Ok(String::new()),
        Job::Open(path, inspect) => {
            if !current.mounted {
                return Err("Mount Drive first".into());
            }
            let file = drive::local_path(&current.mount_path, &path)?;
            registry::folder(if inspect {
                file.parent().unwrap_or(&file)
            } else {
                &file
            })
        }
        Job::Login(Input::Credentials(id, password)) => drive::sign_in(&id, &password)
            .await
            .map(|state| state.label().into()),
        Job::Login(Input::Code(code)) => {
            drive::call(&["verify-2fa".into(), "--code".into(), code], None).await?;
            Ok("Verification submitted".into())
        }
        Job::Command(args) => {
            let result = drive::call(&args, None).await?;
            Ok(match args[0].as_str() {
                "sync" => format!(
                    "{} uploaded · {} refreshed",
                    result["uploaded"], result["refreshed"]
                ),
                "clear-cache" => format!(
                    "{} bytes freed · Pins and pending files are protected",
                    result["freed_bytes"]
                ),
                "migrate-credentials" => match result["credential_stored"].as_bool() {
                    Some(true) => "Credential stored in Secret Service".into(),
                    Some(false) => "Legacy password removed. Sign in again if needed.".into(),
                    None => "No legacy password found".into(),
                },
                "start" | "restart" => "Mount requested".into(),
                "stop" => "Unmount requested".into(),
                "sign-out" if result["credential_cleared"] == false => {
                    "Signed out locally. Could not clear the keyring entry.".into()
                }
                "sign-out" => "Signed out of Drive".into(),
                "pause" => "Sync paused".into(),
                "resume" => "Sync resumed".into(),
                _ => "Settings updated".into(),
            })
        }
    }
}
pub async fn live(job: Job, current: Status) -> Result<Snapshot> {
    let starting =
        matches!(&job,Job::Command(args) if matches!(args[0].as_str(),"start"|"restart"));
    let mut message = execute(job, &current).await?;
    let mut status = drive::status().await?;
    // systemd can acknowledge a start before FUSE is ready. Never poll at rest.
    if starting {
        for delay in [1, 2, 4] {
            if status.mounted {
                break;
            }
            tokio::time::sleep(Duration::from_secs(delay)).await;
            status = drive::status().await?;
        }
        if !status.mounted {
            message = "Waiting for the mount. Refresh again or check Activity.".into()
        }
    }
    match drive::conflicts().await {
        Ok(paths) => status.conflicts = paths,
        Err(_) => message.push_str(" · Using conflicts from the status snapshot"),
    }
    let legacy = drive::legacy_at(&home().join(".config/icloud-linux/config.yaml"));
    let account = Account::read();
    Ok(Snapshot {
        status,
        legacy,
        account: if account.signed_in {
            account.apple_id
        } else {
            String::new()
        },
        message,
    })
}
pub fn simulate(job: Job, mut d: Status, mut legacy: bool) -> Result<Snapshot> {
    match job {
        Job::Refresh | Job::Open(..) => (),
        Job::Login(Input::Credentials(id, _)) => {
            d.apple_id = Some(id);
            d.auth_state = Auth::Needs2fa
        }
        Job::Login(Input::Code(_)) => d.auth_state = Auth::Authenticated,
        Job::Command(args) => match args[0].as_str() {
            "start" | "restart" => d.mounted = true,
            "stop" => d.mounted = false,
            "pause" => d.sync_state = Sync::Paused,
            "resume" => d.sync_state = Sync::Idle,
            "sign-out" => {
                if d.mounted {
                    return Err("Unmount Drive first".into());
                }
                d.apple_id = None;
                d.auth_state = Auth::SignedOut
            }
            "sync" => {
                if !d.mounted || d.sync_state == Sync::Paused {
                    return Err("Mount Drive and resume sync first".into());
                }
                d.last_sync_ts = Some(now() as f64);
                d.pending_uploads = 0
            }
            "clear-cache" => d.cache_bytes = 0,
            "migrate-credentials" => legacy = false,
            "config" => match args[2].as_str() {
                "--mount-path" => {
                    if d.mounted {
                        return Err("Unmount Drive before changing the path".into());
                    }
                    d.mount_path = args[3].clone()
                }
                "--battery-saver" => d.battery_saver = args[3] == "true",
                "--autostart" => d.autostart_enabled = args[3] == "true",
                "--exclude" | "--clear-exclusions" => {
                    d.selective_exclusions = args[3..].iter().step_by(2).cloned().collect()
                }
                "--pin" => {
                    if d.selective_exclusions
                        .iter()
                        .any(|p| Path::new(&args[3]).starts_with(p))
                    {
                        return Err("Remove the exclusion before pinning".into());
                    }
                    if !d.offline_pins.contains(&args[3]) {
                        d.offline_pins.push(args[3].clone())
                    }
                }
                "--unpin" => d.offline_pins.retain(|p| p != &args[3]),
                _ => return Err("Unknown setting".into()),
            },
            _ => return Err("Unknown command".into()),
        },
    }
    Ok(Snapshot {
        status: d,
        legacy,
        account: "sam@example.com".into(),
        message: "Preview · No changes to your files".into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn apply(d: Status, job: Job) -> Status {
        simulate(job, d, false).unwrap().status
    }
    #[test]
    fn mock_fixture() {
        let d = Status::mock();
        assert!(d.mounted);
        assert_eq!(d.health(), "Synced");
        assert_eq!(d.mount_path, "~/iCloud");
        assert_eq!(d.selective_exclusions.len(), 3);
        assert_eq!(d.offline_pins.len(), 2);
        assert_eq!(d.conflicts.len(), 1);
        assert_eq!(d.quota(), "42.8 GB of 200 GB used")
    }
    #[test]
    fn pause_resume_and_sync() {
        let d = apply(Status::mock(), Job::command("pause"));
        assert_eq!(d.health(), "Paused");
        assert!(simulate(Job::command("sync"), d.clone(), false).is_err());
        let d = apply(d, Job::command("resume"));
        assert_eq!(d.health(), "Synced");
        let d = apply(d, Job::command("sync"));
        assert_eq!(d.pending_uploads, 0)
    }
    #[test]
    fn stopped_before_signout_or_move() {
        assert!(simulate(Job::command("sign-out"), Status::mock(), false).is_err());
        assert!(
            simulate(
                Job::config("--mount-path", "/elsewhere"),
                Status::mock(),
                false
            )
            .is_err()
        );
        let d = apply(Status::mock(), Job::command("stop"));
        let d = apply(d, Job::config("--mount-path", "/elsewhere"));
        assert_eq!(d.mount_path, "/elsewhere");
        let d = apply(d, Job::command("sign-out"));
        assert_eq!(d.auth_state, Auth::SignedOut)
    }
    #[test]
    fn exclusion_list_replaced_and_cleared() {
        let mut d = Status::default();
        for item in ["/One/", "/Two", "/Two"] {
            let job = exclusions(&d.selective_exclusions, item, true).unwrap();
            d = apply(d, job)
        }
        assert_eq!(d.selective_exclusions, ["/One", "/Two"]);
        for item in ["/One", "/Two"] {
            let job = exclusions(&d.selective_exclusions, item, false).unwrap();
            d = apply(d, job)
        }
        assert!(d.selective_exclusions.is_empty());
        assert!(
            matches!(exclusions(&["/One".into()],"/One",false),Ok(Job::Command(args)) if args==["config","set","--clear-exclusions"])
        );
    }
    #[test]
    fn pins_are_incremental_and_survive_cache_clear() {
        let d = apply(Status::mock(), Job::config("--pin", "/New"));
        assert_eq!(d.offline_pins.len(), 3);
        assert!(simulate(Job::config("--pin", "/Archives/Hidden"), d.clone(), false).is_err());
        let d = apply(d, Job::command("clear-cache"));
        assert_eq!(d.offline_pins.len(), 3);
        assert_eq!(d.conflicts.len(), 1);
        let d = apply(d, Job::config("--unpin", "/New"));
        assert_eq!(d.offline_pins.len(), 2)
    }
    #[test]
    fn reject_invalid_paths() {
        for entry in ["/", "", "relative", "/bad/../entry", "/a\nb"] {
            assert!(path(entry).is_err())
        }
        assert_eq!(path(" /Valid Folder/ ").unwrap(), "/Valid Folder")
    }
    #[test]
    fn mock_two_factor() {
        let d = apply(
            Status::default(),
            Job::Login(Input::Credentials(
                "id@example.com".into(),
                String::from("fixture").into(),
            )),
        );
        assert_eq!(d.auth_state, Auth::Needs2fa);
        assert_eq!(
            apply(d, Job::Login(Input::Code("012345".into()))).auth_state,
            Auth::Authenticated
        )
    }
}
