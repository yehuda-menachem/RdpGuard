//! Reusable UI pieces: one component per role, used by every screen. Every color/length comes from
//! `theme`; every row goes through `row()` so the layout mirrors in Hebrew; every label goes through `t()` (in `ui`) so it renders RTL.

use super::{Page, Store, ToastKind, is_rtl, store, t, theme as th};
use gpui::{
    Anchor, Animation, AnimationElement, AnimationExt, AnyElement, App, BoxShadow, Context, Div, ElementId, FocusHandle,
    FontWeight, Hsla, KeyBinding, MouseButton, SharedString, Stateful, StyleRefinement, Svg, Window, actions, anchored, deferred, div,
    ease_out_quint, point, prelude::*, pulsating_between, px, svg,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- motion
//
// Short and purposeful only: things that appear (pages, toasts, dialogs) ease in so the eye
// catches what changed. No motion on hover: GPUI has no style transitions, so hover stays an instant color step.

/// How long a toast stays; its fade-out is timed against this.
pub const TOAST_LIFETIME: Duration = Duration::from_secs(4);

/// Fade in and rise `rise` px over `ms` on mount. Changing `id` replays it (a new page, a new dialog).
pub fn enter<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E, ms: u64, rise: f32) -> AnimationElement<E> {
    el.with_animation(id, Animation::new(Duration::from_millis(ms)).with_easing(ease_out_quint()), move |el, d| {
        el.opacity(d).relative().top(px(rise * (1. - d)))
    })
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
    /// Tab just moved the focus, and the newly focused control has not been revealed yet.
    static REVEAL: Cell<bool> = const { Cell::new(false) };
}

/// Let the next `reveal` scroll. Called when Tab / Shift+Tab moves the focus.
pub fn reveal_focus() {
    REVEAL.set(true);
}

/// Scroll the current page so a focused control that sits above or below its viewport comes into
/// view (Tab onto an off-screen control). Controls outside the page horizontally (the sidebar) and
/// ones already visible (a dialog over the page) leave the scroll alone.
/// GPUI calls this on every frame while the control has focus, so it acts once per Tab: otherwise
/// scrolling away from a focused control would snap straight back to it.
pub fn reveal(b: gpui::Bounds<gpui::Pixels>, window: &mut Window, _cx: &mut App) {
    if REVEAL.take() {
        scroll_to(b, window);
    }
}

