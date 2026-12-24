//! RDP settings, in four tabs. Here: on/off, listener port, NLA, security layer, encryption level.
//! Each of these changes is provisional on the service side; the global banner asks to confirm it.
//! The rest of every tab comes from `rdp_extras`.

use super::kit::{self, Icon, Tone, Variant, row};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, refresh, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Div, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::rdpconfig::{Encryption, RdpConfig, RdpConfigView, SecurityLayer};
use rdpguard_core::service::ServiceStatus;

/// The views of the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    General,
    Security,
    Users,
    Sessions,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::General, Tab::Security, Tab::Users, Tab::Sessions];
}

pub struct Rdp {
    tab: Tab,
    store: Entity<Store>,
    view: Option<RdpConfigView>,
    error: Option<SharedString>,
    port: Entity<TextInput>,
    busy: bool,
    was_visible: bool,
    /// The unconfirmed change last seen in the status.
    pending: Option<chrono::DateTime<chrono::Utc>>,
    extras: Entity<super::rdp_extras::RdpExtrasPanel>,
}

impl Rdp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this, _, cx| {
            let st = this.store.read(cx);
            let visible = st.page == Page::Rdp && st.service == ServiceStatus::Running;
            // The service may undo an unconfirmed change by itself. Without a fresh read, the next
            // click here would send the undone values again.
            let pending = st.status.as_ref().and_then(|s| s.rdp_pending_until);
            if visible && (!this.was_visible || pending != this.pending) {
                this.load(cx);
            }
            this.pending = pending;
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
        // RDPGUARD_RDP_TAB=0..3 opens that tab first (dev screenshots).
        let tab = std::env::var("RDPGUARD_RDP_TAB").ok().and_then(|n| Tab::ALL.get(n.parse::<usize>().ok()?).copied()).unwrap_or(Tab::General);
        extras.update(cx, |e, _| e.tab = tab);
        Rdp { tab, store, view: None, error: None, port, busy: false, was_visible: false, pending: None, extras }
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
        // The same port again must not wipe what is being typed.
        if self.view.as_ref().is_none_or(|old| old.config.port != v.config.port) {
            let port = v.config.port.to_string();
            self.port.update(cx, |i, cx| i.set_text(port, cx));
        }
        self.view = Some(v);
        self.error = None;
    }

    fn port_value(&self, cx: &App) -> Option<u16> {
        self.port.read(cx).text().trim().parse().ok().filter(|&p| p != 0)
    }
}

