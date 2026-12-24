//! What the RDP settings page shows beyond `rdp`, by tab: session limits and shadowing, device redirection and
//! start program, logon hardening (lockout policy, Remote Desktop Users), transport options, and
//! the service / licensing tools. Toggles apply at once; typed values save with their card's button.

use super::kit::{self, Icon, Setting, Tone, Variant, row};
use super::rdp::{Tab, locked as locked_by_policy};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, store, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::accounts::LockoutPolicy;
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::rdpextras::{Licensing, RdpExtras, RdpExtrasView, ShadowMode};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::{paths, rdpfile};

struct Inputs {
    idle: Entity<TextInput>,
    disconnected: Entity<TextInput>,
    session: Entity<TextInput>,
    max_conn: Entity<TextInput>,
    keep_alive: Entity<TextInput>,
    program: Entity<TextInput>,
    lk_threshold: Entity<TextInput>,
    lk_duration: Entity<TextInput>,
    lk_window: Entity<TextInput>,
    user: Entity<TextInput>,
    file_address: Entity<TextInput>,
    file_user: Entity<TextInput>,
}

pub struct RdpExtrasPanel {
    /// The open tab, set by the page.
    pub tab: Tab,
    store: Entity<Store>,
    view: Option<RdpExtrasView>,
    lockout: Option<LockoutPolicy>,
    users: Option<Vec<String>>,
    licensing: Option<Licensing>,
    licensing_busy: bool,
    error: Option<SharedString>,
    inputs: Inputs,
    was_visible: bool,
    /// The address filled in by itself; anything else in the field was typed.
    auto_address: String,
    /// A change is on its way to the service.
    busy: bool,
}

fn input(he: &str, en: &str, cx: &mut Context<RdpExtrasPanel>) -> Entity<TextInput> {
    let i = cx.new(|cx| {
        let mut i = TextInput::localized(he, en, cx);
        i.set_ltr(true);
        i
    });
    cx.observe(&i, |_, _, cx| cx.notify()).detach();
    i
}

/// Empty = None; otherwise a whole number.
fn opt_num(s: &str) -> Result<Option<u32>, ()> {
    let s = s.trim();
    if s.is_empty() { Ok(None) } else { s.parse().map(Some).map_err(|_| ()) }
}

impl RdpExtrasPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this, _, cx| {
            let st = this.store.read(cx);
            let visible = st.page == Page::Rdp && st.service == ServiceStatus::Running;
            if visible && !this.was_visible {
                this.load(cx);
            }
            this.was_visible = visible;
        })
        .detach();
        let mut num = |he: &str, en: &str| input(he, en, cx);
        let inputs = Inputs {
            idle: num("בלי הגבלה", "No limit"),
            disconnected: num("בלי הגבלה", "No limit"),
            session: num("בלי הגבלה", "No limit"),
            max_conn: num("בלי הגבלה", "No limit"),
            keep_alive: num("כבוי", "Off"),
            program: num(r"C:\Program Files\App\app.exe", r"C:\Program Files\App\app.exe"),
            lk_threshold: num("0", "0"),
            lk_duration: num("15", "15"),
            lk_window: num("15", "15"),
            user: num("שם משתמש", "User name"),
            file_address: num("כתובת או שם מחשב", "Address or computer name"),
            file_user: num("שם משתמש", "User name"),
        };
        RdpExtrasPanel {
            tab: Tab::General,
            store,
            view: None,
            lockout: None,
            users: None,
            licensing: None,
            licensing_busy: false,
            error: None,
            inputs,
            was_visible: false,
            auto_address: String::new(),
            busy: false,
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.inputs.file_address.read(cx).text() == self.auto_address {
            self.auto_address = default_address(cx);
            let a = self.auto_address.clone();
            self.inputs.file_address.update(cx, |i, cx| i.set_text(a, cx));
        }
        let this = cx.weak_entity();
        call(cx, Request::RdpExtras, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Response::RdpExtras(v)) => s.show(v, cx),
                    Ok(_) => s.error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => s.error = Some(e.into()),
                }
                cx.notify();
            });
        });
        let this = cx.weak_entity();
        call(cx, Request::Lockout, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                // The same policy again must not wipe what is being typed.
                if let Ok(Response::Lockout(p)) = r
                    && s.lockout.as_ref() != Some(&p)
                {
                    s.show_lockout(p, cx);
                }
                cx.notify();
            });
        });
        let this = cx.weak_entity();
        call(cx, Request::RdpUsers, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                if let Ok(Response::RdpUsers(u)) = r {
                    s.users = Some(u);
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, v: RdpExtrasView, cx: &mut Context<Self>) {
        let e = &v.extras;
        let old = self.view.as_ref().map(|v| &v.extras);
        // Only values that changed: flipping a switch must not wipe a limit being typed.
        let put = |i: &Entity<TextInput>, get: fn(&RdpExtras) -> String, cx: &mut Context<Self>| {
            let text = get(e);
            if old.map(get).as_ref() != Some(&text) {
                i.update(cx, |i, cx| i.set_text(text, cx))
            }
        };
        fn num(n: Option<u32>) -> String {
            n.map(|n| n.to_string()).unwrap_or_default()
        }
        put(&self.inputs.idle, |e| num(e.idle_limit_min), cx);
        put(&self.inputs.disconnected, |e| num(e.disconnected_limit_min), cx);
        put(&self.inputs.session, |e| num(e.session_limit_min), cx);
        put(&self.inputs.max_conn, |e| num(e.max_connections), cx);
        put(&self.inputs.keep_alive, |e| num(e.keep_alive_min), cx);
        put(&self.inputs.program, |e| e.initial_program.clone().unwrap_or_default(), cx);
        self.view = Some(v);
        self.error = None;
    }

    fn show_lockout(&mut self, p: LockoutPolicy, cx: &mut Context<Self>) {
        let put = |i: &Entity<TextInput>, n: u32, cx: &mut Context<Self>| i.update(cx, |i, cx| i.set_text(n.to_string(), cx));
        put(&self.inputs.lk_threshold, p.threshold, cx);
        put(&self.inputs.lk_duration, p.duration_min, cx);
        put(&self.inputs.lk_window, p.window_min, cx);
        self.lockout = Some(p);
    }

    fn text(&self, i: &Entity<TextInput>, cx: &App) -> String {
        i.read(cx).text().to_string()
    }
}

