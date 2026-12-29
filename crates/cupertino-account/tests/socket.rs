// The child gets no real home, PATH, runtime directory or session bus.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    process::{Child, Command},
    time::Duration,
};
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn socket_and_read_only_discovery_in_fake_home() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let bin = base.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, body: &str| {
        let f = bin.join(name);
        fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(f, fs::Permissions::from_mode(0o700)).unwrap()
    };
    script(
        "systemctl",
        r#"[ "$1 $2" = "--user is-active" ] || exit 2
echo active"#,
    );
    script(
        "icloudctl",
        &format!(
            "[ \"$*\" = \"status --json\" ] || exit 3\necho '{}'",
            include_str!("fixtures/status.json")
        ),
    );
    script("passwords", "exit 5");
    script("lyra-desktop", "exit 5");
    let _daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_apple-accountd"))
            .env_clear()
            .env("HOME", base)
            .env("XDG_RUNTIME_DIR", base)
            .env("PATH", &bin)
            .spawn()
            .unwrap(),
    );
    let socket = base.join("apple-ecosystem/accountd.sock");
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20))
    }
    let send = |message: &str| {
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        writeln!(stream, "{message}").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    assert_eq!(send("\"GetStatus\"")["Ok"]["account"]["signed_in"], false);
    assert_eq!(
        socket.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let r = send("\"DiscoverEcosystem\"");
    let eco = &r["Ok"]["ecosystem"];
    assert_eq!(eco["drive"]["mount_path"], "/sandbox/Drive");
    assert_eq!(eco["apps"]["Music"]["installed"], true);
    assert_eq!(eco["apps"]["Passwords"]["installed"], true);
    assert_eq!(eco["units"].as_object().unwrap().len(), 5);
    assert_eq!(eco["units"]["icloud.service"], "active");
    assert!(!base.join(".local/state").exists());
    assert!(!base.join(".config").exists());
    assert_eq!(send("bad"), json!({"Err":"Bad account request"}));
    assert!(send(r#"{"Submit2fa":{"code":"012345"}}"#)["Err"].is_string());
    assert_eq!(send("\"SignOut\"")["Ok"]["account"]["signed_in"], false);
    assert_eq!(
        base.join(".local/state/apple-ecosystem/account.json")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn fallback_and_password_pipe() {
    if std::env::var_os("APPLE_ECO_TEST_ROOT").is_some() {
        let base = cupertino_account::home();
        assert_eq!(
            base,
            std::path::PathBuf::from(std::env::var_os("APPLE_ECO_TEST_ROOT").unwrap())
        );
        cupertino_account::run(async {
            let r = cupertino_account::ipc::discover().await;
            let eco = r.ecosystem.unwrap();
            assert_eq!(eco.drive.unwrap().mount_path, "/sandbox/Drive");
            assert_eq!(eco.units["apple-accountd.service"], "inactive");
            assert!(!base.join("apple-ecosystem").exists());
            assert!(!base.join(".local/state").exists());
            let auth = cupertino_account::drive::sign_in("fixture@example.org", "test input")
                .await
                .unwrap();
            assert_eq!(auth, cupertino_account::drive::Auth::Needs2fa);
            assert!(
                cupertino_account::drive::sign_in("fixture@example.org", "first\nsecond")
                    .await
                    .is_err()
            );
        });
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let bin = base.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let cli = bin.join("icloudctl");
    fs::write(
        &cli,
        format!(
            r#"#!/bin/sh
case "$*" in
  "status --json") echo '{}' ;;
  "sign-in --apple-id fixture@example.org --json")
     IFS= read -r input || exit 2
     [ "$input" = "test input" ] || exit 3
     echo '{{"ok":true,"auth_state":"needs_2fa"}}' ;;
  *) exit 5 ;;
esac
"#,
            include_str!("fixtures/status.json")
        ),
    )
    .unwrap();
    let ctl = bin.join("systemctl");
    fs::write(
        &ctl,
        "#!/bin/sh\n[ \"$1 $2\" = \"--user is-active\" ] || exit 2\necho inactive\nexit 3\n",
    )
    .unwrap();
    for file in [cli, ctl] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap()
    }
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", base)
            .env("XDG_RUNTIME_DIR", base)
            .env("PATH", &bin)
            .env("APPLE_ECO_TEST_ROOT", base)
            .args(["--exact", "fallback_and_password_pipe"])
            .status()
            .unwrap()
            .success()
    );
}