/// Send `new` to the service. It applies provisionally; the global banner then asks to confirm.
/// Ignored while another change is on its way: `new` carries every field, so it would undo that one.
fn apply(this: WeakEntity<Rdp>, new: RdpConfig, cx: &mut App) {
    let free = this.update(cx, |s, cx| {
        cx.notify();
        !std::mem::replace(&mut s.busy, true)
    });
    if !free.unwrap_or(false) {
        return;
    }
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

/// Stands in for the control of a value that Group Policy decides.
pub fn locked() -> Div {
    row().items_center().gap(px(th::S_8)).child(kit::icon(Icon::Lock, 16., th::muted())).child(kit::small(t("נקבע במדיניות קבוצתית", "Set by Group Policy")))
}

impl Render for Rdp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = t("הגדרות RDP", "RDP settings");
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
        let enabled: AnyElement = if gpo("enabled") {
            locked().into_any_element()
        } else {
            kit::toggle("rdp-enabled", c.enabled).on_click(move |_, _, cx| {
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
            .into_any_element()
        };

        let port = self.port_value(cx);
        let port_dirty = port.is_some_and(|p| p != c.port);
        let port_error = port.is_none().then(|| t("פורט בין 1 ל-65535.", "A port from 1 to 65535."));
        let w = weak.clone();
        let port_row = row()
            .items_center()
            .gap(px(th::S_8))
            .children(busy.then(|| kit::busy_dot("rdp-busy", th::signal())))
            .child(div().w(px(96.)).child(self.port.clone()))
            .child(
                kit::button("rdp-port-apply", t("החלף", "Change"), if port_dirty { Variant::Primary } else { Variant::Standard })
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
                    .when(!port_dirty || busy, kit::disabled),
            );

        let connection = kit::group(t("חיבור", "Connection"))
            .child(
                kit::setting(t("שולחן עבודה מרוחק", "Remote Desktop"))
                    .icon(Icon::Monitor)
                    .sub(t("כבוי: אף אחד לא מתחבר, גם כשהגישה פתוחה", "Off: nobody connects, even while access is open"))
                    .card(enabled),
            )
            .child(
                kit::setting(t("פורט", "Port"))
                    .icon(Icon::Plug)
                    .sub(t("ההחלפה מעדכנת גם את חומת האש, ומנתקת לרגע את המחוברים", "Changing it also updates the firewall, and drops open connections for a moment"))
                    .err(port_error)
                    .card(port_row),
            );

        // ---- security
        let w = weak.clone();
        let nla: AnyElement = if gpo("nla") {
            locked().into_any_element()
        } else {
            kit::toggle("rdp-nla", c.nla).on_click(move |_, _, cx| apply(w.clone(), RdpConfig { nla: !c.nla, ..c }, cx)).into_any_element()
        };
        let w = weak.clone();
        let security = if gpo("security") {
            locked()
        } else {
            kit::combo(
                "rdp-security",
                kit::choices([t("RDP (ישן)", "RDP (legacy)"), t("בחירה אוטומטית", "Negotiate"), "TLS".into()]),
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
            kit::combo(
                "rdp-encryption",
                kit::choices([t("נמוכה", "Low"), t("לפי הלקוח", "Client compatible"), t("גבוהה", "High"), "FIPS".into()]),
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
                    "בלי NLA, או עם שכבת RDP הישנה או הצפנה נמוכה, קל יותר לנחש סיסמאות ולהתחזות לשרת. בלי NLA גם החסימה האוטומטית עלולה לפספס, כי Windows לא תמיד רושם את כתובת התוקף.",
                    "Without NLA, or with the legacy RDP layer or low encryption, passwords are easier to guess and the server easier to impersonate. Without NLA, automatic banning may also miss, because Windows does not always log the attacker's address.",
                )),
            )
        });
        let security_group = kit::group(t("הזדהות והצפנה", "Identity and encryption"))
            .children(weak_spot)
            .child(
                kit::setting(t("זיהוי לפני התחברות (NLA)", "Network Level Authentication (NLA)"))
                    .icon(Icon::Shield)
                    .sub(t("הסיסמה נבדקת לפני שהשרת פותח סשן. מומלץ להשאיר פועל", "The password is checked before the server opens a session. Best left on"))
                    .card(nla),
            )
            .child(kit::setting(t("שכבת אבטחה", "Security layer")).icon(Icon::Key).sub(t("איך השרת מזדהה ומצפין. TLS הוא הבטוח ביותר", "How the server identifies itself and encrypts. TLS is the safest")).card(security))
            .child(kit::setting(t("הצפנה מינימלית", "Minimum encryption")).icon(Icon::Lock).sub(t("רמה גבוהה עלולה לחסום מחשבים ישנים מאוד", "A high level may refuse very old computers")).card(encryption))
            .child(kit::note(t(
                "שינוי כאן חל על חיבורים חדשים, וחוזר לקדמותו אם לא תאשר אותו תוך 3 דקות.",
                "A change here applies to new connections, and is undone unless you confirm it within 3 minutes.",
            )));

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

        let tabs = kit::tabs(
            "rdp-tab",
            vec![t("כללי", "General"), t("אבטחה", "Security"), t("משתמשים", "Users"), t("סשנים", "Sessions")],
            self.tab as usize,
            move |i, _, cx| {
                let _ = weak.update(cx, |s, cx| {
                    s.tab = Tab::ALL[i];
                    s.extras.update(cx, |e, cx| {
                        e.tab = Tab::ALL[i];
                        cx.notify();
                    });
                    cx.notify();
                });
            },
        );
        let body = kit::groups()
            .child(tabs)
            .children(policy_note)
            .when(self.tab == Tab::General, |d| d.child(connection))
            .when(self.tab == Tab::Security, |d| d.child(security_group))
            .child(self.extras.clone());
        kit::page("rdp-page", title, None, body)
    }
}