/// Ignored while another change is on its way: `new` carries every field, so it would undo that one.
fn apply(this: WeakEntity<RdpExtrasPanel>, new: RdpExtras, cx: &mut App) {
    if !this.update(cx, |s, _| !std::mem::replace(&mut s.busy, true)).unwrap_or(false) {
        return;
    }
    call(cx, Request::SetRdpExtras(new), move |r, cx| {
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            match r {
                Ok(Response::RdpExtras(v)) => {
                    toast(cx, t("נשמר. חל על חיבורים חדשים.", "Saved. Applies to new connections."), ToastKind::Ok);
                    s.show(v, cx);
                }
                Ok(_) => {}
                Err(e) => {
                    toast(cx, e, ToastKind::Error);
                    s.load(cx);
                }
            }
            cx.notify();
        });
    });
}

/// A switch, or the Group Policy mark when the field is locked.
fn switch(row: Setting, id: &'static str, on: bool, locked: bool, flip: impl Fn(&mut App) + 'static) -> Div {
    if locked { row.end(locked_by_policy()) } else { row.end(kit::toggle(id, on).on_click(move |_, _, cx| flip(cx))) }
}

fn minutes() -> SharedString {
    t("דקות", "minutes")
}

/// The button that saves a stack's typed values, under its controls.
fn save_row(button: impl IntoElement) -> Div {
    row().pt(px(th::S_8)).child(div().flex_1()).child(button)
}

