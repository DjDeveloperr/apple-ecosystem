use cupertino_account::{
    Account, Result, Service,
    discovery::Ecosystem,
    drive,
    ipc::{self, Reply, Request},
    registry, run,
    ui::*,
};
use cupertino_kit::*;
use rune::{App, AppHandle, AppSpec, Color, Cx, El, Icon, col, el, row};

const APPLE_LOGO: Icon = Icon {
    name: "apple",
    view: 24.0,
    body: r#"<path d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M13 3.5c.73-.83 1.94-1.46 2.94-1.5.13 1.17-.34 2.35-1.04 3.19-.69.85-1.83 1.51-2.95 1.42-.15-1.15.41-2.35 1.05-3.11z" fill="currentColor"/>"#,
};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Account,
    Services,
    Appearance,
}
struct Hub {
    chrome: Chrome,
    handle: AppHandle<Self>,
    page: Page,
    account: Account,
    eco: Ecosystem,
    login: Option<Login>,
    confirm: bool,
}
fn main() {
    rune::set_app_id("apple-hub");
    let args = rune::extra_args();
    let mock = args.iter().any(|a| a == "--mock");
    let page = if args.iter().any(|a| a == "--account") {
        Page::Account
    } else {
        Page::Home
    };
    let app = App::new(AppSpec {
        families: (theme::DEFAULT_SANS, theme::DEFAULT_MONO),
        min_size: Some((880., 540.)),
        setup: Some(|s: &mut Hub, _| {
            if !s.chrome.mock {
                s.refresh()
            }
        }),
        ..AppSpec::without_init("Apple Ecosystem", (1190., 620.), view)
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
            s.refresh()
        }
    });
    let handle = app.handle();
    app.init(move || initial(handle, mock, page)).run()
}
fn initial(handle: AppHandle<Hub>, mock: bool, page: Page) -> Hub {
    Hub {
        chrome: Chrome::new(mock),
        handle,
        page,
        account: if mock {
            Account::mock()
        } else {
            Account::default()
        },
        eco: if mock {
            Ecosystem::mock()
        } else {
            Ecosystem::default()
        },
        login: None,
        confirm: false,
    }
}
impl Hub {
    fn apply(&mut self, value: Result<Reply>) {
        match value {
            Err(e) => self.chrome.notice(Err(e)),
            Ok(reply) => {
                self.account = reply.account;
                if let Some(e) = reply.ecosystem {
                    self.eco = e;
                }
                if reply.needs_2fa {
                    self.login().verify = true
                } else {
                    self.login = None
                }
                self.chrome.notice(Ok(reply.message))
            }
        }
    }
    fn refresh(&mut self) {
        if self.chrome.busy {
            return;
        }
        if self.chrome.mock {
            self.chrome.notice(Ok("Preview refreshed".into()));
            return;
        }
        self.chrome.busy = true;
        self.chrome.note = "Checking services…".into();
        worker(&self.handle, || run(ipc::discover()), |s, r| s.apply(Ok(r)));
    }
    fn send(&mut self, req: Request) {
        if self.chrome.busy {
            return;
        }
        if self.chrome.mock {
            let reply = simulate(req, &self.account);
            self.apply(Ok(reply));
            return;
        }
        self.chrome.busy = true;
        self.chrome.note = "Contacting Apple Account…".into();
        self.chrome.error = false;
        worker(&self.handle, move || run(ipc::request(req)), Self::apply)
    }
    fn action(&mut self, action: Action) {
        if self.chrome.busy {
            return;
        }
        if self.chrome.mock {
            match action {
                Action::Unit(unit, on) => {
                    self.eco
                        .units
                        .insert(unit.into(), if on { "active" } else { "inactive" }.into());
                }
                Action::Mount => {
                    if let Some(d) = &mut self.eco.drive {
                        d.mounted = true
                    }
                }
                Action::Install(s) => self.eco.apps.entry(s).or_default().installed = true,
                _ => {}
            }
            self.chrome
                .notice(Ok("Preview only · No external changes".into()));
            return;
        }
        self.chrome.busy = true;
        self.chrome.error = false;
        self.chrome.note = if matches!(action, Action::Install(_)) {
            "Building and installing… This may take several minutes."
        } else {
            "Working…"
        }
        .into();
        worker(
            &self.handle,
            move || {
                run(async {
                    let result = match action {
                        Action::Launch(service, setup) => registry::open(service, setup),
                        Action::Install(s) => registry::install(s).await,
                        Action::Folder(path) => registry::folder(&drive::expand(&path)),
                        Action::Unit(unit, on) => {
                            registry::systemctl(unit, if on { "start" } else { "stop" }).await
                        }
                        Action::Mount => drive::call(&["start".into()], None)
                            .await
                            .map(|_| "Mount requested".into()),
                    };
                    (result, ipc::discover().await)
                })
            },
            |s, (result, r)| {
                s.apply(Ok(r));
                s.chrome.notice(result)
            },
        )
    }
    fn sign_in(&mut self) {
        if !self.chrome.busy {
            self.chrome.note.clear();
            self.login = Some(Login::new("", false))
        }
    }
    fn save(&mut self) {
        if !self.chrome.mock {
            let saved = self.chrome.prefs.write();
            if !self.chrome.busy || saved.is_err() {
                self.chrome.error = saved.is_err();
                self.chrome.note = saved.err().unwrap_or_else(|| "Preferences saved".into());
            }
        }
    }
}
#[derive(Clone)]
enum Action {
    Install(Service),
    Launch(Service, bool),
    Unit(&'static str, bool),
    Mount,
    Folder(String),
}
fn simulate(req: Request, account: &Account) -> Reply {
    let mut reply = Reply {
        account: account.clone(),
        ..Default::default()
    };
    match req {
        Request::BeginSignIn { apple_id, .. } | Request::BeginSignInWithDrive { apple_id, .. } => {
            reply.account.apple_id = apple_id;
            reply.needs_2fa = true;
            reply.message = "Preview · Enter any six digits".into()
        }
        Request::Resend2fa => {
            reply.needs_2fa = true;
            reply.message = "Preview · New code requested".into()
        }
        Request::Submit2fa { .. } => {
            reply.account = Account::mock();
            reply.account.apple_id = account.apple_id.clone();
        }
        Request::SignOut => reply.account = Account::default(),
        _ => reply.message = "Preview · All services checked".into(),
    }
    reply
}
impl SignIn for Hub {
    fn login(&mut self) -> &mut Login {
        self.login.as_mut().unwrap()
    }
    fn cancel(&mut self) {
        if !self.chrome.busy {
            let pending = self.login.take().is_some_and(|l| l.verify);
            self.chrome.note.clear();
            if pending && !self.chrome.mock {
                self.send(Request::CancelSignIn)
            }
        }
    }
    fn resend(&mut self) {
        self.send(Request::Resend2fa)
    }
    fn submit(&mut self) {
        if self.chrome.busy {
            return;
        }
        let req = match self.login().take() {
            Ok(Input::Credentials(apple_id, password)) if self.login().with_drive => {
                Request::BeginSignInWithDrive { apple_id, password }
            }
            Ok(Input::Credentials(apple_id, password)) => {
                Request::BeginSignIn { apple_id, password }
            }
            Ok(Input::Code(code)) => Request::Submit2fa { code },
            Err(e) => return self.chrome.notice(Err(e)),
        };
        self.send(req)
    }
}
fn symbol(service: Service, t: Theme) -> (&'static Icon, Color) {
    match service {
        Service::Passwords => (&icons::KEY_FILL_RING, t.indigo),
        Service::Messages => (&icons::MESSAGE, Color::srgb(0x27be57)),
        Service::Music => (&icons::MUSIC, Color::srgb(0xf2335c)),
        Service::Drive => (&icons::CLOUD, t.blue),
    }
}
fn header(s: &Hub, t: Theme) -> El {
    let a = &s.account;
    if a.signed_in {
        account_header(
            &a.display_name,
            &a.apple_id,
            None,
            &initials(&a.display_name),
            None,
            t,
        )
    } else {
        account_header("Sign In", "with Apple Account", None, "+", None, t)
    }
}
fn view(s: &Hub, cx: &mut Cx<Hub>) -> El {
    let (t, m) = s.chrome.theme(cx);
    let mut nav = col().w_full().gap(4.).child(
        row()
            .px(10.)
            .pt(2.)
            .pb(4.)
            .center_y()
            .gap(6.)
            .child(ic(&APPLE_LOGO, 13., t.text2))
            .child(label("APPLE ECOSYSTEM", theme::SMALL, t.text2)),
    );
    for (page, title, icon) in [
        (Page::Home, "Ecosystem", &icons::APPS),
        (Page::Account, "Apple Account", &icons::USER_CIRCLE),
        (Page::Services, "Services", &icons::SETTINGS),
        (Page::Appearance, "Appearance", &icons::SUN),
    ] {
        nav = nav.child(
            nav_row(title, icon, title, None, page == s.page, t)
                .on_press(move |s: &mut Hub| s.page = page),
        );
    }
    let side = s.chrome.sidebar(
        cx,
        header(s, t).key("profile").on_press(|s: &mut Hub| {
            s.page = Page::Account;
            if !s.account.signed_in {
                s.sign_in()
            }
        }),
        nav,
        t,
    );
    let (page, key) = match s.page {
        Page::Home => (dashboard(s, m, t), "home"),
        Page::Account => (account(s, t), "account"),
        Page::Services => (services(s, t), "services"),
        Page::Appearance => (appearance(s, t), "appearance"),
    };
    let mut root = s.chrome.shell(m, side, page, key, t);
    if let Some(login) = &s.login {
        root = root.child(sheet::<Hub>(
            login,
            &s.chrome,
            true,
            s.eco
                .drive
                .as_ref()
                .is_some_and(|d| d.auth_state == drive::Auth::SignedOut),
            t,
        ))
    }
    if s.confirm {
        root = root.child(confirm_sheet(
            "sign-out",
            "Sign Out of Apple Account?",
            "This removes the Hub session. Apps keep their independent sessions.",
            "Sign Out",
            true,
            |s: &mut Hub| {
                s.confirm = false;
                s.send(Request::SignOut)
            },
            |s| s.confirm = false,
            t,
        ))
    }
    full_size_window(cx, root, t)
}
fn tile(s: &Hub, service: Service, t: Theme) -> El {
    let a = s.eco.apps.get(&service).cloned().unwrap_or_default();
    let (icon, color) = symbol(service, t);
    let mut badge = if a.connected { "Connected" } else { "Setup" };
    let mut good = a.connected;
    let mut second = None;
    let (label, action) = if !s.eco.apps.contains_key(&service) {
        badge = "Checking";
        ("Refresh", None)
    } else if !a.installed {
        badge = "Missing";
        good = false;
        ("Install", Some(Action::Install(service)))
    } else if service == Service::Drive {
        if let Some(d) = &s.eco.drive {
            badge = d.health();
            good = d.mounted && d.last_error.is_none();
            second = Some(
                secondary_btn("configure", None, "Configure", t)
                    .on_press(|s: &mut Hub| s.action(Action::Launch(Service::Drive, false))),
            );
            if d.mounted {
                ("Open Folder", Some(Action::Folder(d.mount_path.clone())))
            } else {
                ("Mount", Some(Action::Mount))
            }
        } else {
            badge = "Check CLI";
            ("Configure", Some(Action::Launch(service, false)))
        }
    } else {
        if !a.connected {
            second = Some(
                secondary_btn(
                    &format!("setup-{service:?}"),
                    None,
                    if service == Service::Music {
                        "Sign In"
                    } else {
                        "Finish Setup"
                    },
                    t,
                )
                .on_press(move |s: &mut Hub| s.action(Action::Launch(service, true))),
            )
        }
        ("Open", Some(Action::Launch(service, false)))
    };
    let primary =
        accent_btn(&format!("open-{service:?}"), None, label, t).on_press(move |s: &mut Hub| {
            match action.clone() {
                Some(a) => s.action(a),
                None => s.refresh(),
            }
        });
    service_card(
        service.name(),
        &a.detail,
        badge,
        if good { t.green } else { t.orange },
        glyph(icon, color, 42.),
        primary,
        second,
        t,
    )
}
fn dashboard(s: &Hub, m: ShellMetrics, t: Theme) -> El {
    let mut page = col().w_full().gap(20.).child(
        col()
            .w_full()
            .gap(5.)
            .child(
                row()
                    .center_y()
                    .gap(10.)
                    .child(ic(&APPLE_LOGO, 26., t.text))
                    .child(label("Apple Ecosystem", theme::HERO_TITLE, t.text)),
            )
            .child(label_wrap(
                "One account for Passwords, Messages, Music, and iCloud Drive",
                theme::BODY,
                t.text2,
            )),
    );
    if !s.account.signed_in {
        page = page.child(apple_card(
            two_line_row(
                Some(ic(&icons::USER_CIRCLE, 28., t.accent_text)),
                "Sign In with Apple Account",
                "Connect your apps and review any remaining setup.",
                Some(accent_btn("begin", None, "Sign In", t).on_press(Hub::sign_in)),
                t,
            ),
            t,
        ));
    }
    for pair in Service::ALL.chunks(2) {
        if m.width < 980. {
            for service in pair {
                page = page.child(tile(s, *service, t))
            }
        } else {
            page = page.child(
                row()
                    .w_full()
                    .gap(16.)
                    .child(flex_col().child(tile(s, pair[0], t)))
                    .child(flex_col().child(tile(s, pair[1], t))),
            )
        }
    }
    if let Some(d) = &s.eco.drive
        && let (Some(used), Some(total)) = (d.storage_used_bytes, d.storage_total_bytes)
    {
        page = page.child(card(
            storage_meter(
                used,
                total,
                &format!("iCloud Storage    ·    {}", d.quota()),
                t,
            ),
            t,
        ))
    }
    page.child(divider(t)).child(
        actions()
            .child(
                secondary_btn("refresh", Some(&icons::REFRESH), "Refresh Status", t)
                    .on_press(Hub::refresh),
            )
            .child(spacer())
            .child(
                secondary_btn(
                    "go-account",
                    Some(&icons::USER_CIRCLE),
                    "Open Account Setup",
                    t,
                )
                .on_press(|s: &mut Hub| s.page = Page::Account),
            ),
    )
}
fn account(s: &Hub, t: Theme) -> El {
    let mut page = stack().child(page_header(
        "Apple Account",
        Some("Sign in once, then finish any steps required by each service."),
        None,
        t,
    ));
    if !s.account.signed_in {
        return page.child(card(
            stack().child(header(s, t)).child(
                accent_btn("sign-in", None, "Sign In with Apple Account", t).on_press(Hub::sign_in),
            ),
            t,
        ));
    }
    page = page
        .child(card(
            actions().child(flex_col().child(header(s, t))).child(
                destructive_btn("logout", None, "Sign Out", t)
                    .on_press(|s: &mut Hub| s.confirm = true),
            ),
            t,
        ))
        .child(section_header(
            "Ecosystem Readiness",
            Some(
                secondary_btn("check", Some(&icons::REFRESH), "Check Health", t)
                    .on_press(|s: &mut Hub| s.send(Request::RefreshHealth)),
            ),
            t,
        ));
    let mut list = col().w_full();
    for service in Service::ALL {
        let app = s.eco.apps.get(&service).cloned().unwrap_or_default();
        let linked = app.matches(&s.account);
        let (i, c) = symbol(service, t);
        let step = if linked {
            "Connected to this Apple Account"
        } else if app.connected && app.email.is_none() {
            "Signed in separately · Confirm the account in the app"
        } else if app.connected {
            "A different account is signed in"
        } else if service == Service::Messages && !s.eco.signer {
            "SEP signer unavailable · Check device requirements"
        } else {
            service.step()
        };
        let button = secondary_btn(
            &format!("provision-{service:?}"),
            None,
            if !app.installed {
                "Install"
            } else if linked {
                "Open"
            } else {
                "Finish Setup"
            },
            t,
        )
        .on_press(move |s: &mut Hub| {
            if !app.installed {
                s.action(Action::Install(service))
            } else if linked {
                s.action(Action::Launch(service, false))
            } else {
                s.send(Request::ProvisionService { service })
            }
        });
        list = list.child(two_line_row(
            Some(glyph(i, c, 34.)),
            service.name(),
            step,
            Some(button),
            t,
        ))
    }
    page.child(apple_card(list, t))
}
fn services(s: &Hub, t: Theme) -> El {
    let mut list = col().w_full();
    for unit in registry::UNITS {
        let state = s
            .eco
            .units
            .get(unit)
            .map(String::as_str)
            .unwrap_or("unknown");
        let on = state == "active";
        let button = secondary_btn(unit, None, if on { "Stop" } else { "Start" }, t)
            .on_press(move |s: &mut Hub| s.action(Action::Unit(unit, !on)));
        list = list.child(two_line_row(
            Some(ic(&icons::BOLT, 20., if on { t.green } else { t.orange })),
            unit,
            state,
            Some(button),
            t,
        ))
    }
    stack()
        .child(page_header(
            "Services",
            Some("Background services for this Linux user"),
            Some(
                secondary_btn("refresh-services", Some(&icons::REFRESH), "Refresh", t)
                    .on_press(Hub::refresh),
            ),
            t,
        ))
        .child(apple_card(list, t))
        .child(label_wrap(
            "Stopping icloud.service unmounts Drive. Finish active sync operations first.",
            theme::SUBHEAD,
            t.text2,
        ))
}
fn appearance(s: &Hub, t: Theme) -> El {
    let prefs = s.chrome.prefs;
    let choices = [Appearance::System, Appearance::Dark, Appearance::Light];
    let scheme = segmented_pill(
        "theme",
        &["System", "Dark", "Light"],
        choices
            .iter()
            .position(|v| *v == prefs.appearance)
            .unwrap_or_default(),
        move |s: &mut Hub, i| {
            s.chrome.prefs.appearance = choices[i];
            s.save()
        },
        t,
    );
    let mut palette = row().gap(10.);
    for (accent, name) in Accent::PRESETS {
        let (c, _) = accent.colors(t.dark);
        palette = palette.child(
            el().key(name)
                .role("button")
                .focusable(true)
                .label(name)
                .size(25., 25.)
                .radius(13.)
                .fill(c)
                .center()
                .child_opt((accent == prefs.accent).then(|| ic(&icons::CHECK, 15., Color::WHITE)))
                .on_press(move |s: &mut Hub| {
                    s.chrome.prefs.accent = accent;
                    s.save()
                }),
        )
    }
    let power =
        switch_control("power", prefs.low_power, "Reduce Motion", t).on_press(|s: &mut Hub| {
            s.chrome.prefs.low_power = !s.chrome.prefs.low_power;
            s.save()
        });
    let opaque = switch_control(
        "opaque",
        prefs.reduced_transparency,
        "Reduce Transparency",
        t,
    )
    .on_press(|s: &mut Hub| {
        s.chrome.prefs.reduced_transparency = !s.chrome.prefs.reduced_transparency;
        s.save()
    });
    stack()
        .child(page_header(
            "Appearance",
            Some("Shared by Apple Hub and iCloud Drive"),
            None,
            t,
        ))
        .child(card(
            stack().child(kv_row("Appearance", scheme, t)).child(kv_row(
                "Accent color",
                palette,
                t,
            )),
            t,
        ))
        .child(apple_card(
            col()
                .w_full()
                .child(two_line_row(
                    None,
                    "Reduce Motion",
                    "Limit decorative motion while using the app.",
                    Some(power),
                    t,
                ))
                .child(two_line_row(
                    None,
                    "Reduce Transparency",
                    "Use an opaque sidebar.",
                    Some(opaque),
                    t,
                )),
            t,
        ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_services_only() {
        let eco = Ecosystem::mock();
        assert_eq!(eco.apps.len(), 4);
        assert_eq!(eco.units.len(), 5);
        assert_eq!(
            Service::ALL.map(Service::name),
            ["Passwords", "Messages", "Music", "iCloud Drive"]
        );
        assert!(eco.links(&Account::mock()).values().all(|v| *v));
    }
    #[test]
    fn mismatching_identity_is_not_linked() {
        let mut account = Account::mock();
        account.apple_id = "another@example.com".into();
        assert!(Ecosystem::mock().links(&account).values().all(|v| !*v))
    }
    #[test]
    fn mock_wizard_and_sign_out() {
        let mut response = simulate(
            Request::BeginSignIn {
                apple_id: "test@example.org".into(),
                password: String::from("mock").into(),
            },
            &Account::default(),
        );
        assert!(response.needs_2fa);
        assert!(!response.account.signed_in);
        response = simulate(Request::Resend2fa, &response.account);
        assert!(response.needs_2fa);
        response = simulate(
            Request::Submit2fa {
                code: "012345".into(),
            },
            &response.account,
        );
        assert!(response.account.signed_in);
        assert_eq!(response.account.apple_id, "test@example.org");
        assert_eq!(
            simulate(Request::SignOut, &response.account).account,
            Account::default()
        )
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    #[test]
    fn navigate_and_paste_verification() {
        let app = App::new(AppSpec::without_init("Hub test", (1190., 620.), view));
        let state = initial(app.handle(), true, Page::Home);
        let mut rt = rune::Runtime::new(state, view, (1190., 620.), rune::Env::new(true, 1.));
        rt.frame(0.);
        assert!(!rt.animating());
        for (title, page) in [
            ("Services", Page::Services),
            ("Appearance", Page::Appearance),
            ("Apple Account", Page::Account),
        ] {
            rt.click(title);
            rt.frame(0.1);
            assert!(rt.state.page == page)
        }
        rt.click("logout");
        rt.frame(0.1);
        assert!(rt.state.confirm);
        rt.click("sign-out-confirm");
        rt.frame(0.1);
        assert!(!rt.state.account.signed_in);
        rt.click("sign-in");
        rt.frame(0.1);
        let login = rt.state.login();
        login.id = rune::TextEdit::new("sam@example.com");
        login.password.replace_str("mock");
        rt.frame(0.1);
        rt.click("submit");
        rt.frame(0.1);
        assert!(rt.state.login().verify);
        assert!(rt.state.login().password.is_empty());
        rt.click("verification");
        rt.frame(0.1);
        rt.paste("Code 012-345");
        rt.frame(0.1);
        assert_eq!(rt.state.login().code.text, "012345");
        rt.click("submit");
        rt.frame(0.1);
        assert!(rt.state.account.signed_in);
        assert!(rt.state.login.is_none());
    }
}
