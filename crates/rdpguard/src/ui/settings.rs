//! RdpGuard's own settings, edited in three places (`Part`): the Settings page (language, warning,
//! About, service removal), the Open access page (normal state, local range) and the Bans page
//! (automatic banning). Each part saves only its own fields. The Telegram bot's settings are on the
//! remote management page (`telegram`).

use super::access::scope_name;
use super::kit::{self, Icon, MenuItem, Setting, Variant, row};
use super::text_input::TextInput;
use super::{Store, ToastKind, call, confirm, store, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{ApplyDefaultOutcome, Scope, Settings};
use rdpguard_core::validate::is_valid_local_range;

/// The text boxes.
struct Inputs {
    range: Entity<TextInput>,
    threshold: Entity<TextInput>,
    window: Entity<TextInput>,
    ban: Entity<TextInput>,
}

impl Inputs {
    fn new(cx: &mut Context<SettingsPage>) -> Self {
        Inputs {
            range: text_box("192.168.0.0-192.168.255.255", cx),
            threshold: text_box("5", cx),
            window: text_box("10", cx),
            ban: text_box("60", cx),
        }
    }

    fn texts(&self, cx: &App) -> [String; 4] {
        [&self.range, &self.threshold, &self.window, &self.ban].map(|i| i.read(cx).text().to_string())
    }

    fn set(&self, s: &Settings, cx: &mut Context<SettingsPage>) {
        let put = |i: &Entity<TextInput>, v: String, cx: &mut Context<SettingsPage>| i.update(cx, |i, cx| i.set_text(v, cx));
        put(&self.range, s.local_network_range.clone(), cx);
        put(&self.threshold, s.brute_force.threshold.to_string(), cx);
        put(&self.window, s.brute_force.window_minutes.to_string(), cx);
        put(&self.ban, s.brute_force.ban_minutes.to_string(), cx);
    }
}

/// Everything typed here (ranges, numbers, ids) reads left to right in Hebrew too.
pub fn text_box<T: 'static>(placeholder: &str, cx: &mut Context<T>) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut i = TextInput::new(placeholder, cx);
        i.set_ltr(true);
        i
    });
    // Re-render on every keystroke so inline validation follows the text.
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}

// ---------------------------------------------------------------- validation

fn range_error(text: &str) -> Option<SharedString> {
    (!is_valid_local_range(text.trim())).then(|| t("טווח רשת מקומית לא תקין.", "Invalid local network range."))
}

fn parse_num(text: &str, min: u32) -> Result<u32, SharedString> {
    match text.trim().parse::<u32>() {
        Ok(n) if n >= min => Ok(n),
        _ => Err(t(format!("מספר שלם, לפחות {min}."), format!("A whole number, at least {min}."))),
    }
}

fn outcome_text(o: ApplyDefaultOutcome) -> SharedString {
    match o {
        ApplyDefaultOutcome::Applied => t("ברירת המחדל הוחלה על חומת האש.", "The default was applied to the firewall."),
        ApplyDefaultOutcome::DeferredActiveWindow => t(
            "נשמר. חלון גישה פתוח כעת, ולכן ברירת המחדל החדשה תיכנס לתוקף עם סגירת החלון.",
            "Saved. An access window is open, so the new default will apply when the window closes.",
        ),
        ApplyDefaultOutcome::DeferredLockdown => t(
            "נשמר. המערכת במצב נעילת חירום, ולכן ברירת המחדל החדשה תוחל לאחר שחרור הנעילה.",
            "Saved. Emergency lockdown is active, so the new default will apply after the lockdown is lifted.",
        ),
    }
}

// ---------------------------------------------------------------- page

