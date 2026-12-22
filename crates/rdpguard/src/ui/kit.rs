//! Reusable UI pieces. Every color/length comes from `theme`; every row goes through `row()` so the
//! layout mirrors in Hebrew; every label goes through `t()` (in `ui`) so it renders RTL.

use super::{Page, Store, ToastKind, is_rtl, nav_items, store, t, theme as th};
use gpui::Context;
use gpui::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, FocusHandle,
    FontWeight, Hsla, KeyBinding, SharedString, Stateful, StyleRefinement, Window, actions, div, ease_out_quint, point,
    prelude::*, pulsating_between, px,
};
use std::time::Duration;

// ---------------------------------------------------------------- motion
//
// Short and purposeful only: things that appear (pages, toasts, dialogs) ease in so the eye
// catches what changed, and the one live thing (an open access window) breathes. No motion on
// hover: GPUI has no style transitions, so hover stays an instant color step.

/// How long a toast stays; its fade-out is timed against this.
pub const TOAST_LIFETIME: Duration = Duration::from_secs(4);

/// Fade in and rise `rise` px over `ms` on mount. Changing `id` replays it (a new page, a new dialog).
pub fn enter<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E, ms: u64, rise: f32) -> AnimationElement<E> {
    el.with_animation(id, Animation::new(Duration::from_millis(ms)).with_easing(ease_out_quint()), move |el, d| {
        el.opacity(d).relative().top(px(rise * (1. - d)))
    })
}

/// Slow breathing opacity for a live indicator.
pub fn breathe<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(2400)).repeat().with_easing(pulsating_between(0.35, 1.0)),
        |el, a| el.opacity(a),
    )
}

/// A small pulsing dot for "working…" states.
pub fn busy_dot(id: impl Into<ElementId>, color: Hsla) -> AnimationElement<Div> {
    div().size(px(6.)).flex_none().rounded_full().bg(color).with_animation(
        id,
        Animation::new(Duration::from_millis(900)).repeat().with_easing(pulsating_between(0.2, 1.0)),
        |el, a| el.opacity(a),
    )
}

// ---------------------------------------------------------------- keyboard
//
// Every control is a tab stop (`tabbable`), so Tab / Shift+Tab walk them in paint order: the nav,
// then the page, then an open dialog. Enter and Space on a focused control are GPUI's own keyboard
// click, so any `on_click` control works from the keyboard once it is tabbable.

actions!(rdpguard, [FocusNext, FocusPrev, DialogConfirm, DialogCancel]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
        KeyBinding::new("enter", DialogConfirm, Some("Dialog")),
        KeyBinding::new("escape", DialogCancel, Some("Dialog")),
    ]);
    // FocusNext/FocusPrev are handled on the root view (`Root::render`), which keeps focus inside it.
}

fn halo(color: Hsla, spread: f32, inset: bool) -> BoxShadow {
    BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(spread), inset }
}

/// The keyboard focus ring (only for keyboard focus: `focus_visible`): the control's 1 px border
/// turns accent plus a 1 px inset line inside it, so a 2 px accent ring that also works on
/// transparent controls. The control needs a border (`ring_border` for borderless ones).
pub fn ring(s: StyleRefinement) -> StyleRefinement {
    s.border_color(th::signal()).shadow(vec![halo(th::signal(), 1., true)])
}

/// Ring for accent/danger-filled buttons: a 2 px accent halo outside, a 1 px page-colored gap inside.
/// (An outer halo only works under an opaque fill: under a transparent one it shows as a fill.)
pub fn ring_on_fill(s: StyleRefinement) -> StyleRefinement {
    s.shadow(vec![halo(th::signal(), 2., false), halo(th::ground(), 1., true)])
}

/// A transparent 1 px border for a borderless control, for `ring` to color.
pub fn ring_border<E: Styled>(el: E) -> E {
    el.border_1().border_color(gpui::transparent_black())
}

/// Make a clickable element a tab stop that shows the focus ring. Needs an `id` (its focus
/// handle lives in the element's state) and a border.
pub fn tabbable<E: InteractiveElement>(el: E) -> E {
    el.tab_index(0).focus_visible(ring).on_focused_bounds(reveal)
}

