//! Remote management: the sign-in form for another computer, the live connection, the switch that lets
//! other computers on the home network control this one, and the Telegram bot (`telegram`). Works without the service on this computer.

use super::kit::{self, Icon, Tone, Variant, ltr, row};
use super::telegram::TelegramPanel;
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, call, confirm, demo, store, switch_link, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, KeyDownEvent, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::remote::{self, Conn, HostKey, Target, Trust};
use rdpguard_core::service::ServiceStatus;
use rdpguard_core::sshd::RemoteAccessView;
use std::sync::Arc;

pub struct Remote {
    store: Entity<Store>,
    host: Entity<TextInput>,
    user: Entity<TextInput>,
    password: Entity<TextInput>,
    connecting: bool,
    error: Option<SharedString>,
    /// This page's computer as a server; None until the service answers.
    access: Option<RemoteAccessView>,
    access_error: Option<SharedString>,
    access_busy: bool,
    was_visible: bool,
    telegram: Entity<TelegramPanel>,
}

/// The common ssh failures in plain words; anything else as ssh said it.
fn explain(e: &str) -> SharedString {
    if e.contains("Permission denied") {
        t("שם המשתמש או הסיסמה שגויים, או שהשרת לא מאפשר כניסה בסיסמה.", "Wrong user name or password, or the server does not allow password sign-in.")
    } else if e.contains("requires elevation") || e.contains("Access is denied") {
        t("למשתמש הזה אין הרשאות מנהל בשרת.", "This user is not an administrator on the server.")
    } else if e.contains("cannot find the path") || (e.contains("rdpguard.exe") && e.contains("not recognized")) {
        // cmd names the file only when its folder exists.
        t("RdpGuard לא מותקן בשרת, או שהשירות שלו לא הותקן.", "RdpGuard is not installed on the server, or its service is not installed.")
    } else if e.contains("No SSH server answered") {
        t("אין תשובה מהכתובת הזו. בדוק את הכתובת, ושהניהול מרחוק מופעל בשרת.", "No answer from this address. Check it, and that remote management is on at the server.")
    } else if e.contains("unknown command") {
        t("גרסת RdpGuard בשרת ישנה מדי. עדכן אותה שם.", "RdpGuard on the server is too old. Update it there.")
    } else {
        e.to_string().into()
    }
}

/// Demo mode talks to a relay process with sample data, through the real connection code.
fn open(target: &Target, password: &str) -> anyhow::Result<Conn> {
    if demo::enabled() {
        let mut c = std::process::Command::new(std::env::current_exe()?);
        c.arg(remote::RELAY_ARG);
        return remote::start(c, target.clone());
    }
    remote::connect(target, password)
}

