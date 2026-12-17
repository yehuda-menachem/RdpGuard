//! Settings: language, default access state, local range, brute-force protection, the Telegram bot,
//! service removal and About. One Save button validates and sends everything.

use super::home::scope_name;
use super::kit::{self, Variant, col, row};
use super::text_input::TextInput;
use super::{Store, ToastKind, call, confirm, is_rtl, store, t, theme as th, toast};
use gpui::{App, Context, Div, Entity, FontWeight, SharedString, Stateful, WeakEntity, Window, div, prelude::*, px};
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
        let rdp = self.store.read(cx).status.as_ref().map(|st| st.rdp.clone()).unwrap_or_default();
        let warning = if s.default_state == Scope::RemoteSystems && !was_remote {
            Some((
                t("אזהרת אבטחה — ברירת מחדל מסוכנת", "Security warning — dangerous default"),
                t(
                    "בחרת \"כל הכתובות\" כמצב ברירת המחדל: ה-RDP ייפתח לכל האינטרנט, וכל חלון גישה זמני יחזור למצב פתוח-לחלוטין במקום להיסגר. מומלץ לבחור מצב מגביל. להמשיך בכל זאת?",
                    "You chose \"All addresses\" as the default state: RDP is opened to the whole internet, and every temporary window reverts to fully open instead of closing. A restrictive state is recommended. Continue anyway?",
                ),
            ))
        } else if apply && s.default_state == Scope::CloseRdp && !rdp.has_always_on {
            Some((
                t("סיכון נעילה עצמית", "Self-lockout risk"),
                t(
                    "קבעת את ברירת המחדל ל\"סגור\" ורשימת \"מורשות תמיד\" ריקה. החלה עכשיו תשאיר גישה מקומית בלבד — ייתכן שתינעל החוצה מחיבור מרחוק. להמשיך בכל זאת?",
                    "You set the default to \"Closed\" and the always-on list is empty. Applying it now leaves local access only — you may lock yourself out of remote connections. Continue anyway?",
                ),
            ))
        } else if apply && s.default_state == Scope::WhiteList && !rdp.has_whitelist {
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
        section(t("כללי", "General")).child(
            row().items_center().justify_between().gap(px(th::S_12)).child(kit::para(t("שפה", "Language"))).child(kit::segmented(
                "language",
                vec![t("עברית", "עברית"), t("English", "English")],
                selected,
                move |i, _, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.language = if i == 1 { "en".into() } else { "he".into() };
                        cx.notify();
                    });
                },
            )),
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
        section(t("גישה", "Access"))
            .child(row().child(kit::small(t("מצב ברירת מחדל", "Default state"))))
            .child(row().flex_wrap().gap(px(th::S_8)).children(chips))
            .child(kit::para(t(
                "המצב שהחומה חוזרת אליו בסוף כל חלון גישה.",
                "The state the firewall returns to at the end of every access window.",
            )))
            .child(row().child(
                kit::button("apply-default", t("שמור והחל עכשיו", "Save and apply now"), Variant::Standard)
                    .on_click(cx.listener(|this, _, _, cx| this.save(true, cx))),
            ))
            .child(input_field(
                t("טווח רשת מקומית", "Local network range"),
                &self.inputs.range,
                320.,
                Some(t("למשל 192.168.0.0-192.168.255.255, ‏10.0.0.0/8 או כתובת בודדת.", "e.g. 192.168.0.0-192.168.255.255, 10.0.0.0/8, or a single address.")),
                range_error(&range),
            ))
            .child(kit::toggle_row(
                "suppress-warning",
                t("אל תזהיר לפני פתיחה לכל האינטרנט", "Don't warn before opening to the whole internet"),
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
        section(t("הגנת Brute-force", "Brute-force protection"))
            .child(kit::toggle_row(
                "bf-enabled",
                t("חסום אוטומטית כתובות עם ניסיונות התחברות כושלים", "Automatically ban addresses with failed logons"),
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
                    .gap(px(th::S_16))
                    .child(input_field(t("כישלונות עד חסימה", "Failures before ban"), &self.inputs.threshold, 150., None, te))
                    .child(input_field(t("בתוך (דקות)", "Within (minutes)"), &self.inputs.window, 150., None, we))
                    .child(input_field(t("משך חסימה (דקות, 0 = לצמיתות)", "Ban length (minutes, 0 = permanent)"), &self.inputs.ban, 150., None, be)),
            )
            .child(kit::small(t(
                "כתובות מקומיות (רשת פרטית, localhost) לעולם אינן נחסמות.",
                "Local addresses (private networks, localhost) are never banned.",
            )))
    }

    fn telegram(&self, cx: &mut Context<Self>) -> Div {
        let token_len = self.inputs.token.read(cx).text().chars().count();
        let chats = self.inputs.chats.read(cx).text().to_string();
        let token_box: gpui::AnyElement = if self.show_token {
            div().w(px(360.)).child(self.inputs.token.clone()).into_any_element()
        } else {
            let masked: SharedString = if token_len == 0 {
                t("לא הוגדר", "Not set")
            } else {
                "•".repeat(token_len.min(24)).into()
            };
            row()
                .w(px(360.))
                .h(px(34.))
                .px(px(10.))
                .items_center()
                .rounded(px(th::R_8))
                .bg(th::wash())
                .border_1()
                .border_color(th::line_strong())
                .text_size(px(th::FS_14))
                .text_color(th::muted())
                .child(masked)
                .into_any_element()
        };
        let token_err = (self.tg_enabled && token_len == 0).then(|| t("כדי להפעיל את הבוט יש להזין טוקן.", "Enter a bot token to enable the bot."));
        let toggle = |id: &'static str, he: &str, en: &str, on: bool, flip: fn(&mut Self)| {
            kit::toggle_row(
                id,
                t(he, en),
                on,
                cx.listener(move |this, _, _, cx| {
                    flip(this);
                    cx.notify();
                }),
            )
        };
        section(t("בוט טלגרם", "Telegram bot"))
            .child(toggle("tg-enabled", "הפעל שליטה והתראות דרך טלגרם", "Enable control and alerts via Telegram", self.tg_enabled, |p| {
                p.tg_enabled = !p.tg_enabled
            }))
            .child(
                col()
                    .gap(px(6.))
                    .child(kit::small(t("טוקן הבוט", "Bot token")))
                    .child(
                        row().gap(px(th::S_8)).items_center().child(token_box).child(
                            kit::button(
                                "tg-show",
                                if self.show_token { t("הסתר", "Hide") } else { t("הצג / ערוך", "Show / edit") },
                                Variant::Standard,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_token = !this.show_token;
                                cx.notify();
                            })),
                        ),
                    )
                    .children(token_err.map(error_text)),
            )
            .child(input_field(
                t("מזהי צ'אט מורשים", "Allowed chat IDs"),
                &self.inputs.chats,
                360.,
                Some(t(
                    "מספרים מופרדים בפסיקים. רק צ'אטים אלה יכולים לשלוט בבוט ולקבל התראות.",
                    "Comma-separated numbers. Only these chats may command the bot and receive alerts.",
                )),
                parse_chats(&chats).err(),
            ))
            .child(toggle("tg-sessions", "התראה כשסשן RDP מתחבר", "Alert when an RDP session connects", self.notify_sessions, |p| {
                p.notify_sessions = !p.notify_sessions
            }))
            .child(toggle("tg-bans", "התראה כשכתובת נחסמת", "Alert when an address is banned", self.notify_bans, |p| {
                p.notify_bans = !p.notify_bans
            }))
            .child(
                col()
                    .gap(px(th::S_4))
                    .pt(px(th::S_4))
                    .child(kit::small(t("איך מחברים", "How to connect")))
                    .child(kit::para(t(
                        "1. בטלגרם, פתח שיחה עם \u{200E}@BotFather, שלח \u{200E}/newbot ועקוב אחר ההוראות. העתק את הטוקן שתקבל לשדה למעלה.",
                        "1. In Telegram, open a chat with @BotFather, send /newbot and follow the steps. Paste the token you get into the field above.",
                    )))
                    .child(kit::para(t(
                        "2. הפעל את הבוט, שמור, ושלח לבוט שלך הודעה כלשהי — הוא יענה עם מזהה הצ'אט שלך.",
                        "2. Enable the bot, save, and send your bot any message — it replies with your chat ID.",
                    )))
                    .child(kit::para(t(
                        "3. הוסף את המזהה לרשימת הצ'אטים המורשים ושמור שוב. שלח \u{200E}/help לבוט כדי לראות את הפקודות.",
                        "3. Add that ID to the allowed chat IDs and save again. Send /help to the bot to see its commands.",
                    ))),
            )
    }

    fn service(cx: &mut Context<Self>) -> Div {
        section(t("שירות", "Service"))
            .child(kit::para(t(
                "הסרת השירות מפסיקה את כל האכיפה: חלונות גישה לא ייסגרו, Brute-force והבוט ייעצרו. חוקי החומה יישארו במצבם האחרון.",
                "Uninstalling stops all enforcement: access windows will not close, brute-force protection and the bot stop. Firewall rules stay in their last state.",
            )))
            .child(row().child(kit::button("svc-uninstall", t("הסר את השירות", "Uninstall the service"), Variant::Danger).on_click(
                cx.listener(|_, _, _, cx| {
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
                }),
            )))
    }

    fn about(&self, cx: &App) -> Div {
        let version = self.store.read(cx).status.as_ref().map(|s| s.version.clone()).unwrap_or_else(|| "?".into());
        section(t("אודות", "About"))
            .child(row().child(kit::strong(t(format!("RdpGuard גרסה {version}"), format!("RdpGuard version {version}")))))
            .child(kit::para(t(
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
        if let Err(e) = r {
            toast(cx, e, ToastKind::Error);
            return;
        }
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
        } else {
            toast(cx, t("ההגדרות נשמרו.", "Settings saved."), ToastKind::Ok);
        }
        super::load_settings(cx);
    });
}

