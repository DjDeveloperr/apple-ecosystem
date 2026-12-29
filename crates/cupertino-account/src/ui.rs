//! Event-driven window chrome and the shared credential sheet.
use super::*;
use cupertino_kit::*;
use rune::{AppHandle, Color, Cx, El, Icon, ScrollSpec, SecretInput, TextEdit, col, el, row};
use zeroize::Zeroizing;

pub struct Chrome {
    glass: LibGlassBridge,
    pub prefs: Preferences,
    pub mock: bool,
    pub activity: WindowActivity,
    pub busy: bool,
    pub note: String,
    pub error: bool,
}
impl Chrome {
    pub fn new(mock: bool) -> Self {
        let mut prefs = if mock {
            Preferences::default()
        } else {
            Preferences::read()
        };
        if rune::extra_args().iter().any(|a| a == "--light") {
            prefs.appearance = Appearance::Light
        }
        Self {
            glass: LibGlassBridge::open(1),
            prefs,
            mock,
            activity: WindowActivity::Focused,
            busy: false,
            note: String::new(),
            error: false,
        }
    }
    pub fn visible(&mut self, visible: bool) {
        self.activity = if visible {
            WindowActivity::Focused
        } else {
            self.glass.clear();
            WindowActivity::Hidden
        };
    }
    pub fn focus(&mut self, focused: bool) {
        if self.activity.is_visible() {
            self.activity = if focused {
                WindowActivity::Focused
            } else {
                WindowActivity::Unfocused
            }
        }
    }
    pub fn theme<S: 'static>(&self, cx: &mut Cx<S>) -> (Theme, ShellMetrics) {
        let (w, h) = cx.window_size();
        let mut m = ShellMetrics::compute(w, h);
        m.sidebar_w = if w >= 990. { 268. } else { 230. };
        m.sidebar_overlay = false;
        let dark = self.prefs.appearance.is_dark(cx.system_dark());
        let live = self.activity.is_visible()
            && !self.prefs.reduced_transparency
            && !cx.system_reduced_transparency()
            && self.glass.plugin_alive();
        if live {
            self.glass.sync_sidebar(w, h, m.sidebar_w, !dark)
        } else {
            self.glass.clear()
        }
        let mut t = Theme::resolve_with_glass(dark, cx.env().scale, self.prefs.accent, live);
        t.reduced_motion = cx.is_reduced_motion()
            || self.prefs.low_power
            || self.activity != WindowActivity::Focused;
        cx.focus_ring(2., 2., t.accent.alpha(0.5));
        (t, m)
    }
    pub fn notice(&mut self, result: Result<String>) {
        self.error = result.is_err();
        self.note = result.unwrap_or_else(|e| e);
        self.busy = false;
    }
    pub fn sidebar(&self, header: El, nav: El, t: Theme) -> El {
        col()
            .w_full()
            .h_full()
            .px(12.)
            .pb(16.)
            .gap(12.)
            .child(window_titlebar_drag_area(32., el()))
            .child(header)
            .child(divider(t))
            .child(nav)
            .child(spacer())
            .child(
                row()
                    .px(10.)
                    .center_y()
                    .gap(7.)
                    .child(ic(
                        if self.mock {
                            &icons::SPARKLES
                        } else {
                            &icons::BOLT
                        },
                        14.,
                        t.text2,
                    ))
                    .child(label(
                        if self.mock {
                            "Preview · Sample data"
                        } else if self.prefs.low_power {
                            "Low Power Mode"
                        } else {
                            "Apple Ecosystem"
                        },
                        theme::SMALL,
                        t.text2,
                    )),
            )
    }
    pub fn notice_el(&self, t: Theme) -> Option<El> {
        (!self.note.is_empty()).then(|| {
            label_wrap(
                &self.note,
                theme::SUBHEAD,
                if self.error { t.red } else { t.text2 },
            )
        })
    }
    pub fn shell(&self, m: ShellMetrics, side: El, page: El, key: &str, t: Theme) -> El {
        let body = col()
            .w_full()
            .h_full()
            .child(window_titlebar_drag_area(26., el()))
            .child(
                col()
                    .key(key)
                    .w_full()
                    .grow(1.)
                    .shrink()
                    .min_h(0.)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        col()
                            .w_full()
                            .px(if m.width > 1000. { 36. } else { 20. })
                            .pt(10.)
                            .pb(28.)
                            .gap(16.)
                            .child(page),
                    ),
            )
            .child_opt(
                self.notice_el(t)
                    .map(|n| col().w_full().px(26.).py(12.).child(n)),
            );
        split_shell(m, Some(side), body, None, t)
    }
}
pub fn worker<S: 'static, T: Send + 'static>(
    handle: &AppHandle<S>,
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut S, T) + Send + 'static,
) {
    let handle = handle.clone();
    std::thread::spawn(move || {
        let result = job();
        handle.update(move |s, _| done(s, result));
        handle.wake();
    });
}
pub fn glyph(icon: &'static Icon, color: Color, size: f32) -> El {
    el().size(size, size)
        .radius(size * 0.26)
        .continuous_corners()
        .fill(color)
        .center()
        .child(ic(icon, size * 0.61, Color::WHITE))
}
pub fn stack() -> El {
    col().w_full().gap(16.)
}
pub fn actions() -> El {
    row().w_full().gap(8.).center_y()
}
pub fn card(body: El, t: Theme) -> El {
    apple_card(col().w_full().px(18.).py(17.).gap(12.).child(body), t)
}
pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|s| s.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