impl Remote {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this, _, cx| {
            let st = this.store.read(cx);
            let visible = st.page == Page::Remote && st.service == ServiceStatus::Running;
            if visible && !this.was_visible {
                this.load_access(cx);
            }
            this.was_visible = visible;
            cx.notify();
        })
        .detach();
        let last = store.read(cx).link.as_ref().map(|l| l.target.clone()).or_else(remote::last_target);
        let mut input = |placeholder: &str, text: String, masked: bool| {
            let i = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                i.set_ltr(true);
                i.set_masked(masked);
                i.set_text(text, cx);
                i
            });
            cx.observe(&i, |_, _, cx| cx.notify()).detach();
            i
        };
        let host = input("192.168.1.10", last.as_ref().map(Target::address).unwrap_or_default(), false);
        let user = input("Administrator", last.map(|t| t.user).unwrap_or_default(), false);
        let password = input("", String::new(), true);
        Remote {
            store,
            host,
            user,
            password,
            connecting: false,
            error: None,
            access: None,
            access_error: None,
            access_busy: false,
            was_visible: false,
            telegram: cx.new(TelegramPanel::new),
        }
    }

    // ---------------------------------------------------------------- connecting

    /// Step 1: who is this server? Step 2, `sign_in`, sends the password only to a trusted key.
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.connecting {
            return;
        }
        let target = match Target::parse(self.host.read(cx).text(), self.user.read(cx).text()) {
            Ok(t) => t,
            Err(_) => {
                self.error = Some(t("מלא כתובת או שם מחשב, ושם משתמש.", "Fill in a computer name or address, and a user name."));
                cx.notify();
                return;
            }
        };
        self.connecting = true;
        self.error = None;
        cx.notify();
        if demo::enabled() {
            self.sign_in(target, None, cx);
            return;
        }
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let tgt = target.clone();
            let key = bg.spawn(async move { remote::host_key(&tgt) }).await;
            let _ = this.update(cx, |this, cx| match key {
                Err(e) => this.fail(&format!("{e:#}"), cx),
                Ok(k) if k.trust == Trust::Known => this.sign_in(target, None, cx),
                Ok(k) => {
                    // The dialog may be cancelled, so the form is usable again meanwhile.
                    this.connecting = false;
                    cx.notify();
                    ask_trust(cx.weak_entity(), target, k, cx);
                }
            });
        })
        .detach();
    }

    fn fail(&mut self, e: &str, cx: &mut Context<Self>) {
        self.connecting = false;
        self.error = Some(explain(e));
        cx.notify();
    }

    fn sign_in(&mut self, target: Target, approved: Option<HostKey>, cx: &mut Context<Self>) {
        self.connecting = true;
        cx.notify();
        let password = self.password.read(cx).text().to_string();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let conn = bg
                .spawn(async move {
                    if let Some(k) = approved {
                        remote::trust(&k)?;
                    }
                    let conn = open(&target, &password)?;
                    if !demo::enabled()
                        && let Err(e) = remote::remember(&target)
                    {
                        rdpguard_core::warn!("Could not save the last server: {e:#}");
                    }
                    anyhow::Ok(conn)
                })
                .await;
            let _ = this.update(cx, |this, cx| match conn {
                Ok(c) => {
                    this.connecting = false;
                    this.password.update(cx, |i, cx| i.set_text("", cx));
                    let name = ltr(&c.computer);
                    toast(cx, t(format!("מחובר. עכשיו שולטים במחשב {name}."), format!("Connected. You now control {}.", c.computer)), ToastKind::Ok);
                    switch_link(Some(Arc::new(c)), cx);
                }
                Err(e) => this.fail(&format!("{e:#}"), cx),
            });
        })
        .detach();
    }

    fn form(&self, cx: &mut Context<Self>) -> Div {
        let link = self.store.read(cx).link.clone();
        let busy = self.connecting;
        let field = |row: kit::Setting, input: &Entity<TextInput>| row.end(div().w(px(270.)).child(input.clone()));
        let button = kit::button("remote-connect", if busy { t("מתחבר…", "Connecting…") } else { t("התחבר", "Connect") }, Variant::Primary)
            .when(busy, kit::disabled)
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        kit::group(t("התחברות לשרת", "Connect to a server"))
            .children(link.map(|l| {
                kit::banner(
                    Tone::Bad,
                    t(format!("החיבור ל-{} נותק", ltr(&l.target.host)), format!("The connection to {} was lost", l.target.host)),
                    Some(t("הזן סיסמה כדי להתחבר שוב, או חזור למחשב הזה.", "Enter the password to connect again, or go back to this computer.")),
                )
                .child(kit::button("remote-back", t("חזור למחשב הזה", "Back to this computer"), Variant::Standard).on_click(|_, _, cx| switch_link(None, cx)))
            }))
            .children(self.error.clone().map(|e| kit::banner(Tone::Bad, t("ההתחברות נכשלה", "Could not connect"), Some(e))))
            .child(
                kit::stack(vec![
                    field(kit::setting(t("כתובת או שם מחשב", "Address or computer name")), &self.host),
                    field(kit::setting(t("שם משתמש", "User name")).sub(t("מנהל מערכת באותו שרת", "An administrator on that server")), &self.user),
                    field(kit::setting(t("סיסמה", "Password")).sub(t("לא נשמרת. עם מפתח SSH, השאר ריק", "Not saved. With an SSH key, leave it empty")), &self.password),
                ])
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "enter" && !this.connecting {
                        this.submit(cx);
                    }
                })),
            )
            .child(row().pt(px(th::S_8)).items_center().gap(px(th::S_8)).child(button).children(busy.then(|| kit::busy_dot("remote-busy", th::signal()))))
    }

    fn connected(l: &Conn) -> Div {
        kit::group(t("מחובר לשרת", "Connected to a server"))
            .child(kit::stack(vec![
                info(t("מחשב", "Computer"), &l.computer),
                info(t("כתובת", "Address"), &l.target.address()),
                info(t("משתמש", "User"), &l.target.user),
                info(t("גרסת RdpGuard", "RdpGuard version"), &l.version),
            ]))
            .child(row().pt(px(th::S_8)).child(kit::button("remote-disconnect", t("התנתק", "Disconnect"), Variant::Standard).on_click(|_, _, cx| switch_link(None, cx))))
    }

    // ---------------------------------------------------------------- this computer as a server

    fn load_access(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        call(cx, Request::RemoteAccess, move |r, cx| {
            let _ = this.update(cx, |this, cx| this.show_access(r, cx));
        });
    }

    fn show_access(&mut self, r: Result<Response, String>, cx: &mut Context<Self>) {
        self.access_busy = false;
        match r {
            Ok(Response::RemoteAccess(v)) => {
                self.access = Some(v);
                self.access_error = None;
            }
            Ok(_) => self.access_error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
            Err(e) => self.access_error = Some(e.into()),
        }
        cx.notify();
    }

    fn set_access(this: WeakEntity<Self>, on: bool, cx: &mut App) {
        let _ = this.update(cx, |this, cx| {
            this.access_busy = true;
            this.access_error = None;
            cx.notify();
        });
        call(cx, Request::SetRemoteAccess(on), move |r, cx| {
            let _ = this.update(cx, |this, cx| this.show_access(r, cx));
        });
    }

    fn access_card(&self, cx: &mut Context<Self>) -> Div {
        let remote = self.store.read(cx).link.is_some();
        let title = if remote {
            t("ניהול מרחוק בשרת", "Remote management of the server")
        } else {
            t("שליטה במחשב הזה", "Control of this computer")
        };
        let card = kit::group(title);
        let error = self.access_error.clone().map(|e| kit::banner(Tone::Bad, t("הפעולה נכשלה", "That did not work"), Some(e)));
        let Some(v) = self.access.clone() else {
            return match error {
                Some(e) => card.child(e),
                None => card.child(kit::card().child(kit::empty(t("טוען…", "Loading…")))),
            };
        };
        let weak = cx.weak_entity();
        let busy = self.access_busy;
        let (on, range) = (v.enabled, v.range.clone());
        let toggle = kit::toggle("remote-access", on).on_click(move |_, _, cx| {
            if busy {
                return;
            }
            let weak = weak.clone();
            let (title, body, ok) = if on {
                (
                    t("לכבות את הניהול מרחוק?", "Turn off remote management?"),
                    if remote {
                        t("שרת ה-SSH ייעצר והחיבור הזה יתנתק. להפעלה מחדש צריך לגשת לשרת עצמו.", "The SSH server stops and this connection drops. Turning it on again needs access to the server itself.")
                    } else {
                        t("שרת ה-SSH של Windows במחשב הזה ייעצר, גם אם השתמשת בו לדברים אחרים.", "The Windows SSH server on this computer stops, even if you use it for other things.")
                    },
                    t("כבה", "Turn off"),
                )
            } else {
                (
                    t("להפעיל שליטה מהרשת הביתית?", "Turn on control from the home network?"),
                    t(
                        format!("שרת ה-SSH של Windows יופעל. בפעם הראשונה Windows מוריד אותו, וזה יכול לקחת כמה דקות. רק הכתובות {} יוכלו להתחבר. כל גישת SSH אחרת, כולל מהאינטרנט, תיחסם. כל משתמש Windows במחשב הזה יוכל להתחבר ב-SSH עם הסיסמה שלו.", ltr(&range)),
                        format!("The Windows SSH server is turned on. The first time, Windows downloads it, which can take a few minutes. Only {range} can connect; all other SSH access, including from the internet, is blocked. Any Windows user of this computer can sign in over SSH with their password."),
                    ),
                    t("הפעל", "Turn on"),
                )
            };
            confirm(cx, title, body, ok, on, move |_, cx| Self::set_access(weak.clone(), !on, cx));
        });
        let progress = busy.then(|| if on { t("מכבה…", "Turning off…") } else { t("מפעיל… בפעם הראשונה זה יכול לקחת כמה דקות", "Turning on… the first time can take a few minutes") });
        card.child(
            kit::setting(t("מחשבים ברשת הביתית יכולים לשלוט כאן", "Computers on the home network can control this one"))
                .icon(Icon::Network)
                .sub(progress.unwrap_or_else(|| t("דרך SSH, עם סיסמה של מנהל המחשב", "Over SSH, with this computer's administrator password")))
                .card(row().items_center().gap(px(th::S_12)).children(busy.then(|| kit::busy_dot("access-busy", th::signal()))).child(toggle)),
        )
            .children(error)
            .when(on && !v.running, |c| {
                c.child(kit::banner(Tone::Warn, t("שרת ה-SSH לא פועל", "The SSH server is not running"), Some(t("כבה והפעל מחדש את הניהול מרחוק.", "Turn remote management off and on again."))))
            })
            .when(on, |c| {
                let address = v.address.clone().unwrap_or_else(|| v.computer.clone());
                let address = if v.port == 22 { address } else { format!("{address}:{}", v.port) };
                let mut rows = vec![
                    info(t("כתובת להתחברות", "Address to connect to"), &address),
                    info(t("שם המחשב", "Computer name"), &v.computer),
                    info(t("מי יכול להתחבר", "Who can connect"), &v.range),
                ];
                rows.extend(v.fingerprint.as_ref().map(|f| {
                    // Compared character by character with the other computer's screen, hence monospace.
                    kit::setting(t("טביעת אצבע", "Fingerprint"))
                    .sub(t("בחיבור הראשון, השווה למה שמוצג במחשב השני", "On the first connection, compare it with the other computer")).end(kit::mono(f.clone()))
                }));
                c.child(kit::stack(rows))
            })
            .child(kit::note(t(
                "טווח הרשת הביתית נקבע במסך \"פתיחת גישה\". לשליטה מחוץ לבית אפשר להשתמש בבוט הטלגרם שלמטה.",
                "The home network range is set on the Open access page. From outside, use the Telegram bot below.",
            )))
    }
}

