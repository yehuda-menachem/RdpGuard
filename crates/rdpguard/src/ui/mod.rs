//! Native GPUI desktop UI. Looks like Windows 11's own Settings app (tokens in `theme`, pieces in `kit`).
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

mod access;
mod bans;
mod diag;
mod gate;
mod home;
mod lists;
mod logs;
mod rdp;
mod rdp_extras;
mod remote;
mod sessions;
mod settings;
mod telegram;
mod tray;

use kit::Icon;

use gpui::{
    AnyView, App, Bounds, Context, Div, Entity, FocusHandle, Global, MouseButton, NavigationDirection, SharedString, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{Settings, Status};
use rdpguard_core::remote::Conn;
use rdpguard_core::service::ServiceStatus;
use std::sync::Arc;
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
    Access,
    Lists,
    Sessions,
    Rdp,
    Bans,
    Settings,
    Diagnostics,
    Logs,
    Remote,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Ok,
    Error,
}

pub struct Toast {
    /// Unique per toast, so its enter/exit animation starts fresh.
    pub id: u64,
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
    /// The server every page works on; None = this computer. A lost connection stays here (not
    /// `alive`), so requests fail instead of quietly going to this computer.
    pub link: Option<Arc<Conn>>,
    /// Bumped by `switch_link`: replies from the previous computer are dropped.
    pub epoch: u64,
    /// Status reads in flight.
    pub refreshing: u32,
    pub page: Page,
    pub history: History,
    pub service: ServiceStatus,
    pub status: Option<Status>,
    /// Last Status request error (service unreachable, …).
    pub status_error: Option<SharedString>,
    pub settings: Option<Settings>,
    pub toasts: Vec<Toast>,
    pub dialog: Option<Dialog>,
    /// Bumped by every `confirm`, so a dialog opened from another dialog's OK is noticed as new.
    pub dialog_seq: u64,
    /// The installed service runs a different build than this exe (see `service::binary_outdated`).
    pub service_outdated: bool,
    /// An update of the service binary is in progress.
    pub updating: bool,
    /// Installed services of RdpGuard's predecessors (see `service::legacy_services`).
    pub legacy: Vec<String>,
}

/// The pages behind and ahead of the current one, for the mouse's side buttons.
#[derive(Default)]
pub struct History {
    back: Vec<Page>,
    forward: Vec<Page>,
}

impl History {
    /// Moving from `from` to `to` by a link or the sidebar.
    fn visit(&mut self, from: Page, to: Page) {
        if from != to {
            self.back.push(from);
            self.forward.clear();
        }
    }

    /// The page one step away from `current`, if there is one.
    fn step(&mut self, dir: NavigationDirection, current: Page) -> Option<Page> {
        let (from, to) = match dir {
            NavigationDirection::Back => (&mut self.back, &mut self.forward),
            NavigationDirection::Forward => (&mut self.forward, &mut self.back),
        };
        let page = from.pop()?;
        to.push(current);
        Some(page)
    }
}

/// A side button of the mouse. An open dialog is answered first, so it stays put.
fn navigate(dir: NavigationDirection, cx: &mut App) {
    store(cx).update(cx, |s, cx| {
        if s.dialog.is_none()
            && let Some(page) = s.history.step(dir, s.page)
        {
            kit::close_menu();
            kit::clear_spot();
            s.page = page;
            cx.notify();
        }
    });
}

impl Store {
    pub fn toast(&mut self, text: impl Into<SharedString>, kind: ToastKind, cx: &mut Context<Self>) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.toasts.push(Toast { id, text: text.into(), kind, until: Instant::now() + kit::TOAST_LIFETIME });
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
        s.dialog_seq += 1;
        cx.notify();
    });
}

