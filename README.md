# Apple Ecosystem

Three Rust 2024 crates share one local account coordinator, appearance settings and Cupertino window controls. Keep the sibling cupertino-kit and Passwords repositories next to this workspace. The latter supplies icp-client and icp-vault.

## Build and preview

```sh
CARGO_BUILD_JOBS=3 cargo test --workspace
CARGO_BUILD_JOBS=3 cargo build --release --workspace
target/release/apple-hub --mock
target/release/icloud-drive --mock --light
```

Both apps accept `--account` to open the account pane. Mock mode keeps changes in memory, never runs an installer or service command, and never uses real credentials. Use any six digits for preview verification.

## User installation

Run `packaging/install.sh` after the release build. It installs the three executables, two desktop files and user service. It does not start services. Ensure `~/.local/bin` is on the graphical session's PATH. Start the coordinator on demand from Hub or run `systemctl --user enable --now apple-accountd.service`.

Live sign-in requires Anisette at 127.0.0.1 port 6970, an unlocked Linux Secret Service keyring and secret-tool. Drive requires the JSON-capable icloudctl distributed with icloud-linux. App launch uses the user's local binaries and xdg-open. The installer actions use the sibling Passwords and enclave-messages checkouts. For Music, supply a Lyra checkout beside this workspace or set LYRA_SOURCE. Without that checkout the action opens Lyra's releases.

## Account and service boundaries

The coordinator uses the GSA, verification and MobileMe delegate APIs of icp-client. The delegate token is held in Secret Service. Only the device identity goes in the private data directory. A pending verification keeps the password in process memory until completion, cancellation or expiry. The Hub can also sign into a signed-out Drive account if selected during login. The password passes once through an input pipe to icloudctl. Apple can require another verification code or web approval. Complete that step on Drive's Account pane.

The other apps have separate authorization protocols. The Hub opens their setup flows and reads their published health. It never imports credentials into another app's vault. The checklist links accounts only on matching verified identity and service status. Lyra can report playback and library readiness without publishing an email. A signer socket alone cannot establish iMessage registration. Signing out of Hub clears its own session. Sign out of each independent service separately.

## Local contract

The user socket at `$XDG_RUNTIME_DIR/apple-ecosystem/accountd.sock` accepts one newline-terminated JSON value per connection. Both peers check the UID. Requests are externally tagged Serde values from `cupertino_account::ipc::Request`. Replies are a Rust Result containing a Reply or a sanitized error. Examples include `"GetStatus"`, `"DiscoverEcosystem"` and `{"ProvisionService":{"service":"Drive"}}`. Discovery is read-only and also works in-process without the daemon. RefreshHealth explicitly checks the delegate with Apple when signed in.

- `~/.local/state/apple-ecosystem/account.json` holds the account summary and service links.
- `~/.local/share/apple-ecosystem/device.json` holds the generated device identity.
- `~/.config/apple-ecosystem/preferences.json` holds appearance, accent, low-power and transparency preferences.

Windows update on user input, foreground transitions and worker completion. Only a requested mount uses bounded follow-up checks. Drive activity shows the latest driver error and recent actions from this running window.
