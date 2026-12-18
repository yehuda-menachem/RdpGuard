//! RDP server settings: on/off, listener port, NLA, security layer, encryption level.
//! Every change is provisional on the service side; the global banner asks to confirm it.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, is_rtl, refresh, store, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::rdpconfig::{Encryption, RdpConfig, RdpConfigView, SecurityLayer};
use rdpguard_core::service::ServiceStatus;

pub struct Rdp {
    store: Entity<Store>,
    view: Option<RdpConfigView>,
    error: Option<SharedString>,
    port: Entity<TextInput>,
    busy: bool,
    was_visible: bool,
    extras: Entity<super::rdp_extras::RdpExtrasPanel>,
}

impl Rdp {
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
        let port = cx.new(|cx| {
            let mut i = TextInput::new("3389", cx);
            i.set_ltr(true);
            i
        });
        cx.observe(&port, |_, _, cx| cx.notify()).detach();
        let extras = cx.new(super::rdp_extras::RdpExtrasPanel::new);
        Rdp { store, view: None, error: None, port, busy: false, was_visible: false, extras }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        call(cx, Request::RdpConfig, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Response::RdpConfig(v)) => s.show(v, cx),
                    Ok(_) => s.error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => s.error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, v: RdpConfigView, cx: &mut Context<Self>) {
        let port = v.config.port.to_string();
        self.port.update(cx, |i, cx| i.set_text(port, cx));
        self.view = Some(v);
        self.error = None;
    }

    fn port_value(&self, cx: &App) -> Option<u16> {
        self.port.read(cx).text().trim().parse().ok().filter(|&p| p != 0)
    }
}

/// Send `new` to the service. It applies provisionally; the global banner then asks to confirm.
fn apply(this: WeakEntity<Rdp>, new: RdpConfig, cx: &mut App) {
    let _ = this.update(cx, |s, cx| {
        s.busy = true;
        cx.notify();
    });
    call(cx, Request::SetRdpConfig(new), move |r, cx| {
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            match r {
                Ok(Response::RdpConfig(v)) => {
                    if v.pending_until.is_some() {
                        toast(cx, t("השינוי הוחל. אשר אותו תוך 3 דקות, אחרת הוא יבוטל.", "Applied. Confirm it within 3 minutes or it is undone."), ToastKind::Ok);
                    }
                    s.show(v, cx);
                }
                Ok(_) => toast(cx, t("תשובה לא צפויה מהשירות", "Unexpected reply from the service"), ToastKind::Error),
                Err(e) => {
                    toast(cx, e, ToastKind::Error);
                    s.load(cx);
                }
            }
            cx.notify();
        });
        refresh(cx);
    });
}

fn security_index(s: SecurityLayer) -> usize {
    match s {
        SecurityLayer::Rdp => 0,
        SecurityLayer::Negotiate => 1,
        SecurityLayer::Tls => 2,
    }
}

fn encryption_index(e: Encryption) -> usize {
    match e {
        Encryption::Low => 0,
        Encryption::ClientCompatible => 1,
        Encryption::High => 2,
        Encryption::Fips => 3,
    }
}

/// A short explanation under a control.
fn hint(text: SharedString) -> Div {
    let d = div().w_full().text_size(px(th::FS_12)).text_color(th::subtle()).child(text);
    if is_rtl() { d.text_right() } else { d }
}

fn locked() -> Div {
    row().child(kit::badge(t("נקבע במדיניות קבוצתית", "Set by Group Policy"), Tone::Neutral))
}

