//! Home answers "who can get in right now?": the current state in a sentence, the way to open or end
//! access, who it covers, and the protection that stays on.

use super::kit::{self, Spot, Icon, MenuItem, Tone, Variant};
use super::text_input::TextInput;
use super::{Page, Store, ToastKind, act, call, confirm, is_rtl, store, t, theme as th, toast};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use gpui::{Animation, AnimationExt, AnyElement, Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{Client, RdpState, RdpTask, Scope, SessionInfo, Status, TaskState};
use rdpguard_core::service::ServiceStatus;
use std::time::{Duration, Instant};

pub fn scope_name(s: Scope) -> SharedString {
    match s {
        Scope::CloseRdp => t("רק מורשים תמיד", "Always-allowed only"),
        Scope::RemoteSystems => t("כל האינטרנט", "The whole internet"),
        Scope::WhiteList => t("רשימה לבנה", "Whitelist"),
        Scope::LocalComputersAndWhiteList => t("רשת מקומית ורשימה לבנה", "Local network and whitelist"),
        Scope::LocalComputers => t("רשת מקומית", "Local network"),
    }
}

/// "Access is open to …", for a scope that is wider than always-allowed.
fn open_to(s: Scope) -> SharedString {
    match s {
        Scope::CloseRdp => t("הגישה סגורה", "Access is closed"),
        Scope::RemoteSystems => t("הגישה פתוחה לכל האינטרנט", "Access is open to the whole internet"),
        Scope::WhiteList => t("הגישה פתוחה לרשימה הלבנה", "Access is open to the whitelist"),
        Scope::LocalComputersAndWhiteList => t("הגישה פתוחה לרשת המקומית ולרשימה הלבנה", "Access is open to the local network and the whitelist"),
        Scope::LocalComputers => t("הגישה פתוחה לרשת המקומית", "Access is open to the local network"),
    }
}

/// What the firewall lets in right now, read from the rules themselves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Actual {
    Scope(Scope),
    /// Every RDP rule is disabled: nobody gets in.
    Off,
    /// The rules disagree with each other, or none was found.
    Unclear,
}

fn actual(r: &RdpState) -> Actual {
    if r.is_role_active == Some(false) {
        return Actual::Off;
    }
    // None means the rules disagree, except for a list that is empty and so never matches.
    let mixed = [r.is_role_active, r.open_for_all, r.open_for_local, r.open_for_local_and_whitelist].contains(&None)
        || (r.has_whitelist && r.open_for_whitelist.is_none());
    if mixed {
        return Actual::Unclear;
    }
    let yes = Some(true);
    Actual::Scope(if r.open_for_all == yes {
        Scope::RemoteSystems
    } else if r.open_for_local_and_whitelist == yes && r.has_whitelist {
        Scope::LocalComputersAndWhiteList
    } else if r.open_for_local == yes {
        Scope::LocalComputers
    } else if r.open_for_whitelist == yes {
        Scope::WhiteList
    } else {
        Scope::CloseRdp
    })
}

/// The running / scheduled window the home screen counts down, if any.
enum Win {
    /// Open leg ran; counts down to the revert.
    Open { scope: Scope, from: DateTime<Utc>, until: DateTime<Utc>, end: Scope },
    /// Not started yet.
    Scheduled { id: String, scope: Scope, at: DateTime<Utc>, until: Option<DateTime<Utc>> },
}

fn active_window(st: &Status) -> Option<Win> {
    let task: &RdpTask = st.task.as_ref()?;
    let now = Utc::now();
    let end_of = |leg: &RdpTask| if leg.is_revert_to_default { st.default_scope } else { leg.action };
    if task.is_window_open(now) {
        let next = task.next_task.as_deref()?;
        return Some(Win::Open { scope: task.action, from: task.date, until: next.date, end: end_of(next) });
    }
    if task.state == TaskState::InQueue && task.date > now {
        let until = task.next_task.as_deref().filter(|n| n.state == TaskState::InQueue).map(|n| n.date);
        return Some(Win::Scheduled { id: task.id.clone(), scope: task.action, at: task.date, until });
    }
    None
}

