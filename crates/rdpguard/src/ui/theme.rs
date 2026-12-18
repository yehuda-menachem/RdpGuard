//! Design tokens after Arke's design language's design language (values only; our own code).
//! Two layers: a raw palette per theme, and semantic helpers the UI uses exclusively —
//! text, lines and washes are the ink color at an opacity.

use gpui::{Hsla, Rgba};
use std::sync::atomic::{AtomicBool, Ordering};

struct Palette {
    ground: u32,
    surface: u32,
    overlay: u32,
    ink: u32,
    signal: u32,
    danger: u32,
    ok: u32,
    warn: u32,
    veil: u32,
    on_signal: u32,
    a_muted: f32,
    a_subtle: f32,
    a_line: f32,
    a_line_strong: f32,
    a_wash: f32,
    a_wash_strong: f32,
    a_signal_wash: f32,
}

const LIGHT: Palette = Palette {
    ground: 0xf3f3f3,
    surface: 0xfbfbfb,
    overlay: 0xffffff,
    ink: 0x1b1b1b,
    signal: 0xc2410c,
    danger: 0xc4314b,
    ok: 0x107c10,
    warn: 0x875000,
    veil: 0x141414,
    on_signal: 0xffffff,
    a_muted: 0.78,
    a_subtle: 0.63,
    a_line: 0.10,
    a_line_strong: 0.22,
    a_wash: 0.045,
    a_wash_strong: 0.08,
    a_signal_wash: 0.12,
};

const DARK: Palette = Palette {
    ground: 0x101012,
    surface: 0x18191b,
    overlay: 0x222326,
    ink: 0xcdd0d5,
    signal: 0xfb923c,
    danger: 0xf07a8c,
    ok: 0x6ccb5f,
    warn: 0xf2c661,
    veil: 0x000000,
    on_signal: 0x1a0f0a,
    a_muted: 0.77,
    a_subtle: 0.58,
    a_line: 0.08,
    a_line_strong: 0.16,
    a_wash: 0.045,
    a_wash_strong: 0.08,
    a_signal_wash: 0.10,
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
/// Window frame (sidebar area) under the content. Dark: transparent so Mica shows through.
/// Light: opaque, because Mica follows the *system* theme and may be dark under light content.
/// Without Mica (Windows 10, Server 2022 = build 20348) a transparent frame shows nothing behind it,
/// so dark falls back to an opaque tone close to dark Mica.
pub fn frame() -> Hsla {
    match (is_dark(), mica_supported()) {
        (true, true) => gpui::transparent_black(),
        (true, false) => rgb(0x1c1c1f).into(),
        (false, _) => rgb(0xe8e8e8).into(),
    }
}

/// The DWM system backdrop (Mica) exists from build 22621; GPUI skips it below that.
pub fn mica_supported() -> bool {
    static MICA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // RDPGUARD_NO_MICA=1 previews the fallback on a machine that has Mica.
    *MICA.get_or_init(|| std::env::var_os("RDPGUARD_NO_MICA").is_none() && windows_build().is_some_and(|b| b >= 22621))
}

fn windows_build() -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut buf = [0u16; 16];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: static NUL-terminated key/value names; buf/size describe a live local buffer.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().parse().ok()
}
pub fn ground() -> Hsla {
    rgb(p().ground).into()
}
pub fn surface() -> Hsla {
    rgb(p().surface).into()
}
pub fn overlay() -> Hsla {
    rgb(p().overlay).into()
}

// ---- text ----
pub fn ink() -> Hsla {
    rgb(p().ink).into()
}
pub fn muted() -> Hsla {
    alpha(p().ink, p().a_muted)
}
pub fn subtle() -> Hsla {
    alpha(p().ink, p().a_subtle)
}

// ---- lines & washes ----
pub fn line() -> Hsla {
    alpha(p().ink, p().a_line)
}
pub fn line_strong() -> Hsla {
    alpha(p().ink, p().a_line_strong)
}
pub fn wash() -> Hsla {
    alpha(p().ink, p().a_wash)
}
pub fn wash_strong() -> Hsla {
    alpha(p().ink, p().a_wash_strong)
}

// ---- signal (accent) & states ----
pub fn signal() -> Hsla {
    rgb(p().signal).into()
}
pub fn signal_wash() -> Hsla {
    alpha(p().signal, p().a_signal_wash)
}
pub fn on_signal() -> Hsla {
    rgb(p().on_signal).into()
}
pub fn danger() -> Hsla {
    rgb(p().danger).into()
}
/// A fill one step toward the ink (lighter on dark, darker on light): hover/press of filled buttons.
pub fn step(c: Hsla, amount: f32) -> Hsla {
    let mut c = c;
    c.l = if is_dark() { (c.l + amount).min(1.) } else { (c.l - amount).max(0.) };
    c
}
/// `c` at opacity `a` (tinted washes and hairlines of a state color).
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
pub fn veil() -> Hsla {
    rgb(p().veil).into()
}

// ---- scales ----
pub const S_4: f32 = 4.;
pub const S_8: f32 = 8.;
pub const S_12: f32 = 12.;
pub const S_16: f32 = 16.;
pub const S_20: f32 = 20.;
pub const S_24: f32 = 24.;
pub const S_32: f32 = 32.;
/// Controls up to 24 px, badges.
pub const R_4: f32 = 4.;
/// Buttons, text boxes, rows, cards.
pub const R_8: f32 = 8.;
/// Floating surfaces: menus, dialogs, toasts.
pub const R_12: f32 = 12.;
pub const FS_12: f32 = 12.;
pub const FS_14: f32 = 14.;
pub const FS_16: f32 = 16.;
pub const FS_20: f32 = 20.;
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