thread_local! {
    /// Scroll handle of each page, kept across renders, and the page drawn last (the current one).
    static PAGE_SCROLL: std::cell::RefCell<(std::collections::HashMap<&'static str, gpui::ScrollHandle>, Option<gpui::ScrollHandle>)> =
        Default::default();
}

/// Scroll the current page so a focused control that sits above or below its viewport comes into
/// view (Tab onto an off-screen control). Controls outside the page horizontally (the sidebar) and
/// ones already visible (a dialog over the page) leave the scroll alone.
pub fn reveal(b: gpui::Bounds<gpui::Pixels>, window: &mut Window, _cx: &mut App) {
    let Some(handle) = PAGE_SCROLL.with(|p| p.borrow().1.clone()) else { return };
    let vp = handle.bounds();
    if b.right() <= vp.left() || b.left() >= vp.right() {
        return;
    }
    let margin = px(th::S_16);
    let mut off = handle.offset();
    if b.top() < vp.top() {
        off.y += vp.top() - b.top() + margin;
    } else if b.bottom() > vp.bottom() {
        off.y -= b.bottom() - vp.bottom() + margin;
    } else {
        return;
    }
    off.y = off.y.min(px(0.)).max(-handle.max_offset().y);
    handle.set_offset(off);
    // Called during prepaint, where a plain refresh is cleared when the frame finishes.
    window.on_next_frame(|w, _| w.refresh());
}

// ---------------------------------------------------------------- layout

/// Horizontal flex that mirrors in RTL (first child on the right in Hebrew).
pub fn row() -> Div {
    let d = div().flex();
    if is_rtl() { d.flex_row_reverse() } else { d.flex_row() }
}

/// Vertical flex whose children hug the start side (right in Hebrew).
pub fn col() -> Div {
    let d = div().flex().flex_col();
    if is_rtl() { d.items_end() } else { d.items_start() }
}

/// Text block aligned to the start side (use for paragraphs that may wrap).
pub fn para(text: impl Into<SharedString>) -> Div {
    let d = div().text_size(px(th::FS_14)).text_color(th::muted()).child(text.into());
    if is_rtl() { d.text_right() } else { d }
}

pub fn small(text: impl Into<SharedString>) -> Div {
    div().text_size(px(th::FS_12)).text_color(th::subtle()).child(text.into())
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().text_size(px(th::FS_14)).font_weight(FontWeight::SEMIBOLD).text_color(th::ink()).child(text.into())
}

pub fn mono(text: impl Into<SharedString>) -> Div {
    div().font_family(th::MONO_FONT).text_size(px(th::FS_12)).text_color(th::ink()).child(text.into())
}

/// A scrollable page: title row (title + optional actions on the end side) and a body column.
pub fn page(id: &'static str, title: SharedString, actions: Option<AnyElement>, body: impl IntoElement) -> Stateful<Div> {
    let scroll = PAGE_SCROLL.with(|p| {
        let mut p = p.borrow_mut();
        let h = p.0.entry(id).or_default().clone();
        p.1 = Some(h.clone());
        h
    });
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .p(px(th::S_24))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(th::S_16))
                .child(
                    row()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(th::FS_20)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .children(actions),
                )
                .child(body),
        )
}

pub fn card() -> Div {
    div()
        .p(px(th::S_20))
        .rounded(px(th::R_12))
        .bg(th::surface())
        .border_1()
        .border_color(th::line())
        .flex()
        .flex_col()
        .gap(px(th::S_12))
}

/// Card with a heading.
pub fn section(title: SharedString) -> Div {
    card().child(row().child(strong(title)))
}

/// Label above a control.
pub fn field(label: SharedString, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.)).child(row().child(small(label))).child(control)
}

// ---------------------------------------------------------------- controls

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// Accent fill: the suggested action.
    Primary,
    /// Outline: every other action.
    Standard,
    /// Red fill: destructive.
    Danger,
    /// No chrome until hovered: small actions inside lists.
    Subtle,
}

