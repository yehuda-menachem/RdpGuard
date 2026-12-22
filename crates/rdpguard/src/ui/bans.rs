//! Banned addresses: manual ban, the ban table with unban, reloaded every 10 seconds while shown.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, refresh, store, t, theme as th, toast};
use chrono::{DateTime, Local, Utc};
use gpui::{AnyElement, App, Context, Entity, KeyDownEvent, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::model::Ban;
use rdpguard_core::validate::ban_target;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(10);

/// A text cell that wraps inside its column and aligns to the start side.
fn wrap(text: SharedString) -> gpui::Div {
    let d = div().w_full().min_w(px(0.)).child(text);
    if is_rtl() { d.text_right() } else { d }
}

/// Keep an address left-to-right inside a Hebrew sentence (LRE ... PDF).
fn ltr(s: &str) -> String {
    format!("\u{202A}{s}\u{202C}")
}

/// A failure count in tabular figures, muted dash for zero (manual bans have none).
fn count(n: u32) -> gpui::Div {
    if n == 0 { div().text_color(th::subtle()).child("—") } else { kit::mono(n.to_string()).text_size(px(th::FS_14)) }
}

/// Why the typed address cannot be banned, or None when it can (or nothing is typed yet).
fn ip_problem(ip: &str, list: Option<&Vec<Ban>>) -> Option<SharedString> {
    if ip.is_empty() {
        return None;
    }
    let Some(target) = ban_target(ip) else {
        return Some(t("כתובת IPv4 או IPv6 בודדת בלבד, למשל 203.0.113.7. טווחים אינם נתמכים.", "A single IPv4 or IPv6 address only, e.g. 203.0.113.7. Ranges are not accepted."));
    };
    if list.is_some_and(|l| l.iter().any(|b| b.ip == target)) {
        Some(t("הכתובת הזו כבר חסומה.", "This address is already banned."))
    } else {
        None
    }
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
        // A pattern, not a sample address (which reads as an already-filled value), and language-neutral
        // because this view is built before the language setting arrives.
        let ip_in = cx.new(|cx| {
            let mut i = TextInput::new("x.x.x.x", cx);
            i.set_ltr(true);
            i
        });
        // Re-render per keystroke so the inline error and the button state stay live.
        cx.observe(&ip_in, |_, _, cx| cx.notify()).detach();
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
        // The inline message under the field already says what is wrong; the button is inert then.
        if ip.is_empty() || ip_problem(&ip, self.list.as_ref()).is_some() {
            return;
        }
        // Show what is really banned: an IPv6 address covers its whole /64.
        let ip = ban_target(&ip).unwrap_or(ip);
        let this = cx.weak_entity();
        confirm(
            cx,
            t(format!("לחסום את {}?", ltr(&ip)), format!("Ban {ip}?")),
            t(
                format!("חיבורי RDP מהכתובת {} ייחסמו לצמיתות, עד שתשחרר אותה כאן. ודא שזו לא הכתובת שממנה אתה מנהל את המחשב.", ltr(&ip)),
                format!("RDP connections from {ip} are blocked permanently, until you unban it here. Make sure it is not the address you administer this machine from."),
            ),
            t("חסום", "Ban"),
            true,
            move |_, cx| Self::ban(this.clone(), ip.clone(), cx),
        );
    }

    fn ban(this: WeakEntity<Self>, ip: String, cx: &mut App) {
        let ok = t(format!("הכתובת {} נחסמה.", ltr(&ip)), format!("{ip} banned."));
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
            t(format!("הכתובת {} תוכל שוב לנסות להתחבר ל-RDP.", ltr(&ip)), format!("{ip} will be able to try connecting to RDP again.")),
            t("שחרר", "Unban"),
            false,
            move |_, cx| {
                let ok = t(format!("החסימה של {} שוחררה.", ltr(&ip)), format!("{ip} unbanned."));
                Self::run(this.clone(), Request::Unban { ip: ip.clone() }, ok, cx)
            },
        );
    }

    fn ban_form(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ip = self.ip_in.read(cx).text().trim().to_string();
        let problem = ip_problem(&ip, self.list.as_ref());
        let ready = !ip.is_empty() && problem.is_none();
        let input = div()
            .w(px(240.))
            .p(px(1.))
            .rounded(px(th::R_8 + 2.))
            .border_1()
            .border_color(if problem.is_some() { th::danger() } else { gpui::transparent_black() })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "enter" {
                    this.submit(cx);
                }
            }))
            .child(self.ip_in.clone());
        let ban = kit::button("ban", t("חסום…", "Ban…"), Variant::Danger)
            .when(!ready, |b| b.opacity(0.45).cursor_default())
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        let note = match problem {
            Some(p) => kit::small(p).text_color(th::danger()),
            None => kit::small(t("חסימה ידנית נשארת בתוקף עד שחרור ידני.", "A manual ban stays until you unban it.")),
        };
        kit::section(t("חסימה ידנית", "Ban an address"))
            .child(row().gap(px(th::S_8)).items_center().child(input).child(ban))
            .child(row().child(note))
    }

    fn row_cells(b: &Ban, i: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let reason = match b.reason.as_str() {
            "" => wrap("—".into()).text_color(th::subtle()),
            // The service records manual bans with this fixed English word.
            "manual" => wrap(t("חסימה ידנית", "Manual ban")).text_color(th::muted()),
            r => wrap(r.to_string().into()),
        };
        let until: AnyElement = match b.until {
            Some(u) => div().child(local(u)).into_any_element(),
            None => kit::badge(t("לצמיתות", "Permanent"), Tone::Bad).into_any_element(),
        };
        let weak = cx.weak_entity();
        let ip = b.ip.clone();
        vec![
            kit::mono(b.ip.clone()).text_size(px(th::FS_14)).into_any_element(),
            reason.into_any_element(),
            count(b.failures).into_any_element(),
            div().text_color(th::muted()).child(local(b.banned_at)).into_any_element(),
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
        let n = self.list.as_ref().map_or(0, Vec::len);
        let content: AnyElement = match &self.list {
            None if self.error.is_none() => kit::empty(t("טוען…", "Loading…")).into_any_element(),
            Some(list) if !list.is_empty() => {
                let rows = list.iter().enumerate().map(|(i, b)| Self::row_cells(b, i, cx)).collect();
                kit::table(
                    vec![
                        t("כתובת", "Address"),
                        t("סיבה", "Reason"),
                        t("כישלונות", "Failures"),
                        t("נחסם", "Banned"),
                        t("עד", "Until"),
                        SharedString::default(),
                    ],
                    &[1.1, 2.4, 0.7, 0.9, 0.9, 0.6],
                    rows,
                )
                .into_any_element()
            }
            _ => div()
                .py(px(th::S_20))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(th::S_4))
                .child(kit::strong(t("אין כתובות חסומות", "No banned addresses")))
                .child(kit::small(if bf_off {
                    t("ההגנה האוטומטית כבויה, לכן רק חסימות ידניות יופיעו כאן.", "Automatic protection is off, so only manual bans appear here.")
                } else {
                    t("כתובות עם ניסיונות כניסה כושלים חוזרים ייחסמו ויופיעו כאן.", "Addresses with repeated failed logons are banned and listed here.")
                }))
                .into_any_element(),
        };
        let list_card = kit::card()
            .child(
                row()
                    .items_center()
                    .gap(px(th::S_8))
                    .child(kit::strong(t("חסימות פעילות", "Active bans")))
                    .when(n > 0, |d| d.child(kit::badge(n.to_string(), Tone::Neutral))),
            )
            .child(content);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .when(bf_off, |d| {
                d.child(kit::banner(
                    Tone::Accent,
                    t("הגנת Brute-force כבויה", "Brute-force protection is off"),
                    Some(t(
                        "ההגנה כבויה, ולכן כתובות לא ייחסמו אוטומטית. אפשר להפעיל אותה בהגדרות.",
                        "It is off, so addresses are not banned automatically. Enable it in Settings.",
                    )),
                ))
            })
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("טעינת החסימות נכשלה", "Could not load bans"), Some(e))))
            .child(self.ban_form(cx))
            .child(list_card);
        kit::page("bans", t("כתובות חסומות", "Banned addresses"), None, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_problem_flags_bad_and_duplicate_addresses() {
        let banned = vec![Ban { ip: "45.143.200.17".into(), reason: String::new(), banned_at: Utc::now(), until: None, failures: 0 }];
        assert!(ip_problem("", Some(&banned)).is_none(), "nothing typed is not an error");
        assert!(ip_problem("10.0.0", Some(&banned)).is_some());
        assert!(ip_problem("10.0.0.0/24", None).is_some());
        assert!(ip_problem("45.143.200.17", Some(&banned)).is_some(), "already banned");
        assert!(ip_problem("203.0.113.7", Some(&banned)).is_none());
        assert!(ip_problem("2001:db8::1", Some(&banned)).is_none());
    }
}
