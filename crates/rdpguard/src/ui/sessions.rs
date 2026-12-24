//! Active Terminal Services sessions, refreshed every 3 seconds while the page is shown, with
//! disconnect / log off per session.

use super::kit::{self, Icon, MenuItem, Tone, Variant, ltr, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, refresh, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::model::{Connection, SessionInfo};
use chrono::Local;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(3);
/// Past connections shown before "Show all".
const FEW: usize = 15;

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
    /// Past connections, or why they could not be read. None until the first reply.
    past: Option<Result<Vec<Connection>, SharedString>>,
    all_past: bool,
}

impl Sessions {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        // Load at once when the page becomes current (the poll would take up to 3 s).
        cx.observe(&store, |this, _, cx| {
            let visible = this.visible(cx);
            if visible && !this.was_visible {
                this.load_past(cx);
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
        let message = cx.new(|cx| TextInput::localized("כתוב הודעה…", "Write a message…", cx));
        Sessions { store, list: None, error: None, seq: 0, inflight: false, was_visible: false, message, past: None, all_past: false }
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
                        // Someone came or left: the history has a new line too.
                        let key = |l: &[SessionInfo]| l.iter().map(|s| (s.id, s.state.clone(), s.client_address.clone())).collect::<Vec<_>>();
                        if this.list.as_ref().is_some_and(|old| key(old) != key(&list)) {
                            this.load_past(cx);
                        }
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

    fn load_past(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        call(cx, Request::History, move |r, cx| {
            this.update(cx, |this, cx| {
                this.past = Some(match r {
                    Ok(Response::History(list)) => Ok(list),
                    Ok(_) => Err(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => Err(e.into()),
                });
                cx.notify();
            })
            .ok();
        });
    }

    fn history(&self, cx: &mut Context<Self>) -> gpui::Div {
        let group = kit::group(t("היסטוריית חיבורים", "Connection history"));
        let list = match &self.past {
            None => return group.child(kit::card().child(kit::empty(t("טוען…", "Loading…")))),
            Some(Err(e)) => return group.child(kit::banner(Tone::Bad, t("טעינת ההיסטוריה נכשלה", "Could not load the history"), Some(e.clone()))),
            Some(Ok(list)) if list.is_empty() => return group.child(kit::card().child(kit::empty(t("אין חיבורי RDP ביומן של Windows.", "No RDP connections in Windows' log.")))),
            Some(Ok(list)) => list,
        };
        let shown = if self.all_past { list.len() } else { list.len().min(FEW) };
        let rows = list[..shown].iter().map(past_cells).collect();
        group
            .child(kit::table(
                vec![t("משתמש", "User"), t("התחבר מ", "Connected from"), t("התחלה", "Started"), t("משך", "Length"), t("איך הסתיים", "How it ended")],
                &[1.4, 1.4, 1.1, 1.0, 1.1],
                rows,
            ))
            .when(shown < list.len(), |g| {
                g.child(row().child(
                    kit::button("past-all", t(format!("הצג את כל {}", list.len()), format!("Show all {}", list.len())), Variant::Standard)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.all_past = true;
                            cx.notify();
                        })),
                ))
            })
            .child(kit::note(t(
                "מתוך היומן של Windows, ששומר כמות מוגבלת ומוחק את הישנים.",
                "From Windows' own log, which has limited room and drops the oldest entries.",
            )))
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
                t("לנתק את המשתמש?", "Disconnect this session?"),
                t(
                    format!("{who} ינותק. התוכניות ימשיכו לרוץ והמשתמש יוכל להתחבר מחדש."),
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
        let (state_label, tone) = match s.state.as_str() {
            "Active" => (t("פעיל", "Active"), Tone::Ok),
            "Disconnected" => (t("מנותק", "Disconnected"), Tone::Neutral),
            "Connected" => (t("מחובר", "Connected"), Tone::Ok),
            other => (SharedString::from(other.to_string()), Tone::Neutral),
        };
        // Two facts per cell: the one you scan for, and a quieter one under it.
        let pair = |top: SharedString, under: SharedString| {
            kit::col().w_full().min_w(px(0.)).child(wrap(top)).when(!under.is_empty(), |c| c.child(kit::small(under))).into_any_element()
        };
        let user = if s.user.is_empty() { t("אין משתמש", "No user") } else { s.user.clone().into() };
        let from = match (s.client_name.is_empty(), s.client_address.is_empty()) {
            (true, true) => pair(t("המחשב עצמו", "At the computer"), SharedString::default()),
            (true, false) => pair(ltr(&s.client_address).into(), SharedString::default()),
            (false, _) => pair(s.client_name.clone().into(), ltr(&s.client_address).into()),
        };
        // One visible action, the harmless one. The rest, log off last, wait in the menu.
        let (weak, s1, s2, id) = (cx.weak_entity(), s.clone(), s.clone(), s.id);
        let mut items: Vec<(MenuItem, Act)> = Vec::new();
        if !s.user.is_empty() {
            items.push((MenuItem::new(t("שלח את ההודעה", "Send the message")), Act::Message));
            // Shadowing your own session is not possible.
            if Some(id) != own_session(cx) {
                items.push((MenuItem::new(t("צפה במסך", "View the screen")), Act::View));
                items.push((MenuItem::new(t("השתלט על המסך", "Take control")), Act::Control));
            }
        }
        items.push((MenuItem::new(t("הוצא מהמערכת", "Log off")).danger(), Act::LogOff));
        let (items, acts): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let weak2 = weak.clone();
        let actions = row()
            .items_center()
            .gap(px(th::S_4))
            .child(
                kit::button(("disc", i), t("נתק", "Disconnect"), Variant::Subtle)
                    .on_click(move |_, _, cx| Self::kick(weak.clone(), &s1, false, cx)),
            )
            .child(kit::more(format!("more-{id}").into(), items, move |k, _, cx| match acts[k] {
                Act::Message => {
                    if let Some(this) = weak2.upgrade() {
                        let text = this.read(cx).message.read(cx).text().to_string();
                        send_message(Some(id), text, cx);
                    }
                }
                Act::View => shadow(id, false, cx),
                Act::Control => shadow(id, true, cx),
                Act::LogOff => Self::kick(weak2.clone(), &s2, true, cx),
            }));
        vec![
            pair(user, s.domain.clone().into()),
            from,
            kit::status(state_label, tone).into_any_element(),
            pair(id.to_string().into(), ltr(&s.win_station).into()),
            actions.into_any_element(),
        ]
    }
}

fn past_cells(c: &Connection) -> Vec<AnyElement> {
    let user = c.user.rsplit('\\').next().unwrap_or_default().to_string();
    let ended = match (c.end, c.signed_out) {
        (None, _) if c.active => kit::status(t("מחובר", "Connected"), Tone::Ok).into_any_element(),
        (None, _) => wrap(t("לא ידוע", "Unknown")).into_any_element(),
        (Some(_), true) => wrap(t("יציאה", "Signed out")).into_any_element(),
        (Some(_), false) => wrap(t("ניתוק", "Disconnected")).into_any_element(),
    };
    let until = c.end.or(c.active.then(chrono::Utc::now));
    vec![
        wrap(user.into()).into_any_element(),
        kit::para(ltr(&c.address)).into_any_element(),
        kit::para(ltr(c.start.with_timezone(&Local).format("%d/%m/%y %H:%M").to_string())).into_any_element(),
        wrap(until.map_or(SharedString::default(), |u| length((u - c.start).num_minutes()))).into_any_element(),
        ended,
    ]
}

fn length(minutes: i64) -> SharedString {
    match minutes {
        ..=0 => t("פחות מדקה", "< 1 min"),
        1 => t("דקה", "1 min"),
        m @ 2..60 => t(format!("{m} דקות"), format!("{m} min")),
        m => t(format!("{}:{:02} שעות", m / 60, m % 60), format!("{}:{:02} h", m / 60, m % 60)),
    }
}

#[derive(Clone, Copy)]
enum Act {
    Message,
    View,
    Control,
    LogOff,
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
        toast(cx, t("כתוב קודם את ההודעה בשדה שבראש העמוד.", "Write the message in the box at the top of the page first."), ToastKind::Error);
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
        let content = if self.list.is_none() && self.error.is_none() {
            kit::card().child(kit::empty(t("טוען…", "Loading…")))
        } else if list.is_empty() {
            kit::card().child(kit::empty_state(
                Icon::People,
                t("אין משתמשים מחוברים", "Nobody is signed in"),
                t("כל כניסה למחשב, במקום או ב-RDP, תופיע כאן.", "Every sign-in to this machine, local or over RDP, shows up here."),
            ))
        } else {
            let rows = list.iter().enumerate().map(|(i, s)| Self::row_cells(s, i, cx)).collect();
            kit::table(
                vec![
                    t("משתמש", "User"),
                    t("התחבר מ", "Connected from"),
                    t("מצב", "State"),
                    t("מזהה", "ID"),
                    SharedString::default(),
                ],
                &[1.3, 1.4, 1.0, 1.0, 1.4],
                rows,
            )
        };
        let send = kit::button("msg-all", t("שלח לכולם", "Send to all"), Variant::Standard).on_click(cx.listener(|this, _, _, cx| {
            let text = this.message.read(cx).text().to_string();
            send_message(None, text, cx);
        }));
        let body = kit::groups()
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("טעינת המחוברים נכשלה", "Could not load the sessions"), Some(e))))
            .child(
                kit::setting(t("הודעה למחוברים", "Message to users"))
                    .icon(Icon::Chat)
                    .sub(t("תופיע להם על המסך", "Appears on their screen"))
                    .card(row().items_center().gap(px(th::S_8)).child(div().w(px(280.)).child(self.message.clone())).child(send)),
            )
            .child(kit::group(t("מחוברים עכשיו", "Signed in now")).child(content))
            .child(self.history(cx));
        let port = self.store.read(cx).status.as_ref().map_or(rdpguard_core::DEFAULT_RDP_PORT, |s| s.rdp.port);
        let header = row()
            .child(kit::button(
                "test-session",
                if remote_host(cx).is_some() { t("התחבר ב-RDP", "Connect with RDP") } else { t("בדיקת חיבור", "Test the connection") },
                Variant::Standard,
            ).on_click(move |_, _, cx| test_session(port, cx)));
        kit::page("sessions", t("חיבורים", "Connections"), Some(header.into_any_element()), body)
    }
}
