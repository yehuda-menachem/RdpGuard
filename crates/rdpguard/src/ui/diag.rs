//! Diagnostics: what the firewall and the RDP server look like right now, and the matched rules.

use super::home::scope_name;
use super::kit::{self, Tone, Variant, col, row};
use super::{call, is_rtl, t, theme as th};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px, relative};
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

/// Dot + word. The dot carries the tone so a column of values scans by color and by text.
fn status(text: SharedString, tone: Tone) -> Div {
    let dot = match tone {
        Tone::Ok => th::ok(),
        Tone::Warn => th::warn(),
        Tone::Bad => th::danger(),
        Tone::Accent => th::signal(),
        Tone::Neutral => th::line_strong(),
    };
    row()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if tone == Tone::Bad { th::danger() } else { th::ink() })
                .child(text),
        )
}

/// Yes / No / Unknown. `good_when_true` picks which answer is green.
fn tri(v: Option<bool>, good_when_true: bool) -> Div {
    match v {
        None => status(t("לא ידוע", "Unknown"), Tone::Warn),
        Some(b) => status(if b { t("כן", "Yes") } else { t("לא", "No") }, if b == good_when_true { Tone::Ok } else { Tone::Bad }),
    }
}

/// Open / Closed / Mixed (or Empty when the list behind it has no entries).
fn open_tag(v: Option<bool>, list_empty: bool) -> Div {
    match v {
        Some(true) => status(t("פתוח", "Open"), Tone::Ok),
        Some(false) => status(t("סגור", "Closed"), Tone::Neutral),
        None if list_empty => status(t("ריק", "Empty"), Tone::Warn),
        None => status(t("מעורב", "Mixed"), Tone::Warn),
    }
}

