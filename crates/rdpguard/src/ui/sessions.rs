//! Active Terminal Services sessions, refreshed every 3 seconds while the page is shown, with
//! disconnect / log off per session.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, refresh, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::model::SessionInfo;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(3);

pub struct Sessions {
    store: Entity<Store>,
    /// None until the first reply.
    list: Option<Vec<SessionInfo>>,
    error: Option<SharedString>,
    /// Sequence of the newest request; older replies are dropped.
    seq: u64,
    inflight: bool,
    /// Page shown and service running at the last store change.
    was_visible: bool,
    message: Entity<TextInput>,
}

impl Sessions {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        // Load at once when the page becomes current (the poll would take up to 3 s).
        cx.observe(&store, |this, _, cx| {
            let visible = this.visible(cx);
            if visible && !this.was_visible {
                this.reload(cx);
            }
            this.was_visible = visible;
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                let alive = this.update(cx, |this, cx| {
                    if this.visible(cx) && !this.inflight {
                        this.reload(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
        let message = cx.new(|cx| TextInput::new(if is_rtl() { "הודעה למשתמשים…" } else { "Message to users…" }, cx));
        Sessions { store, list: None, error: None, seq: 0, inflight: false, was_visible: false, message }
    }

    /// This page is on screen (it is current and the service runs, so the gate is not shown).
    fn visible(&self, cx: &App) -> bool {
        let st = self.store.read(cx);
        st.page == Page::Sessions && st.service == ServiceStatus::Running
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.inflight = true;
        let this = cx.weak_entity();
        call(cx, Request::Sessions, move |r, cx| {
            this.update(cx, |this, cx| {
                if seq != this.seq {
                    return;
                }
                this.inflight = false;
                match r {
                    Ok(Response::Sessions(list)) => {
                        this.list = Some(list);
                        this.error = None;
                    }
                    Ok(_) => this.error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn kick(this: WeakEntity<Self>, s: &SessionInfo, logoff: bool, cx: &mut App) {
        let who = who(s).unwrap_or_else(|| format!("#{}", s.id));
        let (title, body, ok_label) = if logoff {
            (
                t("להוציא מהמערכת?", "Log off this user?"),
                t(
                    format!("{who} יוצא מהמערכת. תוכניות פתוחות ייסגרו ועבודה שלא נשמרה תאבד."),
                    format!("{who} will be logged off. Open programs close and unsaved work is lost."),
                ),
                t("הוצא מהמערכת", "Log off"),
            )
        } else {
            (
                t("לנתק את הסשן?", "Disconnect this session?"),
                t(
                    format!("הסשן של {who} ינותק. התוכניות ימשיכו לרוץ והמשתמש יוכל להתחבר מחדש."),
                    format!("{who}'s session will be disconnected. Programs keep running and the user can reconnect."),
                ),
                t("נתק", "Disconnect"),
            )
        };
        let req = Request::Kick { id: s.id, logoff };
        confirm(cx, title, body, ok_label, logoff, move |_, cx| {
            let this = this.clone();
            call(cx, req.clone(), move |r, cx| {
                match r {
                    Ok(_) => toast(cx, t("הפעולה בוצעה.", "Done."), ToastKind::Ok),
                    Err(e) => toast(cx, e, ToastKind::Error),
                }
                refresh(cx);
                this.update(cx, |this, cx| this.reload(cx)).ok();
            });
        });
    }

    fn row_cells(s: &SessionInfo, i: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dash = || div().text_color(th::subtle()).child("—").into_any_element();
        let (state_label, tone) = match s.state.as_str() {
            "Active" => (t("פעיל", "Active"), Tone::Ok),
            "Disconnected" => (t("מנותק", "Disconnected"), Tone::Warn),
            "Connected" => (t("מחובר", "Connected"), Tone::Neutral),
            other => (SharedString::from(other.to_string()), Tone::Neutral),
        };
        let compact = |b: gpui::Stateful<gpui::Div>| b.h(px(26.)).px(px(th::S_12)).text_size(px(th::FS_12));
        let weak = cx.weak_entity();
        let weak2 = weak.clone();
        let (s1, s2) = (s.clone(), s.clone());
        // Both outlined: the dialog carries the danger fill, so a row of red buttons does not shout
        // over the data. Log off keeps the danger color in its label.
        let actions = row()
            .gap(px(th::S_4))
            .flex_wrap()
            .child(
                compact(kit::button(("disc", i), t("נתק", "Disconnect"), Variant::Standard))
                    .on_click(move |_, _, cx| Self::kick(weak.clone(), &s1, false, cx)),
            )
            .child(
                compact(kit::button(("logoff", i), t("הוצא מהמערכת", "Log off"), Variant::Standard))
                    .text_color(th::danger())
                    .on_click(move |_, _, cx| Self::kick(weak2.clone(), &s2, true, cx)),
            );
        // Message / shadow: only sessions with a user; shadowing your own session is not possible.
        let actions = if s.user.is_empty() {
            actions
        } else {
            let id = s.id;
            let weak3 = cx.weak_entity();
            let own = Some(id) == own_session(cx);
            actions
                .child(compact(kit::button(("msg", i), t("הודעה", "Message"), Variant::Standard)).on_click(move |_, _, cx| {
                    if let Some(this) = weak3.upgrade() {
                        let text = this.read(cx).message.read(cx).text().to_string();
                        send_message(Some(id), text, cx);
                    }
                }))
                .when(!own, |a| {
                    a.child(compact(kit::button(("view", i), t("צפה", "View"), Variant::Standard)).on_click(move |_, _, cx| shadow(id, false, cx)))
                        .child(compact(kit::button(("control", i), t("שלוט", "Control"), Variant::Standard)).on_click(move |_, _, cx| shadow(id, true, cx)))
                })
        };
        // User name in ink, its domain quieter underneath: the name is what you scan for.
        let user = if s.user.is_empty() {
            dash()
        } else {
            let c = kit::col().w_full().min_w(px(0.)).child(wrap(s.user.clone().into()));
            c.when(!s.domain.is_empty(), |c| c.child(kit::small(s.domain.clone()))).into_any_element()
        };
        let mono = |v: &str| if v.is_empty() { dash() } else { kit::mono(v.to_string()).text_size(px(th::FS_14)).into_any_element() };
        vec![
            kit::mono(s.id.to_string()).text_color(th::muted()).into_any_element(),
            user,
            if s.client_name.is_empty() { dash() } else { wrap(s.client_name.clone().into()).into_any_element() },
            mono(&s.client_address),
            kit::badge(state_label, tone).into_any_element(),
            if s.win_station.is_empty() { dash() } else { wrap(s.win_station.clone().into()).text_color(th::muted()).into_any_element() },
            actions.into_any_element(),
        ]
    }
}

/// The server's address when controlling another computer.
fn remote_host(cx: &App) -> Option<String> {
    store(cx).read(cx).link.as_ref().map(|l| l.target.host.clone())
}

/// The session this UI runs in; None when the sessions shown are another computer's.
fn own_session(cx: &App) -> Option<u32> {
    if remote_host(cx).is_some() {
        return None;
    }
    let mut id = 0u32;
    // SAFETY: `id` is a live out-parameter.
    unsafe { windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut id) }.ok().map(|_| id)
}

fn send_message(id: Option<u32>, text: String, cx: &mut App) {
    if text.trim().is_empty() {
        toast(cx, t("כתוב קודם את ההודעה בשדה שמעל הטבלה.", "Type the message in the box above the table first."), ToastKind::Error);
        return;
    }
    call(cx, Request::SendMessage { id, text }, |r, cx| match r {
        Ok(_) => toast(cx, t("ההודעה נשלחה.", "Message sent."), ToastKind::Ok),
        Err(e) => toast(cx, e, ToastKind::Error),
    });
}

/// Open the built-in Remote Desktop client: shadow a session, or a test connection to this machine.
fn mstsc(args: &[String], cx: &mut App) {
    if let Err(e) = std::process::Command::new("mstsc.exe").args(args).spawn() {
        toast(cx, t(format!("לא ניתן להפעיל את mstsc: {e}"), format!("Could not start mstsc: {e}")), ToastKind::Error);
    }
}

fn shadow(id: u32, control: bool, cx: &mut App) {
    let mut args = vec![format!("/shadow:{id}")];
    if control {
        args.push("/control".into());
    }
    if let Some(h) = remote_host(cx) {
        args.push(format!("/v:{h}"));
    }
    mstsc(&args, cx);
}

/// Connect to the server being controlled, or to this machine through 127.0.0.2, to check the
/// listener, the port and the login end to end.
fn test_session(port: u16, cx: &mut App) {
    if let Some(h) = remote_host(cx) {
        let h = if h.contains(':') { format!("[{h}]") } else { h };
        return mstsc(&[format!("/v:{h}:{port}")], cx);
    }
    let open = move |cx: &mut App| mstsc(&[format!("/v:127.0.0.2:{port}")], cx);
    if rdpguard_core::rdpextras::is_server() {
        open(cx);
    } else {
        confirm(
            cx,
            t("לפתוח סשן בדיקה?", "Open a test session?"),
            t(
                "במחשב שאינו שרת יש רק סשן אחד: התחברות עם המשתמש שלך תעביר אליה את הסשן הנוכחי, וההתחברות עם משתמש אחר תנתק אותך. לבדיקה מלאה התחבר עם משתמש אחר, או ממחשב אחר.",
                "A non-server Windows has one session: signing in as yourself moves your current session into it, and signing in as someone else signs you out. For a full test, use another user or another computer.",
            ),
            t("פתח", "Open"),
            false,
            move |_, cx| open(cx),
        );
    }
}

/// A text cell that wraps inside its column and aligns to the start side.
fn wrap(text: SharedString) -> gpui::Div {
    let d = div().w_full().min_w(px(0.)).child(text);
    if is_rtl() { d.text_right() } else { d }
}

/// `DOMAIN\user`, or None when the session has no user.
fn who(s: &SessionInfo) -> Option<String> {
    match (s.user.is_empty(), s.domain.is_empty()) {
        (true, _) => None,
        (false, true) => Some(s.user.clone()),
        (false, false) => Some(format!("{}\\{}", s.domain, s.user)),
    }
}

/// Listener stations and the services session carry nothing to act on.
fn visible(s: &SessionInfo) -> bool {
    s.state != "Listen" && !(s.id == 0 && s.user.is_empty())
}

impl Render for Sessions {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list: Vec<SessionInfo> = self.list.iter().flatten().filter(|s| visible(s)).cloned().collect();
        let subtitle = kit::small(if self.list.is_some() {
            match list.len() {
                1 => t("סשן אחד · מתרענן כל 3 שניות", "1 session · refreshes every 3 seconds"),
                n => t(format!("{n} סשנים · מתרענן כל 3 שניות"), format!("{n} sessions · refreshes every 3 seconds")),
            }
        } else {
            t("מתרענן כל 3 שניות", "Refreshes every 3 seconds")
        });
        let content: AnyElement = if self.list.is_none() && self.error.is_none() {
            kit::empty(t("טוען…", "Loading…")).into_any_element()
        } else if list.is_empty() {
            div()
                .py(px(th::S_20))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(th::S_4))
                .child(kit::strong(t("אין משתמשים מחוברים", "Nobody is signed in")))
                .child(kit::small(t(
                    "כל כניסה למחשב, מקומית או ב-RDP, תופיע כאן.",
                    "Every sign-in to this machine, local or over RDP, shows up here.",
                )))
                .into_any_element()
        } else {
            let rows = list.iter().enumerate().map(|(i, s)| Self::row_cells(s, i, cx)).collect();
            kit::table(
                vec![
                    t("מזהה", "ID"),
                    t("משתמש", "User"),
                    t("מחשב הלקוח", "Client"),
                    t("כתובת הלקוח", "Client address"),
                    t("מצב", "State"),
                    t("תחנה", "Station"),
                    SharedString::default(),
                ],
                &[0.45, 1.2, 1.0, 1.2, 0.8, 0.9, 2.6],
                rows,
            )
            .into_any_element()
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("טעינת הסשנים נכשלה", "Could not load sessions"), Some(e))))
            .child(
                kit::card().child(
                    row()
                        .items_center()
                        .gap(px(th::S_8))
                        .child(div().flex_1().min_w(px(0.)).child(self.message.clone()))
                        .child(kit::button("msg-all", t("שלח לכולם", "Send to all"), Variant::Standard).on_click(cx.listener(|this, _, _, cx| {
                            let text = this.message.read(cx).text().to_string();
                            send_message(None, text, cx);
                        }))),
                ),
            )
            .child(kit::card().child(content));
        let port = self.store.read(cx).status.as_ref().map_or(rdpguard_core::DEFAULT_RDP_PORT, |s| s.rdp.port);
        let header = row()
            .items_center()
            .gap(px(th::S_12))
            .child(subtitle)
            .child(kit::button(
                "test-session",
                if remote_host(cx).is_some() { t("התחבר ב-RDP", "Connect with RDP") } else { t("פתח סשן בדיקה", "Open a test session") },
                Variant::Standard,
            ).on_click(move |_, _, cx| test_session(port, cx)));
        kit::page("sessions", t("סשנים פעילים", "Active sessions"), Some(header.into_any_element()), body)
    }
}
