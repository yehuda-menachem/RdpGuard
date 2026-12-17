//! Address lists: the whitelist (reachable while a whitelist-scoped window is open) and the
//! always-on list (reachable even when RDP is closed). Each tab keeps its own draft of rows; Save
//! validates the current tab and sends it to the service.

use super::kit::{self, Tone, Variant, col, row};
use super::text_input::TextInput;
use super::{ToastKind, call, confirm, refresh, t, theme as th, toast};
use gpui::{Context, Entity, Hsla, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::Client;
use rdpguard_core::validate::is_valid_ipv4;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    White = 0,
    Always = 1,
}

impl Tab {
    fn index(self) -> usize {
        self as usize
    }
}

/// One editable line. `id` is stable for the row's lifetime (element ids, click targets).
struct Row {
    id: usize,
    address: Entity<TextInput>,
    name: Entity<TextInput>,
    is_open: bool,
    /// Set by a failed Save (e.g. a name with no address); live checks cover the rest.
    flagged: bool,
}

pub struct Lists {
    tab: Tab,
    /// What the service last returned, per tab.
    loaded: [Vec<Client>; 2],
    /// The working copy, per tab.
    rows: [Vec<Row>; 2],
    next_id: usize,
    loading: bool,
    saving: bool,
    error: Option<SharedString>,
}

const ADDR_W: f32 = 200.;
const OPEN_W: f32 = 56.;
const REMOVE_W: f32 = 64.;