impl Render for Rdp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = t("שרת RDP", "RDP server");
        let Some(v) = self.view.clone() else {
            let body = match &self.error {
                Some(e) => kit::banner(Tone::Bad, t("לא ניתן לקרוא את הגדרות ה-RDP", "Cannot read the RDP settings"), Some(e.clone())),
                None => kit::empty(t("טוען…", "Loading…")),
            };
            return kit::page("rdp-page", title, None, body);
        };
        let c = v.config;
        let gpo = |f: &str| v.policy.iter().any(|p| p == f);
        let weak = cx.weak_entity();
        let busy = self.busy;

        // ---- connection
        let w = weak.clone();
        let enabled_row = if gpo("enabled") {
            row().items_center().justify_between().child(kit::para(t("שולחן עבודה מרוחק מופעל", "Remote Desktop enabled"))).child(locked())
        } else {
            kit::toggle_row("rdp-enabled", t("שולחן עבודה מרוחק מופעל", "Remote Desktop enabled"), c.enabled, move |_, _, cx| {
                let new = RdpConfig { enabled: !c.enabled, ..c };
                if c.enabled {
                    let w = w.clone();
                    confirm(
                        cx,
                        t("לכבות את שולחן העבודה המרוחק?", "Turn off Remote Desktop?"),
                        t(
                            "חיבורי RDP חדשים ייחסמו. אם אתה מחובר מרחוק, החיבור הבא לא יעבוד. אם לא תאשר תוך 3 דקות, ההגדרה תחזור.",
                            "New RDP connections are refused. If you are connected remotely, your next connection will fail. Unless confirmed within 3 minutes, it turns back on.",
                        ),
                        t("כבה", "Turn off"),
                        true,
                        move |_, cx| apply(w.clone(), new, cx),
                    );
                } else {
                    apply(w.clone(), new, cx);
                }
            })
        };

        let port = self.port_value(cx);
        let port_dirty = port.is_some_and(|p| p != c.port);
        let port_error = port.is_none().then(|| t("פורט בין 1 ל-65535.", "A port from 1 to 65535."));
        let w = weak.clone();
        let port_row = row()
            .items_center()
            .gap(px(th::S_8))
            .child(div().w(px(120.)).child(self.port.clone()))
            .child(
                kit::button("rdp-port-apply", t("החל פורט", "Apply port"), if port_dirty { Variant::Primary } else { Variant::Standard })
                    .when(port_dirty && !busy, |b| {
                        b.on_click(move |_, _, cx| {
                            let Some(p) = port else { return };
                            let w = w.clone();
                            confirm(
                                cx,
                                t(format!("להעביר את RDP לפורט {p}?"), format!("Move RDP to port {p}?")),
                                t(
                                    format!("חוקי חומת האש יעודכנו ושירותי Remote Desktop יופעלו מחדש. חיבורים פעילים ינותקו, והסשנים יישארו פתוחים. התחבר מחדש בכתובת server:{p} ואשר את השינוי תוך 3 דקות, אחרת הפורט יחזור ל-{}.", c.port),
                                    format!("The firewall rules are updated and Remote Desktop Services restart. Open connections drop; their sessions stay. Reconnect to server:{p} and confirm within 3 minutes, or the port goes back to {}.", c.port),
                                ),
                                t("העבר פורט", "Move port"),
                                true,
                                move |_, cx| apply(w.clone(), RdpConfig { port: p, ..c }, cx),
                            );
                        })
                    })
                    .when(!port_dirty || busy, |b| b.opacity(0.5)),
            )
            .children(busy.then(|| kit::busy_dot("rdp-busy", th::signal())));

        let connection = kit::section(t("חיבור", "Connection"))
            .child(enabled_row)
            .child(kit::field(t("פורט האזנה", "Listening port"), port_row))
            .children(port_error.map(|e| row().child(div().text_size(px(th::FS_12)).text_color(th::danger()).child(e))))
            .child(hint(t(
                "שינוי הפורט מעדכן את חוקי חומת האש של RDP ומפעיל מחדש את שירותי Remote Desktop.",
                "Changing the port updates the RDP firewall rules and restarts Remote Desktop Services.",
            )));

        // ---- security
        let w = weak.clone();
        let nla_row = if gpo("nla") {
            row().items_center().justify_between().child(kit::para(t("אימות ברמת הרשת (NLA)", "Network Level Authentication (NLA)"))).child(locked())
        } else {
            kit::toggle_row("rdp-nla", t("אימות ברמת הרשת (NLA)", "Network Level Authentication (NLA)"), c.nla, move |_, _, cx| {
                apply(w.clone(), RdpConfig { nla: !c.nla, ..c }, cx)
            })
        };
        let w = weak.clone();
        let security = if gpo("security") {
            locked()
        } else {
            kit::segmented(
                "rdp-security",
                vec![t("RDP (ישן)", "RDP (legacy)"), t("משא ומתן", "Negotiate"), "TLS".into()],
                security_index(c.security),
                move |i, _, cx| {
                    let security = [SecurityLayer::Rdp, SecurityLayer::Negotiate, SecurityLayer::Tls][i];
                    // The legacy layer cannot carry NLA, so choosing it turns NLA off with it.
                    let nla = c.nla && security != SecurityLayer::Rdp;
                    apply(w.clone(), RdpConfig { security, nla, ..c }, cx)
                },
            )
        };
        let w = weak.clone();
        let encryption = if gpo("encryption") {
            locked()
        } else {
            kit::segmented(
                "rdp-encryption",
                vec![t("נמוכה", "Low"), t("תואמת לקוח", "Client compatible"), t("גבוהה", "High"), "FIPS".into()],
                encryption_index(c.encryption),
                move |i, _, cx| {
                    let encryption = [Encryption::Low, Encryption::ClientCompatible, Encryption::High, Encryption::Fips][i];
                    apply(w.clone(), RdpConfig { encryption, ..c }, cx)
                },
            )
        };
        let weak_spot = (!c.nla || c.security == SecurityLayer::Rdp || c.encryption == Encryption::Low).then(|| {
            kit::banner(
                Tone::Warn,
                t("הגדרת אבטחה חלשה", "Weak security setting"),
                Some(t(
                    "בלי NLA, או עם שכבת RDP הישנה או הצפנה נמוכה, השרת חשוף יותר לניחוש סיסמאות ולהתחזות. בלי NLA גם חסימת ניסיונות הפריצה עלולה לא לזהות את כתובת התוקף, כי Windows לא תמיד רושם אותה. מומלץ: NLA מופעל, TLS או משא ומתן, והצפנה תואמת לקוח או גבוהה.",
                    "Without NLA, or with the legacy RDP layer or low encryption, the server is more exposed to password guessing and impersonation. Without NLA, brute-force blocking may also miss the attacker's address, because Windows does not always log it. Recommended: NLA on, TLS or Negotiate, client-compatible or high encryption.",
                )),
            )
        });
        let security_card = kit::section(t("אבטחה", "Security"))
            .child(nla_row)
            // Wrapped in a row so the segmented controls keep their natural width.
            .child(kit::field(t("שכבת אבטחה", "Security layer"), row().child(security)))
            .child(kit::field(t("רמת הצפנה מינימלית", "Minimum encryption level"), row().child(encryption)))
            .child(hint(t(
                "שינויי אבטחה חלים על חיבורים חדשים בלבד. גם הם יחזרו אם לא תאשר אותם תוך 3 דקות.",
                "Security changes apply to new connections only. They also revert unless confirmed within 3 minutes.",
            )))
            .children(weak_spot);

        let policy_note = (!v.policy.is_empty()).then(|| {
            kit::banner(
                Tone::Neutral,
                t("חלק מההגדרות מנוהלות במדיניות קבוצתית", "Some settings are managed by Group Policy"),
                Some(t(
                    "מדיניות של הדומיין או של המחשב קובעת אותן, ולכן אי אפשר לשנות אותן כאן.",
                    "A domain or local policy sets them, so they cannot be changed here.",
                )),
            )
        });

        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .children(policy_note)
            .child(kit::enter("rdp-connection", connection, 160, 6.))
            .child(kit::enter("rdp-security-card", security_card, 220, 6.))
            .child(self.extras.clone());
        kit::page("rdp-page", title, None, body)
    }
}
