//! Banned addresses: manual ban, the ban table with unban, reloaded every 10 seconds while shown.

use super::kit::{self, Icon, Tone, Variant, ltr, row};
use super::settings::{Part, SettingsPage};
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

/// The service words its reason in English: "7 failed logons in 10 min (last user: administrator)".
/// The same facts in the UI's language; anything else is shown as it came.
fn reason_text(r: &str) -> SharedString {
    if r == "manual" {
        return t("חסימה ידנית", "Banned by hand");
    }
    let parts = || {
        let (n, rest) = r.split_once(" failed logons in ")?;
        let (min, rest) = rest.split_once(" min")?;
        let user = rest.trim().strip_prefix("(last user: ").and_then(|u| u.strip_suffix(')'));
        Some((n.parse::<u32>().ok()?, min.parse::<u32>().ok()?, user))
    };
    match parts() {
        Some((n, min, Some(user))) => t(
            format!("{n} כניסות כושלות ב-{min} דקות, למשתמש {}", ltr(user)),
            format!("{n} failed sign-ins in {min} minutes, as {user}"),
        ),
        Some((n, min, None)) => t(format!("{n} כניסות כושלות ב-{min} דקות"), format!("{n} failed sign-ins in {min} minutes")),
        None => r.to_string().into(),
    }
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
    /// The rules of automatic banning are shown, not the list.
    rules: bool,
    settings: Entity<SettingsPage>,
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
        // Words, not a sample address, which would read as an already-filled value.
        let ip_in = cx.new(|cx| {
            let mut i = TextInput::localized("כתובת IP", "IP address", cx);
            i.set_ltr(true);
            i
        });
        // Re-render per keystroke so the inline error and the button state stay live.
        cx.observe(&ip_in, |_, _, cx| cx.notify()).detach();
        let settings = cx.new(|cx| SettingsPage::new(Part::Bans, cx));
        Bans { rules: false, settings, store, ip_in, list: None, error: None, seq: 0, inflight: false, was_visible: false }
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
            .w(px(220.))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "enter" {
                    this.submit(cx);
                }
            }))
            .child(self.ip_in.clone());
        let ban = kit::button("ban", t("חסום", "Ban"), Variant::Standard)
            .when(!ready, kit::disabled)
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        kit::setting(t("חסימת כתובת", "Ban an address"))
            .icon(Icon::Block)
            .sub(t("בתוקף עד שתשחרר אותה ידנית", "Stays until you unban it"))
            .err(problem)
            .card(row().gap(px(th::S_8)).items_center().child(input).child(ban))
    }

    fn row_cells(b: &Ban, i: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let until = match b.until {
            Some(u) => local(u).into(),
            None => t("לתמיד", "For good"),
        };
        let weak = cx.weak_entity();
        let ip = b.ip.clone();
        vec![
            kit::para(ltr(&b.ip)).text_color(th::ink()).into_any_element(),
            wrap(reason_text(&b.reason)).into_any_element(),
            kit::para(local(b.banned_at)).into_any_element(),
            kit::para(until).into_any_element(),
            kit::button(("unban", i), t("שחרר", "Unban"), Variant::Subtle)
                .on_click(move |_, _, cx| Self::unban(weak.clone(), ip.clone(), cx))
                .into_any_element(),
        ]
    }
}

impl Render for Bans {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match kit::spotted() {
            Some(kit::Spot::BruteForce) => self.rules = true,
            Some(kit::Spot::ActiveBans) => self.rules = false,
            _ => {}
        }
        let this = cx.weak_entity();
        let tabs = kit::tabs("bans-tab", vec![t("כתובות חסומות", "Banned addresses"), t("חסימה אוטומטית", "Automatic banning")], self.rules as usize, move |i, _, cx| {
            kit::clear_spot();
            let _ = this.update(cx, |b, cx| {
                b.rules = i == 1;
                cx.notify();
            });
        });
        let bf_off = self.store.read(cx).settings.as_ref().is_some_and(|s| !s.brute_force.enabled);
        let content = match &self.list {
            None if self.error.is_none() => kit::card().child(kit::empty(t("טוען…", "Loading…"))),
            Some(list) if !list.is_empty() => {
                let rows = list.iter().enumerate().map(|(i, b)| Self::row_cells(b, i, cx)).collect();
                kit::table(
                    vec![t("כתובת", "Address"), t("סיבה", "Reason"), t("נחסמה", "Banned"), t("עד", "Until"), SharedString::default()],
                    &[1.3, 2.6, 0.9, 0.9, 0.7],
                    rows,
                )
            }
            _ => kit::card().child(kit::empty_state(
                Icon::Shield,
                t("אין כתובות חסומות", "No banned addresses"),
                if bf_off {
                    t("החסימה האוטומטית כבויה, לכן יופיעו כאן רק חסימות ידניות.", "Automatic banning is off, so only bans made by hand appear here.")
                } else {
                    t("כתובת שנכשלת שוב ושוב בכניסה תיחסם ותופיע כאן.", "An address that keeps failing to sign in is banned and listed here.")
                },
            )),
        };
        let body = kit::groups()
            .child(tabs)
            .when(bf_off && !self.rules, |d| {
                d.child(kit::banner(
                    Tone::Warn,
                    t("החסימה האוטומטית כבויה", "Automatic banning is off"),
                    Some(t(
                        "כתובות שמנסות לנחש סיסמאות לא ייחסמו.",
                        "Addresses that try to guess passwords are not banned.",
                    )),
                )
                .child(kit::button("bans-settings", t("לחסימה האוטומטית", "Automatic banning"), Variant::Standard).on_click(|_, _, cx| kit::go(Page::Bans, Some(kit::Spot::BruteForce), cx))))
            })
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("טעינת החסימות נכשלה", "Could not load bans"), Some(e))))
            .map(|d| {
                if self.rules {
                    d.child(self.settings.clone())
                } else {
                    d.child(self.ban_form(cx)).child(kit::group(t("חסימות פעילות", "Active bans")).child(kit::spot(kit::Spot::ActiveBans, content)))
                }
            });
        kit::page("bans", t("חסימות", "Bans"), None, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_reworded_only_when_understood() {
        super::super::set_hebrew(false);
        assert_eq!(reason_text("7 failed logons in 10 min (last user: administrator)").as_ref(), "7 failed sign-ins in 10 minutes, as administrator");
        assert_eq!(reason_text("7 failed logons in 10 min").as_ref(), "7 failed sign-ins in 10 minutes");
        assert_eq!(reason_text("something else").as_ref(), "something else");
        super::super::set_hebrew(true);
    }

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
