//! Address lists: the whitelist (reachable while a whitelist-scoped window is open) and the
//! always-on list (reachable even when RDP is closed). Each tab keeps its own draft of rows; Save
//! validates the current tab and sends it to the service.

use super::kit::{self, Icon, Spot, Tone, Variant, col, row};
use super::text_input::TextInput;
use super::{Page, ToastKind, call, confirm, refresh, store, t, theme as th, toast};
use gpui::{Context, Entity, Focusable, Hsla, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::Client;
use rdpguard_core::service::ServiceStatus;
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
    was_visible: bool,
}

const OPEN_W: f32 = 96.;
const REMOVE_W: f32 = 64.;

impl Lists {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Lists {
            tab: Tab::White,
            loaded: [Vec::new(), Vec::new()],
            rows: [Vec::new(), Vec::new()],
            next_id: 0,
            loading: false,
            saving: false,
            error: None,
            was_visible: false,
        };
        // Every visit shows the lists as they are now (the CLI and other computers change them too).
        cx.observe(&store(cx), |this, store, cx| {
            let s = store.read(cx);
            let visible = s.page == Page::Lists && s.service == ServiceStatus::Running;
            if visible && !this.was_visible && !this.saving {
                this.load([false; 2], cx);
            }
            this.was_visible = visible;
        })
        .detach();
        this.load([false; 2], cx);
        this
    }

    fn make_row(&mut self, c: &Client, cx: &mut Context<Self>) -> Row {
        let input = |cx: &mut Context<Self>, he: &str, en: &str, text: &str, ltr: bool| {
            let e = cx.new(|cx| {
                let mut i = TextInput::localized(he, en, cx);
                i.set_ltr(ltr);
                i.set_text(text.to_string(), cx);
                i
            });
            // Re-render on every keystroke so the unsaved badge and the red border stay live.
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            e
        };
        // Addresses stay left-to-right in Hebrew too; the name follows the UI language.
        let address = input(cx, "כתובת IPv4", "IPv4 address", &c.address, true);
        let name = input(cx, "שם לזיהוי, לא חובה", "Name, optional", &c.name, false);
        self.next_id += 1;
        Row { id: self.next_id, address, name, is_open: c.is_open, flagged: false }
    }

    /// Rebuild one tab's rows (and their inputs) from what the service returned.
    fn reset_tab(&mut self, tab: Tab, list: Vec<Client>, cx: &mut Context<Self>) {
        let rows = list.iter().map(|c| self.make_row(c, cx)).collect();
        self.rows[tab.index()] = rows;
        self.loaded[tab.index()] = list;
    }

    /// Read both lists. A tab with unsaved changes keeps them, unless `replace` says otherwise.
    fn load(&mut self, replace: [bool; 2], cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let this = cx.weak_entity();
        call(cx, Request::GetLists, move |r, cx| {
            let _ = this.update(cx, |l, cx| {
                l.loading = false;
                match r {
                    Ok(Response::Lists { white_list, always_on }) => {
                        l.error = None;
                        for (tab, list) in [(Tab::White, white_list), (Tab::Always, always_on)] {
                            if replace[tab.index()] || !l.is_dirty(tab, cx) {
                                l.reset_tab(tab, list, cx);
                            }
                        }
                    }
                    Ok(_) => l.error = Some(t("תשובה לא צפויה מהשירות.", "Unexpected reply from the service.")),
                    Err(e) => l.error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }

    /// Drop the open tab's unsaved changes.
    fn discard(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab;
        let this = cx.weak_entity();
        confirm(
            cx,
            t("לבטל את השינויים?", "Discard changes?"),
            t("שינויים שלא נשמרו ברשימה הזו יאבדו.", "Unsaved changes to this list will be lost."),
            t("בטל שינויים", "Discard"),
            true,
            move |_, cx| {
                let _ = this.update(cx, |l, cx| {
                    l.reset_tab(tab, l.loaded[tab.index()].clone(), cx);
                    cx.notify();
                });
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

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank = Client { address: String::new(), name: String::new(), is_open: self.tab == Tab::Always };
        let row = self.make_row(&blank, cx);
        // Straight into typing: the new line's address field takes the focus. Only once it has been drawn
        // (the callbacks run before their frame): Root takes focus back from a control it has not seen.
        let field = row.address.read(cx).focus_handle(cx);
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                kit::reveal_focus();
                field.focus(window, cx);
            })
        });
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
            let saved = r.is_ok();
            match r {
                Ok(_) => toast(cx, t("נשמר", "Saved"), ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            refresh(cx);
            let _ = this.update(cx, |l, cx| {
                l.saving = false;
                // A refused list stays as typed, and so does the other tab's draft.
                if saved {
                    l.load([tab == Tab::White, tab == Tab::Always], cx);
                }
                cx.notify();
            });
        });
    }

    /// Per row, what is visibly wrong with the address (invalid, duplicated, or missing when Save
    /// flagged a name with no address), shown right under that row while the user types.
    fn row_errors(&self, tab: Tab, cx: &Context<Self>) -> Vec<Option<SharedString>> {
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
                if a.is_empty() {
                    (r.flagged && !c.name.trim().is_empty()).then(|| t("חסרה כתובת IP לשם הזה.", "This name has no IP address."))
                } else if !is_valid_ipv4(a) {
                    Some(t("כתובת IPv4 בודדת, למשל 203.0.113.7. טווחים ו-CIDR אינם נתמכים.", "A single IPv4 address, e.g. 203.0.113.7. Ranges and CIDR are not accepted."))
                } else if count.get(a).is_some_and(|n| *n > 1) {
                    Some(t("הכתובת מופיעה יותר מפעם אחת ברשימה.", "This address is in the list more than once."))
                } else {
                    None
                }
            })
            .collect()
    }

    fn list_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let tab = self.tab;
        let rows = &self.rows[tab.index()];
        if rows.is_empty() {
            let (title, body) = match tab {
                Tab::White => (
                    t("הרשימה הלבנה ריקה", "The whitelist is empty"),
                    t("כתובות כאן יוכלו להתחבר כשתפתח גישה לרשימה הלבנה.", "Addresses here can connect while access is open to the whitelist."),
                ),
                Tab::Always => (
                    t("אין כתובות שמורשות תמיד", "No always-allowed addresses"),
                    t("הוסף כאן את הכתובת שממנה אתה מנהל את המחשב.", "Add the address you administer this machine from."),
                ),
            };
            return kit::card().child(kit::empty_state(Icon::List, title, body)).child(
                row().justify_center().pb(px(th::S_16)).child(
                    kit::button("lists-add-empty", t("הוסף כתובת", "Add address"), Variant::Primary)
                        .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
                ),
            );
        }
        let errors = self.row_errors(tab, cx);
        let always = tab == Tab::Always;
        // Labels start where the text inside the inputs starts (1 px ring + 10 px input padding).
        let label = |text: SharedString| row().px(px(11.)).child(kit::small(text));
        let header = row()
            .gap(px(th::S_12))
            .px(px(th::S_4))
            .child(address_cell().child(label(t("כתובת IP", "IP address"))))
            .child(name_cell().child(label(t("שם", "Name"))))
            .when(always, |d| {
                d.child(div().w(px(OPEN_W)).flex_none().child(row().child(kit::small(t("מורשה", "Allowed")))))
            })
            .child(div().w(px(REMOVE_W)).flex_none());
        let lines: Vec<_> = rows
            .iter()
            .zip(errors)
            .map(|(r, err)| {
                let id = r.id;
                let line = row()
                    .gap(px(th::S_12))
                    .items_center()
                    .child(address_cell().child(outline(err.is_some(), r.address.clone())))
                    .child(name_cell().child(outline(false, r.name.clone())))
                    .when(always, |d| {
                        d.child(
                            row().w(px(OPEN_W)).flex_none().child(
                                kit::toggle(SharedString::from(format!("list-open-{id}")), r.is_open)
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_open(tab, id, cx))),
                            ),
                        )
                    })
                    .child(
                        row().w(px(REMOVE_W)).flex_none().child(div().flex_1()).child(
                            remove_button(SharedString::from(format!("list-remove-{id}")))
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_row(tab, id, cx))),
                        ),
                    );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(th::S_4))
                    .px(px(th::S_4))
                    .child(line)
                    .children(err.map(|e| row().px(px(11.)).child(kit::small(e).text_color(th::danger()))))
            })
            .collect();
        let add = kit::button("lists-add", t("הוסף כתובת", "Add address"), Variant::Standard)
            .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx)));
        // Under the last line, where the new one appears.
        kit::card().p(px(th::S_12)).gap(px(th::S_8)).child(header).children(lines).child(row().px(px(th::S_4)).pt(px(th::S_4)).child(add))
    }
}