fn scroll_to(b: gpui::Bounds<gpui::Pixels>, window: &mut Window) {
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

// ---------------------------------------------------------------- icons
//
// Our own line icons on a 24 px grid, one stroke weight, drawn in the text color.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    List,
    People,
    Block,
    Server,
    Monitor,
    Sliders,
    Pulse,
    Page,
    Lock,
    Unlock,
    Shield,
    Clock,
    Calendar,
    Globe,
    Network,
    Key,
    Chat,
    Palette,
    Plug,
    Tag,
    Check,
    Chevron,
    Down,
    More,
    Info,
    Warning,
    Error,
    Success,
}

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Icon::Home => "M4 11 12 4l8 7v8.5a.5.5 0 0 1-.5.5H15v-6H9v6H4.5a.5.5 0 0 1-.5-.5z",
            Icon::List => "M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01",
            Icon::People => "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM2.5 20c0-3.6 2.9-6 6.5-6s6.5 2.4 6.5 6M16 4.3a3.5 3.5 0 0 1 0 6.4M18 14.6c2.1.8 3.5 2.7 3.5 5.4",
            Icon::Block => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM5.7 5.7l12.6 12.6",
            Icon::Server => "M4 4h16v6.5H4zM4 13.5h16V20H4zM7.5 7.25h.01M7.5 16.75h.01M11 7.25h5.5M11 16.75h5.5",
            Icon::Monitor => "M3 5h18v11H3zM8.5 20h7M12 16v4",
            Icon::Sliders => "M4 7h9M17 7h3M4 17h3M11 17h9M15 9.2a2.2 2.2 0 1 0 0-4.4 2.2 2.2 0 0 0 0 4.4zM9 19.2a2.2 2.2 0 1 0 0-4.4 2.2 2.2 0 0 0 0 4.4z",
            Icon::Pulse => "M3 12h4l3-7 4 14 3-7h4",
            Icon::Page => "M6 3h8.5L19 7.5V21H6zM14 3v5h5M9 12.5h6.5M9 16.5h6.5",
            Icon::Lock => "M5.5 10.5h13V20h-13zM8 10.5V8a4 4 0 0 1 8 0v2.5",
            Icon::Unlock => "M5.5 10.5h13V20h-13zM8 10.5V8a4 4 0 0 1 7.7-1.5",
            Icon::Shield => "M12 3l7.5 2.8v5.7c0 4.7-3.2 7.9-7.5 9.5-4.3-1.6-7.5-4.8-7.5-9.5V5.8z",
            Icon::Clock => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 7v5.5l3.5 2",
            Icon::Calendar => "M4 5.500h16V20H4zM4 10h16M8.500 3v4M15.500 3v4",
            Icon::Globe => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c5 5.5 5 12.5 0 18M12 3c-5 5.500-5 12.500 0 18",
            Icon::Network => "M9.5 4h5v5h-5zM3.5 15h5v5h-5zM15.5 15h5v5h-5zM12 9v3M6 15v-3h12v3",
            Icon::Key => "M8 16.500a4.500 4.500 0 1 0 0-9 4.500 4.500 0 0 0 0 9zM12.500 12H21v3.500M17 12v2.500",
            Icon::Chat => "M4 5h16v11h-8.500L7 20v-4H4z",
            Icon::Palette => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 3v18M12 8l7.500-1.500M12 13h9M12 18l6-0.500",
            Icon::Plug => "M9 3v5M15 3v5M6.500 8h11v3.500a5.500 5.500 0 0 1-11 0zM12 17v4",
            Icon::Tag => "M4 4h8l8 8-8 8-8-8zM8.500 8.500h.01",
            Icon::Check => "M5 12.5l4.5 4.5L19 7.5",
            // Points onward: right in LTR, left in RTL.
            Icon::Chevron if is_rtl() => "M14.5 6l-6 6 6 6",
            Icon::Chevron => "M9.5 6l6 6-6 6",
            Icon::Down => "M6 9.5l6 6 6-6",
            Icon::More => "M5.500 12h.01M12 12h.01M18.500 12h.01",
            Icon::Info => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 11v5.500M12 7.500h.01",
            Icon::Warning => "M12 4l9 16H3zM12 10v4.500M12 17.200h.01",
            Icon::Error => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM9 9l6 6M15 9l-6 6",
            Icon::Success => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM8 12.500l2.800 2.800L16 9.500",
        }
    }
}

pub fn icon(i: Icon, size: f32, color: Hsla) -> Svg {
    let width = if i == Icon::More { 2.6 } else { 1.6 };
    let data = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"><path d="{}"/></svg>"##,
        i.path()
    );
    svg().data(data.as_bytes()).size(px(size)).flex_none().text_color(color)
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

/// Stretch a text line to its column so it wraps, keeping start-side alignment.
pub fn fill(d: Div) -> Div {
    let d = d.w_full().min_w(px(0.));
    if is_rtl() { d.text_right() } else { d }
}

/// Body text on the start side (use for paragraphs that may wrap).
pub fn para(text: impl Into<SharedString>) -> Div {
    let d = div().text_size(px(th::FS_14)).text_color(th::muted()).child(text.into());
    if is_rtl() { d.text_right() } else { d }
}

pub fn small(text: impl Into<SharedString>) -> Div {
    div().text_size(px(th::FS_12)).text_color(th::muted()).child(text.into())
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().text_size(px(th::FS_14)).font_weight(FontWeight::SEMIBOLD).text_color(th::ink()).child(text.into())
}

/// Machine text (addresses in tables, fingerprints, log lines).
pub fn mono(text: impl Into<SharedString>) -> Div {
    div().font_family(th::MONO_FONT).text_size(px(th::FS_12)).text_color(th::ink()).child(text.into())
}

/// Data inside Hebrew copy keeps its own left-to-right order (LRE … PDF: the shaper honours
/// embeddings, like the RLE wrap in `t()`, but not the newer isolates).
pub fn ltr(s: impl AsRef<str>) -> String {
    format!("\u{202A}{}\u{202C}", s.as_ref())
}

