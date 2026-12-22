//! Home: live scope indicators, the open-access form or the running window's countdown, and the
//! emergency lockdown.

use super::kit::{self, Tone, Variant, col, row};
use super::text_input::TextInput;
use super::{Store, ToastKind, act, confirm, is_rtl, store, t, theme as th, toast};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use gpui::{Animation, AnimationExt, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use std::time::Duration;
use rdpguard_core::ipc::Request;
use rdpguard_core::model::{RdpTask, Scope, Status, TaskState};

pub fn scope_name(s: Scope) -> SharedString {
    match s {
        Scope::CloseRdp => t("סגור (מלבד מורשות תמיד)", "Closed (except always-on)"),
        Scope::RemoteSystems => t("כל הכתובות", "All addresses"),
        Scope::WhiteList => t("רשימה לבנה", "Whitelist"),
        Scope::LocalComputersAndWhiteList => t("רשת מקומית + רשימה לבנה", "Local network + whitelist"),
        Scope::LocalComputers => t("רשת מקומית", "Local network"),
    }
}

fn scope_hint(s: Scope) -> SharedString {
    match s {
        Scope::CloseRdp => t("רק כתובות מורשות-תמיד", "Only always-on addresses"),
        Scope::RemoteSystems => t("חשוף לכל האינטרנט", "Exposed to the whole internet"),
        Scope::WhiteList => t("רק כתובות ברשימה הלבנה", "Only whitelisted addresses"),
        Scope::LocalComputersAndWhiteList => t("הרשת המקומית והרשימה הלבנה", "Local network and the whitelist"),
        Scope::LocalComputers => t("רק מחשבים ברשת המקומית", "Only computers on the local network"),
    }
}

/// The running / scheduled window the home screen counts down, if any.
enum Win {
    /// Open leg ran; counts down to the revert.
    Open { scope: Scope, from: DateTime<Utc>, until: DateTime<Utc>, end: Scope },
    /// Not started yet.
    Scheduled { id: String, scope: Scope, at: DateTime<Utc>, until: Option<DateTime<Utc>> },
}

fn active_window(st: &Status) -> Option<Win> {
    let task: &RdpTask = st.task.as_ref()?;
    let now = Utc::now();
    let end_of = |leg: &RdpTask| if leg.is_revert_to_default { st.default_scope } else { leg.action };
    if task.is_window_open(now) {
        let next = task.next_task.as_deref()?;
        return Some(Win::Open { scope: task.action, from: task.date, until: next.date, end: end_of(next) });
    }
    if task.state == TaskState::InQueue && task.date > now {
        let until = task.next_task.as_deref().filter(|n| n.state == TaskState::InQueue).map(|n| n.date);
        return Some(Win::Scheduled { id: task.id.clone(), scope: task.action, at: task.date, until });
    }
    None
}

fn hms(secs: i64) -> String {
    let s = secs.max(0);
    let (d, h, m, s) = (s / 86400, s % 86400 / 3600, s % 3600 / 60, s % 60);
    if d > 0 { format!("{d}d {h:02}:{m:02}:{s:02}") } else { format!("{h:02}:{m:02}:{s:02}") }
}

fn local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%d/%m %H:%M").to_string()
}

/// Data inside Hebrew copy keeps its own left-to-right order (LRE … PDF: the shaper honours
/// embeddings, like the RLE wrap in `t()`, but not the newer isolates).
fn ltr(s: String) -> String {
    format!("\u{202A}{s}\u{202C}")
}

const PRESETS: [(u32, &str, &str); 5] =
    [(15, "15 דק׳", "15 min"), (60, "שעה", "1 hour"), (240, "4 שעות", "4 hours"), (480, "8 שעות", "8 hours"), (1440, "יום", "1 day")];