impl Part {
    /// Copy this part's fields from `from`, and leave the rest of `to` alone.
    fn put(self, to: &mut Settings, from: &Settings) {
        match self {
            Part::General => {
                to.language = from.language.clone();
                to.suppress_internet_warning = from.suppress_internet_warning;
            }
            Part::Access => {
                to.default_state = from.default_state;
                to.local_network_range = from.local_network_range.clone();
            }
            Part::Bans => to.brute_force = from.brute_force.clone(),
        }
    }
}

/// Which of the settings an instance shows and saves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    General,
    Access,
    Bans,
}

pub struct SettingsPage {
    part: Part,
    store: Entity<Store>,
    /// Last settings read from (or saved to) the service; unknown to the form = kept as is.
    base: Option<Settings>,
    load_error: Option<SharedString>,
    language: String,
    default_state: Scope,
    suppress: bool,
    bf_enabled: bool,
    inputs: Inputs,
}

impl SettingsPage {
    pub fn new(part: Part, cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this: &mut Self, store, cx| {
            if this.base.is_none()
                && let Some(s) = store.read(cx).settings.clone()
            {
                this.fill(s, cx);
            }
            cx.notify();
        })
        .detach();
        let d = Settings::default();
        let inputs = Inputs::new(cx);
        let mut this = SettingsPage {
            part,
            store: store.clone(),
            base: None,
            load_error: None,
            language: d.language.clone(),
            default_state: d.default_state,
            suppress: d.suppress_internet_warning,
            bf_enabled: d.brute_force.enabled,
            inputs,
        };
        if let Some(s) = store.read(cx).settings.clone() {
            this.fill(s, cx);
        }
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        call(cx, Request::GetSettings, move |r, cx| {
            let _ = this.update(cx, |p, cx| {
                match r {
                    Ok(Response::Settings(s)) => {
                        p.load_error = None;
                        p.fill(s, cx);
                    }
                    Ok(_) => p.load_error = Some(t("תשובה לא צפויה מהשירות", "Unexpected reply from the service")),
                    Err(e) => p.load_error = Some(e.into()),
                }
                cx.notify();
            });
        });
    }

    fn fill(&mut self, s: Settings, cx: &mut Context<Self>) {
        self.language = s.language.clone();
        self.default_state = s.default_state;
        self.suppress = s.suppress_internet_warning;
        self.bf_enabled = s.brute_force.enabled;
        self.inputs.set(&s, cx);
        self.base = Some(s);
        cx.notify();
    }

    /// The form overlaid on the last loaded settings, or the first validation error.
    fn build(&self, cx: &App) -> Result<Settings, SharedString> {
        let Some(mut s) = self.base.clone() else {
            return Err(t("ההגדרות עדיין לא נטענו מהשירות.", "The settings have not been loaded from the service yet."));
        };
        self.part.put(&mut s, &self.typed(cx)?);
        Ok(s)
    }

    /// This part's fields as they are in the form; the other fields are defaults.
    fn typed(&self, cx: &App) -> Result<Settings, SharedString> {
        let mut s = Settings { language: self.language.clone(), default_state: self.default_state, suppress_internet_warning: self.suppress, ..Default::default() };
        let [range, threshold, window, ban] = self.inputs.texts(cx);
        if self.part == Part::Access {
            if let Some(e) = range_error(&range) {
                return Err(e);
            }
            s.local_network_range = range.trim().to_string();
        }
        if self.part != Part::Bans {
            return Ok(s);
        }
        let label = |he: &str, en: &str, e: SharedString| t(format!("{he}: {e}"), format!("{en}: {e}"));
        let threshold = parse_num(&threshold, 1).map_err(|e| label("ניסיונות עד חסימה", "Failures before a ban", e))?;
        let window = parse_num(&window, 1).map_err(|e| label("בתוך", "Within", e))?;
        let ban = parse_num(&ban, 0).map_err(|e| label("אורך החסימה", "Ban for", e))?;
        s.brute_force.enabled = self.bf_enabled;
        s.brute_force.threshold = threshold;
        s.brute_force.window_minutes = window;
        s.brute_force.ban_minutes = ban;
        Ok(s)
    }

    /// Validate, confirm risky defaults, then save (and with `apply`, apply the default now).
    fn save(&mut self, apply: bool, cx: &mut Context<Self>) {
        let s = match self.build(cx) {
            Ok(s) => s,
            Err(e) => {
                toast(cx, e, ToastKind::Error);
                return;
            }
        };
        let was_remote = self.base.as_ref().is_some_and(|b| b.default_state == Scope::RemoteSystems);
        // Saving a changed default applies it too (the service does that), so it gets the same warnings.
        let applies = apply || self.base.as_ref().is_some_and(|b| b.default_state != s.default_state);
        let rdp = self.store.read(cx).status.as_ref().map(|st| st.rdp.clone()).unwrap_or_default();
        let warning = if s.default_state == Scope::RemoteSystems && !was_remote {
            Some((
                t("אזהרת אבטחה: ברירת מחדל מסוכנת", "Security warning: dangerous default"),
                t(
                    "בחרת \"כל האינטרנט\" כמצב ברירת המחדל: ה-RDP ייפתח לכל האינטרנט, וכל חלון גישה זמני יחזור למצב פתוח-לחלוטין במקום להיסגר. מומלץ לבחור מצב מגביל. להמשיך בכל זאת?",
                    "You chose \"The whole internet\" as the default state: RDP is opened to the whole internet, and every temporary window reverts to fully open instead of closing. A restrictive state is recommended. Continue anyway?",
                ),
            ))
        } else if applies && s.default_state == Scope::CloseRdp && !rdp.has_always_on {
            Some((
                t("סיכון נעילה עצמית", "Self-lockout risk"),
                t(
                    "בחרת \"רק מורשים תמיד\" כברירת מחדל, והרשימה הזו ריקה. החלה עכשיו תשאיר גישה מקומית בלבד, וייתכן שתינעל החוצה מחיבור מרחוק. להמשיך בכל זאת?",
                    "You chose \"Always-allowed only\" as the default, and that list is empty. Applying it now leaves local access only, and you may lock yourself out of remote connections. Continue anyway?",
                ),
            ))
        } else if applies && s.default_state == Scope::WhiteList && !rdp.has_whitelist {
            Some((
                t("הרשימה הלבנה ריקה", "The whitelist is empty"),
                t(
                    "בחרת \"רשימה לבנה\" כברירת מחדל, אך הרשימה ריקה. עד שתוסיף כתובות, ה-RDP יישאר סגור בפועל. להמשיך בכל זאת?",
                    "You chose \"Whitelist\" as the default, but the whitelist is empty. Until you add addresses, RDP stays effectively closed. Continue anyway?",
                ),
            ))
        } else {
            None
        };
        let this = cx.entity().downgrade();
        match warning {
            Some((title, body)) => confirm(cx, title, body, t("המשך", "Continue"), true, move |_, cx| commit(this.clone(), s.clone(), apply, cx)),
            None => commit(this, s, apply, cx),
        }
    }

    // ------------------------------------------------------------ sections

    fn general(&self, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let language = kit::combo("language", kit::choices(["עברית".into(), "English".into()]), (self.language == "en") as usize, move |i, _, cx| {
            let _ = this.update(cx, |p, cx| {
                p.language = if i == 1 { "en".into() } else { "he".into() };
                cx.notify();
            });
        });
        // Applies at once and lasts until the program closes; every start follows Windows again.
        let theme = kit::combo("theme", kit::choices([t("בהיר", "Light"), t("כהה", "Dark")]), th::is_dark() as usize, |i, window, _| {
            th::set_dark(i == 1);
            window.refresh();
        });
        let warn = kit::setting(t("אזהרה לפני פתיחה לכל האינטרנט", "Warn before opening to the whole internet"))
            .icon(Icon::Warning)
            .sub(t("עוצרת פתיחה בטעות. מומלץ להשאיר פועלת", "Stops opening by mistake. Best left on"))
            .card(kit::toggle("warn-internet", !self.suppress).on_click(cx.listener(|this, _, _, cx| {
                this.suppress = !this.suppress;
                cx.notify();
            })));
        kit::group(t("כללי", "General"))
            .child(kit::setting(t("שפה", "Language")).icon(Icon::Globe).sub(t("מתחלפת אחרי שמירה", "Changes after you save")).card(language))
            .child(kit::setting(t("מראה", "Appearance")).icon(Icon::Palette).sub(t("עד לסגירת התוכנה. בפתיחה היא לפי Windows", "Until the program closes. It starts in Windows' own mode")).card(theme))
            .child(warn)
    }

    fn access(&self, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let default = kit::combo(
            "default-state",
            Scope::ALL.iter().map(|s| MenuItem::new(scope_name(*s))).collect(),
            Scope::ALL.iter().position(|s| *s == self.default_state).unwrap_or(0),
            move |i, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.default_state = Scope::ALL[i];
                    cx.notify();
                });
            },
        );
        let range = self.inputs.range.read(cx).text().to_string();
        let exposed = (self.default_state == Scope::RemoteSystems).then(|| t("השרת יהיה חשוף לאינטרנט כל הזמן", "The server is exposed to the internet all the time"));
        kit::group(t("כשאין גישה זמנית", "Without temporary access"))
            .child(
                kit::setting(t("המצב הרגיל", "Normal state"))
                    .icon(Icon::Shield)
                    .sub(t("מי יכול להתחבר כשלא פתחת גישה זמנית", "Who can connect when you have not opened temporary access"))
                    .err(exposed)
                    .card(
                        row()
                            .items_center()
                            .gap(px(th::S_8))
                            .child(kit::button("apply-default", t("שמור והחל", "Save and apply"), Variant::Standard).on_click(cx.listener(|this, _, _, cx| this.save(true, cx))))
                            .child(default),
                    ),
            )
            .child(
                kit::spot(
                    kit::Spot::LocalRange,
                    kit::setting(t("טווח הרשת המקומית", "Local network range"))
                        .icon(Icon::Network)
                        .sub(t(format!("המחשבים שנחשבים קרובים. למשל {}", kit::ltr("192.168.1.0/24")), "The computers that count as nearby. For example 192.168.1.0/24"))
                        .err(range_error(&range))
                        .card(div().w(px(270.)).child(self.inputs.range.clone())),
                ),
            )
    }

    fn brute_force(&self, cx: &mut Context<Self>) -> Div {
        let num = |row: Setting, i: &Entity<TextInput>, min: u32, unit: SharedString, cx: &App| {
            row.err(parse_num(i.read(cx).text(), min).err()).end(kit::number(i.clone(), unit))
        };
        let minutes = || t("דקות", "minutes");
        let i = &self.inputs;
        let numbers = kit::stack(vec![
            num(kit::setting(t("ניסיונות עד חסימה", "Failures before a ban"))
                    .sub(t("כמה סיסמאות שגויות מאותה כתובת", "Wrong passwords from the same address")), &i.threshold, 1, t("ניסיונות", "attempts"), cx),
            num(kit::setting(t("בתוך", "Within"))
                    .sub(t("ניסיונות ישנים יותר לא נספרים", "Older attempts are not counted")), &i.window, 1, minutes(), cx),
            num(kit::setting(t("אורך החסימה", "Ban for")).sub(t("אחריה הכתובת משתחררת לבד. 0: לתמיד", "Then the address is freed by itself. 0: for good")), &i.ban, 0, minutes(), cx),
        ]);
        kit::group(t("חסימה אוטומטית", "Automatic banning"))
            .child(
                kit::spot(
                    kit::Spot::BruteForce,
                    kit::setting(t("לחסום מי שמנחש סיסמאות", "Ban password guessers"))
                        .icon(Icon::Block)
                        .sub(t("כתובות ברשת המקומית לא נחסמות אף פעם", "Addresses on the local network are never banned"))
                        .card(kit::toggle("bf-enabled", self.bf_enabled).on_click(cx.listener(|this, _, _, cx| {
                            this.bf_enabled = !this.bf_enabled;
                            cx.notify();
                        }))),
                ),
            )
            .child(numbers.when(!self.bf_enabled, |d| d.opacity(0.5)))
    }

    fn danger_zone(cx: &mut Context<Self>) -> Div {
        kit::group(t("הסרה", "Removal")).child(
            kit::setting(t("הסרת השירות", "Uninstall the service"))
                .icon(Icon::Server)
                .sub(t("הגישה תצומצם ל\"מורשים תמיד\", והחסימה והבוט ייעצרו", "Access is limited to \"Always allowed\", and banning and the bot stop"))
                .card(kit::button("svc-uninstall", t("הסר", "Uninstall"), Variant::DangerQuiet).on_click(cx.listener(|_, _, _, cx| {
                    confirm(
                        cx,
                        t("להסיר את השירות?", "Uninstall the service?"),
                        t(
                            "השירות ייעצר ויוסר, ורק כתובות ב\"מורשים תמיד\" יוכלו להתחבר. בנעילת חירום הגישה תישאר סגורה לכולם. אם התחברת מרחוק והכתובת שלך לא ברשימה, ייתכן שתינעל בחוץ. אחרי ההסרה אפשר לשנות את הגישה בחומת האש של Windows.",
                            "The service is stopped and removed, and only addresses in \"Always allowed\" can connect. In an emergency lockdown, access stays closed to everyone. If you are connected remotely and your address is not on the list, you may be locked out. After the removal you can change the access in Windows Firewall.",
                        ),
                        t("הסר את השירות", "Uninstall the service"),
                        true,
                        |_, cx| uninstall(cx),
                    )
                }))),
        )
    }

    fn about(&self, cx: &App) -> Div {
        let version = self.store.read(cx).status.as_ref().map(|s| s.version.clone()).unwrap_or_else(|| "?".into());
        kit::group(t("אודות", "About")).child(
            kit::setting("RdpGuard".into())
                .icon(Icon::Info)
                .sub(t("ניהול ואבטחה של שולחן עבודה מרוחק ב-Windows", "Remote Desktop management and security for Windows"))
                .card(kit::para(t(format!("גרסה {version}"), format!("Version {version}")))),
        )
    }
}