/// Page title row: title + optional actions on the end side.
pub fn page_title(title: SharedString, actions: Option<AnyElement>) -> Div {
    row()
        .items_center()
        .justify_between()
        .gap(px(th::S_16))
        .min_h(px(36.))
        .child(div().text_size(px(th::FS_28)).line_height(px(36.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .children(actions)
}

fn scroll_area(id: &'static str) -> Stateful<Div> {
    let scroll = PAGE_SCROLL.with(|p| {
        let mut p = p.borrow_mut();
        let h = p.0.entry(id).or_default().clone();
        p.1 = Some(h.clone());
        h
    });
    div().id(id).size_full().overflow_y_scroll().track_scroll(&scroll).px(px(th::S_36))
}

/// A scrollable page: title row and a body column, no wider than `PAGE_W`.
pub fn page(id: &'static str, title: SharedString, actions: Option<AnyElement>, body: impl IntoElement) -> Stateful<Div> {
    scroll_area(id)
        .py(px(th::S_24))
        .child(
            div()
                .w_full()
                .max_w(px(th::PAGE_W))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(th::S_20))
                .child(page_title(title, actions))
                .child(body),
        )
}

/// `page` whose title row (with its Save) stays put while a long form scrolls.
pub fn page_with_pinned_title(id: &'static str, title: SharedString, actions: Option<AnyElement>, body: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().px(px(th::S_36)).pt(px(th::S_24)).pb(px(th::S_20)).child(div().w_full().max_w(px(th::PAGE_W)).mx_auto().child(page_title(title, actions))))
        .child(div().flex_1().min_h(px(0.)).child(scroll_area(id).pb(px(th::S_24)).child(div().w_full().max_w(px(th::PAGE_W)).mx_auto().child(body))))
}

/// The page body: groups one under the other.
pub fn groups() -> Div {
    div().flex().flex_col().gap(px(th::S_24))
}

/// A titled stack of cards. The gap to the next group (24) is wider than title to card (8).
pub fn group(title: SharedString) -> Div {
    div().flex().flex_col().gap(px(th::S_4)).child(row().pb(px(th::S_4)).child(strong(title)))
}

/// One wrapping line under a group: what its settings have in common.
pub fn note(text: SharedString) -> Div {
    fill(small(text)).pt(px(th::S_4))
}

/// An empty card, for content that is not a settings row (tables, forms).
pub fn card() -> Div {
    div().p(px(th::S_16)).rounded(px(th::R_CTL)).bg(th::surface()).border_1().border_color(th::line()).flex().flex_col().gap(px(th::S_12))
}

/// Several settings in one card with hairlines between them.
pub fn stack(rows: Vec<Div>) -> Div {
    card().p(px(0.)).gap(px(0.)).children(rows.into_iter().enumerate().map(|(i, r)| r.when(i > 0, |d| d.border_t_1().border_color(th::line()))))
}

/// The settings row, the app's main building block: icon, name, one line about it, and its control
/// on the end side. `end` gives the bare row (for `stack`), `card` frames it, `link` makes it a way
/// to another page.
pub struct Setting {
    icon: Option<Icon>,
    title: SharedString,
    sub: Option<SharedString>,
    err: Option<SharedString>,
}

pub fn setting(title: SharedString) -> Setting {
    Setting { icon: None, title, sub: None, err: None }
}

impl Setting {
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn sub(mut self, s: impl Into<Option<SharedString>>) -> Self {
        self.sub = s.into();
        self
    }
    /// Replaces the description while the value is not acceptable.
    pub fn err(mut self, e: Option<SharedString>) -> Self {
        self.err = e;
        self
    }
    pub fn end(self, control: impl IntoElement) -> Div {
        let sub = match (self.err, self.sub) {
            (Some(e), _) => Some(small(e).text_color(th::danger())),
            (None, Some(s)) => Some(small(s)),
            _ => None,
        };
        row()
            .items_center()
            .gap(px(th::S_16))
            .px(px(th::S_16))
            .py(px(th::S_8))
            .min_h(px(if sub.is_some() { 60. } else { 48. }))
            .children(self.icon.map(|i| icon(i, 20., th::ink())))
            .child(col().flex_1().min_w(px(120.)).child(fill(para(self.title).text_color(th::ink()))).children(sub.map(fill)))
            .child(div().flex_none().max_w(gpui::relative(0.66)).child(control))
    }
    pub fn card(self, control: impl IntoElement) -> Div {
        self.end(control).rounded(px(th::R_CTL)).bg(th::surface()).border_1().border_color(th::line())
    }
    pub fn link(self, id: impl Into<ElementId>, value: Option<SharedString>, to: Page, spot: Option<Spot>) -> Stateful<Div> {
        let value = row().items_center().gap(px(th::S_12)).children(value.map(para)).child(icon(Icon::Chevron, 16., th::muted()));
        tabbable(self.card(value).id(id)).cursor_pointer().hover(|s| s.bg(th::surface_hover())).on_click(move |_, _, cx| go(to, spot, cx))
    }
}

/// The settings that buttons on other pages lead to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    LocalRange,
    BruteForce,
    Whitelist,
    AlwaysAllowed,
    ActiveBans,
}

/// How long the mark around the target stays, its fade-out included.
const SPOT_TIME: Duration = Duration::from_millis(2600);

thread_local! {
    /// The target of the last such button, when it was clicked, and whether it was scrolled to.
    static SPOT: Cell<Option<(Spot, Instant, bool)>> = const { Cell::new(None) };
}

/// The target to mark now, if a button has just led to one.
pub fn spotted() -> Option<Spot> {
    SPOT.get().filter(|(_, at, _)| at.elapsed() < SPOT_TIME).map(|(s, ..)| s)
}

pub fn clear_spot() {
    SPOT.set(None);
}

/// Wrap a target: right after a button led here, it is scrolled into view and gets a faint accent
/// ring that fades out, so the eye finds it. Any other time it is `el` as is.
pub fn spot(here: Spot, el: Div) -> Div {
    if spotted() != Some(here) {
        return el;
    }
    let bring = gpui::canvas(
        |mut b, window, _| {
            if let Some((s, at, false)) = SPOT.get() {
                SPOT.set(Some((s, at, true)));
                // The top of a long table is enough.
                b.size.height = b.size.height.min(px(120.));
                scroll_to(b, window);
            }
        },
        |_, _, _, _| {},
    );
    let ring = div().absolute().inset(px(-1.)).rounded(px(th::R_CTL)).border_1().with_animation("spot", Animation::new(SPOT_TIME), |el, d| {
        let a = (d / 0.1).min(1.) * ((1. - d) / 0.5).min(1.);
        el.border_color(th::tint(th::signal(), 0.7 * a)).bg(th::tint(th::signal(), 0.06 * a))
    });
    el.relative().child(bring.absolute().inset_0()).child(ring)
}

/// Switch to `page`, and mark `spot` on it.
pub fn go(page: Page, spot: Option<Spot>, cx: &mut App) {
    SPOT.set(spot.map(|s| (s, Instant::now(), false)));
    store(cx).update(cx, |s, cx| {
        s.history.visit(s.page, page);
        s.page = page;
        cx.notify();
    });
}

/// A number box and its unit after it, in a slot of one width so stacked boxes line up.
pub fn number(input: impl IntoElement, unit: SharedString) -> Div {
    row().items_center().gap(px(th::S_8)).child(div().w(px(96.)).child(input)).child(row().w(px(64.)).child(small(unit)))
}

// ---------------------------------------------------------------- controls

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// Accent fill: the one suggested action of a page or form.
    Primary,
    /// Outline: every other action.
    Standard,
    /// Outline with a danger label: destructive, available at rest without shouting.
    DangerQuiet,
    /// Red fill: the destructive button of a confirmation dialog only.
    Danger,
    /// Accent text without a frame: small actions inside rows and lists.
    Subtle,
}