pub struct Home {
    store: Entity<Store>,
    scope: Scope,
    minutes: u32,
    hours_in: Entity<TextInput>,
    mins_in: Entity<TextInput>,
    later: bool,
    start_in: Entity<TextInput>,
}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let input = |cx: &mut Context<Self>, placeholder: &str, text: String| {
            cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                i.set_text(text, cx);
                i
            })
        };
        let hours_in = input(cx, "0", "1".into());
        let mins_in = input(cx, "0", "0".into());
        let start_in = input(cx, "YYYY-MM-DD HH:MM", (Local::now() + chrono::Duration::minutes(10)).format("%Y-%m-%d %H:%M").to_string());
        Home { store, scope: Scope::WhiteList, minutes: 60, hours_in, mins_in, later: false, start_in }
    }

    fn set_minutes(&mut self, m: u32, cx: &mut Context<Self>) {
        self.minutes = m;
        self.hours_in.update(cx, |i, cx| i.set_text((m / 60).to_string(), cx));
        self.mins_in.update(cx, |i, cx| i.set_text((m % 60).to_string(), cx));
        cx.notify();
    }

    /// Duration from the two inputs (what the user typed wins over the last preset).
    fn typed_minutes(&self, cx: &Context<Self>) -> Option<u32> {
        let h: u32 = self.hours_in.read(cx).text().trim().parse().ok()?;
        let m: u32 = self.mins_in.read(cx).text().trim().parse().ok()?;
        h.checked_mul(60)?.checked_add(m)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(minutes) = self.typed_minutes(cx).filter(|m| *m >= 1) else {
            toast(cx, t("משך לא תקין: לפחות דקה אחת.", "Invalid duration: at least one minute."), ToastKind::Error);
            return;
        };
        let start = if self.later {
            let text = self.start_in.read(cx).text().trim().to_string();
            let parsed = NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M")
                .ok()
                .and_then(|n| Local.from_local_datetime(&n).earliest())
                .map(|d| d.with_timezone(&Utc));
            match parsed {
                Some(d) if d > Utc::now() => Some(d),
                _ => {
                    toast(cx, t("זמן התחלה לא תקין (YYYY-MM-DD HH:MM, בעתיד).", "Invalid start time (YYYY-MM-DD HH:MM, in the future)."), ToastKind::Error);
                    return;
                }
            }
        } else {
            None
        };
        let scope = self.scope;
        let st = self.store.read(cx);
        let rdp = st.status.as_ref().map(|s| s.rdp.clone()).unwrap_or_default();
        let suppress = st.settings.as_ref().is_some_and(|s| s.suppress_internet_warning);

        if scope == Scope::WhiteList && !rdp.has_whitelist {
            toast(cx, t("הרשימה הלבנה ריקה. הוסף כתובת במסך הרשימות.", "The whitelist is empty. Add an address on the Lists page."), ToastKind::Error);
            return;
        }
        let req = Request::Open { scope, minutes, start };
        let ok = t("חלון הגישה נקבע.", "Access window scheduled.");
        if scope == Scope::RemoteSystems && !suppress {
            confirm(
                cx,
                t("לפתוח לכל האינטרנט?", "Open to the whole internet?"),
                t("כל כתובת בעולם תוכל לנסות להתחבר ל-RDP במשך החלון. מומלץ רק לזמן קצר.", "Any address in the world can try to connect to RDP during the window. Keep it short."),
                t("פתח בכל זאת", "Open anyway"),
                true,
                move |_, cx| act(cx, req.clone(), ok.clone()),
            );
        } else if scope == Scope::CloseRdp && !rdp.has_always_on {
            confirm(
                cx,
                t("אין כתובות מורשות-תמיד", "No always-on addresses"),
                t("במצב סגור רק כתובות מורשות-תמיד מגיעות ל-RDP, והרשימה ריקה. לא תהיה גישה מרחוק בכלל.", "When closed only always-on addresses reach RDP, and that list is empty. You will have no remote access."),
                t("המשך", "Continue"),
                true,
                move |_, cx| act(cx, req.clone(), ok.clone()),
            );
        } else {
            act(cx, req, ok);
        }
    }

    fn indicators(st: &Status) -> impl IntoElement {
        let r = &st.rdp;
        kit::status_strip(vec![
            kit::lamp(t("חוקי RDP", "RDP rules"), r.is_role_active, false),
            kit::lamp(t("מורשות תמיד", "Always-on"), r.open_for_always_on, !r.has_always_on),
            kit::lamp(t("רשימה לבנה", "Whitelist"), r.open_for_whitelist, !r.has_whitelist),
            kit::lamp(t("מקומי + רשימה", "Local + list"), r.open_for_local_and_whitelist, false),
            kit::lamp(t("רשת מקומית", "Local network"), r.open_for_local, false),
            kit::lamp(t("כל הכתובות", "All addresses"), r.open_for_all, false),
        ])
    }

    fn window_card(&self, win: Win, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Utc::now();
        // The open window's span (None while scheduled): drives the bar under the clock.
        let span = match &win {
            Win::Open { from, until, .. } => Some((*from, *until)),
            Win::Scheduled { .. } => None,
        };
        let (kicker, scope, target, then) = match &win {
            Win::Open { scope, until, end, .. } => (
                t(format!("הגישה פתוחה עד {}, נסגרת בעוד", ltr(local(*until))), format!("Access is open until {}, closes in", local(*until))),
                *scope,
                *until,
                t(format!("לאחר מכן: {}", scope_name(*end)), format!("Then: {}", scope_name(*end))),
            ),
            Win::Scheduled { scope, at, until, .. } => (
                t("חלון מתוזמן, נפתח בעוד", "Scheduled window, opens in"),
                *scope,
                *at,
                match until {
                    Some(u) => t(format!("פתוח עד {}", ltr(local(*u))), format!("Open until {}", local(*u))),
                    None => SharedString::default(),
                },
            ),
        };
        let action = match win {
            Win::Open { end, .. } => kit::button("skip", t(format!("החל עכשיו: {}", scope_name(end)), format!("Apply now: {}", scope_name(end))), Variant::Standard)
                .on_click(cx.listener(|_, _, _, cx| {
                    confirm(
                        cx,
                        t("לסיים את החלון עכשיו?", "End the window now?"),
                        t("הספירה תיעצר ומצב הסיום יוחל מייד. חיבורים פעילים עלולים להתנתק.", "The countdown stops and the end state applies now. Active connections may drop."),
                        t("החל עכשיו", "Apply now"),
                        true,
                        |_, cx| act(cx, Request::SkipCountdown, t("המצב הוחל.", "Applied.")),
                    )
                })),
            Win::Scheduled { id, .. } => kit::button("cancel", t("בטל את החלון", "Cancel window"), Variant::Standard).on_click(
                cx.listener(move |_, _, _, cx| {
                    let req = Request::CancelTask { id: id.clone() };
                    confirm(cx, t("לבטל את החלון המתוזמן?", "Cancel the scheduled window?"), t("החלון לא ייפתח.", "The window will not open."), t("בטל חלון", "Cancel window"), false, move |_, cx| {
                        act(cx, req.clone(), t("החלון בוטל.", "Window cancelled."))
                    })
                }),
            ),
        };
        kit::card()
            .flex_1()
            .items_center()
            .py(px(th::S_32))
            .gap(px(0.))
            // While access is open, a breathing dot says "live" without moving any text.
            .children(span.map(|_| {
                div().pb(px(th::S_8)).child(kit::breathe("live-dot", div().size(px(8.)).rounded_full().bg(th::signal())))
            }))
            .child(div().text_size(px(th::FS_20)).font_weight(FontWeight::SEMIBOLD).child(scope_name(scope)))
            .child(div().pt(px(th::S_4)).text_size(px(th::FS_14)).text_color(th::muted()).child(kicker))
            .child(
                div()
                    .pt(px(th::S_16))
                    .font_family(th::MONO_FONT)
                    .text_size(px(48.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(th::signal())
                    .child(hms((target - now).num_seconds())),
            )
            // Time left of the window, shrinking toward the end side. The width is recomputed from the
            // clock on every frame (30 fps cap), so it glides instead of stepping once a second.
            .children(span.map(|(from, until)| {
                let total = (until - from).num_milliseconds().max(1) as f32;
                let bar = div().h_full().rounded_full().bg(th::signal()).with_animation(
                    "window-left",
                    Animation::new(Duration::from_secs(1)).repeat().with_max_fps(30.),
                    move |el, _| {
                        let left = ((until - Utc::now()).num_milliseconds() as f32 / total).clamp(0., 1.);
                        el.w(gpui::relative(left))
                    },
                );
                let track = div().w(px(280.)).h(px(4.)).mt(px(th::S_12)).rounded_full().bg(th::wash_strong()).flex();
                if is_rtl() { track.justify_end().child(bar) } else { track.child(bar) }
            }))
            .child(div().pt(px(th::S_16)).child(kit::small(then)))
            .child(div().pt(px(th::S_16)).child(action))
    }

    fn open_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.scope;
        let tiles = Scope::ALL.map(|s| {
            let active = s == selected;
            kit::tabbable(col().id(SharedString::from(format!("scope-{s:?}"))))
                .flex_1()
                .min_w(px(150.))
                .gap(px(2.))
                .p(px(th::S_12))
                .rounded(px(th::R_8))
                .border_1()
                .cursor_pointer()
                .border_color(if active { th::signal() } else { th::line() })
                .bg(if active { th::signal_wash() } else { th::wash() })
                .hover(|d| d.border_color(th::line_strong()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scope = s;
                    cx.notify();
                }))
                .child(kit::strong(scope_name(s)))
                .child(kit::small(scope_hint(s)))
        });
        let preset_idx = PRESETS.iter().position(|(m, ..)| *m == self.minutes).unwrap_or(usize::MAX);
        let later = self.later;
        let this = cx.entity();
        // Label + control groups: tight inside (8), generous between (20).
        let group = |label: SharedString, control: gpui::AnyElement| col().w_full().gap(px(th::S_8)).child(row().child(kit::small(label))).child(control);
        kit::card()
            .flex_1()
            .gap(px(th::S_20))
            .child(row().child(div().text_size(px(th::FS_16)).font_weight(FontWeight::SEMIBOLD).child(t("פתיחת גישה", "Open access"))))
            .child(group(t("היקף", "Scope"), row().w_full().flex_wrap().gap(px(th::S_8)).children(tiles).into_any_element()))
            .child(group(
                t("משך", "Duration"),
                row()
                    .gap(px(th::S_12))
                    .items_center()
                    .flex_wrap()
                    .child(kit::segmented("presets", PRESETS.iter().map(|(_, he, en)| t(*he, *en)).collect(), preset_idx, move |i, _, cx| {
                        this.update(cx, |h, cx| h.set_minutes(PRESETS[i].0, cx))
                    }))
                    // Hours and minutes wrap together, never split across lines.
                    .child(
                        row()
                            .gap(px(th::S_12))
                            .items_center()
                            .child(row().gap(px(6.)).items_center().child(div().w(px(52.)).child(self.hours_in.clone())).child(kit::small(t("שעות", "hours"))))
                            .child(row().gap(px(6.)).items_center().child(div().w(px(52.)).child(self.mins_in.clone())).child(kit::small(t("דקות", "minutes")))),
                    )
                    .into_any_element(),
            ))
            .child(kit::toggle_row(
                "later",
                t("התחל במועד מאוחר יותר", "Start at a later time"),
                later,
                cx.listener(|this, _, _, cx| {
                    this.later = !this.later;
                    cx.notify();
                }),
            ))
            .when(later, |d| d.child(kit::field(t("זמן התחלה (מקומי)", "Start time (local)"), div().w(px(220.)).child(self.start_in.clone()))))
            .child(
                row().pt(px(th::S_4)).child(
                    kit::button("open", t("פתח גישה", "Open access"), Variant::Primary)
                        .w_full()
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                ),
            )
    }

    fn lockdown_card(cx: &mut Context<Self>) -> impl IntoElement {
        kit::card()
            .w(px(260.))
            .flex_none()
            .child(row().child(div().text_size(px(th::FS_16)).font_weight(FontWeight::SEMIBOLD).child(t("נעילת חירום", "Emergency lockdown"))))
            .child(kit::para(t(
                "סוגר מייד את כל הגישה ל-RDP, כולל כתובות מורשות-תמיד, ומבטל משימות מתוזמנות.",
                "Immediately closes all RDP access, including always-on addresses, and cancels scheduled tasks.",
            )))
            .child(kit::danger_outline("lockdown", t("נעל עכשיו", "Lock down now")).on_click(cx.listener(|_, _, _, cx| {
                confirm(
                    cx,
                    t("נעילת חירום?", "Emergency lockdown?"),
                    t("כל חוקי ה-RDP יושבתו. חיבורים מרחוק יינתקו ולא יהיה אפשר להתחבר עד שתפתח חלון חדש.", "Every RDP rule is disabled. Remote connections drop and nobody can connect until you open a new window."),
                    t("נעל עכשיו", "Lock down now"),
                    true,
                    |_, cx| act(cx, Request::Lockdown, t("נעילת חירום הופעלה.", "Emergency lockdown is active.")),
                )
            })))
    }
}