/// A fact about a computer.
fn info(label: SharedString, value: &str) -> Div {
    kit::setting(label).end(kit::para(ltr(value)))
}

fn ask_trust(this: WeakEntity<Remote>, target: Target, key: HostKey, cx: &mut App) {
    let (host, print) = (target.host.clone(), key.fingerprint.clone());
    let changed = key.trust == Trust::Changed;
    let (title, body) = if changed {
        (
            t("זהות השרת השתנתה!", "The server's identity has changed!"),
            t(
                format!("המפתח של {} שונה מזה שאישרת בעבר. זה קורה אחרי התקנה מחדש של השרת, אבל גם כשמחשב אחר מתחזה אליו. המשך רק אם זו טביעת האצבע שמופיעה במסך \"ניהול מרחוק\" בשרת עצמו: {}", ltr(&host), ltr(&print)),
                format!("The key of {host} differs from the one you approved. That happens after the server is reinstalled, but also when another computer poses as it. Continue only if the \"Remote management\" page on the server itself shows this fingerprint: {print}"),
            ),
        )
    } else {
        (
            t(format!("להתחבר ל-{} בפעם הראשונה?", ltr(&host)), format!("Connect to {host} for the first time?")),
            t(
                format!("ודא שזו טביעת האצבע שמופיעה במסך \"ניהול מרחוק\" בשרת עצמו: {}. הסיסמה תישלח רק אחרי האישור.", ltr(&print)),
                format!("Check that the \"Remote management\" page on the server itself shows this fingerprint: {print}. The password is sent only after you approve."),
            ),
        )
    };
    confirm(cx, title, body, t("זה השרת שלי, התחבר", "This is my server, connect"), changed, move |_, cx| {
        let (target, key) = (target.clone(), key.clone());
        let _ = this.update(cx, |this, cx| this.sign_in(target, Some(key), cx));
    });
}

impl Render for Remote {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = self.store.read(cx);
        let running = st.service == ServiceStatus::Running;
        let live = st.link.clone().filter(|l| l.alive());
        let first = match &live {
            Some(l) => Self::connected(l),
            None => self.form(cx),
        };
        let body = kit::groups().child(first).when(running, |d| d.child(self.access_card(cx)).child(self.telegram.clone()));
        kit::page("remote", t("ניהול מרחוק", "Remote management"), None, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_without_rdpguard_is_explained() {
        let missing = explain("'C:\\ProgramData\\RdpGuard\\service\\rdpguard.exe' is not recognized as an internal or external command,");
        assert_eq!(explain("The system cannot find the path specified."), missing);
        assert_ne!(explain("Connection reset"), missing);
    }
}