pub fn button(id: impl Into<ElementId>, label: SharedString, variant: Variant) -> Stateful<Div> {
    let base = tabbable(ring_border(div().id(id)))
        .h(px(32.))
        .px(px(th::S_16))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(th::S_8))
        .rounded(px(th::R_CTL))
        .text_size(px(th::FS_14))
        .cursor_pointer()
        .child(label);
    let fill = |b: Stateful<Div>, bg: Hsla, fg: Hsla| {
        b.focus_visible(ring_on_fill)
            .bg(bg)
            .text_color(fg)
            .font_weight(FontWeight::SEMIBOLD)
            .hover(move |s| s.bg(th::step(bg, 0.05)))
            .active(move |s| s.bg(th::step(bg, -0.05)))
    };
    match variant {
        Variant::Primary => fill(base, th::signal(), th::on_signal()),
        Variant::Danger => fill(base, th::danger(), th::on_danger()),
        Variant::Standard | Variant::DangerQuiet => base
            .bg(th::surface())
            .border_color(th::line_strong())
            .text_color(if variant == Variant::Standard { th::ink() } else { th::danger() })
            .hover(|s| s.bg(th::surface_hover()))
            .active(|s| s.bg(th::ground())),
        Variant::Subtle => base.px(px(th::S_8)).text_color(th::signal()).hover(|s| s.bg(th::wash())).active(|s| s.bg(th::wash_strong())),
    }
}

/// Look and cursor of a control that does nothing right now (the caller drops the action).
pub fn disabled<E: Styled>(el: E) -> E {
    el.opacity(0.45).cursor_default()
}