/// Time left in words; seconds only near the end, so the line does not flicker for an hour.
fn left(secs: i64) -> SharedString {
    let s = secs.max(0);
    if s < 120 {
        return t(format!("{s} שניות"), format!("{s} seconds"));
    }
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    let he = |n: i64, one: &str, two: &str, many: &str| match n {
        1 => one.to_string(),
        2 => two.to_string(),
        n => format!("{n} {many}"),
    };
    let en = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let hebrew = [he(d, "יום", "יומיים", "ימים"), he(h, "שעה", "שעתיים", "שעות"), he(m, "דקה", "2 דקות", "דקות")];
    let english = [en(d, "day"), en(h, "hour"), en(m, "minute")];
    // The two largest units that are not zero.
    let parts: Vec<usize> = [d, h, m].iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, _)| i).take(2).collect();
    let he = parts.iter().map(|&i| hebrew[i].as_str()).collect::<Vec<_>>();
    // "שעה ו-41 דקות", but "יום ושעה".
    let he = he.iter().enumerate().fold(String::new(), |acc, (i, p)| match i {
        0 => p.to_string(),
        _ if p.starts_with(|c: char| c.is_ascii_digit()) => format!("{acc} ו-{p}"),
        _ => format!("{acc} ו{p}"),
    });
    t(he, parts.iter().map(|&i| english[i].as_str()).collect::<Vec<_>>().join(" and "))
}

/// A clock time; with the date when it is not today.
fn at(d: DateTime<Utc>) -> String {
    let d = d.with_timezone(&Local);
    let day = d.date_naive() != Local::now().date_naive();
    kit::ltr(d.format(if day { "%d/%m %H:%M" } else { "%H:%M" }).to_string())
}

/// The first names of a list ("Home, Office and 3 more"); an entry without a name shows its address.
fn names(list: &[&Client]) -> SharedString {
    let shown: Vec<&str> = list.iter().take(3).map(|c| if c.name.trim().is_empty() { c.address.as_str() } else { c.name.trim() }).collect();
    let (text, rest) = (shown.join(", "), list.len() - shown.len());
    match rest {
        0 => t(&text, &text),
        n => t(format!("{text} ועוד {n}"), format!("{text} and {n} more")),
    }
}

fn addresses(n: usize) -> SharedString {
    match n {
        0 => t("ריקה", "Empty"),
        1 => t("כתובת אחת", "1 address"),
        n => t(format!("{n} כתובות"), format!("{n} addresses")),
    }
}

const PRESETS: [(u32, &str, &str); 5] =
    [(15, "15 דקות", "15 minutes"), (60, "שעה", "1 hour"), (240, "4 שעות", "4 hours"), (480, "8 שעות", "8 hours"), (1440, "יום", "1 day")];

/// Offered from the narrowest to the widest.
const SCOPES: [Scope; 5] =
    [Scope::WhiteList, Scope::LocalComputers, Scope::LocalComputersAndWhiteList, Scope::RemoteSystems, Scope::CloseRdp];

/// How often the lists and sessions behind the summary are read again while home is shown.
const POLL: Duration = Duration::from_secs(5);