impl Render for RdpExtrasPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(v) = self.view.clone() else {
            return div().children(self.error.clone().map(|e| {
                kit::banner(Tone::Bad, t("לא ניתן לקרוא את הגדרות הסשנים", "Cannot read the session settings"), Some(e))
            }));
        };
        let e = v.extras.clone();
        let locked = |f: &str| v.policy.iter().any(|p| p == f);
        let weak = cx.weak_entity();

        // A switch that flips one field of `e` and applies it.
        macro_rules! flip {
            ($id:literal, $row:expr, $field:ident, $lock:literal) => {{
                let w = weak.clone();
                let e2 = e.clone();
                switch($row, $id, e.$field, locked($lock), move |cx| {
                    let mut n = e2.clone();
                    n.$field = !n.$field;
                    apply(w.clone(), n, cx)
                })
            }};
        }

        // ---- sessions
        let w = weak.clone();
        let e2 = e.clone();
        let save_limits = kit::button("rdpx-save-limits", t("שמור הגבלות", "Save limits"), Variant::Standard).on_click(move |_, _, cx| {
            let Some(this) = w.upgrade() else { return };
            let (idle, disc, sess, maxc) = {
                let s = this.read(cx);
                (
                    s.text(&s.inputs.idle, cx),
                    s.text(&s.inputs.disconnected, cx),
                    s.text(&s.inputs.session, cx),
                    s.text(&s.inputs.max_conn, cx),
                )
            };
            let parsed = (opt_num(&idle), opt_num(&disc), opt_num(&sess), opt_num(&maxc));
            let (Ok(idle), Ok(disc), Ok(sess), Ok(maxc)) = parsed else {
                toast(cx, t("יש להזין מספרים שלמים, או להשאיר ריק ללא הגבלה.", "Enter whole numbers, or leave empty for no limit."), ToastKind::Error);
                return;
            };
            let n = RdpExtras { idle_limit_min: idle, disconnected_limit_min: disc, session_limit_min: sess, max_connections: maxc, ..e2.clone() };
            apply(w.clone(), n, cx);
        });
        // A locked limit that is not being changed does not stop the others from being saved.
        let limits_locked = ["idle_limit", "disconnected_limit", "session_limit", "max_connections"].iter().all(|f| locked(f));
        let w = weak.clone();
        let e2 = e.clone();
        let shadow = if locked("shadow") {
            locked_by_policy()
        } else {
            kit::combo(
                "rdpx-shadow",
                kit::choices([
                    t("כבוי", "Off"),
                    t("שליטה, באישור המשתמש", "Control, with consent"),
                    t("שליטה, בלי לשאול", "Control, without asking"),
                    t("צפייה, באישור המשתמש", "View, with consent"),
                    t("צפייה, בלי לשאול", "View, without asking"),
                ]),
                ShadowMode::ALL.iter().position(|m| *m == e.shadow).unwrap_or(1),
                move |i, _, cx| apply(w.clone(), RdpExtras { shadow: ShadowMode::ALL[i], ..e2.clone() }, cx),
            )
        };
        let limit = |row: Setting, i: &Entity<TextInput>, unit: SharedString, lock: &str| {
            if locked(lock) { row.end(locked_by_policy()) } else { row.end(kit::number(i.clone(), unit)) }
        };
        let i = &self.inputs;
        let limits = kit::group(t("הגבלות זמן", "Time limits"))
            .child(kit::stack(vec![
                limit(kit::setting(t("ניתוק אחרי חוסר פעילות", "Disconnect when idle for"))
                    .sub(t("כשאף אחד לא מזיז עכבר או מקליד. ריק: לא מתנתק", "When nobody moves the mouse or types. Empty: never")), &i.idle, minutes(), "idle_limit"),
                limit(kit::setting(t("סגירת סשן שהתנתק, אחרי", "Close a disconnected session after"))
                    .sub(t("סוגרת גם את התוכניות שנשארו פתוחות. מה שלא נשמר אובד", "Closes its open programs too. Unsaved work is lost")), &i.disconnected, minutes(), "disconnected_limit"),
                limit(kit::setting(t("אורך סשן מרבי", "Longest session"))
                    .sub(t("מהרגע שהתחברו, גם באמצע עבודה. ריק: בלי הגבלה", "From the moment of signing in, even mid-work. Empty: no limit")), &i.session, minutes(), "session_limit"),
                limit(kit::setting(t("מספר חיבורים מרבי", "Most connections at once"))
                    .sub(t("מי שמתחבר מעבר למספר הזה נדחה. ריק: בלי הגבלה", "Anyone past this number is refused. Empty: no limit")), &i.max_conn, t("חיבורים", "users"), "max_connections"),
            ]))
            .when(!limits_locked, |d| d.child(save_row(save_limits)));
        let sessions = kit::group(t("התנהגות הסשן", "Session behavior")).child(kit::stack(vec![
            flip!(
                "rdpx-end",
                kit::setting(t("לסגור סשן שהגיע להגבלה", "Close a session that reaches a limit"))
                    .sub(t("כבוי: הסשן רק מתנתק, והתוכניות נשארות פתוחות", "Off: it only disconnects, and its programs stay open")),
                end_on_limit,
                "end_on_limit"
            ),
            flip!("rdpx-single", kit::setting(t("סשן אחד לכל משתמש", "One session per user"))
                    .sub(t("התחברות נוספת חוזרת לאותו סשן. כבוי: נפתח סשן חדש", "Signing in again returns to the same session. Off: a new one opens")), single_session_per_user, "single_session"),
            kit::setting(t("צפייה והשתלטות של מנהל", "Admin viewing and control"))
                .sub(t("מה מותר למנהל לעשות בסשן של משתמש אחר (Shadow)", "What an admin may do in another user's session (shadowing)"))
                .end(shadow),
        ]));

        // ---- redirection + start program
        let w = weak.clone();
        let e2 = e.clone();
        let program_locked = locked("initial_program");
        let save_program = kit::button("rdpx-program", t("שמור", "Save"), Variant::Standard).on_click(move |_, _, cx| {
            let Some(this) = w.upgrade() else { return };
            let p = { let s = this.read(cx); s.text(&s.inputs.program, cx) };
            let p = p.trim().to_string();
            let n = RdpExtras { initial_program: (!p.is_empty()).then_some(p.clone()), ..e2.clone() };
            if p.is_empty() {
                apply(w.clone(), n, cx);
                return;
            }
            let w = w.clone();
            confirm(
                cx,
                t("להפעיל תוכנה במקום שולחן העבודה?", "Run a program instead of the desktop?"),
                t(
                    format!("כל חיבור RDP חדש, כולל של מנהלים, יפתח רק את {p}, והסשן ייסגר כשהיא נסגרת. ודא שזו התוכנה הנכונה. כדי לבטל, רוקן את השדה ושמור."),
                    format!("Every new RDP connection, admins included, opens only {p}, and the session ends when it closes. Make sure it is the right program. To undo, clear the field and save."),
                ),
                t("שמור", "Save"),
                true,
                move |_, cx| apply(w.clone(), n.clone(), cx),
            );
        });
        let redirection = kit::group(t("מה עובר בין המחשבים", "Shared between the computers"))
            .child(kit::stack(vec![
                flip!("rdpx-clip", kit::setting(t("לוח העתקה", "Clipboard"))
                    .sub(t("העתקה והדבקה בין השרת למחשב של מי שמתחבר", "Copy and paste between the server and the user's own computer")), clipboard, "clipboard"),
                flip!("rdpx-drives", kit::setting(t("כוננים", "Drives"))
                    .sub(t("הכוננים של מי שמתחבר מופיעים בשרת, להעברת קבצים", "The user's own drives appear on the server, to move files")), drives, "drives"),
                flip!("rdpx-printers", kit::setting(t("מדפסות", "Printers"))
                    .sub(t("הדפסה מהשרת במדפסת של מי שמתחבר", "Print from the server on the user's own printer")), printers, "printers"),
                flip!("rdpx-audio", kit::setting(t("שמע", "Sound"))
                    .sub(t("הצלילים של השרת נשמעים אצל מי שמתחבר", "The server's sound plays on the user's computer")), audio, "audio"),
                flip!("rdpx-mic", kit::setting(t("מיקרופון", "Microphone"))
                    .sub(t("תוכנות בשרת יכולות להקליט מהמיקרופון של מי שמתחבר", "Programs on the server can record from the user's microphone")), audio_capture, "audio_capture"),
                flip!("rdpx-com", kit::setting(t("יציאות COM", "COM ports"))
                    .sub(t("לציוד ישן בחיבור טורי, כמו משקל או קורא ברקוד", "For older serial devices, such as a scale or a barcode reader")), com_ports, "com_ports"),
                flip!("rdpx-pnp", kit::setting(t("התקני USB ו-Plug and Play", "USB and Plug and Play devices"))
                    .sub(t("התקנים שמחוברים אצל מי שמתחבר, כמו מצלמה", "Devices plugged in on the user's side, such as a camera")), pnp, "pnp"),
            ]));
        let program = kit::group(t("תוכנה במקום שולחן העבודה", "Program instead of the desktop")).child(
            kit::setting(t("קובץ התוכנה", "Program file")).icon(Icon::Page).sub(t("רק היא נפתחת, לכל מי שמתחבר, גם למנהלים. ריק: שולחן עבודה רגיל", "Only it opens, for everyone, admins too. Empty: the normal desktop")).card(if program_locked {
                locked_by_policy()
            } else {
                row().items_center().gap(px(th::S_8)).child(div().w(px(260.)).child(self.inputs.program.clone())).child(save_program)
            }),
        );

        // ---- hardening: lockout + RD users
        let w = weak.clone();
        let save_lockout = kit::button("rdpx-lockout", t("שמור נעילה", "Save lockout"), Variant::Standard).on_click(move |_, _, cx| {
            let Some(this) = w.upgrade() else { return };
            let (a, b, c) = {
                let s = this.read(cx);
                (s.text(&s.inputs.lk_threshold, cx), s.text(&s.inputs.lk_duration, cx), s.text(&s.inputs.lk_window, cx))
            };
            let (Ok(threshold), Ok(duration_min), Ok(window_min)) = (a.trim().parse(), b.trim().parse(), c.trim().parse()) else {
                toast(cx, t("יש להזין מספרים שלמים בכל שלושת השדות.", "Enter whole numbers in all three fields."), ToastKind::Error);
                return;
            };
            let w = w.clone();
            call(cx, Request::SetLockout(LockoutPolicy { threshold, duration_min, window_min }), move |r, cx| {
                match r {
                    Ok(Response::Lockout(p)) => {
                        toast(cx, t("מדיניות הנעילה נשמרה.", "Lockout policy saved."), ToastKind::Ok);
                        let _ = w.update(cx, |s, cx| {
                            s.show_lockout(p, cx);
                            cx.notify();
                        });
                    }
                    Ok(_) => {}
                    Err(e) => toast(cx, e, ToastKind::Error),
                }
            });
        });
        let users_rows: Vec<Div> = self
            .users
            .clone()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(i, u)| {
                let w = weak.clone();
                let name = u.clone();
                let (w2, user) = (weak.clone(), u.clone());
                let file = kit::button(("rdpx-user-file", i), t("קובץ חיבור", "Connection file"), Variant::Subtle)
                    .on_click(move |_, _, cx| make_file(w2.clone(), Some(user.clone()), cx));
                kit::setting(kit::ltr(u).into())
                    .end(row().items_center().gap(px(th::S_4)).child(file).child(kit::button(("rdpx-user-rm", i), t("הסר", "Remove"), Variant::Subtle).on_click(move |_, _, cx| {
                        let w = w.clone();
                        let name = name.clone();
                        confirm(
                            cx,
                            t("להסיר מ-Remote Desktop Users?", "Remove from Remote Desktop Users?"),
                            t(
                                format!("{name} לא יוכל יותר להתחבר ב-RDP, אלא אם הוא מנהל מערכת."),
                                format!("{name} can no longer connect over RDP unless they are an administrator."),
                            ),
                            t("הסר", "Remove"),
                            true,
                            move |_, cx| change_user(w.clone(), Request::RemoveRdpUser { name: name.clone() }, cx),
                        );
                    })))
            })
            .collect();
        let w = weak.clone();
        let add_user = kit::button("rdpx-user-add", t("הוסף", "Add"), Variant::Standard).on_click(move |_, _, cx| {
            let Some(this) = w.upgrade() else { return };
            let name = { let s = this.read(cx); s.text(&s.inputs.user, cx) };
            if name.trim().is_empty() {
                return;
            }
            change_user(w.clone(), Request::AddRdpUser { name: name.trim().to_string() }, cx);
        });
        let mut users_rows = users_rows;
        users_rows.push(
            kit::setting(t("הוספת משתמש", "Add a user"))
                .sub(t("שם מקומי, או DOMAIN\\name", "A local name, or DOMAIN\\name"))
                .end(row().items_center().gap(px(th::S_8)).child(div().w(px(200.)).child(self.inputs.user.clone())).child(add_user)),
        );
        let users = kit::group(t("משתמשים מורשים", "Allowed users"))
            .child(kit::stack(users_rows))
            .child(kit::note(if self.users.as_ref().is_some_and(|u| u.is_empty()) {
                t("כרגע רק מנהלי מערכת יכולים להתחבר.", "Right now only administrators can connect.")
            } else {
                t("קבוצת Remote Desktop Users. מנהלי מערכת מורשים תמיד.", "The Remote Desktop Users group. Administrators are always allowed.")
            }));
        let w = weak.clone();
        let make = kit::button("rdpx-file", t("צור קובץ", "Create file"), Variant::Standard).on_click(move |_, _, cx| make_file(w.clone(), None, cx));
        let files = kit::group(t("קובץ חיבור מוכן (RDP)", "Ready-made connection file (RDP)"))
            .child(kit::stack(vec![
                kit::setting(t("כתובת השרת", "Server address"))
                    .sub(t("כפי שרואים אותו ממחשב אחר. מהאינטרנט: הכתובת החיצונית", "As other computers reach it. From the internet: the public address"))
                    .end(div().w(px(260.)).child(self.inputs.file_address.clone())),
                kit::setting(t("עבור משתמש", "For user"))
                    .sub(t("ריק: השם יתבקש בחיבור", "Empty: the name is asked when connecting"))
                    .end(row().items_center().gap(px(th::S_8)).child(div().w(px(200.)).child(self.inputs.file_user.clone())).child(make)),
            ]))
            .child(kit::note(t(
                "הסיסמה לא נשמרת בקובץ. מי שמתחבר מסמן \"זכור אותי\" בפעם הראשונה, ו-Windows שומר אותה במחשב שלו לפי הכתובת. גם קובץ חדש לאותה כתובת ואותו משתמש ישתמש בה.",
                "The password is not in the file. The user ticks \"Remember me\" the first time, and Windows keeps it on their computer by address. A new file for the same address and user uses it too.",
            )));
        let i = &self.inputs;
        let lockout = kit::group(t("נעילת חשבון אחרי סיסמאות שגויות", "Lock an account after wrong passwords"))
            .child(kit::stack(vec![
                kit::setting(t("ניסיונות עד נעילה", "Attempts before locking")).sub(t("0 מכבה את הנעילה", "0 turns locking off")).end(kit::number(i.lk_threshold.clone(), t("ניסיונות", "attempts"))),
                kit::setting(t("אורך הנעילה", "Lock for")).sub(t("0: עד שמנהל משחרר", "0: until an admin unlocks it")).end(kit::number(i.lk_duration.clone(), minutes())),
                kit::setting(t("איפוס המונה אחרי", "Reset the count after"))
                    .sub(t("אחרי הזמן הזה בלי טעות, הספירה מתחילה מאפס", "After this long without a mistake, counting starts over")).end(kit::number(i.lk_window.clone(), minutes())),
            ]))
            .child(save_row(save_lockout))
            .child(kit::note(t(
                "לחשבונות מקומיים. עוצר ניחוש סיסמאות גם כשהוא מגיע מהרבה כתובות. בגרסאות חדשות של Windows גם Administrator ננעל, לכן כדאי שיהיה עוד חשבון מנהל.",
                "For local accounts. Stops password guessing even when it comes from many addresses. On newer Windows the built-in Administrator locks too, so keep a second admin account.",
            )));

        // ---- performance + service
        let w = weak.clone();
        let e2 = e.clone();
        let save_keep = kit::button("rdpx-keep", t("שמור", "Save"), Variant::Standard).on_click(move |_, _, cx| {
            let Some(this) = w.upgrade() else { return };
            let k = { let s = this.read(cx); s.text(&s.inputs.keep_alive, cx) };
            let Ok(keep_alive_min) = opt_num(&k) else {
                toast(cx, t("יש להזין מספר דקות, או להשאיר ריק.", "Enter minutes, or leave empty."), ToastKind::Error);
                return;
            };
            apply(w.clone(), RdpExtras { keep_alive_min, ..e2.clone() }, cx);
        });
        let restart = kit::button("rdpx-restart", t("הפעל מחדש", "Restart"), Variant::DangerQuiet).on_click(|_, _, cx| {
            confirm(
                cx,
                t("להפעיל מחדש את שירותי Remote Desktop?", "Restart Remote Desktop Services?"),
                t(
                    "כל חיבורי ה-RDP הפעילים ינותקו, כולל שלך אם אתה מחובר מרחוק. הסשנים יישארו פתוחים ואפשר יהיה להתחבר אליהם מחדש.",
                    "Every open RDP connection drops, yours too if you are remote. The sessions stay and can be reconnected.",
                ),
                t("הפעל מחדש", "Restart"),
                true,
                |_, cx| {
                    call(cx, Request::RestartRdp, |r, cx| match r {
                        Ok(_) => toast(cx, t("שירותי RDP הופעלו מחדש.", "Remote Desktop Services restarted."), ToastKind::Ok),
                        Err(e) => toast(cx, e, ToastKind::Error),
                    })
                },
            );
        });
        let w = weak.clone();
        let check_licensing = kit::button("rdpx-lic", t("בדוק", "Check"), Variant::Standard)
            .when(!self.licensing_busy, |b| {
                b.on_click(move |_, _, cx| {
                    let _ = w.update(cx, |s, cx| {
                        s.licensing_busy = true;
                        cx.notify();
                    });
                    let w = w.clone();
                    call(cx, Request::Licensing, move |r, cx| {
                        let _ = w.update(cx, |s, cx| {
                            s.licensing_busy = false;
                            match r {
                                Ok(Response::Licensing(l)) => s.licensing = Some(l),
                                Ok(_) => {}
                                Err(e) => toast(cx, e, ToastKind::Error),
                            }
                            cx.notify();
                        });
                    });
                })
            });
        let licensing = self.licensing.as_ref().map(licensing_view);
        let performance = kit::group(t("ביצועים", "Performance")).child(kit::stack(vec![
            flip!("rdpx-udp", kit::setting(t("חיבור UDP", "UDP transport")).sub(t("תמונה חלקה יותר ברשת איטית", "Smoother picture over a slow network")), udp, "udp"),
            flip!("rdpx-avc", kit::setting(t("קידוד AVC444", "AVC444 encoding")).sub(t("טקסט וצבעים חדים יותר. מנסה להשתמש בכרטיס המסך של השרת", "Sharper text and color. Tries to use the server's graphics card")), avc444, "avc444"),
            kit::setting(t("בדיקת חיבור חי (Keep-alive)", "Keep-alive check"))
                .sub(t("כל כמה זמן לבדוק שהצד השני עוד מחובר, ולשחרר חיבור שנפל. ריק: כבוי", "How often to check the other side is still there, and free a dropped connection. Empty: off"))
                .end(if locked("keep_alive") { locked_by_policy() } else { row().items_center().gap(px(th::S_8)).child(kit::number(self.inputs.keep_alive.clone(), minutes())).child(save_keep) }),
        ]));
        let sign_in = kit::group(t("מסך הכניסה", "Sign-in screen")).child(kit::stack(vec![flip!(
            "rdpx-hide-user",
            kit::setting(t("להסתיר את שם המשתמש האחרון", "Hide the last user name")).sub(t("מי שמגיע למסך הכניסה לא רואה מי התחבר", "Whoever reaches the sign-in screen cannot see who used it")),
            hide_last_user,
            "hide_last_user"
        )]));
        let service = kit::group(t("תחזוקה", "Maintenance"))
            .child(
                kit::setting(t("שירותי Remote Desktop", "Remote Desktop Services"))
                    .icon(Icon::Server)
                    .sub(t("הפעלה מחדש מנתקת את כל המחוברים", "Restarting drops every open connection"))
                    .card(restart),
            )
            .child(
                kit::setting(t("רישוי", "Licensing"))
                    .icon(Icon::Tag)
                    .sub(t("האם השרת מוכן ליותר משני מחוברים במקביל, ואיזה רישיון מוגדר", "Whether the server is set up for more than two people at once, and the license type"))
                    .card(row().items_center().gap(px(th::S_8)).children(self.licensing_busy.then(|| kit::busy_dot("rdpx-lic-busy", th::signal()))).child(check_licensing)),
            )
            .children(licensing);

        match self.tab {
            Tab::General => kit::groups().child(performance).child(service),
            Tab::Security => kit::groups().child(lockout).child(sign_in),
            Tab::Users => kit::groups().child(users).child(files),
            Tab::Sessions => kit::groups().child(limits).child(sessions).child(redirection).child(program),
        }
    }
}

