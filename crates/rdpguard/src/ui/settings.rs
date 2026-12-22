//! Settings: language, default access state, local range, brute-force protection, the Telegram bot,
//! service removal and About. One Save button validates and sends everything.

use super::home::scope_name;
use super::kit::{self, Variant, col, row};
use super::text_input::TextInput;
use super::{Store, ToastKind, call, confirm, is_rtl, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Div, Entity, FontWeight, SharedString, Stateful, WeakEntity, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::{ApplyDefaultOutcome, Scope, Settings};
use rdpguard_core::validate::is_valid_local_range;

/// The text boxes. Recreated when the UI language flips, because a TextInput fixes its direction
/// when it is created.
struct Inputs {
    range: Entity<TextInput>,
    threshold: Entity<TextInput>,
    window: Entity<TextInput>,
    ban: Entity<TextInput>,
    token: Entity<TextInput>,
    chats: Entity<TextInput>,
}

impl Inputs {
    fn new(texts: [String; 6], cx: &mut Context<SettingsPage>) -> Self {
        let [range, threshold, window, ban, token, chats] = texts;
        Inputs {
            range: text_box("192.168.0.0-192.168.255.255", range, cx),
            threshold: text_box("5", threshold, cx),
            window: text_box("10", window, cx),
            ban: text_box("60", ban, cx),
            token: ltr(text_box("123456:ABC…", token, cx), cx),
            chats: ltr(text_box("123456789, -100200300", chats, cx), cx),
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

fn text_box(placeholder: &str, text: String, cx: &mut Context<SettingsPage>) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut i = TextInput::new(placeholder, cx);
        i.set_text(text, cx);
        i
    });
    // Re-render on every keystroke so inline validation follows the text.
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}

/// Machine values (token, id lists) read left-to-right even in Hebrew.
fn ltr(input: Entity<TextInput>, cx: &mut Context<SettingsPage>) -> Entity<TextInput> {
    input.update(cx, |i, _| i.set_ltr(true));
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
    inputs_rtl: bool,
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this: &mut Self, store, cx| {
            if this.inputs_rtl != is_rtl() {
                let texts = this.inputs.texts(cx);
                this.inputs = Inputs::new(texts, cx);
                this.inputs_rtl = is_rtl();
            }
            if this.base.is_none()
                && let Some(s) = store.read(cx).settings.clone()
            {
                this.fill(s, cx);
            }
            cx.notify();
        })
        .detach();
        let d = Settings::default();
        let inputs = Inputs::new(Default::default(), cx);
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
            inputs_rtl: is_rtl(),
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
        let threshold = parse_num(&threshold, 1).map_err(|e| label("כישלונות עד חסימה", "Failures before ban", e))?;
        let window = parse_num(&window, 1).map_err(|e| label("חלון זמן", "Time window", e))?;
        let ban = parse_num(&ban, 0).map_err(|e| label("משך חסימה", "Ban length", e))?;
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
                    "בחרת \"כל הכתובות\" כמצב ברירת המחדל: ה-RDP ייפתח לכל האינטרנט, וכל חלון גישה זמני יחזור למצב פתוח-לחלוטין במקום להיסגר. מומלץ לבחור מצב מגביל. להמשיך בכל זאת?",
                    "You chose \"All addresses\" as the default state: RDP is opened to the whole internet, and every temporary window reverts to fully open instead of closing. A restrictive state is recommended. Continue anyway?",
                ),
            ))
        } else if applies && s.default_state == Scope::CloseRdp && !rdp.has_always_on {
            Some((
                t("סיכון נעילה עצמית", "Self-lockout risk"),
                t(
                    "קבעת את ברירת המחדל ל\"סגור\" ורשימת \"מורשות תמיד\" ריקה. החלה עכשיו תשאיר גישה מקומית בלבד, וייתכן שתינעל החוצה מחיבור מרחוק. להמשיך בכל זאת?",
                    "You set the default to \"Closed\" and the always-on list is empty. Applying it now leaves local access only, and you may lock yourself out of remote connections. Continue anyway?",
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
        let selected = if self.language == "en" { 1 } else { 0 };
        section(t("כללי", "General"), None).child(
            row().items_center().justify_between().gap(px(th::S_12)).child(row_label(t("שפת הממשק", "Interface language"))).child(
                kit::segmented("language", vec![t("עברית", "עברית"), t("English", "English")], selected, move |i, _, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.language = if i == 1 { "en".into() } else { "he".into() };
                        cx.notify();
                    });
                }),
            ),
        )
    }

    fn access(&self, cx: &mut Context<Self>) -> Div {
        let chips = Scope::ALL.map(|s| {
            chip(SharedString::from(format!("default-{s:?}")), scope_name(s), s == self.default_state).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.default_state = s;
                    cx.notify();
                },
            ))
        });
        let range = self.inputs.range.read(cx).text().to_string();
        section(
            t("גישה", "Access"),
            Some(t(
                "לאן חומת האש חוזרת כשחלון גישה נסגר, ומה נחשב לרשת המקומית.",
                "Where the firewall returns when an access window closes, and what counts as the local network.",
            )),
        )
        .child(field_label(t("מצב ברירת מחדל", "Default state")))
        .child(row().flex_wrap().gap(px(th::S_8)).children(chips))
        .child(
            row()
                .items_center()
                .justify_between()
                .gap(px(th::S_16))
                .child(hint(t(
                    "המצב שהחומה חוזרת אליו בסוף כל חלון גישה. מצב חדש מוחל מיד בשמירה (אלא אם חלון גישה פתוח או שיש נעילה).",
                    "The state the firewall returns to after every access window. A new state is applied as soon as you save (unless an access window is open or lockdown is on).",
                )))
                .child(
                    kit::button("apply-default", t("שמור והחל עכשיו", "Save and apply now"), Variant::Standard)
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.save(true, cx))),
                ),
        )
        .child(divider())
        .child(input_field(
            t("טווח רשת מקומית", "Local network range"),
            &self.inputs.range,
            320.,
            Some(t("למשל 192.168.0.0-192.168.255.255, ‏10.0.0.0/8 או כתובת בודדת.", "e.g. 192.168.0.0-192.168.255.255, 10.0.0.0/8, or a single address.")),
            range_error(&range),
        ))
        .child(divider())
        .child(switch_row(
            "suppress-warning",
            t("אל תזהיר לפני פתיחה לכל האינטרנט", "Don't warn before opening to the whole internet"),
            Some(t("מומלץ להשאיר כבוי: האזהרה עוצרת פתיחה בטעות של RDP לכל העולם.", "Best left off: the warning stops RDP from being opened to everyone by mistake.")),
            self.suppress,
            cx.listener(|this, _, _, cx| {
                this.suppress = !this.suppress;
                cx.notify();
            }),
        ))
    }

    fn brute_force(&self, cx: &mut Context<Self>) -> Div {
        let num_err = |i: &Entity<TextInput>, min: u32, cx: &App| parse_num(i.read(cx).text(), min).err();
        let (te, we, be) = (num_err(&self.inputs.threshold, 1, cx), num_err(&self.inputs.window, 1, cx), num_err(&self.inputs.ban, 0, cx));
        let minutes = || Some(t("דקות", "minutes"));
        section(
            t("הגנת Brute-force", "Brute-force protection"),
            Some(t("חסימה אוטומטית של כתובות שנכשלות שוב ושוב בהתחברות.", "Bans addresses that keep failing to log on.")),
        )
        .child(switch_row(
            "bf-enabled",
            t("חסום כתובות עם ניסיונות התחברות כושלים", "Ban addresses with failed logons"),
            Some(t("כתובות מקומיות (רשת פרטית, localhost) לעולם אינן נחסמות.", "Local addresses (private networks, localhost) are never banned.")),
            self.bf_enabled,
            cx.listener(|this, _, _, cx| {
                this.bf_enabled = !this.bf_enabled;
                cx.notify();
            }),
        ))
        .child(
            row()
                .flex_wrap()
                .items_start()
                .gap(px(th::S_24))
                .when(!self.bf_enabled, |d| d.opacity(0.5))
                .child(num_field(t("כישלונות עד חסימה", "Failures before ban"), &self.inputs.threshold, None, None, te))
                .child(num_field(t("בתוך", "Within"), &self.inputs.window, minutes(), None, we))
                .child(num_field(t("משך חסימה", "Ban length"), &self.inputs.ban, minutes(), Some(t("0 = לצמיתות", "0 = permanent")), be)),
        )
    }

    fn telegram(&self, cx: &mut Context<Self>) -> Div {
        let token = self.inputs.token.read(cx).text().to_string();
        let token_len = token.trim().chars().count();
        let chats = self.inputs.chats.read(cx).text().to_string();
        let token_box: AnyElement = if self.show_token {
            div().w(px(360.)).child(self.inputs.token.clone()).into_any_element()
        } else {
            // Plain flex, not `row()`: the masked value is a machine string and stays LTR in Hebrew.
            kit::tabbable(div().id("tg-token-mask"))
                .w(px(360.))
                .h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(th::R_8))
                .bg(th::wash())
                .border_1()
                .border_color(th::line_strong())
                .cursor_pointer()
                .hover(|d| d.border_color(th::muted()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_token = true;
                    cx.notify();
                }))
                .child(if token_len == 0 {
                    kit::small(t("לא הוגדר", "Not set"))
                } else {
                    kit::mono("•".repeat(token_len.min(32))).text_color(th::muted())
                })
                .into_any_element()
        };
        let token_err = (self.tg_enabled && token_len == 0).then(|| t("כדי להפעיל את הבוט יש להזין טוקן.", "Enter a bot token to enable the bot."));
        let token_warn = token_warning(&token);
        let token_hint = (token_err.is_none() && token_warn.is_none())
            .then(|| t("מתקבל מ-\u{200E}@BotFather בטלגרם. לחץ על השדה כדי לערוך.", "You get it from @BotFather in Telegram. Click the field to edit."));
        let switch = |id: &'static str, he: &str, en: &str, on: bool, flip: fn(&mut Self)| {
            switch_row(
                id,
                t(he, en),
                None,
                on,
                cx.listener(move |this, _, _, cx| {
                    flip(this);
                    cx.notify();
                }),
            )
        };
        section(
            t("בוט טלגרם", "Telegram bot"),
            Some(t("שליטה ב-RdpGuard והתראות מצ'אט טלגרם.", "Control RdpGuard and get alerts from a Telegram chat.")),
        )
        .child(switch("tg-enabled", "הפעל את הבוט", "Enable the bot", self.tg_enabled, |p| p.tg_enabled = !p.tg_enabled))
        .child(divider())
        .child(
            col()
                .gap(px(6.))
                .child(field_label(t("טוקן הבוט", "Bot token")))
                .child(
                    row().gap(px(th::S_8)).items_center().child(token_box).child(
                        kit::button(
                            "tg-show",
                            if self.show_token { t("הסתר", "Hide") } else { t("הצג", "Show") },
                            Variant::Standard,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_token = !this.show_token;
                            cx.notify();
                        })),
                    ),
                )
                .children(token_hint.map(hint_small))
                .children(token_err.map(error_text))
                .children(token_warn.map(warn_text)),
        )
        .child(input_field(
            t("מזהי צ'אט מורשים", "Allowed chat IDs"),
            &self.inputs.chats,
            360.,
            Some(t(
                "מספרים מופרדים בפסיקים. רק צ'אטים אלה יכולים לשלוט בבוט ולקבל התראות. בקבוצה צריך להוסיף גם את מזהה הקבוצה וגם את מזהה המשתמש של כל מי שמורשה לשלוט.",
                "Comma-separated numbers. Only these chats may command the bot and receive alerts. For a group, add the group id and the user id of each person allowed to command it.",
            )),
            parse_chats(&chats).err(),
        ))
        .child(divider())
        .child(field_label(t("התראות", "Alerts")))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(th::S_12))
                .when(!self.tg_enabled, |d| d.opacity(0.5))
                .child(switch("tg-sessions", "כשסשן RDP מתחבר", "When an RDP session connects", self.notify_sessions, |p| {
                    p.notify_sessions = !p.notify_sessions
                }))
                .child(switch("tg-bans", "כשכתובת נחסמת", "When an address is banned", self.notify_bans, |p| p.notify_bans = !p.notify_bans)),
        )
        .child(divider())
        .child(field_label(t("איך מחברים", "How to connect")))
        .child(step(
            1,
            t(
                "בטלגרם, פתח שיחה עם \u{200E}@BotFather, שלח \u{200E}/newbot ועקוב אחר ההוראות. הדבק את הטוקן שתקבל בשדה למעלה.",
                "In Telegram, open a chat with @BotFather, send /newbot and follow the steps. Paste the token you get into the field above.",
            ),
        ))
        .child(step(
            2,
            t(
                "הפעל את הבוט, שמור, ושלח לבוט שלך הודעה כלשהי. הוא יענה עם מזהה הצ'אט שלך.",
                "Enable the bot, save, and send your bot any message. It replies with your chat ID.",
            ),
        ))
        .child(step(
            3,
            t(
                "הוסף את המזהה לרשימת הצ'אטים המורשים ושמור שוב. שלח \u{200E}/help לבוט כדי לראות את הפקודות.",
                "Add that ID to the allowed chat IDs and save again. Send /help to the bot to see its commands.",
            ),
        ))
    }

    /// Save bar under the last editable section, so a long form does not end without its action.
    fn save_bar(&self, cx: &mut Context<Self>) -> Div {
        let dirty = self.base.is_some() && self.build(cx).map_or(true, |s| Some(&s) != self.base.as_ref());
        let status = if dirty {
            row()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded_full().bg(th::warn()))
                .child(kit::para(t("יש שינויים שלא נשמרו", "You have unsaved changes")).text_color(th::ink()))
        } else if self.base.is_some() {
            row().child(hint_small(t("כל השינויים נשמרו", "All changes saved")))
        } else {
            row() // Not loaded yet: claim nothing.
        };
        row()
            .items_center()
            .justify_between()
            .gap(px(th::S_12))
            .px(px(th::S_4))
            .child(status)
            .child(
                kit::button("settings-save-bottom", t("שמור הגדרות", "Save settings"), Variant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| this.save(false, cx))),
            )
    }

    fn danger_zone(cx: &mut Context<Self>) -> Div {
        kit::card()
            .gap(px(th::S_16))
            .child(row().child(heading(t("אזור מסוכן", "Danger zone")).text_color(th::danger())))
            .child(
                row()
                    .items_center()
                    .justify_between()
                    .gap(px(th::S_16))
                    .child(
                        col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(th::S_4))
                            .child(row_label(t("הסרת השירות", "Uninstall the service")))
                            .child(hint(t(
                                "מפסיק את כל האכיפה: חלונות גישה לא ייסגרו, ה-Brute-force והבוט ייעצרו. חוקי החומה יישארו במצבם האחרון.",
                                "Stops all enforcement: access windows will not close, brute-force protection and the bot stop. Firewall rules stay in their last state.",
                            ))),
                    )
                    .child(danger_button("svc-uninstall", t("הסר את השירות", "Uninstall service")).on_click(cx.listener(|_, _, _, cx| {
                        confirm(
                            cx,
                            t("להסיר את השירות?", "Uninstall the service?"),
                            t(
                                "השירות ייעצר ויוסר. RdpGuard יפסיק לאכוף את חוקי הגישה עד להתקנה מחדש.",
                                "The service is stopped and removed. RdpGuard stops enforcing access rules until it is reinstalled.",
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
        section(t("אודות", "About"), None)
            .child(row().child(row_label(t(format!("RdpGuard גרסה {version}"), format!("RdpGuard version {version}")))))
            .child(hint(t(
                "בקרת גישת RDP מבוססת-זמן ל-Windows: חלונות גישה, רשימות, הגנת Brute-force, ניטור סשנים ובוט טלגרם. כתוב ב-Rust.",
                "Time-based RDP access control for Windows: access windows, address lists, brute-force protection, session monitoring and a Telegram bot. Written in Rust.",
            )))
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

/// Selectable pill (default-state picker). The active one differs by fill, weight and a dot, not hue alone.
fn chip(id: SharedString, label: SharedString, active: bool) -> Stateful<Div> {
    kit::tabbable(row().id(id))
        .h(px(32.))
        .px(px(th::S_12))
        .gap(px(6.))
        .items_center()
        .rounded(px(th::R_8))
        .border_1()
        .cursor_pointer()
        .text_size(px(th::FS_14))
        .border_color(if active { th::signal() } else { th::line() })
        .bg(if active { th::signal_wash() } else { th::wash() })
        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(th::ink()).child(div().size(px(6.)).rounded_full().bg(th::signal())))
        .when(!active, |d| d.text_color(th::muted()).hover(|d| d.border_color(th::line_strong()).text_color(th::ink())))
        .child(label)
}

/// Outline destructive button: quiet at rest, fills red on hover.
fn danger_button(id: &'static str, label: SharedString) -> Stateful<Div> {
    kit::tabbable(div().id(id))
        .flex_none()
        .h(px(32.))
        .px(px(th::S_16))
        .flex()
        .items_center()
        .rounded(px(th::R_8))
        .border_1()
        .border_color(th::danger())
        .text_color(th::danger())
        .text_size(px(th::FS_14))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(th::danger()).text_color(th::on_signal()))
        .active(|s| s.opacity(0.85))
        .child(label)
}

/// Section title: one step above field labels.
fn heading(text: SharedString) -> Div {
    div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(th::ink()).child(text)
}

/// Label of a whole row (switch, language): full ink, it is the thing being set.
fn row_label(text: SharedString) -> Div {
    kit::para(text).text_color(th::ink())
}

/// Label above a text box.
fn field_label(text: SharedString) -> Div {
    row().child(kit::small(text).text_color(th::muted()).font_weight(FontWeight::MEDIUM))
}

/// Wrapping secondary text on the start side.
fn hint(text: SharedString) -> Div {
    kit::para(text).text_size(px(13.)).flex_1().min_w(px(0.))
}

fn hint_small(text: SharedString) -> Div {
    kit::small(text)
}

fn error_text(e: SharedString) -> Div {
    kit::small(e).text_color(th::danger())
}

fn warn_text(e: SharedString) -> Div {
    kit::small(e).text_color(th::warn())
}

fn divider() -> Div {
    div().h(px(1.)).bg(th::line())
}

/// Label (+ optional hint under it) on the start side, switch on the end side.
fn switch_row(
    id: &'static str,
    label: SharedString,
    sub: Option<SharedString>,
    on: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    row()
        .items_center()
        .justify_between()
        .gap(px(th::S_16))
        .child(col().flex_1().min_w(px(0.)).gap(px(2.)).child(row_label(label)).children(sub.map(hint)))
        .child(kit::toggle(id, on).on_click(on_click))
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
        .child(hint(text))
}

/// Label, a fixed-width text box on the start side, optional hint and inline error.
fn input_field(label: SharedString, input: &Entity<TextInput>, width: f32, hint: Option<SharedString>, err: Option<SharedString>) -> Div {
    col()
        .gap(px(6.))
        .child(field_label(label))
        .child(div().w(px(width)).child(input.clone()))
        .children(if err.is_some() { None } else { hint.map(hint_small) })
        .children(err.map(error_text))
}

/// Short number box with its unit beside it ("10 minutes").
fn num_field(label: SharedString, input: &Entity<TextInput>, unit: Option<SharedString>, hint: Option<SharedString>, err: Option<SharedString>) -> Div {
    col()
        .gap(px(6.))
        .child(field_label(label))
        .child(row().items_center().gap(px(th::S_8)).child(div().w(px(96.)).child(input.clone())).children(unit.map(kit::small)))
        .children(if err.is_some() { None } else { hint.map(hint_small) })
        .children(err.map(error_text))
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = kit::button("settings-save", t("שמור הגדרות", "Save settings"), Variant::Primary)
            .on_click(cx.listener(|this, _, _, cx| this.save(false, cx)))
            .into_any_element();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(th::S_16))
            .children(
                self.load_error
                    .clone()
                    .map(|e| kit::banner(kit::Tone::Bad, t("שגיאה בטעינת ההגדרות", "Could not load the settings"), Some(e))),
            )
            .child(self.general(cx))
            .child(self.access(cx))
            .child(self.brute_force(cx))
            .child(self.telegram(cx))
            .child(self.save_bar(cx))
            .child(self.about(cx))
            // Removing the service works on this computer only.
            .when(self.store.read(cx).link.is_none(), |d| d.child(Self::danger_zone(cx)));
        kit::page("settings", t("הגדרות", "Settings"), Some(actions), body)
    }
}

/// Card with a heading and an optional one-line purpose, both on the start side.
fn section(title: SharedString, desc: Option<SharedString>) -> Div {
    kit::card().gap(px(th::S_16)).child(col().gap(px(th::S_4)).child(heading(title)).children(desc.map(|d| kit::para(d).text_size(px(13.)))))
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