pub struct Home {
    store: Entity<Store>,
    scope: Scope,
    /// The chosen preset; None = the hours and minutes typed by hand.
    preset: Option<usize>,
    hours_in: Entity<TextInput>,
    mins_in: Entity<TextInput>,
    later: bool,
    start_in: Entity<TextInput>,
    white: Option<Vec<Client>>,
    always: Vec<Client>,
    sessions: Option<Vec<SessionInfo>>,
    polled: Option<Instant>,
}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        // The store changes every second (status poll), so it also paces this page's own reads.
        cx.observe(&store, |this, store, cx| {
            let s = store.read(cx);
            if s.page != Page::Home || s.service != ServiceStatus::Running {
                this.polled = None; // read at once on the next visit
            } else if this.polled.is_none_or(|p| p.elapsed() >= POLL) {
                this.polled = Some(Instant::now());
                this.load(cx);
            }
            cx.notify();
        })
        .detach();
        let input = |cx: &mut Context<Self>, placeholder: &str, text: String| {
            let i = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                i.set_ltr(true);
                i.set_text(text, cx);
                i
            });
            // The closing time under the field follows the typing.
            cx.observe(&i, |_, _, cx| cx.notify()).detach();
            i
        };
        let hours_in = input(cx, "0", "2".into());
        let mins_in = input(cx, "0", "0".into());
        let start_in = input(cx, "YYYY-MM-DD HH:MM", (Local::now() + chrono::Duration::minutes(10)).format("%Y-%m-%d %H:%M").to_string());
        Home {
            store,
            scope: Scope::WhiteList,
            preset: Some(1),
            hours_in,
            mins_in,
            later: false,
            start_in,
            white: None,
            always: Vec::new(),
            sessions: None,
            polled: None,
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        // A failure leaves the summary without names; the status poll already reports a dead service.
        let this = cx.weak_entity();
        call(cx, Request::GetLists, move |r, cx| {
            if let Ok(Response::Lists { white_list, always_on }) = r {
                let _ = this.update(cx, |h, cx| {
                    h.white = Some(white_list);
                    h.always = always_on.into_iter().filter(|c| c.is_open).collect();
                    cx.notify();
                });
            }
        });
        let this = cx.weak_entity();
        call(cx, Request::Sessions, move |r, cx| {
            if let Ok(Response::Sessions(list)) = r {
                let _ = this.update(cx, |h, cx| {
                    h.sessions = Some(list.into_iter().filter(|s| !s.user.is_empty()).collect());
                    cx.notify();
                });
            }
        });
    }

    /// The chosen length in minutes; None when the typed one is not a number.
    fn minutes(&self, cx: &Context<Self>) -> Option<u32> {
        if let Some(i) = self.preset {
            return Some(PRESETS[i].0);
        }
        let num = |i: &Entity<TextInput>| match i.read(cx).text().trim() {
            "" => Some(0),
            s => s.parse::<u32>().ok(),
        };
        num(&self.hours_in)?.checked_mul(60)?.checked_add(num(&self.mins_in)?)
    }

    /// The typed start time, if it is a valid moment in the future.
    fn typed_start(&self, cx: &Context<Self>) -> Option<DateTime<Utc>> {
        NaiveDateTime::parse_from_str(self.start_in.read(cx).text().trim(), "%Y-%m-%d %H:%M")
            .ok()
            .and_then(|n| Local.from_local_datetime(&n).earliest())
            .map(|d| d.with_timezone(&Utc))
            .filter(|d| *d > Utc::now())
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(minutes) = self.minutes(cx).filter(|m| *m >= 1) else {
            toast(cx, t("משך לא תקין: לפחות דקה אחת.", "Invalid duration: at least one minute."), ToastKind::Error);
            return;
        };
        let start = if self.later {
            let Some(d) = self.typed_start(cx) else {
                toast(cx, t("זמן התחלה לא תקין (YYYY-MM-DD HH:MM, בעתיד).", "Invalid start time (YYYY-MM-DD HH:MM, in the future)."), ToastKind::Error);
                return;
            };
            Some(d)
        } else {
            None
        };
        let scope = self.scope;
        let st = self.store.read(cx);
        let rdp = st.status.as_ref().map(|s| s.rdp.clone()).unwrap_or_default();
        let suppress = st.settings.as_ref().is_some_and(|s| s.suppress_internet_warning);
        if scope == Scope::WhiteList && !rdp.has_whitelist {
            toast(cx, t("הרשימה הלבנה ריקה. הוסף כתובת במסך כתובות מורשות.", "The whitelist is empty. Add an address on the Allowed addresses page."), ToastKind::Error);
            return;
        }
        let req = Request::Open { scope, minutes, start };
        let ok = t("הגישה נקבעה.", "Access set.");
        if scope == Scope::RemoteSystems && !suppress {
            confirm(
                cx,
                t("לפתוח לכל האינטרנט?", "Open to the whole internet?"),
                t("כל כתובת בעולם תוכל לנסות להתחבר כל עוד הגישה פתוחה. מומלץ רק לזמן קצר.", "Any address in the world can try to connect while access is open. Keep it short."),
                t("פתח בכל זאת", "Open anyway"),
                true,
                move |_, cx| act(cx, req.clone(), ok.clone()),
            );
        } else if scope == Scope::CloseRdp && !rdp.has_always_on {
            confirm(
                cx,
                t("אין כתובות שמורשות תמיד", "No always-allowed addresses"),
                t("כשהגישה סגורה רק כתובות שמורשות תמיד יכולות להתחבר, והרשימה הזו ריקה. לא תהיה גישה מרחוק בכלל.", "While access is closed only always-allowed addresses can connect, and that list is empty. You will have no remote access."),
                t("המשך", "Continue"),
                true,
                move |_, cx| act(cx, req.clone(), ok.clone()),
            );
        } else {
            act(cx, req, ok);
        }
    }

    // ------------------------------------------------------------ the state

    fn hero(&self, st: &Status, win: Option<&Win>, cx: &mut Context<Self>) -> Div {
        let now = Utc::now();
        let actual = actual(&st.rdp);
        if let Some(Win::Open { scope, from, until, end }) = win {
            let (scope, from, until, end) = (*scope, *from, *until, *end);
            // The rules decide what is shown: rules that are off let nobody in, and rules that were widened
            // from outside let everyone in, whatever the window says.
            let scope = if actual == Actual::Scope(Scope::RemoteSystems) { Scope::RemoteSystems } else { scope };
            let title = match actual {
                Actual::Off => t("חוקי ה-RDP בחומת האש כבויים", "The RDP firewall rules are off"),
                _ => open_to(scope),
            };
            let time = left((until - now).num_seconds());
            let mut sub = t(format!("נסגרת ב-{}, בעוד {time}", at(until)), format!("Closes at {}, in {time}", at(until)));
            if end != Scope::CloseRdp {
                sub = t(format!("עד {}, עוד {time}. אחר כך: {}", at(until), scope_name(end)), format!("Until {}, {time} left. Then: {}", at(until), scope_name(end)));
            }
            let (icon, tone) = if scope == Scope::RemoteSystems { (Icon::Globe, Tone::Bad) } else { (Icon::Unlock, Tone::Accent) };
            let button = if end == Scope::CloseRdp { t("סגור עכשיו", "Close now") } else { t("סיים עכשיו", "End now") };
            let button = kit::button("skip", button, Variant::Primary).on_click(cx.listener(|_, _, _, cx| {
                confirm(
                    cx,
                    t("לסיים את הגישה עכשיו?", "End access now?"),
                    t("הגישה תיסגר מיד, בלי לחכות לסוף הזמן. חיבורים פעילים עלולים להתנתק.", "Access ends right away instead of at the set time. Active connections may drop."),
                    t("סיים עכשיו", "End now"),
                    true,
                    |_, cx| act(cx, Request::SkipCountdown, t("הגישה הסתיימה.", "Access ended.")),
                )
            }));
            return div()
                .flex()
                .flex_col()
                .gap(px(th::S_16))
                .child(kit::hero(icon, tone, title, sub).child(button))
                .child(time_bar(from, until, kit::tone_color(tone)));
        }
        if let Some(Win::Scheduled { id, scope, at: start, until }) = win {
            let id = id.clone();
            let time = left((*start - now).num_seconds());
            let title = t(format!("הגישה תיפתח בעוד {time}"), format!("Access opens in {time}"));
            let sub = match until {
                Some(u) => t(format!("{}, מ-{} עד {}", scope_name(*scope), at(*start), at(*u)), format!("{}, from {} to {}", scope_name(*scope), at(*start), at(*u))),
                None => t(format!("{}, מ-{}", scope_name(*scope), at(*start)), format!("{}, from {}", scope_name(*scope), at(*start))),
            };
            let button = kit::button("cancel", t("בטל", "Cancel"), Variant::Standard).on_click(cx.listener(move |_, _, _, cx| {
                let req = Request::CancelTask { id: id.clone() };
                confirm(cx, t("לבטל את הגישה המתוזמנת?", "Cancel the scheduled access?"), t("הגישה לא תיפתח.", "Access will not open."), t("בטל את התזמון", "Cancel it"), false, move |_, cx| {
                    act(cx, req.clone(), t("התזמון בוטל.", "Schedule cancelled."))
                })
            }));
            return kit::hero(Icon::Clock, Tone::Accent, title, sub).child(button);
        }
        let always: Vec<&Client> = self.always.iter().collect();
        let (icon, tone, title, sub) = match actual {
            Actual::Off if st.lockdown => (
                Icon::Lock,
                Tone::Bad,
                t("נעילת חירום פעילה", "Emergency lockdown is on"),
                t("אף אחד לא יכול להתחבר. פתיחת גישה תסיר את הנעילה.", "Nobody can connect. Opening access lifts the lockdown."),
            ),
            Actual::Off => (
                Icon::Lock,
                Tone::Warn,
                t("חוקי ה-RDP בחומת האש כבויים", "The RDP firewall rules are off"),
                t("אף אחד לא יכול להתחבר עד שתפתח גישה.", "Nobody can connect until you open access."),
            ),
            Actual::Unclear => (
                Icon::Warning,
                Tone::Warn,
                t("מצב חומת האש לא ברור", "The firewall state is unclear"),
                t("חוקי ה-RDP לא תואמים זה לזה, או שלא נמצאו. הפרטים בבדיקת תקינות.", "The RDP rules disagree or were not found. See Health check for details."),
            ),
            Actual::Scope(Scope::CloseRdp) => (
                Icon::Shield,
                Tone::Ok,
                open_to(Scope::CloseRdp),
                match always.len() {
                    0 => t("אף אחד לא יכול להתחבר מרחוק", "Nobody can connect remotely"),
                    1 => t(format!("רק {} יכול להתחבר, כי הוא מורשה תמיד", names(&always)), format!("Only {} can connect, because it is always allowed", names(&always))),
                    _ => t(format!("רק מורשים תמיד יכולים להתחבר: {}", names(&always)), format!("Only always-allowed addresses can connect: {}", names(&always))),
                },
            ),
            Actual::Scope(s) => (
                if s == Scope::RemoteSystems { Icon::Globe } else { Icon::Unlock },
                if s == Scope::RemoteSystems { Tone::Bad } else { Tone::Accent },
                open_to(s),
                t("זה המצב הקבוע שנקבע בהגדרות, בלי הגבלת זמן", "This is the permanent state chosen in Settings, with no time limit"),
            ),
        };
        kit::hero(icon, tone, title, sub)
    }

    // ------------------------------------------------------------ open access

    fn open_form(&self, default: Scope, cx: &mut Context<Self>) -> Div {
        let this = cx.entity();
        let white: Vec<&Client> = self.white.iter().flatten().collect();
        let range = self.store.read(cx).settings.as_ref().map(|s| kit::ltr(&s.local_network_range)).unwrap_or_default();
        let range = t(&range, &range);
        let about = |s: Scope| match s {
            Scope::WhiteList if self.white.is_none() => t("הכתובות שהגדרת", "The addresses you chose"),
            Scope::WhiteList if white.is_empty() => t("הרשימה ריקה", "The list is empty"),
            Scope::WhiteList => names(&white),
            Scope::LocalComputers => range.clone(),
            Scope::LocalComputersAndWhiteList => t("שתי הקבוצות יחד", "Both groups together"),
            Scope::RemoteSystems => t("כל כתובת בעולם תוכל לנסות להתחבר", "Any address in the world can try to connect"),
            Scope::CloseRdp => t("סוגר את כל השאר לזמן קצוב", "Closes everyone else for a limited time"),
        };
        let who = kit::combo(
            "scope",
            SCOPES.iter().map(|s| MenuItem::new(scope_name(*s)).sub(about(*s))).collect(),
            SCOPES.iter().position(|s| *s == self.scope).unwrap_or(0),
            {
                let this = this.clone();
                move |i, _, cx| {
                    this.update(cx, |h, cx| {
                        h.scope = SCOPES[i];
                        cx.notify();
                    })
                }
            },
        );
        let who_row = kit::setting(t("למי לפתוח", "Open to")).icon(Icon::People);
        let who_row = if self.scope == Scope::RemoteSystems { who_row.err(Some(about(self.scope))) } else { who_row.sub(about(self.scope)) };

        let minutes = self.minutes(cx).filter(|m| *m >= 1);
        let start = if self.later { self.typed_start(cx) } else { Some(Utc::now()) };
        let ends = minutes.and_then(|m| start?.checked_add_signed(chrono::Duration::minutes(m.into())));
        let mut lengths: Vec<SharedString> = PRESETS.iter().map(|(_, he, en)| t(he, en)).collect();
        lengths.push(t("זמן אחר", "Another length"));
        let length = kit::combo("length", kit::choices(lengths), self.preset.unwrap_or(PRESETS.len()), {
            let this = this.clone();
            move |i, _, cx| {
                this.update(cx, |h, cx| {
                    h.preset = (i < PRESETS.len()).then_some(i);
                    cx.notify();
                })
            }
        });
        let custom = self.preset.is_none().then(|| {
            kit::row()
                .gap(px(th::S_12))
                .child(kit::number(self.hours_in.clone(), t("שעות", "hours")))
                .child(kit::number(self.mins_in.clone(), t("דקות", "minutes")))
        });
        let ends_line = ends.map(|e| match default {
            Scope::CloseRdp => t(format!("הגישה תיסגר לבד ב-{}", at(e)), format!("Access closes on its own at {}", at(e))),
            d => t(format!("ב-{} תחזור לבד ל: {}", at(e), scope_name(d)), format!("At {} it returns on its own to: {}", at(e), scope_name(d))),
        });
        let bad_length = minutes.is_none().then(|| t("לפחות דקה אחת, במספרים שלמים", "At least one minute, in whole numbers"));

        let when = kit::combo("start", kit::choices([t("עכשיו", "Now"), t("במועד אחר", "At another time")]), self.later as usize, move |i, _, cx| {
            this.update(cx, |h, cx| {
                h.later = i == 1;
                cx.notify();
            })
        });
        let bad_start = (self.later && start.is_none()).then(|| t("תאריך ושעה בעתיד, למשל 2027-01-31 18:00", "A date and time in the future, e.g. 2027-01-31 18:00"));
        let line = || kit::row().items_center().gap(px(th::S_12));
        kit::group(t("פתיחת גישה", "Open access"))
            .child(who_row.card(who))
            .child(kit::setting(t("לכמה זמן", "For how long")).icon(Icon::Clock).sub(ends_line).err(bad_length).card(line().children(custom).child(length)))
            .child(
                kit::setting(t("מתי להתחיל", "When to start"))
                    .icon(Icon::Calendar)
                    .sub(self.later.then(|| t("לפי השעון של המחשב הזה", "By this computer's clock")))
                    .err(bad_start)
                    .card(line().children(self.later.then(|| div().w(px(170.)).child(self.start_in.clone()))).child(when)),
            )
            .child(kit::row().pt(px(th::S_8)).child(kit::button("open", if self.later { t("תזמן גישה", "Schedule access") } else { t("פתח גישה", "Open access") }, Variant::Primary).on_click(cx.listener(|this, _, _, cx| this.submit(cx)))))
    }

    // ------------------------------------------------------------ who, protection

    fn who(&self, st: &Status, cx: &Context<Self>) -> Option<Div> {
        let Actual::Scope(scope) = actual(&st.rdp) else { return None };
        let white: Vec<&Client> = self.white.iter().flatten().collect();
        let always: Vec<&Client> = self.always.iter().collect();
        let some = |l: &[&Client], none: SharedString| if l.is_empty() { none } else { names(l) };
        let local = matches!(scope, Scope::LocalComputers | Scope::LocalComputersAndWhiteList);
        let listed = matches!(scope, Scope::WhiteList | Scope::LocalComputersAndWhiteList);
        let range = self.store.read(cx).settings.as_ref().map(|s| kit::ltr(&s.local_network_range)).unwrap_or_default();
        let users = self.sessions.as_ref().map(|l| {
            let mut u: Vec<&str> = l.iter().map(|s| s.user.as_str()).collect();
            u.dedup();
            (l.len(), if u.is_empty() { t("אין משתמשים מחוברים", "Nobody is signed in") } else { t(u.join(", "), u.join(", ")) })
        });
        Some(
            kit::group(t("מי יכול להתחבר עכשיו", "Who can connect now"))
                .when(scope == Scope::RemoteSystems, |d| {
                    d.child(
                        kit::setting(t("כל האינטרנט", "The whole internet"))
                            .icon(Icon::Globe)
                            .err(Some(t("כל כתובת, חוץ מכתובות חסומות", "Any address, except banned ones")))
                            .card(div()),
                    )
                })
                .when(local, |d| d.child(kit::setting(t("רשת מקומית", "Local network")).icon(Icon::Network).sub(t(&range, &range)).link("who-local", None, Page::Settings, Some(Spot::LocalRange))))
                .when(listed, |d| {
                    d.child(
                        kit::setting(t("רשימה לבנה", "Whitelist"))
                            .icon(Icon::List)
                            .sub(some(&white, t("הרשימה ריקה", "The list is empty")))
                            .link("who-white", Some(addresses(white.len())), Page::Lists, Some(Spot::Whitelist)),
                    )
                })
                .child(
                    kit::setting(t("מורשים תמיד", "Always allowed"))
                        .icon(Icon::Shield)
                        .sub(some(&always, t("גם כשהגישה סגורה", "Even while access is closed")))
                        .link("who-always", Some(addresses(always.len())), Page::Lists, Some(Spot::AlwaysAllowed)),
                )
                .children(users.map(|(n, names)| {
                    kit::setting(t("מחוברים עכשיו", "Signed in now")).icon(Icon::People).sub(names).link("who-users", Some(n.to_string().into()), Page::Sessions, None)
                })),
        )
    }

    fn protection(st: &Status, cx: &mut Context<Self>) -> Div {
        let lock = kit::button("lockdown", t("נעל עכשיו", "Lock now"), Variant::DangerQuiet).on_click(cx.listener(|_, _, _, cx| {
            confirm(
                cx,
                t("נעילת חירום?", "Emergency lockdown?"),
                t("כל חוקי ה-RDP יכובו והתזמונים יבוטלו. חיבורים מרחוק יתנתקו, ואף אחד לא יוכל להתחבר עד שתפתח גישה מחדש.", "Every RDP rule is turned off and scheduled access is cancelled. Remote connections drop, and nobody can connect until you open access again."),
                t("נעל עכשיו", "Lock now"),
                true,
                |_, cx| act(cx, Request::Lockdown, t("נעילת החירום פעילה.", "Emergency lockdown is on.")),
            )
        }));
        kit::group(t("הגנה", "Protection"))
            .child(
                kit::setting(t("כתובות חסומות", "Banned addresses"))
                    .icon(Icon::Block)
                    .sub(t("נחסמו אחרי ניסיונות כניסה כושלים, או ידנית", "Banned after failed sign-ins, or by hand"))
                    .link("go-bans", Some(st.active_bans.to_string().into()), Page::Bans, Some(Spot::ActiveBans)),
            )
            .when(!st.lockdown, |d| {
                d.child(
                    kit::setting(t("נעילת חירום", "Emergency lockdown"))
                        .icon(Icon::Lock)
                        .sub(t("חוסמת את כולם, גם כתובות שמורשות תמיד", "Blocks everyone, always-allowed addresses included"))
                        .card(lock),
                )
            })
    }
}

