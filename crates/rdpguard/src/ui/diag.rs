//! Diagnostics: what the firewall and the RDP server look like right now, and the matched rules.

use super::access::scope_name;
use super::kit::{self, Icon, Tone, Variant, col, status};
use super::{call, t, theme as th};
use gpui::{Context, Div, SharedString, Window, prelude::*, px};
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

fn persisted(raw: &Option<String>) -> SharedString {
    match raw {
        None => t("אין", "None"),
        Some(r) => match Scope::ALL.into_iter().find(|s| format!("{s:?}") == *r) {
            Some(s) => scope_name(s),
            None => r.clone().into(),
        },
    }
}

/// What is definitely wrong, in reading order. Unknown readings are not counted as problems.
pub fn problems(d: &Diagnostics) -> Vec<SharedString> {
    let r = &d.state;
    [
        (r.is_role_active == Some(false), t("חוקי ה-RDP בחומת האש כבויים", "The RDP firewall rules are off")),
        (d.rdp_enabled == Some(false), t("שולחן עבודה מרוחק כבוי", "Remote Desktop is off")),
        (d.nla_required == Some(false), t("זיהוי לפני התחברות (NLA) כבוי", "Network Level Authentication is off")),
        (r.port_fallback, t("הפורט לא זוהה, ולכן משתמשים בפורט 3389", "The port was not detected, so 3389 is used")),
        (!d.port_listening, t("הפורט לא מאזין", "The port is not listening")),
    ]
    .into_iter()
    .filter_map(|(bad, text)| bad.then_some(text))
    .collect()
}

/// The verdict above the details, so the page answers "is it fine?" before anything else.
fn verdict(d: &Diagnostics) -> Div {
    let found = problems(d);
    let title = match found.len() {
        0 => return kit::hero(Icon::Shield, Tone::Ok, t("הכול תקין", "Everything is fine"), t("חומת האש ושרת ה-RDP עובדים כמו שצריך", "The firewall and the RDP server work as they should")),
        1 => t("נמצאה בעיה אחת", "1 problem found"),
        n => t(format!("נמצאו {n} בעיות"), format!("{n} problems found")),
    };
    let list = found.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", ");
    kit::hero(Icon::Warning, Tone::Bad, title, list.into())
}

impl Render for Diag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = kit::button("diag-refresh", t("בדוק שוב", "Check again"), Variant::Standard)
            .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
            .into_any_element();
        let title = t("בדיקת תקינות", "Health check");

        let error = self
            .error
            .clone()
            .map(|e| kit::banner(Tone::Bad, t("הבדיקה נכשלה", "The check failed"), Some(e)));
        let Some(d) = self.data.as_ref() else {
            let body = kit::groups().children(error).when(self.error.is_none(), |b| b.child(kit::empty(t("בודק…", "Checking…"))));
            return kit::page("diag", title, Some(actions), body);
        };
        let r = &d.state;

        let line = |label: SharedString, value: Div| kit::setting(label).end(value);
        let server = kit::group(t("שרת RDP", "RDP server")).child(kit::stack(vec![
            line(t("שולחן עבודה מרוחק פועל", "Remote Desktop is on"), tri(d.rdp_enabled, true)),
            line(t("זיהוי לפני התחברות (NLA)", "Network Level Authentication (NLA)"), tri(d.nla_required, true)),
            line(t(format!("השרת מקשיב בפורט {}", r.port), format!("The server listens on port {}", r.port)), tri(Some(d.port_listening), true)),
            line(t("הפורט נקרא מההגדרות של Windows", "The port was read from Windows' settings"), tri(Some(!r.port_fallback), true)),
        ]));
        let range = if d.local_range.is_empty() { None } else { Some(kit::ltr(&d.local_range).into()) };
        let firewall = kit::group(t("מי עובר בחומת האש", "Who the firewall lets in")).child(kit::stack(vec![
            line(t("חוקי ה-RDP פועלים", "The RDP rules are on"), tri(r.is_role_active, true)),
            line(t("מורשים תמיד", "Always allowed"), open_tag(r.open_for_always_on, !r.has_always_on)),
            line(t("רשימה לבנה", "Whitelist"), open_tag(r.open_for_whitelist, !r.has_whitelist)),
            kit::setting(t("רשת מקומית", "Local network")).sub(range).end(open_tag(r.open_for_local, false)),
            line(t("כל האינטרנט", "The whole internet"), open_tag(r.open_for_all, false)),
            line(t("המצב ששמור לשחזור אחרי הפעלה מחדש", "The state restored after a restart"), kit::para(persisted(&d.persisted_scope))),
        ]));

        let rules = if d.rules.is_empty() {
            kit::card().child(kit::empty(t("לא נמצאו חוקי RDP.", "No RDP rules found.")))
        } else {
            let rows = d
                .rules
                .iter()
                .map(|ru| {
                    // Name with its group under it; addresses one per line so none breaks mid-address.
                    let name = col()
                        .w_full()
                        .min_w(px(0.))
                        .child(kit::fill(kit::para(ru.name.clone()).text_color(th::ink())))
                        .child(kit::small(kit::ltr(format!("{} {}", ru.protocol, ru.local_ports))));
                    let addresses: Vec<String> = if ru.remote_addresses.is_empty() {
                        vec!["*".into()]
                    } else {
                        // Windows writes a single address with a full mask, which says nothing.
                        ru.remote_addresses.split(',').map(|a| a.trim().trim_end_matches("/255.255.255.255").to_string()).filter(|a| !a.is_empty()).collect()
                    };
                    vec![
                        name.into_any_element(),
                        tri(Some(ru.enabled), true).into_any_element(),
                        col().children(addresses.into_iter().map(|a| kit::para(kit::ltr(a)))).into_any_element(),
                    ]
                })
                .collect();
            kit::table(
                vec![
                    t("שם החוק", "Rule name"),
                    t("פועל", "On"),
                    t("כתובות שעוברות", "Addresses let in"),
                ],
                &[2.4, 0.7, 1.8],
                rows,
            )
        };

        let body = kit::groups()
            .children(error)
            .children(d.error.clone().map(|e| kit::banner(Tone::Warn, t("שגיאה", "Error"), Some(e.into()))))
            .child(verdict(d))
            .child(server)
            .child(firewall)
            .child(kit::group(t("חוקי חומת האש של RDP", "RDP firewall rules")).child(rules));
        kit::page("diag", title, Some(actions), body)
    }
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
