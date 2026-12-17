//! Logs: the service's recent log lines, or this app's own error journal (`errlog`), with a substring
//! filter and copy-to-clipboard. Lines are English and stay LTR, left-aligned even in the Hebrew UI.

use super::kit::{self, Tone, Variant, row};
use super::text_input::TextInput;
use super::{ToastKind, call, errlog, is_rtl, t, theme as th, toast};
use gpui::{AnyElement, ClipboardItem, Context, Entity, FontWeight, Hsla, ScrollHandle, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};

const LINES: usize = 300;

pub struct Logs {
    lines: Option<Vec<String>>,
    /// false: the service log; true: this app's error journal.
    app_errors: bool,
    error: Option<SharedString>,
    filter: Entity<TextInput>,
    scroll: ScrollHandle,
}

impl Logs {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let placeholder = if is_rtl() { "סינון…" } else { "Filter…" };
        let filter = cx.new(|cx| TextInput::new(placeholder, cx));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        let mut this = Logs { lines: None, app_errors: false, error: None, filter, scroll: ScrollHandle::new() };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        call(cx, Request::Logs { lines: LINES }, move |r, cx| {
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Response::Logs(lines)) => {
                        s.lines = Some(lines);
                        s.error = None;
                        s.scroll.scroll_to_bottom();
                    }
                    Ok(_) => s.error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => s.error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }
}

fn level_color(line: &str) -> Hsla {
    if line.contains("[ERROR]") || line.contains("[FATAL]") {
        th::danger()
    } else if line.contains("[WARN]") {
        th::warn()
    } else {
        th::muted()
    }
}

impl Render for Logs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let source: Option<Vec<String>> = if self.app_errors { Some(errlog::lines()) } else { self.lines.clone() };
        let shown: Vec<String> = source
            .iter()
            .flatten()
            .filter(|l| query.is_empty() || l.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let total = source.as_ref().map_or(0, Vec::len);
        let copy_text = shown.join("\n");

        let header = row()
            .items_center()
            .justify_between()
            .child(div().text_size(px(th::FS_20)).font_weight(FontWeight::SEMIBOLD).child(t("יומנים", "Logs")))
            .child(
                row()
                    .gap(px(th::S_8))
                    .child(
                        kit::button("logs-copy", t("העתקה", "Copy"), Variant::Standard).on_click(move |_, _, cx| {
                            if copy_text.is_empty() {
                                toast(cx, t("אין מה להעתיק.", "Nothing to copy."), ToastKind::Info);
                            } else {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                                toast(cx, t("השורות הועתקו.", "Lines copied."), ToastKind::Ok);
                            }
                        }),
                    )
                    .child(
                        kit::button("logs-refresh", t("רענון", "Refresh"), Variant::Standard)
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    ),
            );

        let this = cx.entity().downgrade();
        let toolbar = row()
            .items_center()
            .gap(px(th::S_12))
            .child(kit::segmented(
                "logs-source",
                vec![t("שירות", "Service"), t("שגיאות אפליקציה", "App errors")],
                self.app_errors as usize,
                move |i, _, cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.app_errors = i == 1;
                        s.scroll.scroll_to_bottom();
                        cx.notify();
                    });
                },
            ))
            .child(div().w(px(280.)).child(self.filter.clone()))
            .child(kit::small(t(format!("{} מתוך {}", shown.len(), total), format!("{} of {}", shown.len(), total))));

        let body: AnyElement = if shown.is_empty() {
            let msg = match (&source, &self.error) {
                (None, None) => t("טוען…", "Loading…"),
                _ if self.app_errors && total == 0 => t("לא נרשמו שגיאות באפליקציה.", "No app errors recorded."),
                _ => t("אין רשומות יומן להצגה.", "No log entries to show."),
            };
            kit::empty(msg).into_any_element()
        } else {
            // Plain (non-mirrored) column: log lines read left to right in both languages.
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .font_family(th::MONO_FONT)
                .text_size(px(th::FS_12))
                .children(shown.into_iter().map(|l| div().w_full().text_color(level_color(&l)).child(l)))
                .into_any_element()
        };

        div()
            .size_full()
            .p(px(th::S_24))
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .child(header)
            .children(
                self.error
                    .clone()
                    .filter(|_| !self.app_errors)
                    .map(|e| kit::banner(Tone::Bad, t("שגיאה בטעינת היומנים", "Could not load the logs"), Some(e))),
            )
            .child(toolbar)
            .child(
                kit::card().flex_1().min_h(px(0.)).p(px(0.)).child(
                    div()
                        .id("log-lines")
                        .size_full()
                        .p(px(th::S_16))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(body),
                ),
            )
    }
}
