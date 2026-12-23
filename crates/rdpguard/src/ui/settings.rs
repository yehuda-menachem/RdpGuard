//! Settings: language, default access state, local range, brute-force protection, the Telegram bot,
//! service removal and About. One Save button validates and sends everything.

use super::home::scope_name;
use super::kit::{self, Icon, MenuItem, Setting, Variant, row};
use super::text_input::TextInput;
use super::{Store, ToastKind, call, confirm, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Div, Entity, FontWeight, SharedString, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{ApplyDefaultOutcome, Scope, Settings};
use rdpguard_core::validate::is_valid_local_range;

/// The text boxes.
struct Inputs {
    range: Entity<TextInput>,
    threshold: Entity<TextInput>,
    window: Entity<TextInput>,
    ban: Entity<TextInput>,
    token: Entity<TextInput>,
    chats: Entity<TextInput>,
}

impl Inputs {
    fn new(cx: &mut Context<SettingsPage>) -> Self {
        Inputs {
            range: text_box("192.168.0.0-192.168.255.255", cx),
            threshold: text_box("5", cx),
            window: text_box("10", cx),
            ban: text_box("60", cx),
            token: text_box("123456:ABC…", cx),
            chats: text_box("123456789, -100200300", cx),
        }
    }

    fn texts(&self, cx: &App) -> [String; 6] {
        [&self.range, &self.threshold, &self.window, &self.ban, &self.token, &self.chats].map(|i| i.read(cx).text().to_string())
    }

    fn set(&self, s: &Settings, cx: &mut Context<SettingsPage>) {
        let put = |i: &Entity<TextInput>, v: String, cx: &mut Context<SettingsPage>| i.update(cx, |i, cx| i.set_text(v, cx));
        put(&self.range, s.local_network_range.clone(), cx);
        put(&self.threshold, s.brute_force.threshold.to_string(), cx);
        put(&self.window, s.brute_force.window_minutes.to_string(), cx);
        put(&self.ban, s.brute_force.ban_minutes.to_string(), cx);
        put(&self.token, s.telegram.bot_token.clone(), cx);
        let chats = s.telegram.allowed_chat_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        put(&self.chats, chats, cx);
    }
}

/// Everything typed here (ranges, numbers, ids) reads left to right in Hebrew too.
fn text_box(placeholder: &str, cx: &mut Context<SettingsPage>) -> Entity<TextInput> {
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

/// Comma / whitespace separated i64 chat ids, de-duplicated in order.
fn parse_chats(text: &str) -> Result<Vec<i64>, SharedString> {
    let mut out: Vec<i64> = Vec::new();
    for part in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let id = part
            .parse::<i64>()
            .map_err(|_| t("מזהי צ'אט חייבים להיות מספרים שלמים, מופרדים בפסיקים.", "Chat IDs must be whole numbers separated by commas."))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Telegram tokens look like `123456789:AA…`: the bot id, a colon and a ~35-character secret.
/// A soft check: it warns inline but never blocks saving.
fn token_warning(token: &str) -> Option<SharedString> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let ok = token.split_once(':').is_some_and(|(id, secret)| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && secret.len() >= 30
            && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    (!ok).then(|| t("זה לא נראה כמו טוקן של בוט (מספר, נקודתיים ומחרוזת ארוכה).", "This doesn't look like a bot token (a number, a colon and a long string)."))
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

pub struct SettingsPage {
    store: Entity<Store>,
    /// Last settings read from (or saved to) the service; unknown to the form = kept as is.
    base: Option<Settings>,
    load_error: Option<SharedString>,
    language: String,
    default_state: Scope,
    suppress: bool,
    bf_enabled: bool,
    tg_enabled: bool,
    notify_sessions: bool,
    notify_bans: bool,
    show_token: bool,
    inputs: Inputs,
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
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
            store: store.clone(),
            base: None,
            load_error: None,
            language: d.language.clone(),
            default_state: d.default_state,
            suppress: d.suppress_internet_warning,
            bf_enabled: d.brute_force.enabled,
            tg_enabled: d.telegram.enabled,
            notify_sessions: d.telegram.notify_sessions,
            notify_bans: d.telegram.notify_bans,
            show_token: false,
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
        self.tg_enabled = s.telegram.enabled;
        self.notify_sessions = s.telegram.notify_sessions;
        self.notify_bans = s.telegram.notify_bans;
        self.inputs.set(&s, cx);
        self.base = Some(s);
        cx.notify();
    }

    /// The form overlaid on the last loaded settings, or the first validation error.
    fn build(&self, cx: &App) -> Result<Settings, SharedString> {
        let Some(mut s) = self.base.clone() else {
            return Err(t("ההגדרות עדיין לא נטענו מהשירות.", "The settings have not been loaded from the service yet."));
        };
        let [range, threshold, window, ban, token, chats] = self.inputs.texts(cx);
        if let Some(e) = range_error(&range) {
            return Err(e);
        }
        let label = |he: &str, en: &str, e: SharedString| t(format!("{he}: {e}"), format!("{en}: {e}"));
        let threshold = parse_num(&threshold, 1).map_err(|e| label("ניסיונות עד חסימה", "Failures before a ban", e))?;
        let window = parse_num(&window, 1).map_err(|e| label("בתוך", "Within", e))?;
        let ban = parse_num(&ban, 0).map_err(|e| label("אורך החסימה", "Ban for", e))?;
        let chats = parse_chats(&chats)?;
        let token = token.trim().to_string();
        if self.tg_enabled && token.is_empty() {
            return Err(t("כדי להפעיל את הבוט יש להזין טוקן.", "Enter a bot token to enable the bot."));
        }
        s.language = self.language.clone();
        s.default_state = self.default_state;
        s.suppress_internet_warning = self.suppress;
        s.local_network_range = range.trim().to_string();
        s.brute_force.enabled = self.bf_enabled;
        s.brute_force.threshold = threshold;
        s.brute_force.window_minutes = window;
        s.brute_force.ban_minutes = ban;
        s.telegram.enabled = self.tg_enabled;
        s.telegram.bot_token = token;
        s.telegram.allowed_chat_ids = chats;
        s.telegram.notify_sessions = self.notify_sessions;
        s.telegram.notify_bans = self.notify_bans;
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
        kit::group(t("כללי", "General"))
            .child(kit::setting(t("שפה", "Language")).icon(Icon::Globe).sub(t("מתחלפת אחרי שמירה", "Changes after you save")).card(language))
            .child(kit::setting(t("מראה", "Appearance")).icon(Icon::Palette).sub(t("עד לסגירת התוכנה. בפתיחה היא לפי Windows", "Until the program closes. It starts in Windows' own mode")).card(theme))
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
        kit::group(t("גישה", "Access"))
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
                kit::setting(t("טווח הרשת המקומית", "Local network range"))
                    .icon(Icon::Network)
                    .sub(t(format!("למשל {} או כתובת בודדת", kit::ltr("10.0.0.0/8")), "For example 10.0.0.0/8, or a single address"))
                    .err(range_error(&range))
                    .card(div().w(px(270.)).child(self.inputs.range.clone())),
            )
            .child(
                kit::setting(t("אזהרה לפני פתיחה לכל האינטרנט", "Warn before opening to the whole internet"))
                    .icon(Icon::Warning)
                    .sub(t("עוצרת פתיחה בטעות. מומלץ להשאיר פועלת", "Stops opening by mistake. Best left on"))
                    .card(kit::toggle("warn-internet", !self.suppress).on_click(cx.listener(|this, _, _, cx| {
                        this.suppress = !this.suppress;
                        cx.notify();
                    }))),
            )
    }

    fn brute_force(&self, cx: &mut Context<Self>) -> Div {
        let num = |row: Setting, i: &Entity<TextInput>, min: u32, unit: SharedString, cx: &App| {
            row.err(parse_num(i.read(cx).text(), min).err()).end(kit::number(i.clone(), unit))
        };
        let minutes = || t("דקות", "minutes");
        let i = &self.inputs;
        let numbers = kit::stack(vec![
            num(kit::setting(t("ניסיונות עד חסימה", "Failures before a ban")), &i.threshold, 1, t("ניסיונות", "attempts"), cx),
            num(kit::setting(t("בתוך", "Within")), &i.window, 1, minutes(), cx),
            num(kit::setting(t("אורך החסימה", "Ban for")).sub(t("0: לתמיד", "0: for good")), &i.ban, 0, minutes(), cx),
        ]);
        kit::group(t("חסימה אוטומטית", "Automatic banning"))
            .child(
                kit::setting(t("לחסום מי שמנחש סיסמאות", "Ban password guessers"))
                    .icon(Icon::Block)
                    .sub(t("כתובות ברשת המקומית לא נחסמות אף פעם", "Addresses on the local network are never banned"))
                    .card(kit::toggle("bf-enabled", self.bf_enabled).on_click(cx.listener(|this, _, _, cx| {
                        this.bf_enabled = !this.bf_enabled;
                        cx.notify();
                    }))),
            )
            .child(numbers.when(!self.bf_enabled, |d| d.opacity(0.5)))
    }

    fn telegram(&self, cx: &mut Context<Self>) -> Div {
        let token = self.inputs.token.read(cx).text().to_string();
        let token_len = token.trim().chars().count();
        let chats = self.inputs.chats.read(cx).text().to_string();
        let token_box: AnyElement = if self.show_token {
            div().w(px(270.)).child(self.inputs.token.clone()).into_any_element()
        } else {
            // Plain flex, not `row()`: the masked value is a machine string and stays LTR in Hebrew.
            kit::tabbable(div().id("tg-token-mask"))
                .w(px(270.))
                .h(px(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .overflow_hidden()
                .rounded(px(th::R_CTL))
                .bg(th::ground())
                .border_1()
                .border_color(th::line_strong())
                .cursor_pointer()
                .hover(|d| d.border_color(th::muted()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_token = true;
                    cx.notify();
                }))
                .child(if token_len == 0 { kit::para(t("לא הוגדר", "Not set")) } else { kit::para("•".repeat(token_len.min(28))) })
                .into_any_element()
        };
        let show = kit::button("tg-show", if self.show_token { t("הסתר", "Hide") } else { t("הצג", "Show") }, Variant::Subtle).on_click(cx.listener(|this, _, _, cx| {
            this.show_token = !this.show_token;
            cx.notify();
        }));
        let token_err = (self.tg_enabled && token_len == 0)
            .then(|| t("בלי טוקן אי אפשר להפעיל את הבוט", "The bot cannot run without a token"))
            .or_else(|| token_warning(&token));
        let switch = |id: &'static str, row: Setting, on: bool, flip: fn(&mut Self)| {
            row.end(kit::toggle(id, on).on_click(cx.listener(move |this, _, _, cx| {
                flip(this);
                cx.notify();
            })))
        };
        let alerts = kit::stack(vec![
            switch("tg-sessions", kit::setting(t("התראה כשמישהו מתחבר ב-RDP", "Alert when someone connects over RDP")), self.notify_sessions, |p| p.notify_sessions = !p.notify_sessions),
            switch("tg-bans", kit::setting(t("התראה כשכתובת נחסמת", "Alert when an address is banned")), self.notify_bans, |p| p.notify_bans = !p.notify_bans),
        ]);
        let bot = kit::stack(vec![
            kit::setting(t("טוקן הבוט", "Bot token"))
                .sub(t(format!("מתקבל מ-{} בטלגרם", kit::ltr("@BotFather")), "You get it from @BotFather in Telegram"))
                .err(token_err)
                .end(row().items_center().gap(px(th::S_4)).child(show).child(token_box)),
            kit::setting(t("מי יכול לשלוט", "Who may control it"))
                .sub(t("מזהי צ'אט, מופרדים בפסיק. לקבוצה: גם מזהה הקבוצה וגם של כל אדם", "Chat IDs, separated by commas. For a group: its ID and each person's too"))
                .err(parse_chats(&chats).err())
                .end(div().w(px(270.)).child(self.inputs.chats.clone())),
        ]);
        let guide = kit::card()
            .child(row().child(kit::strong(t("איך מחברים", "How to connect"))))
            .child(step(
                1,
                t(
                    format!("בטלגרם, פתח שיחה עם {}, שלח {} ועקוב אחר ההוראות. הדבק למעלה את הטוקן שתקבל.", kit::ltr("@BotFather"), kit::ltr("/newbot")),
                    "In Telegram, open a chat with @BotFather, send /newbot and follow the steps. Paste the token you get above.",
                ),
            ))
            .child(step(
                2,
                t("הפעל את הבוט, שמור, ושלח לו הודעה כלשהי. הוא יענה עם מזהה הצ'אט שלך.", "Turn the bot on, save, and send it any message. It replies with your chat ID."),
            ))
            .child(step(
                3,
                t(
                    format!("הוסף את המזהה למי שיכול לשלוט ושמור שוב. {} מציג את הפקודות.", kit::ltr("/help")),
                    "Add that ID to those who may control it and save again. /help lists the commands.",
                ),
            ));
        kit::group(t("בוט טלגרם", "Telegram bot"))
            .child(
                kit::setting(t("שליטה והתראות מטלגרם", "Control and alerts from Telegram"))
                    .icon(Icon::Chat)
                    .sub(t("לפתוח ולסגור גישה מהטלפון, גם מחוץ לבית", "Open and close access from your phone, away from home too"))
                    .card(kit::toggle("tg-enabled", self.tg_enabled).on_click(cx.listener(|this, _, _, cx| {
                        this.tg_enabled = !this.tg_enabled;
                        cx.notify();
                    }))),
            )
            .child(bot)
            .child(alerts.when(!self.tg_enabled, |d| d.opacity(0.5)))
            // Setup steps are for whoever has not connected a bot yet.
            .when(token_len == 0, |d| d.child(guide))
    }

    fn danger_zone(cx: &mut Context<Self>) -> Div {
        kit::group(t("הסרה", "Removal")).child(
            kit::setting(t("הסרת השירות", "Uninstall the service"))
                .icon(Icon::Server)
                .sub(t("גישה פתוחה לא תיסגר לבד, והחסימה והבוט ייעצרו", "Open access will not close on its own, and banning and the bot stop"))
                .card(kit::button("svc-uninstall", t("הסר", "Uninstall"), Variant::DangerQuiet).on_click(cx.listener(|_, _, _, cx| {
                    confirm(
                        cx,
                        t("להסיר את השירות?", "Uninstall the service?"),
                        t(
                            "השירות ייעצר ויוסר. חוקי חומת האש יישארו כמו שהם עכשיו, ו-RdpGuard לא ישנה אותם עד שתתקין את השירות מחדש.",
                            "The service is stopped and removed. The firewall rules stay as they are now, and RdpGuard does not change them until you install the service again.",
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
                .sub(t("גישת RDP לזמן קצוב, דרך חומת האש של Windows", "Time-limited RDP access through the Windows Firewall"))
                .card(kit::para(t(format!("גרסה {version}"), format!("Version {version}")))),
        )
    }
}

/// Send the validated settings; on success optionally apply the default, then reload the store
/// (which also switches the UI language if it changed).
fn commit(this: WeakEntity<SettingsPage>, s: Settings, apply: bool, cx: &mut App) {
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

/// Numbered setup step.
fn step(n: u8, text: SharedString) -> Div {
    row()
        .items_start()
        .gap(px(th::S_8))
        .child(
            div()
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(th::wash_strong())
                .text_size(px(th::FS_12))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(th::muted())
                .child(n.to_string()),
        )
        .child(kit::fill(kit::para(text)).flex_1())
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The one save button, beside the title: it lights up when there is something to save.
        let dirty = self.base.is_some() && self.build(cx).map_or(true, |s| Some(&s) != self.base.as_ref());
        let actions = row()
            .items_center()
            .gap(px(th::S_12))
            .when(dirty, |d| d.child(kit::small(t("יש שינויים שלא נשמרו", "Unsaved changes"))))
            .child(
                kit::button("settings-save", t("שמור", "Save"), if dirty { Variant::Primary } else { Variant::Standard })
                    .when(!dirty, kit::disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if dirty {
                            this.save(false, cx)
                        }
                    })),
            )
            .into_any_element();
        let body = kit::groups()
            .children(
                self.load_error
                    .clone()
                    .map(|e| kit::banner(kit::Tone::Bad, t("שגיאה בטעינת ההגדרות", "Could not load the settings"), Some(e))),
            )
            .child(self.general(cx))
            .child(self.access(cx))
            .child(self.brute_force(cx))
            .child(self.telegram(cx))
            .child(self.about(cx))
            // Removing the service works on this computer only.
            .when(self.store.read(cx).link.is_none(), |d| d.child(Self::danger_zone(cx)));
        kit::page_with_pinned_title("settings", t("הגדרות", "Settings"), Some(actions), body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape() {
        assert!(token_warning("").is_none());
        assert!(token_warning("  123456789:AAHk3vQ2x_Zp-9LmNoPqRsTuVwXyZ012345 ").is_none());
        assert!(token_warning("123456789").is_some());
        assert!(token_warning("abc:AAHk3vQ2x_Zp-9LmNoPqRsTuVwXyZ012345").is_some());
        assert!(token_warning("123:short").is_some());
        assert!(token_warning("123:AAHk3vQ2x Zp-9LmNoPqRsTuVwXyZ012345").is_some());
    }
}