fn uninstall(cx: &mut App) {
    if super::demo::enabled() {
        toast(cx, t("מצב הדגמה — השירות לא הוסר.", "Demo mode — the service was not removed."), ToastKind::Info);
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

/// Selectable pill (default-state picker).
fn chip(id: SharedString, label: SharedString, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(th::S_12))
        .flex()
        .items_center()
        .rounded(px(th::R_8))
        .border_1()
        .cursor_pointer()
        .text_size(px(th::FS_14))
        .border_color(if active { th::signal() } else { th::line() })
        .bg(if active { th::signal_wash() } else { th::wash() })
        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(th::ink()))
        .when(!active, |d| d.text_color(th::muted()).hover(|d| d.border_color(th::line_strong())))
        .child(label)
}

fn error_text(e: SharedString) -> Div {
    kit::small(e).text_color(th::danger())
}

/// Label, a fixed-width text box on the start side, optional hint and inline error.
fn input_field(label: SharedString, input: &Entity<TextInput>, width: f32, hint: Option<SharedString>, err: Option<SharedString>) -> Div {
    col()
        .gap(px(6.))
        .child(kit::small(label))
        .child(div().w(px(width)).child(input.clone()))
        .children(hint.map(kit::small))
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
            .child(Self::service(cx))
            .child(self.about(cx));
        kit::page("settings", t("הגדרות", "Settings"), Some(actions), body)
    }
}

/// Card with a heading on the start side (`kit::section` leaves it on the left in Hebrew).
fn section(title: SharedString) -> Div {
    kit::card().child(row().child(kit::strong(title)))
}
