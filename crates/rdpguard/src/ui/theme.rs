//! Design tokens. The look is Windows 11's own Settings app: a quiet page, flat cards with a
//! hairline, one accent. Values only live here; screens use the semantic helpers.
//! Color rule: the accent means "you can act here", green/amber/red mean a state, nothing else is colored.

use gpui::{Hsla, Rgba};
use std::sync::atomic::{AtomicBool, Ordering};

struct Palette {
    /// Window frame: title bar and sidebar.
    frame: u32,
    /// The page.
    ground: u32,
    /// Cards on the page.
    surface: u32,
    /// Menus, dialogs, toasts.
    overlay: u32,
    ink: u32,
    /// Secondary text: descriptions, units.
    muted: u32,
    /// Placeholders, table headers, "off" marks.
    subtle: u32,
    line: u32,
    /// Control outlines.
    line_strong: u32,
    signal: u32,
    on_signal: u32,
    danger: u32,
    on_danger: u32,
    ok: u32,
    warn: u32,
}

const LIGHT: Palette = Palette {
    frame: 0xeef1f5,
    ground: 0xf7f9fb,
    surface: 0xffffff,
    overlay: 0xffffff,
    ink: 0x1a1c1f,
    muted: 0x575d65,
    subtle: 0x666d76,
    line: 0xe1e5ea,
    line_strong: 0xc3cad3,
    signal: 0x0a5fb4,
    on_signal: 0xffffff,
    danger: 0xb3261e,
    on_danger: 0xffffff,
    ok: 0x0f7a3d,
    warn: 0x8a5200,
};

const DARK: Palette = Palette {
    frame: 0x1d2126,
    ground: 0x252a30,
    surface: 0x2d333a,
    overlay: 0x343b43,
    ink: 0xf3f5f7,
    muted: 0xb4bcc6,
    subtle: 0xa3acb7,
    line: 0x3b424b,
    line_strong: 0x56606c,
    signal: 0x6cb8ff,
    on_signal: 0x06233d,
    danger: 0xff9a92,
    on_danger: 0x3d0a06,
    ok: 0x6fd598,
    warn: 0xf2c661,
};

static DARK_MODE: AtomicBool = AtomicBool::new(true);

pub fn set_dark(dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
}
pub fn is_dark() -> bool {
    DARK_MODE.load(Ordering::Relaxed)
}
fn p() -> &'static Palette {
    if is_dark() { &DARK } else { &LIGHT }
}

fn rgb(v: u32) -> Rgba {
    gpui::rgb(v)
}
fn alpha(v: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(v).into();
    c.a = a;
    c
}

// ---- surfaces ----
/// Window frame (title bar and sidebar) around the page. A flat color rather than Mica: Mica takes on
/// the wallpaper's hue, and brown or pink beside the page's cool grays looks like a mistake.
pub fn frame() -> Hsla {
    rgb(p().frame).into()
}

/// Paint the native title bar in the app's theme, which may differ from the system's, and in the
/// frame's color so the two read as one piece. Before Windows 11 only the light/dark part takes effect.
/// Cheap and idempotent; called on every render because GPUI resets it when the system theme changes.
pub fn match_title_bar(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    let dark = is_dark() as u32;
    let color = p().frame.swap_bytes() >> 8; // 0xRRGGBB to COLORREF's 0xBBGGRR
    for (attribute, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, dark), (DWMWA_CAPTION_COLOR, color)] {
        // SAFETY: a live window of this process and a 4-byte value that outlives the call.
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, attribute, (&value as *const u32).cast(), size_of::<u32>() as u32);
        }
    }
}

pub fn ground() -> Hsla {
    rgb(p().ground).into()
}
pub fn surface() -> Hsla {
    rgb(p().surface).into()
}
/// A card or outlined button under the pointer.
pub fn surface_hover() -> Hsla {
    rgb(if is_dark() { 0x353c44 } else { 0xf3f6f9 }).into()
}
pub fn overlay() -> Hsla {
    rgb(p().overlay).into()
}

// ---- text ----
pub fn ink() -> Hsla {
    rgb(p().ink).into()
}
pub fn muted() -> Hsla {
    rgb(p().muted).into()
}
pub fn subtle() -> Hsla {
    rgb(p().subtle).into()
}