/// The address of the server being controlled, else the one last used here, else this computer's name.
fn default_address(cx: &App) -> String {
    if let Some(l) = &store(cx).read(cx).link {
        return l.target.host.clone();
    }
    let saved = if super::demo::enabled() { None } else { std::fs::read_to_string(paths::rdp_file_address()).ok() };
    saved.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(super::computer_name)
}

/// Ask where to save, then write a connection file. `user` None takes the name typed in the field.
fn make_file(this: WeakEntity<RdpExtrasPanel>, user: Option<String>, cx: &mut App) {
    let Some(this) = this.upgrade() else { return };
    let (address, user) = {
        let s = this.read(cx);
        (s.text(&s.inputs.file_address, cx).trim().to_string(), user.unwrap_or_else(|| s.text(&s.inputs.file_user, cx)))
    };
    let st = store(cx).read(cx);
    let here = st.link.is_none() && !super::demo::enabled();
    let Some(port) = st.status.as_ref().map(|s| s.rdp.port) else {
        return toast(cx, t("מצב השרת עוד לא נטען. נסה שוב בעוד רגע.", "The server's state is not loaded yet. Try again in a moment."), ToastKind::Error);
    };
    let Ok(bytes) = rdpfile::build(&address, port, &user) else {
        return toast(cx, t("כתובת השרת או שם המשתמש לא תקינים.", "The server address or the user name is not valid."), ToastKind::Error);
    };
    let profile = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
    let dir = Some(profile.join("Desktop")).filter(|d| d.is_dir()).unwrap_or(profile);
    let chosen = cx.prompt_for_new_path(&dir, Some(&rdpfile::file_name(&address, &user)));
    cx.spawn(async move |cx| {
        let done = match chosen.await {
            Ok(Ok(Some(mut path))) => {
                if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("rdp")) {
                    path.as_mut_os_string().push(".rdp");
                }
                std::fs::write(&path, bytes).map_err(|e| e.to_string())
            }
            Ok(Err(e)) => Err(format!("{e:#}")),
            _ => return, // canceled
        };
        cx.update(|cx| match done {
            Ok(()) => {
                if here {
                    // Only a convenience for next time.
                    let _ = std::fs::write(paths::rdp_file_address(), &address);
                }
                toast(cx, t("קובץ החיבור נשמר.", "Connection file saved."), ToastKind::Ok)
            }
            Err(e) => toast(cx, t(format!("שמירת הקובץ נכשלה: {e}"), format!("Could not save the file: {e}")), ToastKind::Error),
        });
    })
    .detach();
}

