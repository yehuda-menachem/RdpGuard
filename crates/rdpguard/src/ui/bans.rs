//! Banned addresses: manual ban, the ban table with unban, reloaded every 10 seconds while shown.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, refresh, store, t, theme as th, toast};
use chrono::{DateTime, Local, Utc};
use gpui::{AnyElement, App, Context, Entity, KeyDownEvent, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::model::Ban;
use rdpguard_core::validate::is_valid_ipv4;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(10);

/// A text cell that wraps inside its column and aligns to the start side.
fn wrap(text: SharedString) -> gpui::Div {
    let d = div().w_full().min_w(px(0.)).child(text);
    if is_rtl() { d.text_right() } else { d }
}

fn local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%d/%m %H:%M").to_string()
}

pub struct Bans {
    store: Entity<Store>,
    ip_in: Entity<TextInput>,
    /// None until the first reply.
    list: Option<Vec<Ban>>,
    error: Option<SharedString>,
    /// Sequence of the newest request; older replies are dropped.
    seq: u64,
    inflight: bool,
    /// Page shown and service running at the last store change.
    was_visible: bool,
}

impl Bans {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        // Load at once when the page becomes current.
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
        let ip_in = cx.new(|cx| TextInput::new(&t("כתובת IP לחסימה", "IP address to ban"), cx));
        Bans { store, ip_in, list: None, error: None, seq: 0, inflight: false, was_visible: false }
    }

    /// This page is on screen (it is current and the service runs, so the gate is not shown).
    fn visible(&self, cx: &App) -> bool {
        let st = self.store.read(cx);
        st.page == Page::Bans && st.service == ServiceStatus::Running
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.inflight = true;
        let this = cx.weak_entity();
        call(cx, Request::Bans, move |r, cx| {
            this.update(cx, |this, cx| {
                if seq != this.seq {
                    return;
                }
                this.inflight = false;
                match r {
                    Ok(Response::Bans(list)) => {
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

    /// Run `req`, toast the outcome, then reload the status (sidebar count) and this table.
    fn run(this: WeakEntity<Self>, req: Request, ok_text: SharedString, cx: &mut App) {
        call(cx, req, move |r, cx| {
            match r {
                Ok(_) => toast(cx, ok_text, ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            refresh(cx);
            this.update(cx, |this, cx| this.reload(cx)).ok();
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let ip = self.ip_in.read(cx).text().trim().to_string();
        if !is_valid_ipv4(&ip) {
            toast(
                cx,
                t(
                    "כתובת IPv4 לא תקינה (למשל 203.0.113.7). טווחים ו-CIDR אינם נתמכים כאן.",
                    "Invalid IPv4 address (e.g. 203.0.113.7). Ranges and CIDR are not accepted here.",
                ),
                ToastKind::Error,
            );
            return;
        }
        let ok = t(format!("הכתובת {ip} נחסמה."), format!("{ip} banned."));
        let this = cx.weak_entity();
        // Clear the input only once the ban succeeded, so a refused ban keeps what was typed.
        call(cx, Request::Ban { ip }, move |r, cx| {
            let banned = r.is_ok();
            match r {
                Ok(_) => toast(cx, ok, ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            refresh(cx);
            this.update(cx, |this, cx| {
                if banned {
                    this.ip_in.update(cx, |i, cx| i.set_text("", cx));
                }
                this.reload(cx);
            })
            .ok();
        });
    }

    fn unban(this: WeakEntity<Self>, ip: String, cx: &mut App) {
        confirm(
            cx,
            t("לשחרר את החסימה?", "Unban this address?"),
            t(format!("הכתובת {ip} תוכל שוב לנסות להתחבר ל-RDP."), format!("{ip} will be able to try connecting to RDP again.")),
            t("שחרר", "Unban"),
            false,
            move |_, cx| {
                let ok = t(format!("החסימה של {ip} שוחררה."), format!("{ip} unbanned."));
                Self::run(this.clone(), Request::Unban { ip: ip.clone() }, ok, cx)
            },
        );
    }

    fn ban_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .gap(px(th::S_8))
            .items_center()
            .child(
                div()
                    .w(px(240.))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if ev.keystroke.key == "enter" {
                            this.submit(cx);
                        }
                    }))
                    .child(self.ip_in.clone()),
            )
            .child(kit::button("ban", t("חסום", "Ban"), Variant::Danger).on_click(cx.listener(|this, _, _, cx| this.submit(cx))))
    }

    fn row_cells(b: &Ban, i: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let reason = if b.reason.is_empty() { SharedString::from("—") } else { SharedString::from(b.reason.clone()) };
        let until: AnyElement = match b.until {
            Some(u) => div().child(local(u)).into_any_element(),
            None => kit::badge(t("לצמיתות", "Permanent"), Tone::Bad).into_any_element(),
        };
        let weak = cx.weak_entity();
        let ip = b.ip.clone();
        vec![
            kit::mono(b.ip.clone()).into_any_element(),
            wrap(reason).into_any_element(),
            div().child(b.failures.to_string()).into_any_element(),
            div().child(local(b.banned_at)).into_any_element(),
            until,
            kit::button(("unban", i), t("שחרר", "Unban"), Variant::Subtle)
                .on_click(move |_, _, cx| Self::unban(weak.clone(), ip.clone(), cx))
                .into_any_element(),
        ]
    }
}

impl Render for Bans {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bf_off = self.store.read(cx).settings.as_ref().is_some_and(|s| !s.brute_force.enabled);
        let content: AnyElement = match &self.list {
            None if self.error.is_none() => kit::empty(t("טוען…", "Loading…")).into_any_element(),
            Some(list) if !list.is_empty() => {
                let rows = list.iter().enumerate().map(|(i, b)| Self::row_cells(b, i, cx)).collect();
                kit::table(
                    vec![
                        t("כתובת", "Address"),
                        t("סיבה", "Reason"),
                        t("כישלונות", "Failures"),
                        t("נחסם ב-", "Banned at"),
                        t("עד", "Until"),
                        SharedString::default(),
                    ],
                    &[1.1, 2.4, 0.8, 0.9, 0.9, 0.6],
                    rows,
                )
                .into_any_element()
            }
            _ => kit::empty(t("אין כתובות חסומות.", "No banned addresses.")).into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .when(bf_off, |d| {
                d.child(kit::banner(
                    Tone::Accent,
                    t("הגנת Brute-force", "Brute-force protection"),
                    Some(t(
                        "הגנת Brute-force כבויה — כתובות לא ייחסמו אוטומטית. אפשר להפעיל אותה בהגדרות.",
                        "Brute-force protection is off — addresses are not banned automatically. Enable it in Settings.",
                    )),
                ))
            })
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("טעינת החסימות נכשלה", "Could not load bans"), Some(e))))
            .child(kit::card().child(self.ban_form(cx)).child(content));
        kit::page("bans", t("כתובות חסומות", "Banned addresses"), None, body)
    }
}