pub fn button(id: impl Into<ElementId>, label: SharedString, variant: Variant) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(32.))
        .px(px(th::S_16))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(th::R_8))
        .text_size(px(th::FS_14))
        .cursor_pointer()
        .child(label);
    let base = tabbable(base);
    match variant {
        Variant::Primary => base
            .focus_visible(ring_on_fill)
            .bg(th::signal())
            .text_color(th::on_signal())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.bg(th::step(th::signal(), 0.06)))
            .active(|s| s.bg(th::step(th::signal(), -0.05))),
        Variant::Danger => base
            .focus_visible(ring_on_fill)
            .bg(th::danger())
            .text_color(th::on_signal())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.bg(th::step(th::danger(), 0.06)))
            .active(|s| s.bg(th::step(th::danger(), -0.05))),
        Variant::Standard => base
            .border_1()
            .border_color(th::line_strong())
            .text_color(th::ink())
            .hover(|s| s.bg(th::wash()))
            .active(|s| s.bg(th::wash_strong())),
        Variant::Subtle => ring_border(base)
            .h(px(26.))
            .px(px(th::S_8))
            .rounded(px(th::R_4))
            .text_size(px(th::FS_12))
            .text_color(th::muted())
            .hover(|s| s.bg(th::wash_strong())),
    }
}

/// Destructive action that is available at rest but must not be the loudest thing on screen:
/// danger-colored outline, filling with a danger wash on hover.
pub fn danger_outline(id: impl Into<ElementId>, label: SharedString) -> Stateful<Div> {
    tabbable(div())
        .id(id)
        .h(px(32.))
        .px(px(th::S_16))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(th::R_8))
        .text_size(px(th::FS_14))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_1()
        .border_color(th::tint(th::danger(), 0.5))
        .text_color(th::danger())
        .hover(|s| s.bg(th::tint(th::danger(), 0.10)).border_color(th::danger()))
        .active(|s| s.bg(th::tint(th::danger(), 0.18)))
        .child(label)
}

/// Switch. The caller adds `.on_click(...)` to flip the value.
pub fn toggle(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let knob = div().size(px(14.)).rounded_full().bg(if on { th::on_signal() } else { th::muted() });
    let track = div()
        .w(px(38.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .flex()
        .items_center()
        .border_1()
        .border_color(if on { th::signal() } else { th::line_strong() })
        .bg(if on { th::signal() } else { th::wash() })
        .child(knob);
    // The knob sits at the "on" end: right in LTR, left in RTL.
    let track = if on != is_rtl() { track.justify_end() } else { track.justify_start() };
    tabbable(ring_border(div().id(id).cursor_pointer().rounded_full().p(px(1.))).child(track))
}

/// A labelled switch row: label on the start side, switch on the end side.
pub fn toggle_row(
    id: impl Into<ElementId>,
    label: SharedString,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    row().items_center().justify_between().gap(px(th::S_12)).child(para(label)).child(toggle(id, on).on_click(on_click))
}

/// Segmented control: one option selected. `on_select(index)`.
pub fn segmented(
    id: &'static str,
    options: Vec<SharedString>,
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = std::rc::Rc::new(on_select);
    row()
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(th::R_8))
        .bg(th::wash())
        .border_1()
        .border_color(th::line())
        .children(options.into_iter().enumerate().map(|(i, label)| {
            let active = i == selected;
            let f = on_select.clone();
            tabbable(ring_border(div().id((id, i))))
                .h(px(28.))
                .px(px(th::S_12))
                .flex()
                .items_center()
                .rounded(px(th::R_4 + 2.))
                .text_size(px(th::FS_12))
                .cursor_pointer()
                .when(active, |d| d.bg(th::overlay()).text_color(th::ink()).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.text_color(th::muted()).hover(|s| s.bg(th::wash())))
                .on_click(move |_, w, cx| f(i, w, cx))
                .child(label)
        }))
}

// ---------------------------------------------------------------- status pieces

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Ok,
    Warn,
    Bad,
    Accent,
}

fn tone_color(tone: Tone) -> Hsla {
    match tone {
        Tone::Neutral => th::subtle(),
        Tone::Ok => th::ok(),
        Tone::Warn => th::warn(),
        Tone::Bad => th::danger(),
        Tone::Accent => th::signal(),
    }
}