/// Time left of the window, shrinking toward the end side. The width is recomputed from the clock on
/// every frame (30 fps cap), so it glides instead of stepping once a second.
fn time_bar(from: DateTime<Utc>, until: DateTime<Utc>, color: gpui::Hsla) -> Div {
    let total = (until - from).num_milliseconds().max(1) as f32;
    let bar = div().h_full().rounded_full().bg(color).with_animation(
        "window-left",
        Animation::new(Duration::from_secs(1)).repeat().with_max_fps(30.),
        move |el, _| {
            let left = ((until - Utc::now()).num_milliseconds() as f32 / total).clamp(0., 1.);
            el.w(gpui::relative(left))
        },
    );
    let track = div().w_full().h(px(4.)).rounded_full().bg(th::line_strong()).flex();
    if is_rtl() { track.justify_end().child(bar) } else { track.child(bar) }
}

impl Render for Home {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let status = s.status.clone();
        let status_error = s.status_error.clone();
        let title = t("גישה מרחוק", "Remote access");
        let Some(st) = status else {
            let body = match status_error {
                Some(e) => kit::banner(Tone::Bad, t("אין תקשורת עם השירות", "Service unreachable"), Some(e)),
                None => kit::empty(t("טוען…", "Loading…")),
            };
            return kit::page("home", title, None, body);
        };
        let win = active_window(&st);
        if win.is_some() {
            // The form (and a menu open in it) goes away when access opens, e.g. from Telegram.
            kit::close_menu();
        }
        let hero = self.hero(&st, win.as_ref(), cx);
        // The rules must let in what the open window says; wider or unclear is worth a word.
        let off_script = match (&win, actual(&st.rdp)) {
            (Some(Win::Open { scope, .. }), Actual::Scope(Scope::RemoteSystems)) => *scope != Scope::RemoteSystems,
            (Some(Win::Open { .. }), Actual::Unclear | Actual::Off) => true,
            _ => false,
        };
        let form: Option<AnyElement> = win.is_none().then(|| self.open_form(st.default_scope, cx).into_any_element());
        // While choosing whom to open to, the answer to "who now" is already in the sentence above.
        let who = if win.is_some() || !matches!(actual(&st.rdp), Actual::Scope(Scope::CloseRdp)) { self.who(&st, cx) } else { None };
        let body = kit::groups()
            .children(status_error.map(|e| kit::banner(Tone::Bad, t("אין תקשורת עם השירות", "Service unreachable"), Some(e))))
            .children(st.error.clone().map(|e| kit::banner(Tone::Warn, t("שגיאת חומת אש", "Firewall error"), Some(e.into()))))
            .when(st.rdp.port_fallback, |d| {
                d.child(kit::banner(Tone::Warn, t("פורט ה-RDP לא זוהה", "RDP port not detected"), Some(t("משתמשים בפורט 3389, ברירת המחדל.", "Using 3389, the default port."))))
            })
            .when(off_script, |d| {
                d.child(
                    kit::banner(Tone::Warn, t("חומת האש לא תואמת לגישה שנפתחה", "The firewall does not match the access you opened"), None)
                        .child(kit::button("go-diag", t("בדיקת תקינות", "Health check"), Variant::Standard).on_click(|_, _, cx| kit::go(Page::Diagnostics, None, cx))),
                )
            })
            .child(hero)
            .children(form)
            .children(who)
            .child(Self::protection(&st, cx));
        kit::page("home", title, None, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(all: bool, local: bool, white: bool) -> RdpState {
        RdpState {
            is_role_active: Some(true),
            open_for_all: Some(all),
            open_for_local: Some(all || local),
            open_for_whitelist: Some(all || white),
            open_for_local_and_whitelist: Some(all || (local && white)),
            open_for_always_on: Some(true),
            has_whitelist: true,
            has_always_on: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_rules_decide_the_state() {
        assert_eq!(actual(&rules(false, false, false)), Actual::Scope(Scope::CloseRdp));
        assert_eq!(actual(&rules(false, false, true)), Actual::Scope(Scope::WhiteList));
        assert_eq!(actual(&rules(false, true, false)), Actual::Scope(Scope::LocalComputers));
        assert_eq!(actual(&rules(false, true, true)), Actual::Scope(Scope::LocalComputersAndWhiteList));
        assert_eq!(actual(&rules(true, false, false)), Actual::Scope(Scope::RemoteSystems));
        // An empty whitelist reads None: that is not a disagreement between rules.
        let empty = RdpState { has_whitelist: false, open_for_whitelist: None, ..rules(false, false, false) };
        assert_eq!(actual(&empty), Actual::Scope(Scope::CloseRdp));
        // Never call it closed when the rules disagree or are missing.
        assert_eq!(actual(&RdpState { open_for_all: None, ..rules(false, false, false) }), Actual::Unclear);
        assert_eq!(actual(&RdpState::default()), Actual::Unclear);
        assert_eq!(actual(&RdpState { is_role_active: Some(false), ..Default::default() }), Actual::Off);
    }
}