pub struct Login {
    pub id: TextEdit,
    pub password: SecretInput,
    pub code: TextEdit,
    pub verify: bool,
    pub with_drive: bool,
}
pub enum Input {
    Credentials(String, Zeroizing<String>),
    Code(String),
}
impl Login {
    pub fn new(id: &str, verify: bool) -> Self {
        Self {
            id: TextEdit::new(id),
            password: SecretInput::empty(),
            code: TextEdit::new(""),
            verify,
            with_drive: false,
        }
    }
    pub fn take(&mut self) -> Result<Input> {
        if self.verify {
            if !ipc::valid_code(&self.code.text) {
                return Err("Enter the six-digit code".into());
            }
            let code = self.code.text.clone();
            self.code.clear();
            Ok(Input::Code(code))
        } else {
            let id = self.id.text.trim().to_owned();
            if id.is_empty() || self.password.is_empty() {
                return Err("Enter your Apple ID and password".into());
            }
            let password = self
                .password
                .expose_secret(|p| Zeroizing::new(p.to_string()));
            self.password.clear_and_hide();
            Ok(Input::Credentials(id, password))
        }
    }
}
pub trait SignIn: 'static {
    fn login(&mut self) -> &mut Login;
    fn submit(&mut self);
    fn cancel(&mut self);
    fn resend(&mut self) {}
}
pub fn sheet<S: SignIn>(
    login: &Login,
    chrome: &Chrome,
    hub: bool,
    allow_drive: bool,
    t: Theme,
) -> El {
    let mut body = stack().child(label(
        if login.verify {
            "Verification Code"
        } else if hub {
            "Sign In with Apple Account"
        } else {
            "Sign In to iCloud Drive"
        },
        theme::PAGE_TITLE,
        t.text,
    ));
    if login.verify {
        body = body
            .child(label_wrap(
                "Enter the six-digit code from Apple. You can paste the entire code.",
                theme::BODY,
                t.text2,
            ))
            .child(verification_code_field(
                "verification",
                &login.code,
                |s: &mut S| &mut s.login().code,
                |s, _| s.submit(),
                t,
            ));
    } else {
        body = body
            .child(labeled_text_field(
                "apple-id",
                "apple-id-input",
                "Apple ID",
                "name@example.com",
                &login.id,
                |s: &mut S| &mut s.login().id,
                Some(|_: &mut S, tx: &mut rune::Tx| tx.focus("password-input", true)),
                t,
            ))
            .child(labeled_secret_field(
                "password",
                "password-input",
                "Password",
                "Required",
                &login.password,
                |s: &mut S| &mut s.login().password,
                Some(|s: &mut S, _: &mut rune::Tx| s.submit()),
                t,
            ));
        if allow_drive {
            body = body.child(kv_row(
                "Also sign in to iCloud Drive",
                switch_control(
                    "also-drive",
                    login.with_drive,
                    "Also sign in to iCloud Drive",
                    t,
                )
                .on_press(|s: &mut S| s.login().with_drive = !s.login().with_drive),
                t,
            ));
        }
    }
    let buttons = actions()
        .child_opt(
            (hub && login.verify)
                .then(|| secondary_btn("resend", None, "Resend", t).on_press(S::resend)),
        )
        .child(spacer())
        .child(secondary_btn("cancel", None, "Cancel", t).on_press(S::cancel))
        .child(
            accent_btn(
                "submit",
                None,
                if chrome.busy {
                    "Working…"
                } else if login.verify {
                    "Verify"
                } else {
                    "Sign In"
                },
                t,
            )
            .on_press(S::submit),
        );
    modal_sheet_dismiss(
        "sign-in",
        440.,
        body.child_opt(chrome.notice_el(t)).child(buttons),
        t,
        S::cancel,
    )
}