impl Lists {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Lists {
            tab: Tab::White,
            loaded: [Vec::new(), Vec::new()],
            rows: [Vec::new(), Vec::new()],
            next_id: 0,
            loading: true,
            saving: false,
            error: None,
        };
        this.load(cx);
        this
    }

    fn make_row(&mut self, c: &Client, cx: &mut Context<Self>) -> Row {
        let input = |cx: &mut Context<Self>, placeholder: &str, text: &str| {
            let e = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                i.set_text(text.to_string(), cx);
                i
            });
            // Re-render on every keystroke so the unsaved badge and the red border stay live.
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            e
        };
        let address = input(cx, "203.0.113.7", &c.address);
        let name = input(cx, "", &c.name);
        self.next_id += 1;
        Row { id: self.next_id, address, name, is_open: c.is_open, flagged: false }
    }

    /// Rebuild one tab's rows (and their inputs) from what the service returned.
    fn reset_tab(&mut self, tab: Tab, list: Vec<Client>, cx: &mut Context<Self>) {
        let rows = list.iter().map(|c| self.make_row(c, cx)).collect();
        self.rows[tab.index()] = rows;
        self.loaded[tab.index()] = list;
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let this = cx.weak_entity();
        call(cx, Request::GetLists, move |r, cx| {
            let _ = this.update(cx, |l, cx| {
                l.loading = false;
                match r {
                    Ok(Response::Lists { white_list, always_on }) => {
                        l.error = None;
                        l.reset_tab(Tab::White, white_list, cx);
                        l.reset_tab(Tab::Always, always_on, cx);                    }
                    Ok(_) => l.error = Some(t("תשובה לא צפויה מהשירות.", "Unexpected reply from the service.")),
                    Err(e) => l.error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.is_dirty(Tab::White, cx) && !self.is_dirty(Tab::Always, cx) {
            self.load(cx);
            return;
        }
        let this = cx.weak_entity();
        confirm(
            cx,
            t("לבטל את השינויים?", "Discard changes?"),
            t("שינויים שלא נשמרו ברשימות יאבדו.", "Unsaved changes to the lists will be lost."),
            t("טען מחדש", "Reload"),
            true,
            move |_, cx| {
                let _ = this.update(cx, |l, cx| l.load(cx));
            },
        );
    }

    /// Current inputs as clients (raw text, untrimmed).
    fn current(&self, tab: Tab, cx: &Context<Self>) -> Vec<Client> {
        self.rows[tab.index()]
            .iter()
            .map(|r| Client {
                address: r.address.read(cx).text().to_string(),
                name: r.name.read(cx).text().to_string(),
                is_open: tab == Tab::Always && r.is_open,
            })
            .collect()
    }

    fn is_dirty(&self, tab: Tab, cx: &Context<Self>) -> bool {
        let loaded = &self.loaded[tab.index()];
        let cur = self.current(tab, cx);
        cur.len() != loaded.len()
            || cur.iter().zip(loaded).any(|(a, b)| {
                a.address != b.address || a.name != b.name || (tab == Tab::Always && a.is_open != b.is_open)
            })
    }

    fn add_row(&mut self, cx: &mut Context<Self>) {
        let blank = Client { address: String::new(), name: String::new(), is_open: self.tab == Tab::Always };
        let row = self.make_row(&blank, cx);
        self.rows[self.tab.index()].push(row);
        cx.notify();
    }

    fn remove_row(&mut self, tab: Tab, id: usize, cx: &mut Context<Self>) {
        self.rows[tab.index()].retain(|r| r.id != id);
        cx.notify();
    }

    fn toggle_open(&mut self, tab: Tab, id: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.rows[tab.index()].iter_mut().find(|r| r.id == id) {
            r.is_open = !r.is_open;
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.loading {
            return;
        }
        let tab = self.tab;
        let cur = self.current(tab, cx);
        let mut clean = Vec::new();
        let mut seen = HashSet::new();
        let mut first_error: Option<SharedString> = None;
        for (row, c) in self.rows[tab.index()].iter_mut().zip(&cur) {
            row.flagged = false;
            let address = c.address.trim();
            let name = c.name.trim();
            if address.is_empty() && name.is_empty() {
                continue; // blank line: dropped silently
            }
            let err = if !is_valid_ipv4(address) {
                let shown = if address.is_empty() { t("(ריקה)", "(empty)").to_string() } else { address.to_string() };
                Some(t(
                    format!("כתובת IPv4 לא תקינה: {shown} (למשל 203.0.113.7; טווחים ו-CIDR אינם נתמכים)."),
                    format!("Invalid IPv4 address: {shown} (e.g. 203.0.113.7; ranges and CIDR are not accepted)."),
                ))
            } else if !seen.insert(address.to_string()) {
                Some(t(format!("כתובת כפולה ברשימה: {address}"), format!("Duplicate address in the list: {address}")))
            } else {
                None
            };
            match err {
                Some(e) => {
                    row.flagged = true;
                    first_error.get_or_insert(e);
                }
                None => clean.push(Client {
                    address: address.to_string(),
                    name: name.to_string(),
                    is_open: tab == Tab::Always && c.is_open,
                }),
            }
        }
        if let Some(e) = first_error {
            cx.notify();
            toast(cx, e, ToastKind::Error);
            return;
        }
        let req = match tab {
            Tab::White => Request::SetWhiteList(clean),
            Tab::Always => Request::SetAlwaysOn(clean),
        };
        self.saving = true;
        cx.notify();
        // Not `act`: it refreshes Status but not this screen, and the reload must start only after
        // the write landed so the GetLists cannot overtake it.
        let this = cx.weak_entity();
        call(cx, req, move |r, cx| {
            match r {
                Ok(_) => toast(cx, t("נשמר", "Saved"), ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            refresh(cx);
            let _ = this.update(cx, |l, cx| {
                l.saving = false;
                l.load(cx);
            });
        });
    }

    /// Red border when the address is visibly wrong: invalid, duplicated, or flagged by Save.
    fn bad_rows(&self, tab: Tab, cx: &Context<Self>) -> Vec<bool> {
        let cur = self.current(tab, cx);
        let mut count = HashMap::<&str, usize>::new();
        for c in &cur {
            let a = c.address.trim();
            if !a.is_empty() {
                *count.entry(a).or_default() += 1;
            }
        }
        self.rows[tab.index()]
            .iter()
            .zip(&cur)
            .map(|(r, c)| {
                let a = c.address.trim();
                let name_only = a.is_empty() && !c.name.trim().is_empty();
                (!a.is_empty() && !is_valid_ipv4(a)) || count.get(a).is_some_and(|n| *n > 1) || (r.flagged && name_only)
            })
            .collect()
    }

    fn list_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let tab = self.tab;
        let rows = &self.rows[tab.index()];
        if rows.is_empty() {
            let text = match tab {
                Tab::White => t("אין עדיין כתובות ברשימה הלבנה. לחץ \"הוסף\" כדי להתחיל.", "No whitelisted addresses yet. Click \"Add\" to start."),
                Tab::Always => t("אין עדיין כתובות מורשות-תמיד. לחץ \"הוסף\" כדי להתחיל.", "No always-on addresses yet. Click \"Add\" to start."),
            };
            return kit::card().child(kit::empty(text));
        }
        let bad = self.bad_rows(tab, cx);
        let always = tab == Tab::Always;
        let header = row()
            .gap(px(th::S_12))
            .px(px(th::S_4))
            .child(div().w(px(ADDR_W)).flex_none().child(row().child(kit::small(t("כתובת IP", "IP address")))))
            .child(div().flex_1().min_w(px(0.)).child(row().child(kit::small(t("שם", "Name")))))
            .when(always, |d| {
                d.child(div().w(px(OPEN_W)).flex_none().child(row().justify_center().child(kit::small(t("פתוח", "Open")))))
            })
            .child(div().w(px(REMOVE_W)).flex_none());
        let lines: Vec<_> = rows
            .iter()
            .zip(bad)
            .map(|(r, bad)| {
                let id = r.id;
                row()
                    .gap(px(th::S_12))
                    .items_center()
                    .px(px(th::S_4))
                    .child(div().w(px(ADDR_W)).flex_none().child(outline(bad, r.address.clone())))
                    .child(div().flex_1().min_w(px(0.)).child(outline(false, r.name.clone())))
                    .when(always, |d| {
                        d.child(
                            div().w(px(OPEN_W)).flex_none().flex().justify_center().child(
                                kit::toggle(SharedString::from(format!("list-open-{id}")), r.is_open)
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_open(tab, id, cx))),
                            ),
                        )
                    })
                    .child(
                        div().w(px(REMOVE_W)).flex_none().flex().justify_center().child(
                            kit::button(SharedString::from(format!("list-remove-{id}")), t("הסר", "Remove"), Variant::Subtle)
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_row(tab, id, cx))),
                        ),
                    )
            })
            .collect();
        kit::card().gap(px(th::S_8)).child(header).children(lines)
    }
}

/// A 1px ring around an input: danger when `bad`, invisible otherwise (keeps the layout still).
fn outline(bad: bool, input: Entity<TextInput>) -> gpui::Div {
    let color: Hsla = if bad {
        th::danger()
    } else {
        let mut c = th::line();
        c.a = 0.;
        c
    };
    div().p(px(1.)).rounded(px(th::R_8 + 2.)).border_1().border_color(color).child(input)
}

impl Render for Lists {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab;
        let dirty = self.is_dirty(tab, cx);
        let this = cx.weak_entity();
        let tabs = kit::segmented(
            "lists-tab",
            vec![t("רשימה לבנה", "Whitelist"), t("מורשות תמיד", "Always-on")],
            tab.index(),
            move |i, _, cx| {
                let _ = this.update(cx, |l, cx| {
                    l.tab = if i == 1 { Tab::Always } else { Tab::White };
                    cx.notify();
                });
            },
        );
        let hint = match tab {
            Tab::White => t(
                "כתובות שמקבלות גישה כשנפתח חלון \"רשימה לבנה\" או \"רשימה לבנה + מקומי\".",
                "Addresses that get access while a \"Whitelist\" or \"Whitelist + local\" window is open.",
            ),
            Tab::Always => t(
                "כתובות שמגיעות ל-RDP גם כשהוא \"סגור\" (למעט נעילת חירום), כשהן מסומנות \"פתוח\". שמור כאן את הכתובת שממנה אתה מנהל את המחשב.",
                "Addresses that reach RDP even while it is \"closed\" (except emergency lockdown) when marked \"Open\". Keep the address you administer this machine from here.",
            ),
        };
        let actions = kit::button("lists-reload", t("טען מחדש", "Reload"), Variant::Standard)
            .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
        let toolbar = row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(th::S_12))
            .child(tabs)
            .child(
                row()
                    .items_center()
                    .gap(px(th::S_8))
                    .when(dirty, |d| d.child(kit::badge(t("שינויים לא שמורים", "Unsaved changes"), Tone::Warn)))
                    .child(
                        kit::button("lists-add", t("הוסף", "Add"), Variant::Standard)
                            .on_click(cx.listener(|this, _, _, cx| this.add_row(cx))),
                    )
                    .child(
                        kit::button("lists-save", t("שמור", "Save"), Variant::Primary)
                            .when(self.saving, |d| d.opacity(0.6))
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            );
        let first_load = self.loading && self.rows.iter().all(Vec::is_empty);
        let list = if first_load { kit::card().child(kit::empty(t("טוען…", "Loading…"))) } else { self.list_card(cx) };
        let body = col()
            .w_full()
            .gap(px(th::S_12))
            .children(self.error.clone().map(|e| {
                kit::banner(Tone::Bad, t("טעינת הרשימות נכשלה", "Could not load the lists"), Some(e)).w_full()
            }))
            .child(toolbar)
            .child(kit::para(hint).w_full())
            .child(list.w_full());
        kit::page("lists", t("רשימות כתובות", "Address lists"), Some(actions.into_any_element()), body)
    }
}