impl Render for Home {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let status = s.status.clone();
        let status_error = s.status_error.clone();
        let Some(st) = status else {
            return kit::page("home", t("גישת RDP", "RDP access"), None, kit::empty(status_error.unwrap_or_else(|| t("טוען…", "Loading…"))));
        };
        let meta = kit::small(t(
            format!("פורט {} · ברירת מחדל: {}", st.rdp.port, scope_name(st.default_scope)),
            format!("Port {} · Default: {}", st.rdp.port, scope_name(st.default_scope)),
        ));
        let main: gpui::AnyElement = match active_window(&st) {
            Some(w) => self.window_card(w, cx).into_any_element(),
            None => self.open_form(cx).into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .when(st.lockdown && st.rdp.is_role_active == Some(false), |d| {
                d.child(kit::banner(Tone::Bad, t("נעילת חירום פעילה", "Emergency lockdown active"), Some(t("כל חוקי ה-RDP מושבתים. פתיחת חלון גישה חדש תסיר את הנעילה.", "All RDP rules are disabled. Opening a new access window lifts the lockdown."))))
            })
            .when(st.rdp.port_fallback, |d| {
                d.child(kit::banner(Tone::Warn, t("פורט ה-RDP לא זוהה", "RDP port not detected"), Some(t("משתמשים בפורט 3389 כברירת מחדל.", "Falling back to port 3389."))))
            })
            .children(st.error.clone().map(|e| kit::banner(Tone::Warn, t("שגיאת חומת אש", "Firewall error"), Some(e.into()))))
            .children(status_error.map(|e| kit::banner(Tone::Bad, t("אין תקשורת עם השירות", "Service unreachable"), Some(e))))
            .child(Self::indicators(&st))
            .child(row().gap(px(th::S_16)).items_start().child(main).child(Self::lockdown_card(cx)));
        kit::page("home", t("גישת RDP", "RDP access"), Some(meta.into_any_element()), body)
    }
}