// ---- lines & washes ----
pub fn line() -> Hsla {
    rgb(p().line).into()
}
pub fn line_strong() -> Hsla {
    rgb(p().line_strong).into()
}
/// Hover fill.
pub fn wash() -> Hsla {
    alpha(p().ink, 0.05)
}
/// Selected / pressed fill.
pub fn wash_strong() -> Hsla {
    alpha(p().ink, 0.09)
}

// ---- signal (accent) & states ----
pub fn signal() -> Hsla {
    rgb(p().signal).into()
}
pub fn on_signal() -> Hsla {
    rgb(p().on_signal).into()
}
pub fn danger() -> Hsla {
    rgb(p().danger).into()
}
pub fn on_danger() -> Hsla {
    rgb(p().on_danger).into()
}
/// A fill one step toward the ink (lighter on dark, darker on light): hover/press of filled buttons.
pub fn step(c: Hsla, amount: f32) -> Hsla {
    let mut c = c;
    c.l = if is_dark() { (c.l + amount).min(1.) } else { (c.l - amount).max(0.) };
    c
}
/// `c` at opacity `a` (tinted washes and hairlines of a state color).
/// Quiet fill behind a state: its hue, clean rather than a grayed-out copy of the text color.
pub fn tone_fill(c: Hsla) -> Hsla {
    if is_dark() { tint(c, 0.14) } else { gpui::hsla(c.h, 0.9, 0.5, 0.12) }
}
pub fn tint(c: Hsla, a: f32) -> Hsla {
    let mut c = c;
    c.a = a;
    c
}
pub fn ok() -> Hsla {
    rgb(p().ok).into()
}
pub fn warn() -> Hsla {
    rgb(p().warn).into()
}

// ---- scales ----
pub const S_4: f32 = 4.;
pub const S_8: f32 = 8.;
pub const S_12: f32 = 12.;
pub const S_16: f32 = 16.;
pub const S_20: f32 = 20.;
pub const S_24: f32 = 24.;
pub const S_36: f32 = 36.;
/// Buttons, text boxes, rows, cards.
pub const R_CTL: f32 = 5.;
/// Floating surfaces: menus, dialogs, toasts.
pub const R_POP: f32 = 8.;
/// Windows' type ramp: caption, body, subtitle, title. Weight (regular / semibold) does the rest.
pub const FS_12: f32 = 12.;
pub const FS_14: f32 = 14.;
pub const FS_20: f32 = 20.;
pub const FS_28: f32 = 28.;
/// Widest a page's content gets; beyond it the label and its control lose each other.
pub const PAGE_W: f32 = 960.;
pub const UI_FONT: &str = "Segoe UI Variable Text";
pub const MONO_FONT: &str = "Cascadia Mono";

/// Start in the Windows app theme (Settings → Personalization → Colors → app mode).
pub fn follow_system() {
    // RDPGUARD_THEME=light|dark overrides (dev screenshots).
    match std::env::var("RDPGUARD_THEME").as_deref() {
        Ok("light") => return set_dark(false),
        Ok("dark") => return set_dark(true),
        _ => {}
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut light = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: valid key/value names and an out buffer of the stated size.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light as *mut u32).cast()),
            Some(&mut len),
        )
    }
    .is_ok();
    set_dark(!(ok && light == 1));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(v: u32) -> f32 {
        let c = |s: u32| {
            let x = (v >> s & 0xff) as f32 / 255.;
            if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
    }
    fn ratio(a: u32, b: u32) -> f32 {
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// WCAG AA: every text color on every surface it is drawn on.
    #[test]
    fn text_is_readable_in_both_themes() {
        for (name, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for bg in [p.frame, p.ground, p.surface, p.overlay] {
                for fg in [p.ink, p.muted, p.subtle, p.signal, p.danger, p.ok, p.warn] {
                    assert!(ratio(fg, bg) >= 4.5, "{name}: {fg:06x} on {bg:06x} = {:.2}", ratio(fg, bg));
                }
            }
            assert!(ratio(p.on_signal, p.signal) >= 4.5 && ratio(p.on_danger, p.danger) >= 4.5, "{name}: button labels");
        }
    }
}
