//! Native GPUI desktop UI. Design language after Arke (tokens in `theme`), our own code.
//!
//! - `Store` (one global entity) holds what every screen shares: service state, the last Status,
//!   Settings, language, toasts and the open dialog. Screens observe it.
//! - `call` runs one pipe request on the background executor and hands the reply back on the UI thread.
//! - RTL: in Hebrew every row is mirrored (`kit::row`) and every label is wrapped in an RTL embedding
//!   (`t`), because GPUI lays text out with a left-to-right base direction.

mod demo;
mod errlog;
pub mod kit;
pub mod text_input;
pub mod theme;

mod bans;
mod diag;
mod gate;
mod home;
mod lists;
mod logs;
mod sessions;
mod settings;
mod tray;

use gpui::{
    AnyView, App, Bounds, Context, Entity, Global, SharedString, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{Settings, Status};
use rdpguard_core::service::ServiceStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- language / direction

static HEBREW: AtomicBool = AtomicBool::new(true);

pub fn is_rtl() -> bool {
    HEBREW.load(Ordering::Relaxed)
}

fn set_hebrew(he: bool) {
    HEBREW.store(he, Ordering::Relaxed);
}

/// A UI string in the current language. Hebrew is wrapped in RLE…PDF so mixed text orders right.
pub fn t(he: impl AsRef<str>, en: impl AsRef<str>) -> SharedString {
    if is_rtl() { format!("\u{202B}{}\u{202C}", he.as_ref()).into() } else { en.as_ref().to_string().into() }
}

// ---------------------------------------------------------------- shared state

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Lists,
    Sessions,
    Bans,
    Settings,
    Diagnostics,
    Logs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Ok,
    Error,
}

pub struct Toast {
    pub text: SharedString,
    pub kind: ToastKind,
    pub until: Instant,
}

type OnOk = Box<dyn Fn(&mut Window, &mut App)>;

/// A confirmation dialog. `on_ok` runs on the UI thread when the user confirms.
pub struct Dialog {
    pub title: SharedString,
    pub body: SharedString,
    pub ok_label: SharedString,
    pub danger: bool,
    pub on_ok: OnOk,
}

pub struct Store {
    pub page: Page,
    pub service: ServiceStatus,
    pub status: Option<Status>,
    /// Last Status request error (service unreachable, …).
    pub status_error: Option<SharedString>,
    pub settings: Option<Settings>,
    pub toasts: Vec<Toast>,
    pub dialog: Option<Dialog>,
}

impl Store {
    pub fn toast(&mut self, text: impl Into<SharedString>, kind: ToastKind, cx: &mut Context<Self>) {
        self.toasts.push(Toast { text: text.into(), kind, until: Instant::now() + Duration::from_secs(4) });
        cx.notify();
    }
}

struct StoreHandle(Entity<Store>);
impl Global for StoreHandle {}

pub fn store(cx: &App) -> Entity<Store> {
    cx.global::<StoreHandle>().0.clone()
}

pub fn toast(cx: &mut App, text: impl Into<SharedString>, kind: ToastKind) {
    let text = text.into();
    store(cx).update(cx, |s, cx| s.toast(text, kind, cx));
}

pub fn confirm(
    cx: &mut App,
    title: SharedString,
    body: SharedString,
    ok_label: SharedString,
    danger: bool,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    store(cx).update(cx, |s, cx| {
        s.dialog = Some(Dialog { title, body, ok_label, danger, on_ok: Box::new(on_ok) });
        cx.notify();
    });
}

/// Run one request on the background executor; `done` gets the reply on the UI thread.
/// `Response::Error` arrives as `Err`.
pub fn call(cx: &mut App, req: Request, done: impl FnOnce(Result<Response, String>, &mut App) + 'static) {
    let bg = cx.background_executor().clone();
    let cmd = errlog::cmd_name(&req);
    cx.spawn(async move |cx| {
        let r = bg
            .spawn(async move {
                let r = if demo::enabled() {
                    demo::handle(req)
                } else {
                    rdpguard_core::ipc::call_ok(&req).map_err(|e| format!("{e:#}"))
                };
                if let Err(e) = &r {
                    errlog::record(&cmd, e); // file append stays off the UI thread
                }
                r
            })
            .await;
        cx.update(|cx| done(r, cx));
    })
    .detach();
}

/// `call` for fire-and-forget actions: toast `ok_text` on success, the error otherwise, then refresh.
pub fn act(cx: &mut App, req: Request, ok_text: SharedString) {
    call(cx, req, move |r, cx| {
        match r {
            Ok(_) => toast(cx, ok_text, ToastKind::Ok),
            Err(e) => toast(cx, e, ToastKind::Error),
        }
        refresh(cx);
    });
}

/// Re-read service state + Status now (the poll loop also does it every second).
pub fn refresh(cx: &mut App) {
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let (service, status) = bg
            .spawn(async move {
                if demo::enabled() {
                    return (ServiceStatus::Running, Some(demo::handle(Request::Status).map_err(anyhow::Error::msg)));
                }
                let service = rdpguard_core::service::query();
                let status = (service == ServiceStatus::Running).then(|| rdpguard_core::ipc::call_ok(&Request::Status));
                (service, status)
            })
            .await;
        cx.update(|cx| {
            store(cx).update(cx, |s, cx| {
                s.service = service;
                match status {
                    Some(Ok(Response::Status(st))) => {
                        s.status = Some(st);
                        s.status_error = None;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => s.status_error = Some(format!("{e:#}").into()),
                    None => s.status = None,
                }
                let now = Instant::now();
                s.toasts.retain(|t| t.until > now);
                cx.notify();
            })
        });
    })
    .detach();
}