/// Small pill with text.
pub fn badge(text: impl Into<SharedString>, tone: Tone) -> Div {
    let c = tone_color(tone);
    let mut bg = c;
    bg.a = 0.14;
    div()
        .px(px(th::S_8))
        .h(px(20.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(bg)
        .text_color(c)
        .text_size(px(th::FS_12))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// Status tile: label, dot + on/off/mixed. `value=None` is "mixed"; `dim` greys it (not applicable).
pub fn lamp(label: SharedString, value: Option<bool>, dim: bool) -> Div {
    let (tone, text) = match (value, dim) {
        (_, true) => (Tone::Neutral, t("לא רלוונטי", "N/A")),
        (Some(true), _) => (Tone::Ok, t("פעיל", "On")),
        (Some(false), _) => (Tone::Neutral, t("כבוי", "Off")),
        (None, _) => (Tone::Warn, t("מעורב", "Mixed")),
    };
    let on = value == Some(true) && !dim;
    // Off is a hollow ring, on/mixed a filled dot: the state survives a grayscale screenshot.
    let dot = div().size(px(8.)).flex_none().rounded_full();
    let dot = if tone == Tone::Neutral { dot.border_1().border_color(th::subtle()) } else { dot.bg(tone_color(tone)) };
    // A flat cell: `status_strip` draws the frame and the dividers.
    div()
        .flex_1()
        .min_w(px(0.))
        .px(px(th::S_16))
        .py(px(th::S_12))
        .when(dim, |d| d.opacity(0.5))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(row().child(small(label)))
        .child(
            row()
                .items_center()
                .gap(px(th::S_8))
                .child(dot)
                .child(div().text_size(px(th::FS_14)).font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).text_color(if on { th::ink() } else { th::muted() }).child(text)),
        )
}

/// One framed strip of `lamp`s with hairline dividers between them (mirrors in RTL).
pub fn status_strip(lamps: Vec<Div>) -> Div {
    let n = lamps.len();
    row()
        .rounded(px(th::R_12))
        .bg(th::surface())
        .border_1()
        .border_color(th::line())
        .overflow_hidden()
        .children(lamps.into_iter().enumerate().map(move |(i, l)| {
            // Divider on the end side of every cell but the last (left in RTL, right in LTR).
            let l = if i + 1 < n { l.border_color(th::line()) } else { l };
            match (i + 1 < n, is_rtl()) {
                (true, true) => l.border_l_1(),
                (true, false) => l.border_r_1(),
                _ => l,
            }
        }))
}

/// Inline message strip.
pub fn banner(tone: Tone, title: SharedString, body: Option<SharedString>) -> Div {
    let c = tone_color(tone);
    // Tinted wash + hairline; the tone dot sits on the title's line (no thick side stripe).
    row()
        .gap(px(th::S_12))
        .px(px(th::S_16))
        .py(px(th::S_12))
        .rounded(px(th::R_8))
        .bg(th::tint(c, 0.10))
        .border_1()
        .border_color(th::tint(c, 0.30))
        .child(div().h(px(20.)).flex().items_center().child(div().size(px(8.)).rounded_full().bg(c)))
        // min_w(0) + full-width lines let long text wrap instead of pushing trailing actions off-screen.
        .child(col().flex_1().min_w(px(0.)).gap(px(2.)).child(fill(strong(title))).children(body.map(|b| fill(para(b)))))
}

/// Stretch a text line to its column so it wraps, keeping start-side alignment.
fn fill(d: Div) -> Div {
    let d = d.w_full();
    if is_rtl() { d.text_right() } else { d }
}

/// Empty-state line inside a card.
pub fn empty(text: SharedString) -> Div {
    div().py(px(th::S_20)).flex().justify_center().child(para(text))
}

// ---------------------------------------------------------------- table

/// Simple table: header labels and rows of cells. `widths[i]` = flex weight of column i
/// (0 = a fixed 96 px column, the same in the header and every row). Columns mirror in RTL.
pub fn table(headers: Vec<SharedString>, widths: &[f32], rows: Vec<Vec<AnyElement>>) -> Div {
    let cell = |w: f32| {
        let d = div().min_w(px(0.)).px(px(th::S_8)).flex().items_center();
        let d = if w > 0. { d.flex_grow(w).flex_shrink(1.).flex_basis(px(0.)) } else { d.flex_none().w(px(96.)) };
        if is_rtl() { d.justify_end() } else { d }
    };
    let weights: Vec<f32> = widths.to_vec();
    let header = row()
        .h(px(32.))
        .border_b_1()
        .border_color(th::line())
        .children(headers.into_iter().enumerate().map(|(i, h)| cell(weights.get(i).copied().unwrap_or(1.)).child(small(h))));
    let body = rows.into_iter().map(|cells| {
        row()
            .min_h(px(38.))
            .py(px(4.))
            .border_b_1()
            .border_color(th::line())
            .hover(|s| s.bg(th::wash()))
            .children(cells.into_iter().enumerate().map(|(i, c)| cell(weights.get(i).copied().unwrap_or(1.)).child(c)))
    });
    div().flex().flex_col().text_size(px(th::FS_14)).child(header).children(body)
}

// ---------------------------------------------------------------- shell pieces (used by Root)

pub(super) fn sidebar(current: Page, bans: usize, running: bool, cx: &mut Context<super::Root>) -> impl IntoElement {
    let remote = store(cx).read(cx).link.is_some();
    col()
        .w(px(208.))
        .h_full()
        .flex_none()
        .p(px(th::S_12))
        .gap(px(2.))
        .child(
            row()
                .items_center()
                .gap(px(th::S_8))
                .px(px(th::S_8))
                .pt(px(th::S_4))
                .pb(px(th::S_16))
                .child(logo())
                .child(col().child(strong("RdpGuard")).child(small(t("בקרת גישת RDP", "RDP access control")))),
        )
        .children(nav_items().into_iter().map(|(page, label)| {
            let active = page == current && (running || page == Page::Remote);
            tabbable(ring_border(row().id(SharedString::from(format!("nav-{page:?}")))))
                .w_full()
                .h(px(34.))
                .px(px(th::S_12))
                .gap(px(th::S_8))
                .items_center()
                .rounded(px(th::R_8))
                .text_size(px(th::FS_14))
                .cursor_pointer()
                .text_color(if active { th::ink() } else { th::muted() })
                .when(active, |d| d.bg(th::wash_strong()).font_weight(FontWeight::SEMIBOLD))
                .hover(|s| s.bg(th::wash()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.page = page;
                        cx.notify();
                    });
                }))
                .child(div().w(px(3.)).h(px(16.)).rounded(px(2.)).when(active, |d| d.bg(th::signal())))
                .child(div().flex_1().when(is_rtl(), |d| d.flex().justify_end()).child(label))
                .when(page == Page::Bans && bans > 0, |d| d.child(badge(bans.to_string(), Tone::Bad)))
        }))
        .child(div().flex_1())
        .child(
            // Footer: service health, then the theme switch as a real two-state control.
            col()
                .w_full()
                .gap(px(th::S_12))
                .pt(px(th::S_12))
                .px(px(th::S_4))
                .border_t_1()
                .border_color(th::line())
                .child(
                    row()
                        .items_center()
                        .gap(px(th::S_8))
                        .px(px(th::S_8))
                        .child(div().size(px(8.)).rounded_full().bg(if running { th::ok() } else { th::danger() }))
                        .child(
                            div()
                                .text_size(px(th::FS_12))
                                .text_color(th::muted())
                                .child(if running { t("השירות פועל", "Service running") } else { if remote { t("החיבור לשרת נותק", "Disconnected from the server") } else { t("השירות לא פועל", "Service not running") } }),
                        ),
                )
                .child(segmented("theme", vec![t("בהיר", "Light"), t("כהה", "Dark")], th::is_dark() as usize, |i, window, _| {
                    th::set_dark(i == 1);
                    window.refresh();
                })),
        )
}