/// Send the validated settings; on success optionally apply the default, then reload the store
/// (which also switches the UI language if it changed).
///
/// The service takes the settings whole, so they are read again first and only this part's fields
/// are replaced: the form's copy of what other pages edit may be old.
fn commit(this: WeakEntity<SettingsPage>, s: Settings, apply: bool, cx: &mut App) {
    call(cx, Request::GetSettings, move |r, cx| match r {
        Ok(Response::Settings(mut now)) => {
            let Ok(part) = this.read_with(cx, |p, _| p.part) else { return };
            part.put(&mut now, &s);
            send(this, now, apply, cx)
        }
        Ok(_) => toast(cx, t("תשובה לא צפויה מהשירות", "Unexpected reply from the service"), ToastKind::Error),
        Err(e) => toast(cx, e, ToastKind::Error),
    });
}

fn send(this: WeakEntity<SettingsPage>, s: Settings, apply: bool, cx: &mut App) {
    let saved = s.clone();
    call(cx, Request::SetSettings(s), move |r, cx| {
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                toast(cx, e, ToastKind::Error);
                return;
            }
        };
        let _ = this.update(cx, |p, cx| {
            p.base = Some(saved);
            cx.notify();
        });
        if apply {
            call(cx, Request::ApplyDefaultNow, |r, cx| {
                match r {
                    Ok(Response::ApplyDefault(o)) => toast(cx, outcome_text(o), ToastKind::Ok),
                    Ok(_) => toast(cx, t("ההגדרות נשמרו.", "Settings saved."), ToastKind::Ok),
                    Err(e) => toast(cx, e, ToastKind::Error),
                }
                super::refresh(cx);
            });
        } else if let Response::ApplyDefault(o) = r {
            // The default changed, so the service already applied it.
            toast(cx, outcome_text(o), ToastKind::Ok);
            super::refresh(cx);
        } else {
            toast(cx, t("ההגדרות נשמרו.", "Settings saved."), ToastKind::Ok);
        }
        super::load_settings(cx);
    });
}

