use super::*;
use std::os::unix::fs::PermissionsExt;

pub const UNITS: [&str; 5] = [
    "anisette-rs.service",
    "icp-orion-daemon.service",
    "icloud.service",
    "enclave-messages.service",
    "apple-accountd.service",
];
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}
fn executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
pub fn binary(base: &Path, service: Service) -> Option<PathBuf> {
    let names: &[&str] = match service {
        Service::Passwords => &["passwords"],
        Service::Messages => &["enclave-messages-cupertino", "enclave-messages"],
        Service::Music => &["lyra-desktop"],
        Service::Drive => &["icloud-drive"],
    };
    let mut dirs = vec![base.join(".local/bin")];
    if service == Service::Messages {
        for profile in ["release", "debug"] {
            dirs.push(root().join("enclave-messages/target").join(profile))
        }
    }
    if service == Service::Drive
        && let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.into())
    }
    dirs.into_iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|p| executable(p))
        .or_else(|| {
            (service == Service::Music)
                .then(|| base.join(".local/lib/lyra/lyra"))
                .filter(|p| executable(p))
        })
}
fn launch(mut cmd: std::process::Command) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not launch: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
pub fn open(service: Service, setup: bool) -> Result<String> {
    let mut cmd =
        std::process::Command::new(binary(&home(), service).ok_or("Install the app first")?);
    if setup && service == Service::Drive {
        cmd.arg("--account");
    }
    launch(cmd)?;
    Ok(if setup {
        service.step().into()
    } else {
        format!("Opened {}", service.name())
    })
}
pub fn folder(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err("Missing absolute folder path".into());
    }
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(path);
    launch(cmd)?;
    Ok(format!("Opening {}", path.display()))
}
pub async fn systemctl(unit: &str, action: &str) -> Result<String> {
    if !UNITS.contains(&unit) || !["start", "stop", "is-active"].contains(&action) {
        return Err("Unknown service action".into());
    }
    let mut cmd = Command::new("systemctl");
    cmd.args(["--user", action, unit]);
    let out = output(cmd, None, if action == "is-active" { 3 } else { 45 }).await?;
    if action == "is-active" {
        let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        return Ok(if state.is_empty() {
            "unknown".into()
        } else {
            state
        });
    }
    if !out.status.success() {
        return Err(format!(
            "Could not {action} {unit} · check the user journal"
        ));
    }
    Ok(format!("{unit} · {action} request completed"))
}
pub async fn install(service: Service) -> Result<String> {
    let source = root();
    let mut cmd = match service {
        Service::Passwords => Command::new(source.join("Passwords/packaging/install.sh")),
        Service::Music => {
            let path = std::env::var_os("LYRA_SOURCE")
                .map(PathBuf::from)
                .unwrap_or_else(|| source.join("lyra"));
            if !path.join("install.sh").is_file() {
                let mut cmd = std::process::Command::new("xdg-open");
                cmd.arg("https://github.com/vekhyat/lyra/releases/latest");
                launch(cmd)?;
                return Ok("Opened Lyra releases. Set LYRA_SOURCE to a local checkout for automatic installation.".into());
            }
            let mut cmd = Command::new("bash");
            cmd.arg(path.join("install.sh"));
            cmd
        }
        Service::Messages | Service::Drive => {
            let (path, bin) = if service == Service::Messages {
                (
                    "enclave-messages/crates/messages-cupertino",
                    "enclave-messages-cupertino",
                )
            } else {
                ("apple-ecosystem/crates/icloud-drive", "icloud-drive")
            };
            let mut cmd = Command::new("cargo");
            cmd.args(["install", "--locked", "--root"])
                .arg(home().join(".local"))
                .arg("--path")
                .arg(source.join(path))
                .args(["--bin", bin]);
            cmd
        }
    };
    cmd.env("CARGO_BUILD_JOBS", "3")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let success = cmd
        .status()
        .await
        .map_err(|e| format!("Installer unavailable: {e}"))?
        .success();
    if !success || binary(&home(), service).is_none() {
        return Err(format!(
            "{} installation failed. Check the source checkout and build dependencies.",
            service.name()
        ));
    }
    Ok(format!("Installed {}", service.name()))
}
