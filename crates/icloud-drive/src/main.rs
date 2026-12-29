mod model;
use cupertino_account::{
    Preferences, Result,
    drive::{self, Auth, Status, Sync},
    now, run,
    ui::*,
};
use cupertino_kit::*;
use model::{Job, Snapshot};
use rune::{App, AppHandle, AppSpec, Cx, El, TextEdit, Tx, col};
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Mount,
    Selective,
    Activity,
    Account,
}
struct Drive {
    handle: AppHandle<Self>,
    chrome: Chrome,
    page: Page,
    d: Status,
    legacy: bool,
    hub_id: String,
    login: Option<Login>,
    mount: TextEdit,
    exclude: TextEdit,
    pin: TextEdit,
    events: Vec<String>,
    confirm: Option<&'static str>,
}
fn main() {
    rune::set_app_id("icloud-drive");
    let args = rune::extra_args();
    let mock = args.iter().any(|a| a == "--mock");
    let page = if args.iter().any(|a| a == "--account") {
        Page::Account
    } else {
        Page::Overview
    };
    let app = App::new(AppSpec {
        families: (theme::DEFAULT_SANS, theme::DEFAULT_MONO),
        min_size: Some((890., 560.)),
        setup: Some(|s: &mut Drive, _| {
            if !s.chrome.mock {
                s.start(Job::Refresh)
            }
        }),
        ..AppSpec::without_init("iCloud Drive", (1110., 660.), view)
    })
    .cupertino_low_power()
    .transparent(true)
    .titlebar(full_size_titlebar(36.))
    .on_visibility(|s, v, _| s.chrome.visible(v))
    .on_focus(|s, f, _| {
        let refresh = f
            && s.chrome.activity == WindowActivity::Unfocused
            && !s.chrome.mock
            && s.login.is_none();
        s.chrome.focus(f);
        if refresh {
            s.start(Job::Refresh)
        }
    });
    let handle = app.handle();
    app.init(move || initial(handle, mock, page)).run()
}
fn initial(handle: AppHandle<Drive>, mock: bool, page: Page) -> Drive {
    let d = if mock {
        Status::mock()
    } else {
        Status::default()
    };
    Drive {
        handle,
        chrome: Chrome::new(mock),
        page,
        mount: TextEdit::new(&d.mount_path),
        d,
        legacy: false,
        hub_id: String::new(),
        login: None,
        exclude: TextEdit::new(""),
        pin: TextEdit::new(""),
        events: if mock {
            vec![
                "Uploaded 3 documents".into(),
                "Offline folders are up to date".into(),
            ]
        } else {
            vec![]
        },
        confirm: None,
    }
}
impl Drive {
    fn apply(&mut self, snapshot: Result<Snapshot>) {
        let note = match snapshot {
            Err(e) => {
                if let Some(login) = &mut self.login {
                    login.verify = false
                }
                Err(e)
            }
            Ok(data) => {
                if self.mount.text == self.d.mount_path
                    || self.d.mount_path != data.status.mount_path
                {
                    self.mount = TextEdit::new(&data.status.mount_path)
                }
                self.d = data.status;
                self.legacy = data.legacy;
                self.hub_id = data.account;
                if let Some(login) = &mut self.login {
                    if self.d.auth_state == Auth::Needs2fa {
                        login.verify = true
                    } else {
                        self.login = None
                    }
                }
                Ok(data.message)
            }
        };
        self.chrome.notice(note);
        if !self.chrome.note.is_empty() {
            self.events.insert(0, self.chrome.note.clone());
            self.events.truncate(12)
        }
    }
    fn start(&mut self, job: Job) {
        if self.chrome.busy {
            return;
        }
        if self.chrome.mock {
            return self.apply(model::simulate(job, self.d.clone(), self.legacy));
        }
        self.chrome.busy = true;
        self.chrome.error = false;
        self.chrome.note = if job.is_refresh() {
            "Checking Drive…"
        } else {
            "Working…"
        }
        .into();
        let d = self.d.clone();
        worker(
            &self.handle,
            move || (run(model::live(job, d)), Preferences::read()),
            |s, (result, prefs)| {
                s.chrome.prefs = prefs;
                s.apply(result)
            },
        )
    }
    fn edit_path(&mut self, pin: bool) {
        if self.chrome.busy {
            return;
        }
        let job = if pin {
            model::path(&self.pin.text).map(|v| Job::config("--pin", v))
        } else {
            model::exclusions(&self.d.selective_exclusions, &self.exclude.text, true)
        };
        match job {
            Ok(job) => {
                if pin {
                    self.pin.clear()
                } else {
                    self.exclude.clear()
                }
                self.start(job)
            }
            Err(e) => self.chrome.notice(Err(e)),
        }
    }
    fn set_mount(&mut self) {
        let p = drive::expand(self.mount.text.trim());
        if !p.is_absolute() || p.parent().is_none() {
            return self
                .chrome
                .notice(Err("Enter an absolute folder or ~/iCloud".into()));
        }
        if self.d.mounted {
            return self
                .chrome
                .notice(Err("Unmount before changing the folder".into()));
        }
        self.start(Job::config("--mount-path", p.display()))
    }
    fn sign_in(&mut self) {
        if self.chrome.busy {
            return;
        }
        self.chrome.note.clear();
        self.login = Some(Login::new(
            self.d
                .apple_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.hub_id),
            self.d.auth_state == Auth::Needs2fa,
        ))
    }
}
impl SignIn for Drive {
    fn login(&mut self) -> &mut Login {
        self.login.as_mut().unwrap()
    }
    fn cancel(&mut self) {
        if !self.chrome.busy {
            self.login = None;
            self.chrome.note.clear()
        }
    }
    fn submit(&mut self) {
        if self.chrome.busy {
            return;
        }
        match self.login().take() {
            Ok(i) => self.start(Job::Login(i)),
            Err(e) => self.chrome.notice(Err(e)),
        }
    }
}
fn view(s: &Drive, cx: &mut Cx<Drive>) -> El {
    let (t, m) = s.chrome.theme(cx);
    let mut nav = col()
        .w_full()
        .gap(4.)
        .child(nav_section_header("ICLOUD DRIVE", t));
    for (page, title, icon) in [
        (Page::Overview, "Overview", &icons::CLOUD),
        (Page::Mount, "Mount & Startup", &icons::HARD_DRIVE),
        (Page::Selective, "Selective Sync & Offline", &icons::PIN),
        (Page::Activity, "Conflicts & Activity", &icons::ACTIVITY),
        (Page::Account, "Account", &icons::USER_CIRCLE),
    ] {
        let count = s.d.conflicts.len();
        let badge = (page == Page::Activity && count > 0)
            .then(|| pill_badge(count.to_string(), t.orange, 0.12));
        nav = nav.child(
            nav_row(title, icon, title, badge, s.page == page, t)
                .on_press(move |s: &mut Drive| s.page = page),
        );
    }
    let header = actions().child(glyph(&icons::CLOUD, t.blue, 48.)).child(
        flex_col()
            .gap(2.)
            .child(label("iCloud Drive", theme::TITLE2, t.text))
            .child(label_trunc(
                s.d.apple_id.as_deref().unwrap_or(s.d.auth_state.label()),
                theme::SUBHEAD,
                t.text2,
            )),
    );
    let side = s.chrome.sidebar(cx, header, nav, t);
    let (title, content) = match s.page {
        Page::Overview => ("Overview", overview(s, t)),
        Page::Mount => ("Mount & Startup", mount(s, t)),
        Page::Selective => ("Selective Sync & Offline", selective(s, t)),
        Page::Activity => ("Conflicts & Activity", activity(s, t)),
        Page::Account => ("Account", account(s, t)),
    };
    let refresh = secondary_btn("refresh", Some(&icons::REFRESH), "Refresh", t)
        .on_press(|s: &mut Drive| s.start(Job::Refresh));
    let body = stack()
        .child(page_header(title, None, Some(refresh), t))
        .child(content);
    let mut root = s.chrome.shell(m, side, body, &format!("scroll-{title}"), t);
    if let Some(l) = &s.login {
        root = root.child(sheet::<Drive>(l, &s.chrome, false, false, t))
    }
    if let Some(cmd) = s.confirm {
        let (title, description, action) = if cmd == "sign-out" {
            (
                "Sign Out of iCloud Drive?",
                "Drive must be unmounted. Cached files remain on disk.",
                "Sign Out",
            )
        } else {
            (
                "Clear Cache?",
                "Only clean, remote-backed files are eligible. Offline pins and conflicts remain local.",
                "Clear Cache",
            )
        };
        root = root.child(confirm_sheet(
            "confirmation",
            title,
            description,
            action,
            true,
            move |s: &mut Drive| {
                s.confirm = None;
                s.start(Job::command(cmd))
            },
            |s| s.confirm = None,
            t,
        ))
    }
    full_size_window(cx, root, t)
}
fn command(title: &str, name: &'static str, t: Theme) -> El {
    secondary_btn(name, None, title, t).on_press(move |s: &mut Drive| s.start(Job::command(name)))
}
fn mount_button(d: &Status, t: Theme) -> El {
    if d.mounted {
        command("Unmount", "stop", t)
    } else {
        command("Mount", "start", t)
    }
}
fn age(timestamp: Option<f64>) -> String {
    let Some(when) = timestamp else {
        return "No successful sync recorded".into();
    };
    let seconds = now().saturating_sub(when as u64);
    match seconds {
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86400),
    }
}
fn overview(s: &Drive, t: Theme) -> El {
    let d = &s.d;
    if d.mount_path.is_empty() {
        return card(
            label_wrap(
                "Waiting for icloudctl status. Check that icloud-linux is installed and configured.",
                theme::BODY,
                t.text2,
            ),
            t,
        );
    }
    let mount = if d.mounted { "Mounted" } else { "Unmounted" };
    let status = two_line_row(
        Some(glyph(&icons::CLOUD, t.blue, 52.)),
        &format!("{mount} · {}", d.mount_path),
        d.auth_state.label(),
        Some(status_badge(
            d.health(),
            if d.health() == "Synced" {
                t.green
            } else {
                t.orange
            },
            t,
        )),
        t,
    );
    let buttons = actions()
        .child_opt(d.mounted.then(|| {
            accent_btn("open", Some(&icons::FOLDER_OPEN), "Open iCloud Folder", t)
                .on_press(|s: &mut Drive| s.start(Job::Open("/".into(), false)))
        }))
        .child(
            secondary_btn("sync", Some(&icons::SYNC), "Sync Now", t).on_press(|s: &mut Drive| {
                s.start(Job::Command(vec![
                    "sync".into(),
                    "--timeout".into(),
                    "900".into(),
                ]))
            }),
        )
        .child(if d.sync_state == Sync::Paused {
            command("Resume", "resume", t)
        } else {
            command("Pause", "pause", t)
        });
    let storage = storage_meter(
        d.storage_used_bytes.unwrap_or_default(),
        if d.storage_used_bytes.is_some() {
            d.storage_total_bytes.unwrap_or_default()
        } else {
            0
        },
        &d.quota(),
        t,
    );
    stack()
        .child(apple_card(col().w_full().py(8.).child(status), t))
        .child(section_header("Quick Actions", None, t))
        .child(card(
            stack()
                .child(buttons)
                .child(actions().child(mount_button(d, t)).child(command(
                    "Reconnect",
                    "restart",
                    t,
                ))),
            t,
        ))
        .child(section_header("iCloud Storage", None, t))
        .child(card(storage, t))
        .child(apple_card(
            col()
                .w_full()
                .child(kv_row(
                    "Last successful sync",
                    label(age(d.last_sync_ts), theme::NUM, t.text),
                    t,
                ))
                .child(kv_row(
                    "Pending uploads",
                    label(d.pending_uploads.to_string(), theme::NUM, t.text),
                    t,
                ))
                .child_opt(d.last_error.as_ref().map(|e| {
                    kv_row(
                        "Last error",
                        label_trunc(e.as_str(), theme::SUBHEAD, t.red),
                        t,
                    )
                })),
            t,
        ))
}
fn mount(s: &Drive, t: Theme) -> El {
    let d = &s.d;
    let field = labeled_text_field(
        "location",
        "mount-path",
        "Mount folder",
        "~/iCloud",
        &s.mount,
        |s: &mut Drive| &mut s.mount,
        Some(|s: &mut Drive, _: &mut Tx| s.set_mount()),
        t,
    );
    let path = stack()
        .child(field)
        .child(
            actions()
                .child(mount_button(d, t))
                .child(spacer())
                .child(accent_btn("save-path", None, "Save Path", t).on_press(Drive::set_mount)),
        )
        .child(label_wrap(
            "Stop the service and choose an empty folder before saving.",
            theme::SUBHEAD,
            t.text2,
        ));
    let login = switch_control("startup", d.autostart_enabled, "Start on Login", t)
        .on_press(|s: &mut Drive| s.start(Job::config("--autostart", !s.d.autostart_enabled)));
    let battery = switch_control("battery", d.battery_saver, "Battery-Aware Sync", t)
        .on_press(|s: &mut Drive| s.start(Job::config("--battery-saver", !s.d.battery_saver)));
    let security = if s.legacy {
        stack().child(label_wrap("The legacy YAML contains a password. Migration removes it even if the keyring is unavailable.",theme::BODY,t.orange)).child(command("Migrate Legacy YAML Credentials","migrate-credentials",t))
    } else {
        label_wrap(
            "No legacy password detected. Drive uses Secret Service or an existing session.",
            theme::BODY,
            t.text2,
        )
    };
    stack()
        .child(card(path, t))
        .child(apple_card(
            col()
                .w_full()
                .child(two_line_row(
                    None,
                    "Start on Login",
                    "Enable the icloud.service user unit.",
                    Some(login),
                    t,
                ))
                .child(two_line_row(
                    None,
                    "Battery-Aware Sync",
                    "Suspend polling and unpinned downloads to save power.",
                    Some(battery),
                    t,
                )),
            t,
        ))
        .child(section_header("Credential Security", None, t))
        .child(card(security, t))
}
fn paths(s: &Drive, pin: bool, t: Theme) -> El {
    let (title, btn, key, items) = if pin {
        ("Offline Pins", "Pin", "pin", &s.d.offline_pins)
    } else {
        (
            "Excluded Folders",
            "Add",
            "exclude",
            &s.d.selective_exclusions,
        )
    };
    let mut list = col().w_full().gap(6.);
    for (idx, path) in items.iter().enumerate() {
        let p = path.clone();
        let button = secondary_btn(
            &format!("{key}-{idx}"),
            None,
            if pin { "Unpin" } else { "Remove" },
            t,
        )
        .on_press(move |s: &mut Drive| {
            if pin {
                s.start(Job::config("--unpin", &p))
            } else {
                match model::exclusions(&s.d.selective_exclusions, &p, false) {
                    Ok(j) => s.start(j),
                    Err(e) => s.chrome.notice(Err(e)),
                }
            }
        });
        list = list.child(
            actions()
                .child(ic(
                    if pin { &icons::PIN } else { &icons::FOLDER },
                    17.,
                    t.accent_text,
                ))
                .child(flex_col().child(label_trunc(path.as_str(), theme::BODY, t.text)))
                .child(button),
        )
    }
    let edit = labeled_text_field(
        key,
        &format!("{key}-input"),
        title,
        "/Documents",
        if pin { &s.pin } else { &s.exclude },
        move |s: &mut Drive| if pin { &mut s.pin } else { &mut s.exclude },
        Some(move |s: &mut Drive, _: &mut Tx| s.edit_path(pin)),
        t,
    );
    card(
        stack()
            .child(actions().child(flex_col().child(edit)).child(
                accent_btn(btn, None, btn, t).on_press(move |s: &mut Drive| s.edit_path(pin)),
            ))
            .child(list),
        t,
    )
}
fn selective(s: &Drive, t: Theme) -> El {
    stack()
        .child(paths(s, false, t))
        .child(paths(s, true, t))
        .child(apple_card(
            two_line_row(
                Some(ic(&icons::DISK, 23., t.accent_text)),
                "Cache Usage",
                &format!("{} bytes on disk", s.d.cache_bytes),
                Some(
                    secondary_btn("clear", None, "Clear Cache", t)
                        .on_press(|s: &mut Drive| s.confirm = Some("clear-cache")),
                ),
                t,
            ),
            t,
        ))
}
fn activity(s: &Drive, t: Theme) -> El {
    let mut conflicts = col().w_full().gap(8.);
    if s.d.conflicts.is_empty() {
        conflicts = conflicts.child(label("No conflicts reported", theme::BODY, t.text2))
    }
    for (index, path) in s.d.conflicts.iter().enumerate() {
        let p = path.clone();
        let dir = p.clone();
        conflicts = conflicts.child(
            actions()
                .child(flex_col().child(label_wrap(path.as_str(), theme::BODY, t.text)))
                .child(
                    secondary_btn(&format!("open-{index}"), None, "Open", t)
                        .on_press(move |s: &mut Drive| s.start(Job::Open(p.clone(), false))),
                )
                .child(
                    secondary_btn(&format!("inspect-{index}"), None, "Inspect Folder", t)
                        .on_press(move |s: &mut Drive| s.start(Job::Open(dir.clone(), true))),
                ),
        )
    }
    let mut events = col().w_full().gap(10.).child(label(
        format!("Last sync · {}", age(s.d.last_sync_ts)),
        theme::SUBHEAD,
        t.text2,
    ));
    if let Some(e) = &s.d.last_error {
        events = events.child(label_wrap(e.as_str(), theme::BODY, t.red))
    }
    for msg in &s.events {
        events = events.child(label_wrap(msg.as_str(), theme::BODY, t.text))
    }
    stack()
        .child(section_header("Conflicting Copies", None, t))
        .child(card(conflicts, t))
        .child(section_header("Recent Activity", None, t))
        .child(card(events, t))
}
fn account(s: &Drive, t: Theme) -> El {
    let auth = s.d.auth_state;
    let button = if auth == Auth::Authenticated {
        destructive_btn("logout", None, "Sign Out", t)
            .on_press(|s: &mut Drive| s.confirm = Some("sign-out"))
    } else {
        accent_btn(
            "login",
            None,
            if auth == Auth::Needs2fa {
                "Verify"
            } else {
                "Sign In"
            },
            t,
        )
        .on_press(Drive::sign_in)
    };
    let info = two_line_row(
        Some(glyph(&icons::USER_CIRCLE, t.indigo, 44.)),
        s.d.apple_id.as_deref().unwrap_or("Apple Account"),
        auth.label(),
        Some(button),
        t,
    );
    stack().child(apple_card(info,t))
        .child_opt(s.d.mounted.then(||actions().child(mount_button(&s.d,t)).child(label("Unmount before signing out.",theme::SUBHEAD,t.text2))))
        .child(section_header("Advanced Data Protection",None,t))
        .child(card(label_wrap("If Apple requests approval, enable Access iCloud Data on the Web in iCloud settings on a trusted device. Approve the request there, then retry sign-in. Drive uses a separate web session.",theme::BODY,t.text2),t))
}

