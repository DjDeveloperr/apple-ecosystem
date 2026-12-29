//! One newline-delimited JSON request and response per same-UID Unix connection.
use super::*;
use crate::{auth::Coordinator, discovery::Ecosystem};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::{UnixListener, UnixStream},
    time::sleep_until,
};
use zeroize::Zeroizing;
#[derive(Serialize, Deserialize)]
pub enum Request {
    GetStatus,
    BeginSignIn {
        apple_id: String,
        password: Zeroizing<String>,
    },
    BeginSignInWithDrive {
        apple_id: String,
        password: Zeroizing<String>,
    },
    Submit2fa {
        code: String,
    },
    Resend2fa,
    CancelSignIn,
    SignOut,
    DiscoverEcosystem,
    ProvisionService {
        service: Service,
    },
    RefreshHealth,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Reply {
    pub account: Account,
    pub needs_2fa: bool,
    pub ecosystem: Option<Ecosystem>,
    pub message: String,
}
pub fn valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|c| c.is_ascii_digit())
}
fn socket() -> Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("apple-ecosystem/accountd.sock"))
        .ok_or("XDG_RUNTIME_DIR unavailable".into())
}
fn verify(stream: &UnixStream) -> Result<()> {
    if stream.peer_cred().map_err(|_| "Unknown peer")?.uid() != rustix::process::geteuid().as_raw()
    {
        Err("Account socket owner mismatch".into())
    } else {
        Ok(())
    }
}
async fn read<T: serde::de::DeserializeOwned>(stream: &mut UnixStream, max: u64) -> Result<T> {
    let mut data = Zeroizing::new(vec![]);
    BufReader::new(stream.take(max))
        .read_until(b'\n', &mut data)
        .await
        .map_err(|_| "Account socket read failed")?;
    if data.last() != Some(&b'\n') {
        return Err("Incomplete or oversized message".into());
    }
    serde_json::from_slice(&data).map_err(|_| "Invalid account message".into())
}
async fn write(stream: &mut UnixStream, v: &impl Serialize) -> Result<()> {
    let mut bytes =
        Zeroizing::new(serde_json::to_vec(v).map_err(|_| "Could not encode account message")?);
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .await
        .map_err(|_| "Account socket write failed".into())
}
async fn exchange(stream: &mut UnixStream, req: &Request) -> Result<Reply> {
    verify(stream)?;
    write(stream, req).await?;
    read::<Result<Reply>>(stream, 4 * 1024 * 1024).await?
}
pub async fn request(req: Request) -> Result<Reply> {
    let path = socket()?;
    let mut stream = match UnixStream::connect(&path).await {
        Ok(s) => s,
        Err(_)
            if matches!(
                req,
                Request::BeginSignIn { .. } | Request::BeginSignInWithDrive { .. }
            ) =>
        {
            registry::systemctl("apple-accountd.service", "start").await?;
            // Type=exec reports success slightly before the daemon binds its socket.
            timeout(Duration::from_secs(3), async {
                loop {
                    if let Ok(stream) = UnixStream::connect(&path).await {
                        return stream;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .map_err(|_| "Start apple-accountd.service and retry")?
        }
        Err(_) => return Err("Start apple-accountd.service to manage the account".into()),
    };
    timeout(
        Duration::from_secs(if matches!(req, Request::DiscoverEcosystem) {
            7
        } else {
            330
        }),
        exchange(&mut stream, &req),
    )
    .await
    .map_err(|_| "Account request timed out")?
}
pub async fn discover() -> Reply {
    if let Ok(response) = request(Request::DiscoverEcosystem).await {
        return response;
    }
    Reply {
        account: Account::read(),
        ecosystem: Some(discovery::discover().await),
        ..Default::default()
    }
}
pub async fn serve() -> Result<()> {
    let path = socket()?;
    let parent = path.parent().unwrap();
    private_dir(parent).map_err(|e| e.to_string())?;
    let lock = fs::File::create(parent.join("daemon.lock")).map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Account daemon already running")?;
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.file_type().is_socket() {
            return Err("Refusing to replace a non-socket".into());
        }
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    let mut auth = Coordinator::default();
    loop {
        let accepted = if let Some(d) = auth.deadline() {
            tokio::select! {_ = sleep_until(d)=>{auth.expire();continue},r=listener.accept()=>r}
        } else {
            listener.accept().await
        };
        let (mut stream, _) = accepted.map_err(|e| e.to_string())?;
        if verify(&stream).is_err() {
            continue;
        }
        let result = match timeout(Duration::from_secs(3), read(&mut stream, 16384)).await {
            Ok(Ok(req)) => auth.handle(req).await,
            _ => Err("Bad account request".into()),
        };
        let _ = timeout(Duration::from_secs(3), write(&mut stream, &result)).await;
    }
}