/// Run one request on the background executor; `done` gets the reply on the UI thread.
/// `Response::Error` arrives as `Err`. The request goes to the computer that is current now; if that
/// changes before the reply, `done` never runs.
pub fn call(cx: &mut App, req: Request, done: impl FnOnce(Result<Response, String>, &mut App) + 'static) {
    let bg = cx.background_executor().clone();
    let cmd = errlog::cmd_name(&req);
    let (link, epoch) = { let s = store(cx).read(cx); (s.link.clone(), s.epoch) };
    cx.spawn(async move |cx| {
        let r = bg
            .spawn(async move {
                let r = if let Some(l) = link {
                    l.call(&req).map_err(|e| format!("{e:#}"))
                } else if demo::enabled() {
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
        cx.update(|cx| {
            if store(cx).read(cx).epoch == epoch {
                done(r, cx)
            }
        });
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

/// Point the whole UI at another computer (None = this one).
pub fn switch_link(link: Option<Arc<Conn>>, cx: &mut App) {
    store(cx).update(cx, |s, cx| {
        if let Some(old) = std::mem::replace(&mut s.link, link) {
            old.close();
        }
        s.epoch += 1;
        s.page = Page::Home;
        s.history = History::default();
        s.service = if s.link.is_some() { ServiceStatus::Running } else { ServiceStatus::NotInstalled };
        s.status = None;
        s.status_error = None;
        s.settings = None;
        s.dialog = None;
        s.service_outdated = false;
        s.legacy.clear();
        cx.notify();
    });
    load_settings(cx);
    check_service_binary(cx);
    refresh(cx);
}

/// `rdpguard.exe relay`: the server side of a remote connection.
pub fn relay() -> anyhow::Result<()> {
    if demo::enabled() {
        return rdpguard_core::remote::relay(std::io::stdin().lock(), std::io::stdout(), |json| {
            let r = demo::handle(serde_json::from_str(json)?).unwrap_or_else(Response::Error);
            Ok(serde_json::to_string(&r)?)
        });
    }
    rdpguard_core::remote::relay_stdio()
}

/// Off the UI thread: is the installed service binary this build, and is a legacy service installed?
pub fn check_service_binary(cx: &mut App) {
    // These are about services on this computer.
    if store(cx).read(cx).link.is_some() {
        return;
    }
    let epoch = store(cx).read(cx).epoch;
    if demo::enabled() {
        // RDPGUARD_DEMO_BANNERS=1 shows both service banners, for layout checks.
        if std::env::var_os("RDPGUARD_DEMO_BANNERS").is_some() {
            store(cx).update(cx, |s, _| {
                s.service_outdated = true;
                s.legacy = vec!["RdpWatcherService".into()];
            });
        }
        return;
    }
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let (outdated, legacy) = bg
            .spawn(async { (rdpguard_core::service::binary_outdated(), rdpguard_core::service::legacy_services()) })
            .await;
        cx.update(|cx| store(cx).update(cx, |s, cx| {
            if s.epoch != epoch {
                return;
            }
            s.service_outdated = outdated;
            s.legacy = legacy;
            cx.notify();
        }));
    })
    .detach();
}

/// Ask, then stop and delete the legacy services.
fn remove_legacy(cx: &mut App) {
    let names = store(cx).read(cx).legacy.clone();
    if names.is_empty() {
        return;
    }
    let list = names.join(", ");
    confirm(
        cx,
        t("להסיר את השירות הישן?", "Remove the old service?"),
        t(
            format!("השירות {list} ייעצר וימחק. הנתונים שלו ב-ProgramData יישארו. RdpGuard יחיל מחדש את מצב הגישה הנוכחי."),
            format!("{list} is stopped and deleted. Its data in ProgramData is kept. RdpGuard then re-applies the current access state."),
        ),
        t("הסר", "Remove"),
        true,
        move |_, cx| {
            let names = names.clone();
            let bg = cx.background_executor().clone();
            cx.spawn(async move |cx| {
                let r = bg
                    .spawn(async move {
                        names.iter().try_for_each(|n| rdpguard_core::service::remove_legacy(n)).map_err(|e| format!("{e:#}"))
                    })
                    .await;
                cx.update(|cx| {
                    match r {
                        Ok(()) => toast(cx, t("השירות הישן הוסר.", "The old service was removed."), ToastKind::Ok),
                        Err(e) => toast(cx, e, ToastKind::Error),
                    }
                    check_service_binary(cx);
                    refresh(cx);
                });
            })
            .detach();
        },
    );
}

/// Reinstall the service from this exe (stop, copy, reconfigure, start), then re-check.
fn update_service(cx: &mut App) {
    let st = store(cx);
    if st.read(cx).updating {
        return;
    }
    st.update(cx, |s, cx| {
        s.updating = true;
        cx.notify();
    });
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let r = bg.spawn(async { rdpguard_core::service::install().map_err(|e| format!("{e:#}")) }).await;
        cx.update(|cx| {
            store(cx).update(cx, |s, cx| {
                s.updating = false;
                cx.notify();
            });
            match r {
                Ok(()) => toast(cx, t("השירות עודכן לגרסה הזו.", "The service was updated to this build."), ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            check_service_binary(cx);
            refresh(cx);
        });
    })
    .detach();
}

/// Re-read service state + Status now (the poll loop also does it every second).
pub fn refresh(cx: &mut App) {
    let bg = cx.background_executor().clone();
    let (link, epoch) = store(cx).update(cx, |s, _| {
        s.refreshing += 1;
        (s.link.clone(), s.epoch)
    });
    cx.spawn(async move |cx| {
        let (service, status) = bg
            .spawn(async move {
                if let Some(l) = link {
                    let status = l.call(&Request::Status);
                    // A dead link shows the sign-in page, never this computer's data.
                    let service = if l.alive() { ServiceStatus::Running } else { ServiceStatus::Other("disconnected".into()) };
                    return (service, l.alive().then_some(status));
                }
                if demo::enabled() {
                    if std::env::var("RDPGUARD_DEMO_STATE").as_deref() == Ok("noservice") {
                        return (ServiceStatus::NotInstalled, None);
                    }
                    return (ServiceStatus::Running, Some(demo::handle(Request::Status).map_err(anyhow::Error::msg)));
                }
                let service = rdpguard_core::service::query();
                let status = (service == ServiceStatus::Running).then(|| rdpguard_core::ipc::call_ok(&Request::Status));
                (service, status)
            })
            .await;
        cx.update(|cx| {
            store(cx).update(cx, |s, cx| {
                s.refreshing -= 1;
                if s.epoch != epoch {
                    return;
                }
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
    access: Entity<access::Access>,
    lists: Entity<lists::Lists>,
    sessions: Entity<sessions::Sessions>,
    rdp: Entity<rdp::Rdp>,
    bans: Entity<bans::Bans>,
    settings: Entity<settings::SettingsPage>,
    diag: Entity<diag::Diag>,
    logs: Entity<logs::Logs>,
    remote: Entity<remote::Remote>,
    gate: Entity<gate::Gate>,
    /// `Store::epoch` the pages were built for.
    epoch: u64,
    /// The root's own focus (not a tab stop): where keyboard focus rests when no control has it, so
    /// Tab / Shift+Tab always have a dispatch path.
    focus: FocusHandle,
    /// Focus handles of the confirm dialog's buttons, and where focus was before it opened.
    dlg_ok: FocusHandle,
    dlg_cancel: FocusHandle,
    dialog_open: bool,
    dialog_seq: u64,
    focus_before_dialog: Option<FocusHandle>,
    /// Show every message strip, not only the most pressing one.
    bars_open: bool,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this, store, cx| {
            // Another computer: fresh pages, so nothing loaded from the last one can be shown or saved.
            let epoch = store.read(cx).epoch;
            if this.epoch != epoch {
                this.epoch = epoch;
                this.home = cx.new(home::Home::new);
                this.access = cx.new(access::Access::new);
                this.lists = cx.new(lists::Lists::new);
                this.sessions = cx.new(sessions::Sessions::new);
                this.rdp = cx.new(rdp::Rdp::new);
                this.bans = cx.new(bans::Bans::new);
                this.settings = cx.new(|cx| settings::SettingsPage::new(settings::Part::General, cx));
                this.diag = cx.new(diag::Diag::new);
                this.logs = cx.new(logs::Logs::new);
                this.remote = cx.new(remote::Remote::new);
            }
            cx.notify();
        })
        .detach();
        Root {
            home: cx.new(home::Home::new),
            access: cx.new(access::Access::new),
            lists: cx.new(lists::Lists::new),
            sessions: cx.new(sessions::Sessions::new),
            rdp: cx.new(rdp::Rdp::new),
            bans: cx.new(bans::Bans::new),
            settings: cx.new(|cx| settings::SettingsPage::new(settings::Part::General, cx)),
            diag: cx.new(diag::Diag::new),
            logs: cx.new(logs::Logs::new),
            remote: cx.new(remote::Remote::new),
            gate: cx.new(gate::Gate::new),
            epoch: 0,
            focus: cx.focus_handle(),
            dlg_ok: cx.focus_handle().tab_stop(true),
            dlg_cancel: cx.focus_handle().tab_stop(true),
            dialog_open: false,
            dialog_seq: 0,
            focus_before_dialog: None,
            bars_open: false,
            store,
        }
    }

    fn page_view(&self, page: Page) -> AnyView {
        match page {
            Page::Home => self.home.clone().into(),
            Page::Access => self.access.clone().into(),
            Page::Lists => self.lists.clone().into(),
            Page::Sessions => self.sessions.clone().into(),
            Page::Rdp => self.rdp.clone().into(),
            Page::Bans => self.bans.clone().into(),
            Page::Settings => self.settings.clone().into(),
            Page::Diagnostics => self.diag.clone().into(),
            Page::Logs => self.logs.clone().into(),
            Page::Remote => self.remote.clone().into(),
        }
    }
}

type NavItem = (Page, Icon, SharedString);

/// The sidebar: each part's heading (empty for the first) and pages. Page titles repeat these names.
pub fn nav_groups() -> [(SharedString, Vec<NavItem>); 4] {
    [
        (SharedString::default(), vec![(Page::Home, Icon::Home, t("סקירה", "Overview"))]),
        (
            t("גישה והגנה", "Access and protection"),
            vec![
                (Page::Access, Icon::Unlock, t("פתיחת גישה", "Open access")),
                (Page::Lists, Icon::List, t("כתובות מורשות", "Allowed addresses")),
                (Page::Bans, Icon::Block, t("חסימות", "Bans")),
            ],
        ),
        (
            t("השרת", "Server"),
            vec![(Page::Sessions, Icon::People, t("חיבורים", "Connections")), (Page::Rdp, Icon::Server, t("הגדרות RDP", "RDP settings"))],
        ),
        (
            t("התוכנה", "Program"),
            vec![
                (Page::Remote, Icon::Monitor, t("ניהול מרחוק", "Remote management")),
                (Page::Settings, Icon::Sliders, t("הגדרות", "Settings")),
                (Page::Diagnostics, Icon::Pulse, t("בדיקת תקינות", "Health check")),
                (Page::Logs, Icon::Page, t("יומנים", "Logs")),
            ],
        ),
    ]
}

/// This computer's name, as the sidebar shows it.
pub fn computer_name() -> String {
    if demo::enabled() { "HOME-SERVER".into() } else { std::env::var("COMPUTERNAME").unwrap_or_default() }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(h) = tray::hwnd(window) {
            theme::match_title_bar(h);
        }
        // Focus on nothing, or on a control that is gone (a removed row, the other page): rest on the root.
        // Checked first: it reads the last frame, where a just-focused dialog button is not drawn yet.
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        // A dialog that just opened takes focus on its safe choice (Cancel); closing it gives focus back.
        // A dialog chained from another one's OK (same open state, new seq) gets Cancel again too.
        let (open, seq) = { let s = self.store.read(cx); (s.dialog.is_some(), s.dialog_seq) };
        if open != self.dialog_open || (open && seq != self.dialog_seq) {
            if open && !self.dialog_open {
                self.focus_before_dialog = window.focused(cx);
            }
            if open {
                kit::close_menu();
                window.focus(&self.dlg_cancel, cx);
            } else if let Some(h) = self.focus_before_dialog.take() {
                window.focus(&h, cx);
            }
            self.dialog_open = open;
            self.dialog_seq = seq;
        }
        let s = self.store.read(cx);
        let running = s.service == ServiceStatus::Running;
        // A lost connection shows the sign-in page instead of the gate, which installs services here.
        let page = if !running && s.link.is_some() { Page::Remote } else { s.page };
        let link_bar = s.link.as_ref().filter(|l| l.alive()).map(|l| {
            let version = (l.version != rdpguard_core::VERSION).then(|| {
                t(
                    format!("בשרת מותקנת גרסה {}, וכאן {}. מומלץ לעדכן לאותה גרסה.", l.version, rdpguard_core::VERSION),
                    format!("The server runs version {}, this program is {}. Update them to the same version.", l.version, rdpguard_core::VERSION),
                )
            });
            kit::banner(
                    kit::Tone::Accent,
                    t(format!("שולטים עכשיו במחשב \u{202A}{}\u{202C}", l.computer), format!("You are controlling {}", l.computer)),
                    version,
                )
                .child(kit::button("link-end", t("חזור למחשב הזה", "Back to this computer"), kit::Variant::Standard).on_click(|_, _, cx| switch_link(None, cx)))
        });
        let bans = s.status.as_ref().map(|st| st.active_bans).unwrap_or(0);
        let toasts = kit::toasts(s);
        let dialog = kit::dialog(s, &self.dlg_ok, &self.dlg_cancel);
        let body: AnyView = if running || page == Page::Remote { self.page_view(page) } else { self.gate.clone().into() };
        let legacy_bar = (!s.legacy.is_empty()).then(|| {
            kit::banner(
                    kit::Tone::Bad,
                    t(
                        format!("שירות ישן מותקן: {}", s.legacy.join(", ")),
                        format!("An old service is installed: {}", s.legacy.join(", ")),
                    ),
                    Some(t(
                        "השירות של RdpWatcher משנה את אותם חוקי חומת אש של RDP ודורס את ההגדרות של RdpGuard. מומלץ להסיר אותו.",
                        "The RdpWatcher service rewrites the same RDP firewall rules and overrides RdpGuard. Removing it is recommended.",
                    )),
                )
                .child(kit::button("legacy-remove", t("הסר את השירות הישן", "Remove the old service"), kit::Variant::Standard).on_click(|_, _, cx| remove_legacy(cx)))
        });
        let pending_bar = s.status.as_ref().and_then(|st| st.rdp_pending_until).filter(|_| running).map(|until| {
            let at = until.with_timezone(&chrono::Local).format("%H:%M:%S").to_string();
            kit::banner(
                    kit::Tone::Warn,
                    t("שינוי בהגדרות ה-RDP ממתין לאישור", "An RDP settings change is waiting for confirmation"),
                    Some(t(
                        format!("אם לא תאשר עד {at}, ההגדרות הקודמות יחזרו אוטומטית. אשר רק אחרי שווידאת שאפשר להתחבר."),
                        format!("Unless you confirm by {at}, the previous settings come back on their own. Confirm only after checking you can connect."),
                    )),
                )
                .child(kit::button("rdp-confirm", t("אשר את השינוי", "Confirm the change"), kit::Variant::Standard).on_click(|_, _, cx| {
                    call(cx, Request::ConfirmRdpConfig, |r, cx| {
                        match r {
                            Ok(_) => toast(cx, t("ההגדרות נשמרו.", "Settings kept."), ToastKind::Ok),
                            Err(e) => toast(cx, e, ToastKind::Error),
                        }
                        refresh(cx);
                    });
                }))
        });
        let update_bar = (running && s.service_outdated).then(|| {
            let label = if s.updating { t("מעדכן…", "Updating…") } else { t("עדכן את השירות", "Update the service") };
            kit::banner(
                    kit::Tone::Warn,
                    t("השירות רץ בגרסה אחרת", "The service runs a different build"),
                    Some(t(
                        "קובץ השירות המותקן שונה מהתוכנה הזו. עדכן אותו כדי שהממשק והשירות יעבדו באותה גרסה. השירות ייעצר לכמה שניות.",
                        "The installed service binary differs from this program. Update it so the UI and the service run the same build. The service stops for a few seconds.",
                    )),
                )
                .child(
                    kit::row()
                        .flex_none()
                        .items_center()
                        .gap(px(theme::S_8))
                        .children(s.updating.then(|| kit::busy_dot("svc-update-busy", theme::signal())))
                        .child(kit::button("svc-update", label, kit::Variant::Standard).on_click(|_, _, cx| update_service(cx))),
                )
        });
        // Most pressing first: the confirmation runs out in minutes, the others can wait folded.
        let mut bars: Vec<Div> = [pending_bar, legacy_bar, update_bar].into_iter().flatten().collect();
        let hidden = bars.len().saturating_sub(1);
        if !self.bars_open {
            bars.truncate(1);
        }
        let fold = (hidden > 0).then(|| {
            let label = match (self.bars_open, hidden) {
                (true, _) => t("הצג פחות", "Show less"),
                (false, 1) => t("עוד הודעה אחת", "1 more message"),
                (false, n) => t(format!("עוד {n} הודעות"), format!("{n} more messages")),
            };
            kit::row().child(kit::button("bars-fold", label, kit::Variant::Subtle).on_click(cx.listener(|this, _, _, cx| {
                this.bars_open = !this.bars_open;
                cx.notify();
            })))
        });
        let strips: Vec<Div> = link_bar.into_iter().chain(bars).chain(fold).collect();
        let strips = (!strips.is_empty()).then(|| {
            div().px(px(theme::S_36)).pt(px(theme::S_16)).child(
                div().w_full().max_w(px(theme::PAGE_W)).mx_auto().flex().flex_col().gap(px(theme::S_4)).children(strips),
            )
        });
        div()
            .track_focus(&self.focus)
            // The mouse's side buttons act on release, as in browsers.
            .on_mouse_up(MouseButton::Navigate(NavigationDirection::Back), |_, _, cx| navigate(NavigationDirection::Back, cx))
            .on_mouse_up(MouseButton::Navigate(NavigationDirection::Forward), |_, _, cx| navigate(NavigationDirection::Forward, cx))
            .on_action(|_: &kit::FocusNext, window, cx| {
                kit::close_menu();
                kit::reveal_focus();
                window.focus_next(cx)
            })
            .on_action(|_: &kit::FocusPrev, window, cx| {
                kit::close_menu();
                kit::reveal_focus();
                window.focus_prev(cx)
            })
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
                            .min_w(px(0.))
                            .h_full()
                            // The page fills to the window's edges; one rounded corner where it meets the
                            // title bar and the sidebar.
                            .when(is_rtl(), |d| d.rounded_tr(px(theme::R_POP)).border_r_1())
                            .when(!is_rtl(), |d| d.rounded_tl(px(theme::R_POP)).border_l_1())
                            .bg(theme::ground())
                            .border_t_1()
                            .border_color(theme::line())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .children(strips)
                            // A new page (or the gate) eases in, so the switch reads as a switch.
                            .child(kit::enter(
                                SharedString::from(format!("page-{page:?}-{running}")),
                                div().flex_1().min_h(px(0.)).child(body),
                                180,
                                6.,
                            )),
                    ),
            )
            .children(toasts)
            .children(dialog)
    }
}

// ---------------------------------------------------------------- entry

pub fn run() {
    // Demo windows (screenshots) may run next to the real one.
    let show_request = if demo::enabled() {
        None
    } else {
        match tray::claim_instance() {
            tray::Instance::First(event) => event,
            tray::Instance::AlreadyRunning => return,
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
        // RDPGUARD_PAGE=access|lists|sessions|rdp|bans|settings|diag|logs|remote opens that page first (dev screenshots).
        let first_page = match std::env::var("RDPGUARD_PAGE").unwrap_or_default().as_str() {
            "access" => Page::Access,
            "lists" => Page::Lists,
            "sessions" => Page::Sessions,
            "rdp" => Page::Rdp,
            "bans" => Page::Bans,
            "settings" => Page::Settings,
            "diag" => Page::Diagnostics,
            "logs" => Page::Logs,
            "remote" => Page::Remote,
            _ => Page::Home,
        };
        let store = cx.new(|_| Store {
            link: None,
            epoch: 0,
            refreshing: 0,
            page: first_page,
            history: History::default(),
            service: ServiceStatus::NotInstalled,
            status: None,
            status_error: None,
            settings: None,
            toasts: Vec::new(),
            dialog: None,
            dialog_seq: 0,
            service_outdated: false,
            updating: false,
            legacy: Vec::new(),
        });
        cx.set_global(StoreHandle(store));
        text_input::bind_keys(cx);
        kit::bind_keys(cx);
        theme::follow_system();

        let bounds = Bounds::centered(None, size(px(1040.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(860.), px(560.))),
                    titlebar: Some(TitlebarOptions { title: Some("RdpGuard".into()), ..Default::default() }),
                    window_background: WindowBackgroundAppearance::Opaque,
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

        tray::install(cx, window, show_request);
        load_settings(cx);
        check_service_binary(cx);

        // Poll loop: service state + Status every second.
        cx.spawn(async move |cx| {
            loop {
                // Over a slow link, wait for the last answer instead of piling up requests.
                cx.update(|cx| {
                    if self::store(cx).read(cx).refreshing == 0 {
                        refresh(cx);
                    } else {
                        // Still drop expired toasts.
                        self::store(cx).update(cx, |s, cx| {
                            let now = Instant::now();
                            s.toasts.retain(|t| t.until > now);
                            cx.notify();
                        });
                    }
                });
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use NavigationDirection::{Back, Forward};

    #[test]
    fn side_buttons_walk_the_visited_pages() {
        let mut h = History::default();
        assert_eq!(h.step(Back, Page::Home), None);
        h.visit(Page::Home, Page::Rdp);
        h.visit(Page::Rdp, Page::Rdp); // the same page again is not a step
        h.visit(Page::Rdp, Page::Logs);
        assert_eq!(h.step(Back, Page::Logs), Some(Page::Rdp));
        assert_eq!(h.step(Back, Page::Rdp), Some(Page::Home));
        assert_eq!(h.step(Back, Page::Home), None);
        assert_eq!(h.step(Forward, Page::Home), Some(Page::Rdp));
        h.visit(Page::Rdp, Page::Bans); // a new way drops the pages ahead
        assert_eq!(h.step(Forward, Page::Bans), None);
        assert_eq!(h.step(Back, Page::Bans), Some(Page::Rdp));
    }
}
