//! GSA and delegate exchange use the same client as Passwords. No vault or daemon
//! belonging to another app is opened here.
use super::*;
use crate::ipc::{Reply, Request};
use icp_client::{
    ClientError,
    anisette::AnisetteClient,
    gsa::{GsaAuthResult, GsaClient, extract_pet},
    icloud::{fetch_account_settings, login_mobileme},
};
use icp_vault::store::{DeviceIdentity, Session};
use tokio::time::Instant;
use zeroize::{Zeroize, Zeroizing};

struct Challenge {
    apple_id: String,
    password: Zeroizing<String>,
    sms: bool,
    dsid: String,
    idms: Zeroizing<String>,
    deadline: Instant,
    drive: bool,
}
#[derive(Default)]
pub(crate) struct Coordinator {
    pending: Option<Challenge>,
}
const KEYRING: &str = "Unlock your Secret Service keyring and check that secret-tool is installed.";
async fn keyring(action: &str, data: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
    let mut cmd = Command::new("secret-tool");
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=Apple Ecosystem · MobileMe");
    }
    cmd.args(["application", "apple-ecosystem", "kind", "mobileme"]);
    let out = output(cmd, data, 30).await.map_err(|_| KEYRING)?;
    if !out.status.success() {
        return Err(KEYRING.into());
    }
    Ok(Zeroizing::new(out.stdout))
}
fn device() -> Result<DeviceIdentity> {
    let path = home().join(".local/share/apple-ecosystem/device.json");
    if path.exists() {
        return load(&path).ok_or("Could not load Apple device identity".into());
    }
    let d = DeviceIdentity::generate();
    save(&path, &d)?;
    Ok(d)
}
fn anisette() -> Result<AnisetteClient> {
    AnisetteClient::new("http://127.0.0.1:6970").map_err(|_| "Check the Anisette service".into())
}
fn auth_error(e: ClientError) -> String {
    match e {
        ClientError::Anisette(_) => "Start anisette-rs on localhost:6970.",
        ClientError::Http(_) => "Could not contact Apple. Check your connection.",
        _ => "Apple could not complete sign-in. Check your credentials and try again.",
    }
    .into()
}
async fn trigger(gsa: &GsaClient<'_>, p: &Challenge) -> Result<()> {
    if p.sms {
        gsa.trigger_sms_factor(&p.dsid, &p.idms, 1).await
    } else {
        gsa.trigger_trusted_factor(&p.dsid, &p.idms).await
    }
    .map_err(|_| "Could not send a verification code".into())
}
async fn finish(
    id: String,
    password: Zeroizing<String>,
    drive: bool,
    res: GsaAuthResult,
    d: &DeviceIdentity,
    ani: &AnisetteClient,
) -> Result<Reply> {
    let mut pet = extract_pet(&res.spd).map_err(auth_error)?;
    let login = login_mobileme(&id, &pet.pet, &pet.dsid, &d.device_id, d, ani).await;
    pet.pet.zeroize();
    let mm = login.map_err(auth_error)?;
    let name = ["fn", "ln"]
        .into_iter()
        .filter_map(|k| res.spd.get(k)?.as_string())
        .collect::<Vec<_>>()
        .join(" ");
    // A single scoped delegate, never a password, PET, or serialized GSA response.
    let token = Zeroizing::new(mm.mme_auth_token);
    let bytes = Zeroizing::new(
        serde_json::to_vec(&(&mm.dsid, token.as_str())).map_err(|_| "Could not encode delegate")?,
    );
    keyring("store", Some(&bytes)).await?;
    let mut account = Account {
        display_name: if name.trim().is_empty() {
            "Apple Account".into()
        } else {
            name
        },
        apple_id: id,
        dsid: mm.dsid,
        signed_in: true,
        ..Default::default()
    };
    if let Err(e) = account.write() {
        let _ = keyring("clear", None).await;
        return Err(e);
    }
    let mut message = "Signed in to Apple Account".to_string();
    if drive {
        message = match drive::status().await {
            Ok(s)
                if s.auth_state == drive::Auth::SignedOut
                    && s.apple_id.as_ref().is_none_or(|v| {
                        v.is_empty() || v.eq_ignore_ascii_case(&account.apple_id)
                    }) =>
            {
                match drive::sign_in(&account.apple_id, &password).await {
                    Ok(drive::Auth::Authenticated) => {
                        "Signed in to Apple Account and iCloud Drive".into()
                    }
                    Ok(state) => {
                        format!("Apple Account connected · iCloud Drive: {}", state.label())
                    }
                    Err(e) => format!("Apple Account connected · {e}"),
                }
            }
            _ => "Apple Account connected · Review the existing Drive account in Settings".into(),
        };
    }
    drop(password);
    refresh(account, message).await
}
async fn validate(account: &Account) -> Result<()> {
    let bytes = keyring("lookup", None).await?;
    let (dsid, token): (String, Zeroizing<String>) =
        serde_json::from_slice(&bytes).map_err(|_| KEYRING)?;
    if dsid != account.dsid {
        return Err("The saved session does not match this account".into());
    }
    let session = Session {
        mme: Some(serde_json::json!({"dsid":dsid,"mmeAuthToken":token.as_str()})),
        ..Default::default()
    };
    fetch_account_settings(&session, &device()?, &anisette()?)
        .await
        .map(|_| ())
        .map_err(|e| {
            if e.is_auth_error() {
                "Session expired. Sign out and sign in again.".into()
            } else {
                "Could not verify the Apple session. Check Anisette and your connection.".into()
            }
        })
}
async fn refresh(mut account: Account, message: String) -> Result<Reply> {
    let ecosystem = discovery::discover().await;
    if account.signed_in {
        account.service_links = ecosystem.links(&account);
        account.write()?;
    }
    Ok(Reply {
        account,
        message,
        ecosystem: Some(ecosystem),
        ..Default::default()
    })
}
impl Coordinator {
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.deadline)
    }
    pub(crate) fn expire(&mut self) {
        if self.deadline().is_some_and(|d| d <= Instant::now()) {
            self.pending = None
        }
    }
    pub(crate) async fn handle(&mut self, req: Request) -> Result<Reply> {
        self.expire();
        let mut account = Account::read();
        let reply = |account, message: &str, needs_2fa| {
            Ok(Reply {
                account,
                message: message.into(),
                needs_2fa,
                ..Default::default()
            })
        };
        let drive = matches!(req, Request::BeginSignInWithDrive { .. });
        match req {
            Request::GetStatus => reply(account, "", self.pending.is_some()),
            Request::DiscoverEcosystem => Ok(Reply {
                account,
                ecosystem: Some(discovery::discover().await),
                ..Default::default()
            }),
            Request::BeginSignIn { apple_id, password }
            | Request::BeginSignInWithDrive { apple_id, password } => {
                if account.signed_in {
                    return Err("Sign out before switching accounts".into());
                }
                if apple_id.trim().is_empty() || password.is_empty() {
                    return Err("Enter an Apple ID and password".into());
                }
                self.pending = None;
                let d = device()?;
                let ani = anisette()?;
                let gsa = GsaClient::new(&d, &ani);
                match gsa.authenticate_or_2fa(&apple_id, &password).await {
                    Ok(res) => finish(apple_id, password, drive, res, &d, &ani).await,
                    Err(ClientError::TwoFactorRequired {
                        factor,
                        dsid,
                        idms_token,
                        code_already_sent,
                    }) => {
                        let p = Challenge {
                            apple_id,
                            password,
                            sms: factor == "sms",
                            dsid,
                            idms: Zeroizing::new(idms_token),
                            deadline: Instant::now() + Duration::from_secs(300),
                            drive,
                        };
                        if !code_already_sent {
                            trigger(&gsa, &p).await?
                        }
                        self.pending = Some(p);
                        reply(account, "Enter the six-digit code from Apple", true)
                    }
                    Err(e) => Err(auth_error(e)),
                }
            }
            Request::Resend2fa | Request::Submit2fa { .. } => {
                let p = self
                    .pending
                    .as_ref()
                    .ok_or("Verification expired. Sign in again.")?;
                let d = device()?;
                let ani = anisette()?;
                let gsa = GsaClient::new(&d, &ani);
                if let Request::Submit2fa { code } = req {
                    if !ipc::valid_code(&code) {
                        return Err("Enter six digits".into());
                    }
                    if p.sms {
                        gsa.submit_sms_factor(&code, &p.dsid, &p.idms, 1).await
                    } else {
                        gsa.submit_trusted_factor(&code, &p.dsid, &p.idms).await
                    }
                    .map_err(|_| "Verification failed. Check the code or request another.")?;
                    let p = self.pending.take().unwrap();
                    let res = gsa
                        .authenticate(&p.apple_id, &p.password, "re-auth after 2FA")
                        .await
                        .map_err(auth_error)?;
                    finish(p.apple_id, p.password, p.drive, res, &d, &ani).await
                } else {
                    trigger(&gsa, p).await?;
                    reply(account, "New code sent", true)
                }
            }
            Request::CancelSignIn => {
                self.pending = None;
                reply(account, "", false)
            }
            Request::SignOut => {
                self.pending = None;
                if account.signed_in {
                    keyring("clear", None).await?;
                }
                account = Account::default();
                account.write()?;
                reply(
                    account,
                    "Signed out of the Hub. Individual app sessions are unchanged.",
                    false,
                )
            }
            Request::RefreshHealth => {
                if account.signed_in {
                    validate(&account).await?
                }
                refresh(account, "Health refreshed".into()).await
            }
            Request::ProvisionService { service } => {
                if !account.signed_in {
                    return Err("Sign in to Apple Account first".into());
                }
                validate(&account).await?;
                let mut result = refresh(account, String::new()).await?;
                result.message = if result.account.service_links.get(&service) == Some(&true) {
                    format!("{} connected", service.name())
                } else {
                    registry::open(service, true)?
                };
                Ok(result)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_challenge_is_dropped_without_another_login() {
        let mut auth = Coordinator {
            pending: Some(Challenge {
                apple_id: "example@invalid".into(),
                password: String::from("dummy").into(),
                sms: false,
                dsid: String::new(),
                idms: String::new().into(),
                deadline: Instant::now(),
                drive: false,
            }),
        };
        auth.expire();
        assert!(auth.pending.is_none());
        assert!(auth.deadline().is_none());
    }
}