fn logo() -> Div {
    // Monogram tile in the accent color.
    div()
        .size(px(28.))
        .rounded(px(th::R_8))
        .bg(th::signal())
        .flex()
        .items_center()
        .justify_center()
        .text_color(th::on_signal())
        .font_weight(FontWeight::BOLD)
        .text_size(px(th::FS_14))
        .child("R")
}

pub(super) fn toasts(s: &Store) -> Option<Div> {
    if s.toasts.is_empty() {
        return None;
    }
    let stack = div().absolute().bottom(px(th::S_20)).flex().flex_col().gap(px(th::S_8));
    // Bottom corner on the content side (left in RTL, right in LTR).
    let stack = if is_rtl() { stack.left(px(th::S_24)) } else { stack.right(px(th::S_24)) };
    Some(stack.children(s.toasts.iter().map(|toast| {
        let life = TOAST_LIFETIME.as_secs_f32() * 1000.;
        let tone = match toast.kind {
            ToastKind::Info => Tone::Neutral,
            ToastKind::Ok => Tone::Ok,
            ToastKind::Error => Tone::Bad,
        };
        row()
            .max_w(px(420.))
            .gap(px(th::S_8))
            .items_center()
            .px(px(th::S_16))
            .py(px(th::S_12))
            .rounded(px(th::R_12))
            .bg(th::overlay())
            .border_1()
            .border_color(th::line_strong())
            .shadow_lg()
            .child(div().size(px(8.)).flex_none().rounded_full().bg(tone_color(tone)))
            .child(para(toast.text.clone()).text_color(th::ink()))
            // One animation over the toast's whole life: 180 ms in (fade + rise), hold, 260 ms out.
            .with_animation(("toast", toast.id), Animation::new(TOAST_LIFETIME), move |el, d| {
                let ms = d * life;
                let fade_in = (ms / 180.).min(1.);
                let a = fade_in.min(((life - ms) / 260.).max(0.));
                let rise = 1. - ease_out_quint()(fade_in);
                el.opacity(a).relative().top(px(10. * rise))
            })
    })))
}