/// Switch with its state in words beside it. The caller adds `.on_click(...)` to flip the value.
pub fn toggle(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let knob = div().size(px(12.)).rounded_full().bg(if on { th::on_signal() } else { th::muted() });
    let track = div()
        .w(px(40.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .flex()
        .items_center()
        .border_1()
        .border_color(if on { th::signal() } else { th::muted() })
        .when(on, |d| d.bg(th::signal()))
        .child(knob);
    // The knob sits at the "on" end: right in LTR, left in RTL.
    let track = if on != is_rtl() { track.justify_end() } else { track.justify_start() };
    tabbable(ring_border(row().id(id)))
        .items_center()
        .gap(px(th::S_12))
        // Room for the focus ring, taken back outside so the track lines up with the other controls.
        .p(px(3.))
        .mx(px(-4.))
        .rounded(px(th::R_CTL))
        .cursor_pointer()
        .child(para(if on { t("פועל", "On") } else { t("כבוי", "Off") }).text_color(th::ink()))
        .child(track)
}

/// Views of one page: text with an accent underline on the open one. `on_select(index)`.
pub fn tabs(id: &'static str, options: Vec<SharedString>, selected: usize, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
    let on_select = Rc::new(on_select);
    // Pulled out by a tab's own padding, so the first label starts on the page's edge.
    row().mx(px(-th::S_12)).gap(px(th::S_4)).children(options.into_iter().enumerate().map(|(i, label)| {
        let active = i == selected;
        let f = on_select.clone();
        tabbable(ring_border(div().id((id, i))))
            .h(px(36.))
            .px(px(th::S_12))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .rounded(px(th::R_CTL))
            .text_size(px(th::FS_14))
            .cursor_pointer()
            .text_color(if active { th::ink() } else { th::muted() })
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .hover(|s| s.bg(th::wash()))
            .on_click(move |_, w, cx| f(i, w, cx))
            .child(div().pt(px(5.)).child(label))
            .child(div().w(px(20.)).h(px(3.)).rounded(px(2.)).when(active, |d| d.bg(th::signal())))
    }))
}

// ---------------------------------------------------------------- menus

pub struct MenuItem {
    pub label: SharedString,
    pub sub: Option<SharedString>,
    pub checked: bool,
    pub danger: bool,
}

impl MenuItem {
    pub fn new(label: SharedString) -> Self {
        MenuItem { label, sub: None, checked: false, danger: false }
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn sub(mut self, s: impl Into<Option<SharedString>>) -> Self {
        self.sub = s.into();
        self
    }
}

thread_local! {
    /// The open menu (at most one) and its highlighted item.
    static MENU: RefCell<Option<(SharedString, usize)>> = const { RefCell::new(None) };
    /// The menu that a mouse press just closed, and when: a press on its own button closes it here
    /// first, and the click that follows must not open it again.
    static CLOSED: RefCell<Option<(SharedString, Instant)>> = const { RefCell::new(None) };
    static SWALLOW: Cell<bool> = const { Cell::new(false) };
}

/// Close the open menu (Tab moves on, a dialog opened, …).
pub fn close_menu() {
    MENU.with(|m| m.borrow_mut().take());
}

/// `trigger` with a menu under it. Mouse: click opens, click elsewhere closes. Keyboard, on the
/// trigger: Enter / Space open and pick, Up / Down move, Esc closes.
fn menu(id: SharedString, trigger: Stateful<Div>, items: Vec<MenuItem>, pick: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
    let pick = Rc::new(pick);
    let open = MENU.with(|m| m.borrow().as_ref().filter(|(o, _)| *o == id).map(|(_, i)| *i));
    let (n, first) = (items.len(), items.iter().position(|i| i.checked).unwrap_or(0));
    let set = |id: &SharedString, i: usize, w: &mut Window| {
        MENU.with(|m| *m.borrow_mut() = Some((id.clone(), i)));
        w.refresh();
    };
    let (id1, id2, id3, id4) = (id.clone(), id.clone(), id.clone(), id.clone());
    let pick1 = pick.clone();
    let trigger = trigger
        .on_mouse_down(MouseButton::Left, move |_, _, _| {
            // Same press as the one that closed it: both run in one dispatch.
            let same = CLOSED.with(|c| c.borrow_mut().take()).is_some_and(|(c, at)| c == id1 && at.elapsed() < Duration::from_millis(50));
            SWALLOW.with(|s| s.set(same));
        })
        .on_click(move |ev, w, cx| {
            let swallow = SWALLOW.with(|s| s.replace(false));
            match open {
                Some(i) if ev.is_keyboard() => {
                    close_menu();
                    w.refresh();
                    pick1(i, w, cx);
                }
                None if ev.is_keyboard() || !swallow => set(&id2, first, w),
                _ => {}
            }
        })
        .on_key_down(move |ev, w, cx| {
            let to = match (ev.keystroke.key.as_str(), open) {
                ("escape", Some(_)) => {
                    close_menu();
                    w.refresh();
                    return cx.stop_propagation();
                }
                ("down", Some(i)) => (i + 1) % n.max(1),
                ("up", Some(i)) => (i + n.max(1) - 1) % n.max(1),
                ("down" | "up", None) => first,
                _ => return,
            };
            cx.stop_propagation();
            set(&id3, to, w);
        });
    let any_checked = items.iter().any(|i| i.checked);
    let list = open.map(|hot| {
        let rows = items.into_iter().enumerate().map(|(i, item)| {
            let pick = pick.clone();
            row()
                .id((id.clone(), i))
                .items_center()
                .gap(px(th::S_12))
                .px(px(th::S_12))
                .py(px(6.))
                .min_h(px(34.))
                .rounded(px(th::R_CTL))
                .cursor_pointer()
                .when(i == hot, |d| d.bg(th::wash_strong()))
                .hover(|s| s.bg(th::wash_strong()))
                .on_click(move |_, w, cx| {
                    close_menu();
                    w.refresh();
                    pick(i, w, cx);
                })
                .when(any_checked, |d| {
                    d.child(div().size(px(16.)).flex_none().when(item.checked, |d| d.child(icon(Icon::Check, 16., th::signal()))))
                })
                .child(
                    col()
                        .flex_1()
                        .child(para(item.label).whitespace_nowrap().text_color(if item.danger { th::danger() } else { th::ink() }))
                        .children(item.sub.map(|s| small(s).whitespace_nowrap())),
                )
        });
        let list = div()
            .id("menu")
            .occlude()
            .min_w(px(180.))
            .p(px(th::S_4))
            .rounded(px(th::R_POP))
            .bg(th::overlay())
            .border_1()
            .border_color(th::line_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_mouse_down_out(move |_, w, _| {
                close_menu();
                CLOSED.with(|c| *c.borrow_mut() = Some((id4.clone(), Instant::now())));
                w.refresh();
            })
            .children(rows);
        // Hangs from the trigger's end edge, where the controls line up, and grows toward the page.
        let corner = if is_rtl() { Anchor::TopLeft } else { Anchor::TopRight };
        let hang = div().absolute().top(px(36.));
        let hang = if is_rtl() { hang.left(px(0.)) } else { hang.right(px(0.)) };
        hang.child(deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(list)).with_priority(1))
    });
    div().relative().flex_none().child(trigger).children(list)
}

/// Pick one of a few values: shows the current one, opens a menu of all.
pub fn combo(id: &'static str, mut options: Vec<MenuItem>, selected: usize, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
    let label = options.get(selected).map(|o| o.label.clone()).unwrap_or_default();
    if let Some(o) = options.get_mut(selected) {
        o.checked = true;
    }
    let trigger = button(id, SharedString::default(), Variant::Standard)
        .px(px(th::S_12))
        .when(is_rtl(), |d| d.flex_row_reverse())
        .child(label)
        .child(icon(Icon::Down, 14., th::muted()));
    menu(id.into(), trigger, options, move |i, w, cx| {
        if i != selected {
            on_select(i, w, cx)
        }
    })
}

/// `combo` for plain labels.
pub fn choices(labels: impl IntoIterator<Item = SharedString>) -> Vec<MenuItem> {
    labels.into_iter().map(MenuItem::new).collect()
}

/// The "…" button of a table row: every action that is not the row's main one.
pub fn more(id: SharedString, items: Vec<MenuItem>, on_pick: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
    let trigger = tabbable(ring_border(div().id(id.clone())))
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(th::R_CTL))
        .cursor_pointer()
        .hover(|s| s.bg(th::wash_strong()))
        .child(icon(Icon::More, 18., th::ink()));
    menu(id, trigger, items, on_pick)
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

pub fn tone_color(tone: Tone) -> Hsla {
    match tone {
        Tone::Neutral => th::muted(),
        Tone::Ok => th::ok(),
        Tone::Warn => th::warn(),
        Tone::Bad => th::danger(),
        Tone::Accent => th::signal(),
    }
}

fn tone_icon(tone: Tone) -> Icon {
    match tone {
        Tone::Ok => Icon::Success,
        Tone::Warn => Icon::Warning,
        Tone::Bad => Icon::Error,
        Tone::Neutral | Tone::Accent => Icon::Info,
    }
}

/// The answer at the top of a page: a big round mark, a sentence, a line under it.
pub fn hero(i: Icon, tone: Tone, title: SharedString, sub: SharedString) -> Div {
    let c = tone_color(tone);
    row()
        .items_center()
        .gap(px(th::S_20))
        .child(div().size(px(68.)).flex_none().rounded_full().bg(th::tone_fill(c)).flex().items_center().justify_center().child(icon(i, 34., c)))
        .child(
            col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(fill(div().text_size(px(th::FS_20)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(title)))
                .child(fill(para(sub))),
        )
}

/// A state in a word with its mark. The mark differs by shape too, so it reads without color.
pub fn status(text: SharedString, tone: Tone) -> Div {
    let mark = match tone {
        Tone::Neutral => div().size(px(16.)).flex().items_center().justify_center().child(div().size(px(8.)).rounded_full().border_1().border_color(th::subtle())).into_any_element(),
        _ => icon(tone_icon(tone), 16., tone_color(tone)).into_any_element(),
    };
    row()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(mark)
        .child(div().text_size(px(th::FS_14)).text_color(if tone == Tone::Bad { th::danger() } else { th::ink() }).child(text))
}

/// Inline message strip. Append its button with `.child(...)`.
pub fn banner(tone: Tone, title: SharedString, body: Option<SharedString>) -> Div {
    let c = tone_color(tone);
    row()
        .items_center()
        .gap(px(th::S_12))
        .px(px(th::S_16))
        .py(px(th::S_12))
        .rounded(px(th::R_CTL))
        .bg(th::tone_fill(c))
        .border_1()
        .border_color(th::tint(c, 0.30))
        .child(icon(tone_icon(tone), 20., c))
        // min_w(0) + full-width lines let long text wrap instead of pushing trailing actions off-screen.
        .child(col().flex_1().min_w(px(0.)).child(fill(strong(title))).children(body.map(|b| fill(small(b).text_color(th::ink())))))
}

/// Nothing to list: what will appear here, and why it is empty.
pub fn empty_state(i: Icon, title: SharedString, body: SharedString) -> Div {
    div()
        .py(px(th::S_24))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(th::S_4))
        .child(div().pb(px(th::S_8)).child(icon(i, 28., th::subtle())))
        .child(strong(title))
        .child(small(body))
}

/// One quiet line in a card ("Loading…").
pub fn empty(text: SharedString) -> Div {
    div().py(px(th::S_20)).flex().justify_center().child(para(text))
}

// ---------------------------------------------------------------- table

/// Table in its own card. `widths[i]` = flex weight of column i. Columns mirror in RTL; an empty
/// last header is the actions column and hugs the end side.
pub fn table(headers: Vec<SharedString>, widths: &[f32], rows: Vec<Vec<AnyElement>>) -> Div {
    let actions = headers.last().is_some_and(|h| h.is_empty()).then(|| headers.len() - 1);
    let weights: Vec<f32> = widths.to_vec();
    let cell = move |i: usize| {
        let d = div().min_w(px(0.)).flex().items_center().flex_grow(weights.get(i).copied().unwrap_or(1.)).flex_shrink(1.).flex_basis(px(0.));
        if is_rtl() != (Some(i) == actions) { d.justify_end() } else { d }
    };
    let line = || row().px(px(th::S_16)).gap(px(th::S_12));
    let header = line().h(px(36.)).items_center().children(headers.into_iter().enumerate().map(|(i, h)| cell(i).child(small(h))));
    let body = rows.into_iter().map(|cells| {
        line()
            .min_h(px(48.))
            .py(px(6.))
            .items_center()
            .border_t_1()
            .border_color(th::line())
            .children(cells.into_iter().enumerate().map(|(i, c)| cell(i).child(c)))
    });
    card().p(px(0.)).gap(px(0.)).text_size(px(th::FS_14)).child(header).children(body)
}

// ---------------------------------------------------------------- shell pieces (used by Root)

pub(super) fn sidebar(current: Page, bans: usize, running: bool, cx: &mut Context<super::Root>) -> impl IntoElement {
    let link = store(cx).read(cx).link.as_ref().map(|l| l.computer.clone());
    let remote = link.is_some();
    // Whose firewall these pages change.
    let computer = link.unwrap_or_else(super::computer_name);
    let nav = |page: Page, i: Icon, label: SharedString| {
        let active = page == current && (running || page == Page::Remote);
        // The marker sits on the window's edge side: right in RTL, left in LTR.
        let mark = div().absolute().top(px(10.)).h(px(16.)).w(px(3.)).rounded(px(2.)).when(active, |d| d.bg(th::signal()));
        let mark = if is_rtl() { mark.right(px(0.)) } else { mark.left(px(0.)) };
        tabbable(ring_border(row().id(SharedString::from(format!("nav-{page:?}")))))
            .relative()
            .w_full()
            .h(px(36.))
            .px(px(th::S_12))
            .gap(px(th::S_12))
            .items_center()
            .rounded(px(th::R_CTL))
            .text_size(px(th::FS_14))
            .cursor_pointer()
            .when(active, |d| d.bg(th::wash_strong()))
            .hover(|s| s.bg(th::wash()))
            .on_click(move |_, _, cx| go(page, None, cx))
            .child(mark)
            .child(icon(i, 18., th::ink()))
            .child(div().flex_1().when(is_rtl(), |d| d.flex().justify_end()).child(label))
            .when(page == Page::Bans && bans > 0, |d| d.child(small(bans.to_string())))
    };
    let mut items = col().w_full().gap(px(2.));
    for (heading, part) in super::nav_groups() {
        if !heading.is_empty() {
            items = items.child(row().w_full().px(px(th::S_12)).pt(px(th::S_12)).pb(px(th::S_4)).child(small(heading)));
        }
        items = items.children(part.into_iter().map(|(p, i, l)| nav(p, i, l)));
    }
    col()
        .w(px(216.))
        .h_full()
        .flex_none()
        .px(px(th::S_8))
        .pb(px(th::S_12))
        .child(
            col().w_full().px(px(th::S_12)).pt(px(th::S_8)).pb(px(th::S_16)).child(strong("RdpGuard")).child(small(computer)),
        )
        // Scrolls when the window is too short for every page.
        .child(div().id("nav").w_full().flex_1().min_h(px(0.)).overflow_y_scroll().child(items))
        .child(
            row()
                .items_center()
                .gap(px(th::S_12))
                .px(px(th::S_12))
                .pt(px(th::S_8))
                .child(icon(if running { Icon::Success } else { Icon::Error }, 18., if running { th::ok() } else { th::danger() }))
                .child(small(if running {
                    t("השירות פועל", "Service running")
                } else if remote {
                    t("החיבור לשרת נותק", "Disconnected from the server")
                } else {
                    t("השירות לא פועל", "Service not running")
                })),
        )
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
            .gap(px(th::S_12))
            .items_center()
            .px(px(th::S_16))
            .py(px(th::S_12))
            .rounded(px(th::R_POP))
            .bg(th::overlay())
            .border_1()
            .border_color(th::line_strong())
            .shadow_lg()
            .child(icon(tone_icon(tone), 20., tone_color(tone)))
            .child(para(toast.text.clone()).min_w(px(0.)).text_color(th::ink()))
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
    let veil = gpui::black();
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
                    .rounded(px(th::R_POP))
                    .bg(th::overlay())
                    .border_1()
                    .border_color(th::line_strong())
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .key_context("Dialog")
                    .on_action(|_: &DialogConfirm, window, cx| dialog_confirm(window, cx))
                    .on_action(|_: &DialogCancel, _, cx| dialog_cancel(cx))
                    .on_action(move |_: &FocusNext, window, cx| swap(window, cx))
                    .on_action(move |_: &FocusPrev, window, cx| swap2(window, cx))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p(px(th::S_24))
                            .flex()
                            .flex_col()
                            .gap(px(th::S_12))
                            .child(fill(div().text_size(px(th::FS_20)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(d.title.clone())))
                            .child(para(d.body.clone()).text_color(th::ink())),
                    )
                    // Buttons on their own strip, two equal halves, as in Windows' dialogs.
                    .child(
                        row()
                            .gap(px(th::S_8))
                            .p(px(th::S_24))
                            // The dialog's own rounding does not clip its children.
                            .rounded_b(px(th::R_POP))
                            .bg(th::ground())
                            .border_t_1()
                            .border_color(th::line())
                            .child(button("dlg-ok", d.ok_label.clone(), ok_variant).flex_1().track_focus(ok).on_click(|_, window, cx| dialog_confirm(window, cx)))
                            .child(button("dlg-cancel", t("ביטול", "Cancel"), Variant::Standard).flex_1().track_focus(cancel).on_click(|_, _, cx| dialog_cancel(cx))),
                    ),
                180,
                8.,
            )),
    )
}
