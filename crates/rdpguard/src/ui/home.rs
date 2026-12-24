//! The overview: who can get in right now, who is connected, whether the server is healthy and what
//! protects it. Every row leads to the page that manages it.

use super::access::{active_window, alerts, at, hero, no_status, POLL};
use super::kit::{self, Icon, Spot, Variant};
use super::{Page, Store, act, call, confirm, diag, store, t};
use gpui::{App, Context, Div, Entity, SharedString, Window, prelude::*};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{Client, Connection, Diagnostics, SessionInfo, Status};
use rdpguard_core::service::ServiceStatus;
use std::time::{Duration, Instant};

/// How often the slower readings (health, Windows' log) are read again while the page is shown. Rare:
/// the page stays current while the window is hidden, and the health check connects to the RDP port.
const SLOW_POLL: Duration = Duration::from_secs(300);

pub struct Home {
    store: Entity<Store>,
    always: Vec<Client>,
    sessions: Option<Vec<SessionInfo>>,
    last: Option<Connection>,
    health: Option<Diagnostics>,
    polled: Option<Instant>,
    slow_polled: Option<Instant>,
}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        // The store changes every second (status poll), so it also paces this page's own reads.
        cx.observe(&store, |this, store, cx| {
            let s = store.read(cx);
            if s.page != Page::Home || s.service != ServiceStatus::Running {
                // Read at once on the next visit.
                this.polled = None;
                this.slow_polled = None;
            } else {
                if this.polled.is_none_or(|p| p.elapsed() >= POLL) {
                    this.polled = Some(Instant::now());
                    this.load(cx);
                }
                if this.slow_polled.is_none_or(|p| p.elapsed() >= SLOW_POLL) {
                    this.slow_polled = Some(Instant::now());
                    this.load_slow(cx);
                }
            }
            cx.notify();
        })
        .detach();
        Home { store, always: Vec::new(), sessions: None, last: None, health: None, polled: None, slow_polled: None }
    }

    /// Run `req` and keep its reply. A failure leaves the row as it was; the status poll already
    /// reports a dead service.
    fn read(req: Request, keep: impl FnOnce(&mut Self, Response) + 'static, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        call(cx, req, move |r, cx| {
            if let Ok(r) = r {
                let _ = this.update(cx, |h, cx| {
                    keep(h, r);
                    cx.notify();
                });
            }
        });
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        Self::read(
            Request::GetLists,
            |h, r| {
                if let Response::Lists { always_on, .. } = r {
                    h.always = always_on.into_iter().filter(|c| c.is_open).collect();
                }
            },
            cx,
        );
        Self::read(
            Request::Sessions,
            |h, r| {
                if let Response::Sessions(list) = r {
                    h.sessions = Some(list.into_iter().filter(|s| !s.user.is_empty()).collect());
                }
            },
            cx,
        );
    }

    fn load_slow(&mut self, cx: &mut Context<Self>) {
        Self::read(
            Request::Diagnostics,
            |h, r| {
                if let Response::Diagnostics(d) = r {
                    h.health = Some(d);
                }
            },
            cx,
        );
        // Newest first.
        Self::read(
            Request::History,
            |h, r| {
                if let Response::History(list) = r {
                    h.last = list.into_iter().next();
                }
            },
            cx,
        );
    }

    fn connections(&self) -> Div {
        let (count, names) = match &self.sessions {
            None => (None, t("טוען…", "Loading…")),
            Some(l) => {
                let mut users: Vec<&str> = l.iter().map(|s| s.user.as_str()).collect();
                users.dedup();
                let names = if users.is_empty() { t("אין משתמשים מחוברים", "Nobody is signed in") } else { t(users.join(", "), users.join(", ")) };
                (Some(l.len().to_string().into()), names)
            }
        };
        kit::group(t("חיבורים", "Connections"))
            .child(kit::setting(t("מחוברים עכשיו", "Signed in now")).icon(Icon::People).sub(names).link("go-sessions", count, Page::Sessions, None))
            .children(self.last.as_ref().map(|c| {
                let (user, address) = (kit::ltr(&c.user), kit::ltr(&c.address));
                kit::setting(t("חיבור ה-RDP האחרון", "Last RDP connection"))
                    .icon(Icon::Clock)
                    .sub(if c.address.is_empty() { t(&user, &user) } else { t(format!("{user}, מהכתובת {address}"), format!("{user}, from {address}")) })
                    .link("go-last", Some(at(c.start).into()), Page::Sessions, None)
            }))
    }

    fn server(&self, st: &Status) -> Div {
        let on = self.health.as_ref().map(|d| match d.rdp_enabled {
            Some(true) => t("פועל", "On"),
            Some(false) => t("כבוי", "Off"),
            None => t("לא ידוע", "Unknown"),
        });
        let health = kit::setting(t("תקינות", "Health")).icon(Icon::Pulse);
        let health = match self.health.as_ref().map(health_problems) {
            None => health.sub(t("בודק…", "Checking…")),
            Some(p) if p.is_empty() => health.sub(t("הכול תקין", "Everything is fine")),
            Some(p) => health.err(Some(p.join(", ").into())),
        };
        kit::group(t("השרת", "Server"))
            .child(
                kit::setting(t("שולחן עבודה מרוחק", "Remote Desktop"))
                    .icon(Icon::Monitor)
                    .sub(t(format!("פורט {}", st.rdp.port), format!("Port {}", st.rdp.port)))
                    .link("go-rdp", on, Page::Rdp, None),
            )
            .child(health.link("go-health", None, Page::Diagnostics, None))
    }

    fn protection(&self, st: &Status, cx: &App) -> Div {
        let lock = kit::button("lockdown", t("נעל עכשיו", "Lock now"), Variant::DangerQuiet).on_click(|_, _, cx| {
            confirm(
                cx,
                t("נעילת חירום?", "Emergency lockdown?"),
                t("כל חוקי ה-RDP יכובו והתזמונים יבוטלו. חיבורים מרחוק יתנתקו, ואף אחד לא יוכל להתחבר עד שתפתח גישה מחדש.", "Every RDP rule is turned off and scheduled access is cancelled. Remote connections drop, and nobody can connect until you open access again."),
                t("נעל עכשיו", "Lock now"),
                true,
                |_, cx| act(cx, Request::Lockdown, t("נעילת החירום פעילה.", "Emergency lockdown is on.")),
            )
        });
        let auto_off = self.store.read(cx).settings.as_ref().is_some_and(|s| !s.brute_force.enabled);
        kit::group(t("הגנה", "Protection"))
            .child(
                kit::setting(t("כתובות חסומות", "Banned addresses"))
                    .icon(Icon::Block)
                    .sub(t("נחסמו אחרי ניסיונות כניסה כושלים, או ידנית", "Banned after failed sign-ins, or by hand"))
                    .err(auto_off.then(|| t("החסימה האוטומטית כבויה", "Automatic banning is off")))
                    .link("go-bans", Some(st.active_bans.to_string().into()), Page::Bans, Some(if auto_off { Spot::BruteForce } else { Spot::ActiveBans })),
            )
            .when(!st.lockdown, |d| {
                d.child(
                    kit::setting(t("נעילת חירום", "Emergency lockdown"))
                        .icon(Icon::Lock)
                        .sub(t("חוסמת את כולם, גם כתובות שמורשות תמיד", "Blocks everyone, always-allowed addresses included"))
                        .card(lock),
                )
            })
    }
}

/// What the health check found, with a failed reading of the firewall counted too.
fn health_problems(d: &Diagnostics) -> Vec<SharedString> {
    let failed = d.error.as_ref().map(|_| t("בדיקת חומת האש נכשלה", "The firewall check failed"));
    diag::problems(d).into_iter().chain(failed).collect()
}

impl Render for Home {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let status_error = s.status_error.clone();
        let title = t("סקירה", "Overview");
        let Some(st) = s.status.clone() else { return kit::page("home", title, None, no_status(status_error)) };
        let win = active_window(&st);
        let body = kit::groups()
            .children(alerts(&st, win.as_ref(), status_error))
            .child(hero(&st, win.as_ref(), &self.always, true))
            .child(self.connections())
            .child(self.server(&st))
            .child(self.protection(&st, cx));
        kit::page("home", title, None, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_is_never_called_fine() {
        let good = Diagnostics { port_listening: true, ..Default::default() };
        assert!(health_problems(&good).is_empty());
        assert_eq!(health_problems(&Diagnostics { error: Some("x".into()), ..good }).len(), 1);
    }
}