fn uninstall(cx: &mut App) {
    if super::demo::enabled() {
        toast(cx, t("מצב הדגמה: השירות לא הוסר.", "Demo mode: the service was not removed."), ToastKind::Info);
        return;
    }
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let r = bg.spawn(async { rdpguard_core::service::uninstall().map_err(|e| format!("{e:#}")) }).await;
        cx.update(|cx| {
            match r {
                Ok(()) => toast(cx, t("השירות הוסר.", "Service uninstalled."), ToastKind::Ok),
                Err(e) => toast(cx, e, ToastKind::Error),
            }
            super::refresh(cx);
        });
    })
    .detach();
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.base.is_some() && self.build(cx).map_or(true, |s| Some(&s) != self.base.as_ref());
        let general = self.part == Part::General;
        // The page has its save button beside the title; a part inside another page, under its rows,
        // without the accent, which belongs to that page's own action.
        let save = row()
            .items_center()
            .gap(px(th::S_12))
            .child(
                kit::button("settings-save", t("שמור", "Save"), if dirty && general { Variant::Primary } else { Variant::Standard })
                    .when(!dirty, kit::disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if dirty {
                            this.save(false, cx)
                        }
                    })),
            );
        let unsaved = dirty.then(|| kit::small(t("יש שינויים שלא נשמרו", "Unsaved changes")));
        let error = self
            .load_error
            .clone()
            .map(|e| kit::banner(kit::Tone::Bad, t("שגיאה בטעינת ההגדרות", "Could not load the settings"), Some(e)));
        let rows = match self.part {
            Part::General => {
                let body = kit::groups()
                    .children(error)
                    .child(self.general(cx))
                    .child(self.about(cx))
                    // Removing the service works on this computer only.
                    .when(self.store.read(cx).link.is_none(), |d| d.child(Self::danger_zone(cx)));
                let actions = row().items_center().gap(px(th::S_12)).children(unsaved).child(save).into_any_element();
                return kit::page_with_pinned_title("settings", t("הגדרות", "Settings"), Some(actions), body);
            }
            Part::Access => self.access(cx),
            Part::Bans => self.brute_force(cx),
        };
        kit::groups().children(error).child(rows.child(row().items_center().gap(px(th::S_12)).pt(px(th::S_8)).child(div().flex_1()).children(unsaved).child(save)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_saves_only_its_own_fields() {
        let mut form = Settings { language: "en".into(), suppress_internet_warning: true, default_state: Scope::RemoteSystems, local_network_range: "10.0.0.0/8".into(), ..Default::default() };
        form.brute_force.threshold = 99;
        form.telegram.allowed_chat_ids = vec![1];
        let d = Settings::default();
        let saved = |p: Part| {
            let mut now = d.clone();
            p.put(&mut now, &form);
            now
        };
        assert_eq!(saved(Part::General), Settings { language: "en".into(), suppress_internet_warning: true, ..d.clone() });
        assert_eq!(saved(Part::Access), Settings { default_state: Scope::RemoteSystems, local_network_range: "10.0.0.0/8".into(), ..d.clone() });
        assert_eq!(saved(Part::Bans), Settings { brute_force: form.brute_force.clone(), ..d.clone() });
    }
}
