//! Notification-area icon: left click or "Show" restores the window, "Quit" exits.
//! Closing the window only hides it (see `on_window_should_close` in `ui::run`).

use super::{Root, t};
use gpui::{App, Global, Window, WindowHandle};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, SetForegroundWindow, ShowWindow};

/// Keeps the icon alive for the app's lifetime.
struct Tray(#[allow(dead_code)] TrayIcon);
impl Global for Tray {}

pub fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub fn hide(window: &Window) {
    if let Some(h) = hwnd(window) {
        // SAFETY: a live top-level window handle owned by this process.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

fn show(window: &Window) {
    if let Some(h) = hwnd(window) {
        // SAFETY: as above.
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn install(cx: &mut App, window: WindowHandle<Root>) {
    let show_item = MenuItem::new(t("הצג", "Show").to_string().replace(['\u{202B}', '\u{202C}'], ""), true, None);
    let quit_item = MenuItem::new(t("יציאה", "Quit").to_string().replace(['\u{202B}', '\u{202C}'], ""), true, None);
    let menu = Menu::new();
    let _ = menu.append(&show_item);
    let _ = menu.append(&quit_item);
    let mut builder = TrayIconBuilder::new().with_tooltip("RdpGuard").with_menu(Box::new(menu));
    // Icon resource 1 is embedded by build.rs (winresource).
    if let Ok(icon) = tray_icon::Icon::from_resource(1, None) {
        builder = builder.with_icon(icon);
    }
    match builder.build() {
        Ok(tray) => cx.set_global(Tray(tray)),
        Err(e) => {
            rdpguard_core::warn!("Tray icon unavailable: {e}");
            return;
        }
    }
    let (show_id, quit_id) = (show_item.id().clone(), quit_item.id().clone());

    // The tray crate delivers events on channels; drain them a few times a second on the UI thread.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let mut do_show = false;
            let mut do_quit = false;
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                do_show |= ev.id == show_id;
                do_quit |= ev.id == quit_id;
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                    do_show = true;
                }
            }
            if do_quit {
                cx.update(|cx| cx.quit());
                return;
            }
            if do_show {
                let _ = window.update(cx, |_, window, _| show(window));
            }
        }
    })
    .detach();
}