fn change_user(this: WeakEntity<RdpExtrasPanel>, req: Request, cx: &mut App) {
    let added = matches!(req, Request::AddRdpUser { .. });
    call(cx, req, move |r, cx| match r {
        Ok(Response::RdpUsers(u)) => {
            toast(cx, if added { t("נוסף לקבוצה.", "Added to the group.") } else { t("הוסר מהקבוצה.", "Removed from the group.") }, ToastKind::Ok);
            let _ = this.update(cx, |s, cx| {
                s.users = Some(u);
                if added {
                    s.inputs.user.update(cx, |i, cx| i.set_text("", cx));
                }
                cx.notify();
            });
        }
        Ok(_) => {}
        Err(e) => toast(cx, e, ToastKind::Error),
    });
}

fn licensing_view(l: &Licensing) -> Div {
    if let Some(n) = &l.note {
        return kit::card().child(kit::para(n.clone()));
    }
    let line = |label: SharedString, value: SharedString| kit::setting(label).end(kit::para(value));
    let host = match l.session_host {
        Some(true) => t("מותקן", "Installed"),
        Some(false) => t("לא מותקן (עד 2 סשנים של מנהלים)", "Not installed (up to 2 admin sessions)"),
        None => t("לא ידוע", "Unknown"),
    };
    let mut rows = vec![line(t("תפקיד Remote Desktop Session Host", "Remote Desktop Session Host role"), host)];
    if let Some(lt) = l.licensing_type {
        let mode = match lt {
            2 => t("לפי מכשיר", "Per device"),
            4 => t("לפי משתמש", "Per user"),
            5 => t("לא הוגדר", "Not configured"),
            n => format!("{n}").into(),
        };
        rows.push(line(t("סוג הרישיונות", "License type"), mode));
    }
    if let Some(d) = l.grace_days {
        rows.push(line(t("ימים שנותרו בתקופת החסד", "Grace period days left"), d.to_string().into()));
    }
    kit::stack(rows)
}

#[cfg(test)]
mod tests {
    use super::opt_num;

    #[test]
    fn optional_numbers() {
        assert_eq!(opt_num(""), Ok(None));
        assert_eq!(opt_num(" 30 "), Ok(Some(30)));
        assert_eq!(opt_num("x"), Err(()));
        assert_eq!(opt_num("-1"), Err(()));
    }
}