/// Label/value lines with hairlines between them: label on the start side (wraps), value on the end side.
fn kv_list(items: Vec<(SharedString, AnyElement)>) -> Div {
    div().flex().flex_col().children(items.into_iter().enumerate().map(|(i, (label, value))| {
        row()
            .items_center()
            .justify_between()
            .gap(px(th::S_12))
            .min_h(px(36.))
            .py(px(6.))
            .when(i > 0, |d| d.border_t_1().border_color(th::line()))
            // The label keeps a readable minimum; a long value wraps within its share instead of
            // squeezing the label to one letter per line.
            .child(kit::para(label).flex_1().min_w(px(110.)))
            .child(
                div()
                    .min_w(px(0.))
                    .max_w(relative(0.65))
                    .when(is_rtl(), |d| d.text_left())
                    .when(!is_rtl(), |d| d.text_right())
                    .child(value),
            )
    }))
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

/// What is definitely wrong, in reading order. Unknown readings are not counted as problems.
fn problems(d: &Diagnostics) -> Vec<SharedString> {
    let r = &d.state;
    [
        (r.is_role_active == Some(false), t("חוקי ה-RDP בחומת האש כבויים", "The RDP firewall rules are off")),
        (d.rdp_enabled == Some(false), t("שולחן עבודה מרוחק כבוי", "Remote Desktop is off")),
        (d.nla_required == Some(false), t("אימות ברמת הרשת (NLA) לא נדרש", "Network Level Authentication is not required")),
        (r.port_fallback, t("נעשה שימוש בפורט ברירת המחדל כגיבוי", "Falling back to the default port")),
        (!d.port_listening, t("הפורט לא מאזין", "The port is not listening")),
    ]
    .into_iter()
    .filter_map(|(bad, text)| bad.then_some(text))
    .collect()
}

/// One-line verdict above the details, so the page answers "is it fine?" before anything else.
fn verdict(d: &Diagnostics) -> Div {
    let found = problems(d);
    let (tone, title) = match found.len() {
        0 => (Tone::Ok, t("כל הבדיקות תקינות", "All checks pass")),
        1 => (Tone::Bad, t("נמצאה בעיה אחת", "1 problem found")),
        n => (Tone::Bad, t(format!("נמצאו {n} בעיות"), format!("{n} problems found"))),
    };
    let body = (!found.is_empty()).then(|| SharedString::from(found.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", ")));
    let dot = if tone == Tone::Ok { th::ok() } else { th::danger() };
    kit::card()
        .py(px(th::S_16))
        .gap(px(th::S_4))
        .child(
            row()
                .items_center()
                .gap(px(th::S_8))
                .child(div().size(px(10.)).flex_none().rounded_full().bg(dot))
                .child(kit::strong(title)),
        )
        .children(body.map(kit::para))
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

        let firewall = section(t("חומת האש", "Firewall")).flex_1().min_w(px(0.)).child(kv_list(vec![
            (t("חוקי RDP", "RDP rules"), tri(r.is_role_active, true).into_any_element()),
            (t("מורשות תמיד", "Always-on"), open_tag(r.open_for_always_on, !r.has_always_on).into_any_element()),
            (t("רשימה לבנה", "Whitelist"), open_tag(r.open_for_whitelist, !r.has_whitelist).into_any_element()),
            (t("רשת מקומית + רשימה לבנה", "Local network + whitelist"), open_tag(r.open_for_local_and_whitelist, false).into_any_element()),
            (t("רשת מקומית", "Local network"), open_tag(r.open_for_local, false).into_any_element()),
            (t("כל הכתובות", "All addresses"), open_tag(r.open_for_all, false).into_any_element()),
            (t("מצב מאוחסן", "Persisted state"), kit::strong(persisted(&d.persisted_scope)).into_any_element()),
        ]))
        // The range is long machine text: its own stacked line instead of squeezing the label.
        .child(
            col()
                .gap(px(th::S_4))
                .pt(px(th::S_8))
                .border_t_1()
                .border_color(th::line())
                .child(kit::para(t("טווח רשת מקומית", "Local network range")))
                .child(kit::mono(if d.local_range.is_empty() { t("אין", "None") } else { d.local_range.clone().into() })),
        );

        let server = section(t("שרת RDP", "RDP server")).flex_1().min_w(px(0.)).child(kv_list(vec![
            (t("שולחן עבודה מרוחק מופעל", "Remote Desktop enabled"), tri(d.rdp_enabled, true).into_any_element()),
            (t("נדרש אימות ברמת הרשת (NLA)", "Network Level Authentication required"), tri(d.nla_required, true).into_any_element()),
            (t("הפורט מאזין", "Port listening"), tri(Some(d.port_listening), true).into_any_element()),
            (t("גיבוי לפורט ברירת המחדל", "Default port fallback in use"), tri(Some(r.port_fallback), false).into_any_element()),
            (t("פורט", "Port"), kit::mono(r.port.to_string()).into_any_element()),
        ]));

        let rules: AnyElement = if d.rules.is_empty() {
            kit::empty(t("לא נמצאו חוקי RDP.", "No RDP rules found.")).into_any_element()
        } else {
            let rows = d
                .rules
                .iter()
                .map(|ru| {
                    // Name with its group under it; addresses one per line so none breaks mid-address.
                    let name = col()
                        .w_full()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(div().w_full().min_w(px(0.)).child(ru.name.clone()))
                        .when(!ru.grouping.is_empty(), |c| c.child(kit::small(ru.grouping.clone())));
                    let addresses: Vec<String> = if ru.remote_addresses.is_empty() {
                        vec!["*".into()]
                    } else {
                        ru.remote_addresses.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
                    };
                    vec![
                        name.into_any_element(),
                        tri(Some(ru.enabled), true).into_any_element(),
                        kit::mono(ru.protocol.clone()).into_any_element(),
                        kit::mono(ru.local_ports.clone()).into_any_element(),
                        col().gap(px(2.)).children(addresses.into_iter().map(kit::mono)).into_any_element(),
                    ]
                })
                .collect();
            kit::table(
                vec![
                    t("שם החוק", "Rule name"),
                    t("מופעל", "Enabled"),
                    t("פרוטוקול", "Protocol"),
                    t("פורטים", "Ports"),
                    t("כתובות מרוחקות", "Remote addresses"),
                ],
                &[2.0, 0.8, 0.8, 0.8, 2.8],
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
            .child(verdict(d))
            .child(row().gap(px(th::S_16)).items_start().child(firewall).child(server))
            .child(section(t("חוקי חומה תואמים", "Matched firewall rules")).child(rules));
        kit::page("diag", title, Some(actions), body)
    }
}

/// Card with a heading on the start side (`kit::section` leaves it on the left in Hebrew).
fn section(title: SharedString) -> Div {
    if is_rtl() { kit::card().child(row().child(kit::strong(title))) } else { kit::section(title) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_counts_only_definite_failures() {
        let mut d = Diagnostics { port_listening: true, ..Default::default() };
        assert!(problems(&d).is_empty(), "unknown readings are not problems");
        d.rdp_enabled = Some(false);
        d.state.port_fallback = true;
        d.port_listening = false;
        assert_eq!(problems(&d).len(), 3);
    }
}