/// Reload Settings into the store (language follows it).
pub fn load_settings(cx: &mut App) {
    call(cx, Request::GetSettings, |r, cx| {
        if let Ok(Response::Settings(s)) = r {
            let he = s.language != "en";
            let changed = he != is_rtl();
            set_hebrew(he);
            store(cx).update(cx, |st, cx| {
                st.settings = Some(s);
                cx.notify();
            });
            if changed {
                cx.refresh_windows();
            }
        }
    });
}

// ---------------------------------------------------------------- root view

struct Root {
    store: Entity<Store>,
    home: Entity<home::Home>,
    lists: Entity<lists::Lists>,
    sessions: Entity<sessions::Sessions>,
    bans: Entity<bans::Bans>,
    settings: Entity<settings::SettingsPage>,
    diag: Entity<diag::Diag>,
    logs: Entity<logs::Logs>,
    gate: Entity<gate::Gate>,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Root {
            home: cx.new(home::Home::new),
            lists: cx.new(lists::Lists::new),
            sessions: cx.new(sessions::Sessions::new),
            bans: cx.new(bans::Bans::new),
            settings: cx.new(settings::SettingsPage::new),
            diag: cx.new(diag::Diag::new),
            logs: cx.new(logs::Logs::new),
            gate: cx.new(gate::Gate::new),
            store,
        }
    }

    fn page_view(&self, page: Page) -> AnyView {
        match page {
            Page::Home => self.home.clone().into(),
            Page::Lists => self.lists.clone().into(),
            Page::Sessions => self.sessions.clone().into(),
            Page::Bans => self.bans.clone().into(),
            Page::Settings => self.settings.clone().into(),
            Page::Diagnostics => self.diag.clone().into(),
            Page::Logs => self.logs.clone().into(),
        }
    }
}

pub fn nav_items() -> [(Page, SharedString); 7] {
    [
        (Page::Home, t("ראשי", "Home")),
        (Page::Lists, t("רשימות", "Lists")),
        (Page::Sessions, t("סשנים", "Sessions")),
        (Page::Bans, t("חסימות", "Bans")),
        (Page::Settings, t("הגדרות", "Settings")),
        (Page::Diagnostics, t("דיאגנוסטיקה", "Diagnostics")),
        (Page::Logs, t("יומנים", "Logs")),
    ]
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let running = s.service == ServiceStatus::Running;
        let page = s.page;
        let bans = s.status.as_ref().map(|st| st.active_bans).unwrap_or(0);
        let toasts = kit::toasts(s);
        let dialog = kit::dialog(s);
        let body: AnyView = if running { self.page_view(page) } else { self.gate.clone().into() };
        div()
            .size_full()
            .relative()
            .bg(theme::frame())
            .font_family(theme::UI_FONT)
            .text_color(theme::ink())
            .child(
                kit::row()
                    .size_full()
                    .child(kit::sidebar(page, bans, running, cx))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .m(px(theme::S_8))
                            .when(is_rtl(), |d| d.ml(px(theme::S_8)).mr(px(0.)))
                            .when(!is_rtl(), |d| d.mr(px(theme::S_8)).ml(px(0.)))
                            .rounded(px(theme::R_12))
                            .bg(theme::ground())
                            .border_1()
                            .border_color(theme::line())
                            .overflow_hidden()
                            .child(body),
                    ),
            )
            .children(toasts)
            .children(dialog)
    }
}

// ---------------------------------------------------------------- entry

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        // RDPGUARD_PAGE=lists|sessions|bans|settings|diag|logs opens that page first (dev screenshots).
        let first_page = match std::env::var("RDPGUARD_PAGE").unwrap_or_default().as_str() {
            "lists" => Page::Lists,
            "sessions" => Page::Sessions,
            "bans" => Page::Bans,
            "settings" => Page::Settings,
            "diag" => Page::Diagnostics,
            "logs" => Page::Logs,
            _ => Page::Home,
        };
        let store = cx.new(|_| Store {
            page: first_page,
            service: ServiceStatus::NotInstalled,
            status: None,
            status_error: None,
            settings: None,
            toasts: Vec::new(),
            dialog: None,
        });
        cx.set_global(StoreHandle(store));
        text_input::bind_keys(cx);
        theme::follow_system();

        let bounds = Bounds::centered(None, size(px(1040.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(860.), px(560.))),
                    titlebar: Some(TitlebarOptions { title: Some("RdpGuard".into()), ..Default::default() }),
                    window_background: WindowBackgroundAppearance::MicaBackdrop,
                    ..Default::default()
                },
                |window, cx| {
                    // Closing the window hides it to the tray; Quit lives in the tray menu.
                    window.on_window_should_close(cx, |window, _cx| {
                        tray::hide(window);
                        false
                    });
                    cx.new(Root::new)
                },
            )
            .expect("open the main window");

        tray::install(cx, window);
        load_settings(cx);

        // Poll loop: service state + Status every second.
        cx.spawn(async move |cx| {
            loop {
                cx.update(refresh);
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
        cx.activate(true);
    });
}