fn dialog_confirm(window: &mut Window, cx: &mut App) {
    let dialog = store(cx).update(cx, |s, cx| {
        cx.notify();
        s.dialog.take()
    });
    if let Some(dialog) = dialog {
        (dialog.on_ok)(window, cx);
    }
}

fn dialog_cancel(cx: &mut App) {
    store(cx).update(cx, |s, cx| {
        s.dialog = None;
        cx.notify();
    })
}

/// The confirm dialog. `ok`/`cancel` are its buttons' focus handles: Root focuses `cancel` (the safe
/// choice) when it opens; Tab cycles between the two only; Enter confirms, Esc cancels.
pub(super) fn dialog(s: &Store, ok: &FocusHandle, cancel: &FocusHandle) -> Option<Div> {
    let d = s.dialog.as_ref()?;
    let (ok2, cancel2) = (ok.clone(), cancel.clone());
    let swap = move |window: &mut Window, cx: &mut App| {
        let to = if ok2.is_focused(window) { &cancel2 } else { &ok2 };
        window.focus(to, cx);
    };
    let swap = std::rc::Rc::new(swap);
    let swap2 = swap.clone();
    let ok_variant = if d.danger { Variant::Danger } else { Variant::Primary };
    let veil = th::veil();
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude() // modal: the page under the veil takes no clicks
            .bg(gpui::transparent_black())
            .flex()
            .items_center()
            .justify_center()
            // The veil fades in under the card; the card fades and rises a little.
            .child(div().absolute().inset_0().bg(veil).with_animation(
                "dlg-veil",
                Animation::new(Duration::from_millis(160)),
                |el, d| el.opacity(d * 0.45),
            ))
            .child(enter(
                "dlg-card",
                div()
                    .id("dialog")
                    .w(px(440.))
                    .p(px(th::S_20))
                    .rounded(px(th::R_12))
                    .bg(th::overlay())
                    .border_1()
                    .border_color(th::line_strong())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(th::S_12))
                    .key_context("Dialog")
                    .on_action(|_: &DialogConfirm, window, cx| dialog_confirm(window, cx))
                    .on_action(|_: &DialogCancel, _, cx| dialog_cancel(cx))
                    .on_action(move |_: &FocusNext, window, cx| swap(window, cx))
                    .on_action(move |_: &FocusPrev, window, cx| swap2(window, cx))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(row().child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(d.title.clone())))
                    .child(para(d.body.clone()))
                    .child(
                        row()
                            .gap(px(th::S_8))
                            .pt(px(th::S_8))
                            .child(button("dlg-ok", d.ok_label.clone(), ok_variant).track_focus(ok).on_click(|_, window, cx| dialog_confirm(window, cx)))
                            .child(button("dlg-cancel", t("ביטול", "Cancel"), Variant::Standard).track_focus(cancel).on_click(|_, _, cx| dialog_cancel(cx))),
                    ),
                180,
                8.,
            )),
    )
}
