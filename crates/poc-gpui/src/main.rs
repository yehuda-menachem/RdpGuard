//! GPUI proof of concept for the RdpGuard UI: Hebrew RTL layout, mixed-direction text,
//! a text input, Arke-style tokens, Mica, light/dark and a subtle animation.
//! Run: `cargo run -p poc-gpui` (no elevation needed; no service calls).

mod text_input;
mod theme;

use gpui::{Focusable as _,
    Animation, AnimationExt, App, Bounds, Context, Entity, FontWeight, SharedString, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, ease_in_out, prelude::*, px, size,
};
use gpui_platform::application;
use std::time::Duration;
use text_input::TextInput;
use theme as t;

/// Right-to-left embedding (RLE … PDF): makes the line's base direction RTL so mixed Hebrew /
/// Latin / numbers order correctly. GPUI lays every line out with an LTR base otherwise.
fn rtl(s: impl AsRef<str>) -> String {
    format!("\u{202B}{}\u{202C}", s.as_ref())
}

struct Poc {
    nav: usize,
    input: Entity<TextInput>,
    clicks: u32,
}

const NAV: [&str; 7] = ["ראשי", "רשימות", "סשנים", "חסימות", "הגדרות", "דיאגנוסטיקה", "יומנים"];

impl Poc {
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(200.))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(t::S_4))
            .p(px(t::S_12))
            // Frame area: transparent so Mica shows through, like Arke's sidebar.
            .child(
                div()
                    .flex()
                    .flex_row_reverse()
                    .items_center()
                    .gap(px(t::S_8))
                    .px(px(t::S_8))
                    .pb(px(t::S_16))
                    .child(div().size(px(22.)).rounded(px(t::R_4)).bg(t::signal()))
                    .child(div().text_size(px(t::FS_14)).font_weight(FontWeight::SEMIBOLD).text_color(t::ink()).child("RdpGuard")),
            )
            .children(NAV.iter().enumerate().map(|(i, name)| {
                let active = i == self.nav;
                div()
                    .id(("nav", i))
                    .h(px(32.))
                    .px(px(t::S_12))
                    .flex()
                    .flex_row_reverse()
                    .items_center()
                    .rounded(px(t::R_8))
                    .text_size(px(t::FS_14))
                    .text_color(if active { t::ink() } else { t::muted() })
                    .when(active, |d| d.bg(t::wash_strong()))
                    .hover(|s| s.bg(t::wash()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.nav = i;
                        cx.notify();
                    }))
                    // Active marker on the RIGHT edge (RTL).
                    .when(active, |d| d.child(div().w(px(3.)).h(px(16.)).rounded(px(2.)).bg(t::signal()).ml(px(t::S_8))))
                    .child(rtl(name))
            }))
            .child(div().flex_1())
            .child(
                div()
                    .id("theme")
                    .h(px(32.))
                    .px(px(t::S_12))
                    .flex()
                    .flex_row_reverse()
                    .items_center()
                    .rounded(px(t::R_8))
                    .text_size(px(t::FS_12))
                    .text_color(t::subtle())
                    .hover(|s| s.bg(t::wash()))
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, window, cx| {
                        t::set_dark(!t::is_dark());
                        window.refresh();
                        cx.notify();
                    }))
                    .child(rtl(if t::is_dark() { "מצב בהיר ☀" } else { "מצב כהה ☾" })),
            )
    }

    fn lamp(label: &str, on: bool) -> impl IntoElement {
        div()
            .flex_1()
            .p(px(t::S_12))
            .rounded(px(t::R_8))
            .border_1()
            .border_color(if on { t::signal_wash() } else { t::line() })
            .bg(if on { t::signal_wash() } else { t::wash() })
            .flex()
            .flex_col()
            .items_end()
            .gap(px(t::S_8))
            .child(div().text_size(px(t::FS_12)).text_color(t::subtle()).child(rtl(label)))
            .child(
                div()
                    .flex()
                    .flex_row_reverse()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(8.)).rounded_full().bg(if on { t::ok() } else { t::line_strong() }))
                    .child(div().text_size(px(t::FS_14)).font_weight(FontWeight::SEMIBOLD).text_color(t::ink()).child(rtl(if on { "פעיל" } else { "כבוי" }))),
            )
    }

    fn card() -> gpui::Div {
        div().p(px(t::S_20)).rounded(px(t::R_12)).bg(t::surface()).border_1().border_color(t::line())
    }

    fn content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let typed: SharedString = self.input.read(cx).text().to_string().into();
        div()
            .flex_1()
            .h_full()
            .m(px(t::S_8))
            .ml(px(0.))
            .rounded(px(t::R_12))
            .bg(t::ground())
            .border_1()
            .border_color(t::line())
            .p(px(t::S_24))
            .flex()
            .flex_col()
            .gap(px(t::S_16))
            .child(
                div().flex().flex_row_reverse().items_center().justify_between()
                    .child(div().text_size(px(t::FS_20)).font_weight(FontWeight::SEMIBOLD).text_color(t::ink()).child(rtl("גישת RDP")))
                    .child(div().text_size(px(t::FS_12)).text_color(t::subtle()).child(rtl("פורט 3389 · גרסה 1.0.0"))),
            )
            .child(
                div().flex().flex_row_reverse().gap(px(t::S_8))
                    .child(Self::lamp("חוקי RDP", true))
                    .child(Self::lamp("מורשות תמיד", true))
                    .child(Self::lamp("רשימה לבנה", true))
                    .child(Self::lamp("כתובות מקומיות", false))
                    .child(Self::lamp("כל הכתובות", false)),
            )
            .child(
                Self::card()
                    .flex().flex_col().items_center().gap(px(t::S_12))
                    // Mixed-direction line: Hebrew + IP + time + English word.
                    .child(div().text_size(px(t::FS_14)).text_color(t::muted())
                        .child(rtl("חלון פתוח לרשימה לבנה (WhiteList) עד 14:30 — מ-84.229.10.4")))
                    .child(
                        div().text_size(px(t::FS_28 * 1.6)).font_weight(FontWeight::BOLD).text_color(t::signal())
                            .font_family("Cascadia Mono").child("00:41:58")
                            .with_animation("pulse", Animation::new(Duration::from_millis(1600)).repeat().with_easing(ease_in_out),
                                |el, d| el.opacity(0.75 + 0.25 * (1.0 - (d * 2.0 - 1.0).abs()))),
                    )
                    .child(
                        div()
                            .id("apply")
                            .h(px(34.))
                            .px(px(t::S_16))
                            .flex()
                            .items_center()
                            .rounded(px(t::R_8))
                            .bg(t::signal())
                            .text_color(t::on_signal())
                            .text_size(px(t::FS_14))
                            .font_weight(FontWeight::SEMIBOLD)
                            .hover(|s| s.opacity(0.9))
                            .active(|s| s.opacity(0.75))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clicks += 1;
                                cx.notify();
                            }))
                            .child(rtl(format!("החל עכשיו: סגור (נלחץ {} פעמים)", self.clicks))),
                    ),
            )
            .child(
                Self::card()
                    .flex().flex_col().items_end().gap(px(t::S_8))
                    .child(div().text_size(px(t::FS_14)).font_weight(FontWeight::SEMIBOLD).text_color(t::ink()).child(rtl("שדה טקסט (בדיקת הקלדה בעברית)")))
                    .child(div().w_full().child(self.input.clone()))
                    .child(div().text_size(px(t::FS_12)).text_color(t::subtle()).child(rtl(format!("הוקלד: {typed}")))),
            )
    }
}

impl Render for Poc {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // RTL: the sidebar sits on the right, so the row is reversed.
        div()
            .size_full()
            .font_family(t::UI_FONT)
            .flex()
            .flex_row_reverse()
            .child(self.sidebar(cx))
            .child(self.content(cx))
    }
}

fn main() {
    application().run(|cx: &mut App| {
        text_input::bind_keys(cx);
        t::set_dark(std::env::var_os("POC_LIGHT").is_none());
        let bounds = Bounds::centered(None, size(px(1000.), px(680.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("RdpGuard — GPUI POC".into()), ..Default::default() }),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                ..Default::default()
            },
            |window, cx| {
                let input = cx.new(|cx| TextInput::new("הקלד כתובת IP או שם…", cx));
                window.focus(&input.focus_handle(cx), cx);
                cx.new(|_| Poc { nav: 0, input, clicks: 0 })
            },
        )
        .expect("open window");
        cx.activate(true);
    });
}