/// The two text columns share the line's free room, so it has no hole in it.
fn address_cell() -> gpui::Div {
    div().flex_grow(1.).flex_shrink(1.).flex_basis(px(0.)).min_w(px(0.))
}

fn name_cell() -> gpui::Div {
    div().flex_grow(1.5).flex_shrink(1.).flex_basis(px(0.)).min_w(px(0.))
}

/// "Remove" that turns danger on hover, so the destructive meaning shows before the click.
/// (kit's Subtle variant already sets a hover style, and gpui allows only one.)
fn remove_button(id: SharedString) -> gpui::Stateful<gpui::Div> {
    kit::tabbable(kit::ring_border(div().id(id)))
        .h(px(32.))
        .px(px(th::S_8))
        .flex()
        .items_center()
        .rounded(px(th::R_CTL))
        .text_size(px(th::FS_14))
        .text_color(th::signal())
        .cursor_pointer()
        .hover(|s| s.bg(th::wash()).text_color(th::danger()))
        .child(t("הסר", "Remove"))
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
    // Clip: a value longer than the box would otherwise paint over the next column.
    div().p(px(1.)).rounded(px(th::R_CTL + 2.)).border_1().border_color(color).overflow_hidden().child(input)
}

impl Render for Lists {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A button on another page leads to one of the two lists.
        match kit::spotted() {
            Some(Spot::Whitelist) => self.tab = Tab::White,
            Some(Spot::AlwaysAllowed) => self.tab = Tab::Always,
            _ => {}
        }
        let tab = self.tab;
        let dirty = self.is_dirty(tab, cx);
        let this = cx.weak_entity();
        let tabs = kit::tabs(
            "lists-tab",
            vec![
                t(format!("רשימה לבנה ({})", self.rows[0].len()), format!("Whitelist ({})", self.rows[0].len())),
                t(format!("מורשים תמיד ({})", self.rows[1].len()), format!("Always allowed ({})", self.rows[1].len())),
            ],
            tab.index(),
            move |i, _, cx| {
                kit::clear_spot();
                let _ = this.update(cx, |l, cx| {
                    l.tab = if i == 1 { Tab::Always } else { Tab::White };
                    cx.notify();
                });
            },
        );
        let hint = match tab {
            Tab::White => t(
                "יכולות להתחבר רק בזמן שהגישה פתוחה לרשימה הלבנה.",
                "These can connect only while access is open to the whitelist.",
            ),
            Tab::Always => t(
                "יכולות להתחבר גם כשהגישה סגורה, חוץ מנעילת חירום. שמור כאן את הכתובת שממנה אתה מנהל את המחשב.",
                "These can connect even while access is closed, except in an emergency lockdown. Keep the address you administer this machine from here.",
            ),
        };
        let actions = row()
            .items_center()
            .gap(px(th::S_8))
            .when(dirty, |d| d.child(kit::small(t("יש שינויים שלא נשמרו", "Unsaved changes"))))
            .when(dirty && !self.saving, |d| {
                d.child(
                    kit::button("lists-discard", t("בטל שינויים", "Discard"), Variant::Standard)
                        .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                )
            })
            .child(
                // Primary only when there is something to save; otherwise it reads as done.
                kit::button("lists-save", t("שמור", "Save"), if dirty { Variant::Primary } else { Variant::Standard })
                    .when(self.saving || !dirty, kit::disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if dirty {
                            this.save(cx)
                        }
                    })),
            );
        let first_load = self.loading && self.rows.iter().all(Vec::is_empty);
        let list = if first_load { kit::card().child(kit::empty(t("טוען…", "Loading…"))) } else { self.list_card(cx) };
        let body = col()
            .w_full()
            .gap(px(th::S_12))
            .children(self.error.clone().map(|e| {
                kit::banner(Tone::Bad, t("טעינת הרשימות נכשלה", "Could not load the lists"), Some(e)).w_full()
            }))
            .child(tabs)
            .child(kit::para(hint).w_full())
            .child(kit::spot(if tab == Tab::Always { Spot::AlwaysAllowed } else { Spot::Whitelist }, list.w_full()));
        kit::page("lists", t("כתובות מורשות", "Allowed addresses"), Some(actions.into_any_element()), body)
    }
}