#[cfg(test)]
mod window_tests {
    use super::*;
    #[test]
    fn navigate_and_edit_without_a_live_driver() {
        let app = App::new(AppSpec::without_init("Drive test", (1110., 740.), view));
        let state = initial(app.handle(), true, Page::Overview);
        let mut rt = rune::Runtime::new(state, view, (1110., 740.), rune::Env::new(false, 1.));
        rt.frame(0.);
        assert!(!rt.animating());
        rt.click("pause");
        rt.frame(0.1);
        assert_eq!(rt.state.d.sync_state, Sync::Paused);
        rt.click("resume");
        rt.frame(0.1);
        assert_eq!(rt.state.d.sync_state, Sync::Idle);
        rt.click("stop");
        rt.frame(0.1);
        assert!(!rt.state.d.mounted);
        rt.click("Mount & Startup");
        rt.frame(0.1);
        rt.click("startup");
        rt.frame(0.1);
        assert!(!rt.state.d.autostart_enabled);
        rt.click("battery");
        rt.frame(0.1);
        assert!(!rt.state.d.battery_saver);
        rt.click("Selective Sync & Offline");
        rt.frame(0.1);
        rt.click("exclude-0");
        rt.frame(0.1);
        assert_eq!(rt.state.d.selective_exclusions.len(), 2);
        rt.click("pin-0");
        rt.frame(0.1);
        assert_eq!(rt.state.d.offline_pins.len(), 1);
        rt.click("Conflicts & Activity");
        rt.frame(0.1);
        assert!(rt.state.page == Page::Activity);
        rt.click("Account");
        rt.frame(0.1);
        assert!(rt.state.page == Page::Account);
        rt.click("logout");
        rt.frame(0.1);
        rt.click("confirmation-confirm");
        rt.frame(0.1);
        assert_eq!(rt.state.d.auth_state, Auth::SignedOut);
    }
}
