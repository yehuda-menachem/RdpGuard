//! The lower part of the RDP server page: session limits and shadowing, device redirection and
//! start program, logon hardening (lockout policy, Remote Desktop Users), transport options, and
//! the service / licensing tools. Toggles apply at once; typed values save with their card's button.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, store, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::accounts::LockoutPolicy;
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::rdpextras::{Licensing, RdpExtras, RdpExtrasView, ShadowMode};
use rdpguard_core::service::ServiceStatus;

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
}

pub struct RdpExtrasPanel {
    store: Entity<Store>,
    view: Option<RdpExtrasView>,
    lockout: Option<LockoutPolicy>,
    users: Option<Vec<String>>,
    licensing: Option<Licensing>,
    licensing_busy: bool,
    error: Option<SharedString>,
    inputs: Inputs,
    was_visible: bool,
}

fn input(placeholder: &str, ltr: bool, cx: &mut Context<RdpExtrasPanel>) -> Entity<TextInput> {
    let i = cx.new(|cx| {
        let mut i = TextInput::new(placeholder, cx);
        i.set_ltr(ltr);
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
        let none = if is_rtl() { "ללא הגבלה" } else { "No limit" };
        let inputs = Inputs {
            idle: input(none, true, cx),
            disconnected: input(none, true, cx),
            session: input(none, true, cx),
            max_conn: input(none, true, cx),
            keep_alive: input(if is_rtl() { "כבוי" } else { "Off" }, true, cx),
            program: input(r"C:\Program Files\App\app.exe", true, cx),
            lk_threshold: input("0", true, cx),
            lk_duration: input("15", true, cx),
            lk_window: input("15", true, cx),
            user: input(if is_rtl() { "שם משתמש או DOMAIN\\name" } else { "user name or DOMAIN\\name" }, true, cx),
        };
        RdpExtrasPanel {
            store,
            view: None,
            lockout: None,
            users: None,
            licensing: None,
            licensing_busy: false,
            error: None,
            inputs,
            was_visible: false,
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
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
                if let Ok(Response::Lockout(p)) = r {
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
        let put = |i: &Entity<TextInput>, val: Option<u32>, cx: &mut Context<Self>| {
            i.update(cx, |i, cx| i.set_text(val.map(|n| n.to_string()).unwrap_or_default(), cx))
        };
        put(&self.inputs.idle, e.idle_limit_min, cx);
        put(&self.inputs.disconnected, e.disconnected_limit_min, cx);
        put(&self.inputs.session, e.session_limit_min, cx);
        put(&self.inputs.max_conn, e.max_connections, cx);
        put(&self.inputs.keep_alive, e.keep_alive_min, cx);
        let program = e.initial_program.clone().unwrap_or_default();
        self.inputs.program.update(cx, |i, cx| i.set_text(program, cx));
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

fn apply(this: WeakEntity<RdpExtrasPanel>, new: RdpExtras, cx: &mut App) {
    call(cx, Request::SetRdpExtras(new), move |r, cx| {
        let _ = this.update(cx, |s, cx| {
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

fn hint(text: SharedString) -> Div {
    let d = div().w_full().text_size(px(th::FS_12)).text_color(th::subtle()).child(text);
    if is_rtl() { d.text_right() } else { d }
}

fn locked_badge() -> Div {
    row().child(kit::badge(t("נקבע במדיניות קבוצתית", "Set by Group Policy"), Tone::Neutral))
}

/// A switch row, or the label with a Group Policy badge when the field is locked.
fn switch(
    id: &'static str,
    label: SharedString,
    on: bool,
    locked: bool,
    flip: impl Fn(&mut App) + 'static,
) -> Div {
    if locked {
        row().items_center().justify_between().gap(px(th::S_12)).child(kit::para(label)).child(locked_badge())
    } else {
        kit::toggle_row(id, label, on, move |_, _, cx| flip(cx))
    }
}

/// A labelled number box with a unit after it.
fn num_field(label: SharedString, input: &Entity<TextInput>, unit: SharedString) -> Div {
    kit::field(
        label,
        row()
            .items_center()
            .gap(px(th::S_8))
            .child(div().w(px(110.)).child(input.clone()))
            .child(div().text_size(px(th::FS_12)).text_color(th::subtle()).child(unit)),
    )
}

fn minutes() -> SharedString {
    t("דקות", "minutes")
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
            ($id:literal, $label:expr, $field:ident, $lock:literal) => {{
                let w = weak.clone();
                let e2 = e.clone();
                switch($id, $label, e.$field, locked($lock), move |cx| {
                    let mut n = e2.clone();
                    n.$field = !n.$field;
                    apply(w.clone(), n, cx)
                })
            }};
        }

        // ---- sessions
        let w = weak.clone();
        let e2 = e.clone();
        let save_limits = kit::button("rdpx-save-limits", t("שמור הגבלות", "Save limits"), Variant::Primary).on_click(move |_, _, cx| {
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
        let limits_locked = ["idle_limit", "disconnected_limit", "session_limit", "max_connections"].iter().any(|f| locked(f));
        let w = weak.clone();
        let e2 = e.clone();
        let shadow = if locked("shadow") {
            locked_badge()
        } else {
            row().child(kit::segmented(
                "rdpx-shadow",
                vec![
                    t("כבוי", "Off"),
                    t("שליטה באישור", "Control, ask"),
                    t("שליטה בלי אישור", "Control, no ask"),
                    t("צפייה באישור", "View, ask"),
                    t("צפייה בלי אישור", "View, no ask"),
                ],
                ShadowMode::ALL.iter().position(|m| *m == e.shadow).unwrap_or(1),
                move |i, _, cx| apply(w.clone(), RdpExtras { shadow: ShadowMode::ALL[i], ..e2.clone() }, cx),
            ))
        };
        let sessions = kit::section(t("סשנים", "Sessions"))
            .child(
                row()
                    .gap(px(th::S_16))
                    .flex_wrap()
                    .child(num_field(t("ניתוק אחרי חוסר פעילות", "Disconnect when idle for"), &self.inputs.idle, minutes()))
                    .child(num_field(t("סיום סשן מנותק אחרי", "End a disconnected session after"), &self.inputs.disconnected, minutes()))
                    .child(num_field(t("משך סשן מרבי", "Maximum session length"), &self.inputs.session, minutes()))
                    .child(num_field(t("מספר חיבורים מרבי", "Maximum connections"), &self.inputs.max_conn, t("חיבורים", "connections"))),
            )
            .child(if limits_locked {
                hint(t("חלק מההגבלות נקבעו במדיניות קבוצתית ולא יישמרו מכאן.", "Some limits are set by Group Policy and are not saved from here."))
            } else {
                row().child(save_limits)
            })
            .child(flip!("rdpx-end", t("בהגעה להגבלה: לסיים את הסשן במקום לנתק", "At a limit: end the session instead of disconnecting"), end_on_limit, "end_on_limit"))
            .child(flip!("rdpx-single", t("סשן אחד לכל משתמש", "One session per user"), single_session_per_user, "single_session"))
            .child(kit::field(t("צפייה והשתלטות על סשן (Shadow)", "Session shadowing"), shadow))
            .child(hint(t(
                "שדה ריק = ללא הגבלה. \"באישור\" מציג למשתמש בקשה לפני שמנהל צופה או שולט בסשן שלו.",
                "Empty = no limit. \"Ask\" shows the user a prompt before an admin views or controls their session.",
            )));

        // ---- redirection + start program
        let w = weak.clone();
        let e2 = e.clone();
        let program_locked = locked("initial_program");
        let save_program = kit::button("rdpx-program", t("שמור תוכנה", "Save program"), Variant::Standard).on_click(move |_, _, cx| {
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
        let redirection = kit::section(t("הפניית התקנים", "Device redirection"))
            .child(hint(t("מה מותר להעביר מהמחשב המתחבר אל הסשן.", "What the connecting computer may bring into the session.")))
            .child(flip!("rdpx-clip", t("לוח העתקה", "Clipboard"), clipboard, "clipboard"))
            .child(flip!("rdpx-drives", t("כוננים", "Drives"), drives, "drives"))
            .child(flip!("rdpx-printers", t("מדפסות", "Printers"), printers, "printers"))
            .child(flip!("rdpx-audio", t("השמעת שמע", "Audio playback"), audio, "audio"))
            .child(flip!("rdpx-mic", t("מיקרופון", "Microphone"), audio_capture, "audio_capture"))
            .child(flip!("rdpx-com", t("יציאות COM", "COM ports"), com_ports, "com_ports"))
            .child(flip!("rdpx-pnp", t("התקני Plug and Play ו-USB נתמכים", "Plug and Play and supported USB devices"), pnp, "pnp"))
            .child(kit::field(
                t("תוכנה שנפתחת במקום שולחן העבודה", "Program that opens instead of the desktop"),
                if program_locked {
                    locked_badge()
                } else {
                    row().items_center().gap(px(th::S_8)).child(div().w(px(360.)).child(self.inputs.program.clone())).child(save_program)
                },
            ))
            .child(hint(t("שדה ריק = שולחן עבודה רגיל.", "Empty = the normal desktop.")));

        // ---- hardening: lockout + RD users
        let w = weak.clone();
        let save_lockout = kit::button("rdpx-lockout", t("שמור מדיניות נעילה", "Save lockout policy"), Variant::Standard).on_click(move |_, _, cx| {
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
                row()
                    .items_center()
                    .justify_between()
                    .py(px(4.))
                    .when(i > 0, |d| d.border_t_1().border_color(th::line()))
                    .child(kit::mono(u))
                    .child(kit::button(("rdpx-user-rm", i), t("הסר", "Remove"), Variant::Subtle).on_click(move |_, _, cx| {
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
                    }))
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
        let hardening = kit::section(t("הקשחת כניסה", "Logon hardening"))
            .child(flip!("rdpx-hide-user", t("לא להציג את שם המשתמש האחרון במסך הכניסה", "Do not show the last user name on the sign-in screen"), hide_last_user, "hide_last_user"))
            .child(kit::field(
                t("נעילת חשבון אחרי ניסיונות כושלים", "Account lockout after failed sign-ins"),
                row()
                    .gap(px(th::S_16))
                    .flex_wrap()
                    .child(num_field(t("ניסיונות", "Attempts"), &self.inputs.lk_threshold, t("(0 = כבוי)", "(0 = off)")))
                    .child(num_field(t("משך נעילה", "Lock for"), &self.inputs.lk_duration, t("דקות (0 = עד שחרור ידני)", "min (0 = until unlocked)")))
                    .child(num_field(t("איפוס המונה אחרי", "Reset the count after"), &self.inputs.lk_window, minutes())),
            ))
            .child(row().child(save_lockout))
            .child(hint(t(
                "חל על חשבונות מקומיים. משלים את חסימת הכתובות: כאן ננעל החשבון שמנסים לנחש, גם כשהניסיונות מגיעים מהרבה כתובות. בגרסאות חדשות של Windows גם חשבון Administrator המובנה ננעל, אז כדאי שיהיה עוד חשבון מנהל.",
                "Applies to local accounts. Complements address blocking: here the guessed account locks, even when attempts come from many addresses. On newer Windows the built-in Administrator locks too, so keep a second admin account.",
            )))
            .child(kit::field(
                t("משתמשים מורשים ל-RDP (Remote Desktop Users)", "Users allowed to use RDP (Remote Desktop Users)"),
                div()
                    .flex()
                    .flex_col()
                    .children(users_rows)
                    .when(self.users.as_ref().is_some_and(|u| u.is_empty()), |d| {
                        d.child(hint(t("הקבוצה ריקה: רק מנהלי מערכת יכולים להתחבר.", "The group is empty: only administrators can connect.")))
                    }),
            ))
            .child(row().items_center().gap(px(th::S_8)).child(div().w(px(260.)).child(self.inputs.user.clone())).child(add_user));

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
        let restart = kit::danger_outline("rdpx-restart", t("הפעל מחדש את שירותי RDP", "Restart Remote Desktop Services")).on_click(|_, _, cx| {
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
        let check_licensing = kit::button("rdpx-lic", t("בדוק רישוי", "Check licensing"), Variant::Standard)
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
        let performance = kit::section(t("ביצועים ושירות", "Performance and service"))
            .child(flip!("rdpx-udp", t("חיבור UDP (תמונה חלקה יותר ברשת איטית)", "UDP transport (smoother over slow networks)"), udp, "udp"))
            .child(flip!("rdpx-avc", t("קידוד AVC444 עם האצת חומרה", "AVC444 encoding with hardware acceleration"), avc444, "avc444"))
            .child(if locked("keep_alive") {
                kit::field(t("שמירת חיבור (Keep-alive)", "Keep-alive"), locked_badge())
            } else {
                kit::field(
                    t("שמירת חיבור (Keep-alive) כל", "Keep-alive every"),
                    row()
                        .items_center()
                        .gap(px(th::S_8))
                        .child(div().w(px(110.)).child(self.inputs.keep_alive.clone()))
                        .child(div().text_size(px(th::FS_12)).text_color(th::subtle()).child(minutes()))
                        .child(save_keep),
                )
            })
            .child(hint(t(
                "שמירת חיבור מזהה חיבורים שנפלו ומשחררת אותם. שדה ריק = לא מוגדר.",
                "Keep-alive detects dropped connections and frees them. Empty = not configured.",
            )))
            .child(
                row()
                    .gap(px(th::S_8))
                    .items_center()
                    .child(restart)
                    .child(check_licensing)
                    .children(self.licensing_busy.then(|| kit::busy_dot("rdpx-lic-busy", th::signal()))),
            )
            .children(licensing);

        div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .child(kit::enter("rdpx-sessions", sessions, 260, 6.))
            .child(kit::enter("rdpx-redirection", redirection, 300, 6.))
            .child(kit::enter("rdpx-hardening", hardening, 340, 6.))
            .child(kit::enter("rdpx-performance", performance, 380, 6.))
    }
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
    let line = |label: SharedString, value: SharedString| {
        row().items_center().justify_between().gap(px(th::S_12)).child(kit::para(label)).child(kit::strong(value))
    };
    let mut col = div().flex().flex_col().gap(px(th::S_4));
    if let Some(n) = &l.note {
        return col.child(hint(n.clone().into()));
    }
    let host = match l.session_host {
        Some(true) => t("מותקן", "Installed"),
        Some(false) => t("לא מותקן (עד 2 סשנים של מנהלים)", "Not installed (up to 2 admin sessions)"),
        None => t("לא ידוע", "Unknown"),
    };
    col = col.child(line(t("תפקיד Remote Desktop Session Host", "Remote Desktop Session Host role"), host));
    if let Some(lt) = l.licensing_type {
        let mode = match lt {
            2 => t("לפי מכשיר", "Per device"),
            4 => t("לפי משתמש", "Per user"),
            5 => t("לא הוגדר", "Not configured"),
            n => format!("{n}").into(),
        };
        col = col.child(line(t("מצב רישוי", "Licensing mode"), mode));
    }
    if let Some(d) = l.grace_days {
        col = col.child(line(t("ימים שנותרו בתקופת החסד", "Grace period days left"), d.to_string().into()));
    }
    col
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
