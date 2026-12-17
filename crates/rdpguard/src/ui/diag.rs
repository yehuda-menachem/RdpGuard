//! Diagnostics: what the firewall and the RDP server look like right now, and the matched rules.

use super::home::scope_name;
use super::kit::{self, Tone, Variant, row};
use super::{call, is_rtl, t, theme as th};
use gpui::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{Diagnostics, Scope};

pub struct Diag {
    data: Option<Diagnostics>,
    error: Option<SharedString>,
}

impl Diag {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Diag { data: None, error: None };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        call(cx, Request::Diagnostics, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Response::Diagnostics(d)) => {
                        s.data = Some(d);
                        s.error = None;
                    }
                    Ok(_) => s.error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => s.error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }
}

/// Yes / No / Unknown. `good_when_true` picks which answer is green.
fn tri(v: Option<bool>, good_when_true: bool) -> Div {
    match v {
        None => kit::badge(t("לא ידוע", "Unknown"), Tone::Warn),
        Some(b) => kit::badge(
            if b { t("כן", "Yes") } else { t("לא", "No") },
            if b == good_when_true { Tone::Ok } else { Tone::Bad },
        ),
    }
}

/// Open / Closed / Mixed (or Empty when the list behind it has no entries).
fn open_tag(v: Option<bool>, list_empty: bool) -> Div {
    match v {
        Some(true) => kit::badge(t("פעיל", "On"), Tone::Ok),
        Some(false) => kit::badge(t("כבוי", "Off"), Tone::Neutral),
        None if list_empty => kit::badge(t("ריק", "Empty"), Tone::Warn),
        None => kit::badge(t("מעורב", "Mixed"), Tone::Warn),
    }
}

/// One label/value line: label on the start side, value on the end side.
fn kv(label: SharedString, value: impl IntoElement) -> Div {
    row()
        .items_center()
        .justify_between()
        .gap(px(th::S_12))
        .min_h(px(28.))
        .child(kit::para(label))
        .child(value)
}

/// Long comma lists get a space after each comma so the line wrapper can break them.
fn breakable(list: &str) -> String {
    list.split(',').map(str::trim).collect::<Vec<_>>().join(", ")
}

fn persisted(raw: &Option<String>) -> SharedString {
    match raw {
        None => t("אין", "None"),
        Some(r) => match Scope::ALL.into_iter().find(|s| format!("{s:?}") == *r) {
            Some(s) => format!("{} ({r})", scope_name(s)).into(),
            None => r.clone().into(),
        },
    }
}

impl Render for Diag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = kit::button("diag-refresh", t("רענון", "Refresh"), Variant::Standard)
            .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
            .into_any_element();
        let title = t("דיאגנוסטיקה", "Diagnostics");

        let error = self
            .error
            .clone()
            .map(|e| kit::banner(Tone::Bad, t("שגיאה בקריאת הדיאגנוסטיקה", "Could not read diagnostics"), Some(e)));
        let Some(d) = self.data.as_ref() else {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(th::S_16))
                .children(error)
                .when(self.error.is_none(), |b| b.child(kit::card().child(kit::empty(t("טוען…", "Loading…")))));
            return kit::page("diag", title, Some(actions), body);
        };
        let r = &d.state;

        let summary = section(t("סיכום", "Summary"))
            .flex_1()
            .min_w(px(0.))
            .child(kv(t("חוקי RDP", "RDP rules"), tri(r.is_role_active, true)))
            .child(kv(t("מורשות תמיד", "Always-on"), open_tag(r.open_for_always_on, !r.has_always_on)))
            .child(kv(t("רשימה לבנה", "Whitelist"), open_tag(r.open_for_whitelist, !r.has_whitelist)))
            .child(kv(t("רשת מקומית + רשימה לבנה", "Local network + whitelist"), open_tag(r.open_for_local_and_whitelist, false)))
            .child(kv(t("רשת מקומית", "Local network"), open_tag(r.open_for_local, false)))
            .child(kv(t("כל הכתובות", "All addresses"), open_tag(r.open_for_all, false)))
            .child(kv(t("מצב מאוחסן", "Persisted state"), kit::strong(persisted(&d.persisted_scope))))
            .child(kv(
                t("טווח רשת מקומית", "Local network range"),
                kit::mono(if d.local_range.is_empty() { t("אין", "None") } else { d.local_range.clone().into() }),
            ));

        let server = section(t("שרת RDP", "RDP server"))
            .flex_1()
            .min_w(px(0.))
            .child(kv(t("שולחן עבודה מרוחק מופעל", "Remote Desktop enabled"), tri(d.rdp_enabled, true)))
            .child(kv(t("נדרש אימות ברמת הרשת (NLA)", "Network Level Authentication required"), tri(d.nla_required, true)))
            .child(kv(t("פורט", "Port"), kit::mono(r.port.to_string())))
            .child(kv(t("פורט ברירת מחדל (גיבוי)", "Default port (fallback)"), tri(Some(r.port_fallback), false)))
            .child(kv(t("הפורט מאזין", "Port listening"), tri(Some(d.port_listening), true)));

        let rules: AnyElement = if d.rules.is_empty() {
            kit::empty(t("לא נמצאו חוקי RDP.", "No RDP rules found.")).into_any_element()
        } else {
            let wrap = |s: String| div().w_full().min_w(px(0.)).child(s);
            let rows = d
                .rules
                .iter()
                .map(|ru| {
                    vec![
                        wrap(ru.name.clone()).into_any_element(),
                        tri(Some(ru.enabled), true).into_any_element(),
                        kit::mono(ru.protocol.clone()).into_any_element(),
                        kit::mono(ru.local_ports.clone()).into_any_element(),
                        wrap(if ru.remote_addresses.is_empty() { "*".into() } else { breakable(&ru.remote_addresses) })
                            .font_family(th::MONO_FONT)
                            .text_size(px(th::FS_12))
                            .into_any_element(),
                        wrap(if ru.grouping.is_empty() { "—".into() } else { ru.grouping.clone() })
                            .text_size(px(th::FS_12))
                            .text_color(th::muted())
                            .into_any_element(),
                    ]
                })
                .collect();
            kit::table(
                vec![
                    t("שם החוק", "Rule name"),
                    t("מופעל", "Enabled"),
                    t("פרוטוקול", "Protocol"),
                    t("פורטים מקומיים", "Local ports"),
                    t("כתובות מרוחקות", "Remote addresses"),
                    t("קבוצה", "Group"),
                ],
                &[2.2, 0., 0., 0., 3.0, 1.4],
                rows,
            )
            .into_any_element()
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .children(error)
            .children(d.error.clone().map(|e| kit::banner(Tone::Warn, t("שגיאה", "Error"), Some(e.into()))))
            .child(row().gap(px(th::S_16)).items_start().child(summary).child(server))
            .child(section(t("חוקי חומה תואמים", "Matched firewall rules")).child(rules));
        kit::page("diag", title, Some(actions), body)
    }
}

/// Card with a heading on the start side (`kit::section` leaves it on the left in Hebrew).
fn section(title: SharedString) -> Div {
    if is_rtl() { kit::card().child(row().child(kit::strong(title))) } else { kit::section(title) }
}
