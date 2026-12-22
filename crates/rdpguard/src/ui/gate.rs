//! Shown instead of every page while the background service isn't running: install or start it.

use super::kit::{self, Tone, Variant, col};
use super::{Store, ToastKind, refresh, store, t, theme as th, toast};
use gpui::{Context, Entity, Window, div, prelude::*, px};
use rdpguard_core::service::{self, ServiceStatus};

pub struct Gate {
    store: Entity<Store>,
    busy: bool,
}

impl Gate {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Gate { store, busy: false }
    }

    fn run(&mut self, install: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let r = bg.spawn(async move { if install { service::install() } else { service::start() } }).await;
            let _ = this.update(cx, |g, cx| {
                g.busy = false;
                match r {
                    Ok(()) => toast(cx, t("השירות פועל.", "The service is running."), ToastKind::Ok),
                    Err(e) => toast(cx, format!("{e:#}"), ToastKind::Error),
                }
                refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Gate {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.store.read(cx).service.clone();
        let installed = status != ServiceStatus::NotInstalled;
        let (title, body) = if installed {
            (t("השירות לא פועל", "The service is not running"), t("RdpGuard מנהל את חומת האש דרך שירות רקע. הפעל אותו כדי להמשיך.", "RdpGuard manages the firewall through a background service. Start it to continue."))
        } else {
            (
                t("התקנת שירות הרקע", "Install the background service"),
                t(
                    "השירות רץ כ-LocalSystem, מבצע את החלונות המתוזמנים גם כשאף אחד לא מחובר, חוסם ניסיונות פריצה ומפעיל את בוט הטלגרם. הקובץ יועתק ל-%ProgramData%\\RdpGuard\\service.",
                    "The service runs as LocalSystem, runs scheduled windows even when nobody is signed in, blocks brute-force attempts and runs the Telegram bot. The program is copied to %ProgramData%\\RdpGuard\\service.",
                ),
            )
        };
        let label = match (self.busy, installed) {
            (true, _) => t("עובד…", "Working…"),
            (false, true) => t("הפעל את השירות", "Start the service"),
            (false, false) => t("התקן והפעל", "Install and start"),
        };
        div().size_full().flex().items_center().justify_center().child(
            kit::card()
                .w(px(480.))
                .gap(px(th::S_16))
                .child(col().gap(px(th::S_8)).child(div().text_size(px(th::FS_20)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)).child(kit::para(body)))
                .when(matches!(status, ServiceStatus::Other(_)), |d| {
                    d.child(kit::banner(Tone::Warn, t("מצב השירות", "Service state"), Some(format!("{status:?}").into())))
                })
                .child(
                    kit::row()
                        .items_center()
                        .gap(px(th::S_8))
                        .child(
                            kit::button("gate-go", label, Variant::Primary)
                                .when(self.busy, |b| b.opacity(0.6))
                                .on_click(cx.listener(move |this, _, _, cx| this.run(!installed, cx))),
                        )
                        .children(self.busy.then(|| kit::busy_dot("gate-busy", th::signal())))
                        .child(kit::button("gate-remote", t("שלוט במחשב אחר", "Control another computer"), Variant::Standard).on_click(|_, _, cx| {
                            store(cx).update(cx, |s, cx| {
                                s.page = super::Page::Remote;
                                cx.notify();
                            });
                        })),
                )
                .child(kit::small(t(
                    "לשליטה בשרת אחר בלבד אין צורך להתקין את השירות כאן.",
                    "To only control another server, the service is not needed here.",
                ))),
        )
    }
}
