//! The Telegram bot's settings, a part of the remote management page. Saves on its own: it reads the
//! service's current settings and replaces only the Telegram part.

use super::kit::{self, Icon, Setting, Variant, row};
use super::settings::text_box;
use super::text_input::TextInput;
use super::{Store, ToastKind, call, store, t, theme as th, toast};
use gpui::{AnyElement, App, Context, Div, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::TelegramSettings;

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

pub struct TelegramPanel {
    store: Entity<Store>,
    /// Last values read from (or saved to) the service; None until it answers.
    base: Option<TelegramSettings>,
    enabled: bool,
    notify_sessions: bool,
    notify_bans: bool,
    show_token: bool,
    token: Entity<TextInput>,
    chats: Entity<TextInput>,
}

impl TelegramPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = store(cx);
        cx.observe(&store, |this, _, cx| this.sync(cx)).detach();
        let mut this = TelegramPanel {
            store,
            base: None,
            enabled: false,
            notify_sessions: false,
            notify_bans: false,
            show_token: false,
            token: text_box("123456:ABC…", cx),
            chats: text_box("123456789, -100200300", cx),
        };
        this.sync(cx);
        this
    }

    /// Fill the form when the service's values changed. The store notifies every second, so the
    /// same values again must not touch what is being typed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(tg) = self.store.read(cx).settings.as_ref().map(|s| s.telegram.clone()) else { return };
        if self.base.as_ref() == Some(&tg) {
            return;
        }
        self.enabled = tg.enabled;
        self.notify_sessions = tg.notify_sessions;
        self.notify_bans = tg.notify_bans;
        self.token.update(cx, |i, cx| i.set_text(tg.bot_token.clone(), cx));
        let chats = tg.allowed_chat_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        self.chats.update(cx, |i, cx| i.set_text(chats, cx));
        self.base = Some(tg);
        cx.notify();
    }

    /// The form's values, or the first validation error.
    fn build(&self, cx: &App) -> Result<TelegramSettings, SharedString> {
        let allowed_chat_ids = parse_chats(self.chats.read(cx).text())?;
        let bot_token = self.token.read(cx).text().trim().to_string();
        if self.enabled && bot_token.is_empty() {
            return Err(t("כדי להפעיל את הבוט יש להזין טוקן.", "Enter a bot token to enable the bot."));
        }
        Ok(TelegramSettings { enabled: self.enabled, bot_token, allowed_chat_ids, notify_sessions: self.notify_sessions, notify_bans: self.notify_bans })
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let tg = match self.build(cx) {
            Ok(tg) => tg,
            Err(e) => return toast(cx, e, ToastKind::Error),
        };
        let this = cx.weak_entity();
        call(cx, Request::GetSettings, move |r, cx| {
            let mut s = match r {
                Ok(Response::Settings(s)) => s,
                Ok(_) => return toast(cx, t("תשובה לא צפויה מהשירות", "Unexpected reply from the service"), ToastKind::Error),
                Err(e) => return toast(cx, e, ToastKind::Error),
            };
            s.telegram = tg.clone();
            call(cx, Request::SetSettings(s.clone()), move |r, cx| {
                if let Err(e) = r {
                    return toast(cx, e, ToastKind::Error);
                }
                let _ = this.update(cx, |p, cx| {
                    p.base = Some(tg);
                    cx.notify();
                });
                // Together with `base`, so `sync` does not put the old values back in the form.
                store(cx).update(cx, |st, cx| {
                    st.settings = Some(s);
                    cx.notify();
                });
                toast(cx, t("הגדרות הבוט נשמרו.", "Bot settings saved."), ToastKind::Ok);
            });
        });
    }

    fn save_row(&self, cx: &mut Context<Self>) -> Div {
        let dirty = self.build(cx).map_or(true, |tg| Some(&tg) != self.base.as_ref());
        row()
            .pt(px(th::S_8))
            .items_center()
            .gap(px(th::S_12))
            .child(
                kit::button("tg-save", t("שמור", "Save"), if dirty { Variant::Primary } else { Variant::Standard })
                    .when(!dirty, kit::disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if dirty {
                            this.save(cx)
                        }
                    })),
            )
            .when(dirty, |d| d.child(kit::small(t("יש שינויים שלא נשמרו", "Unsaved changes"))))
    }

    fn body(&self, cx: &mut Context<Self>) -> Div {
        let token = self.token.read(cx).text().to_string();
        let token_len = token.trim().chars().count();
        let chats = self.chats.read(cx).text().to_string();
        let token_box: AnyElement = if self.show_token {
            div().w(px(270.)).child(self.token.clone()).into_any_element()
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
        let token_err = (self.enabled && token_len == 0)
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
                .end(div().w(px(270.)).child(self.chats.clone())),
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
                    .card(kit::toggle("tg-enabled", self.enabled).on_click(cx.listener(|this, _, _, cx| {
                        this.enabled = !this.enabled;
                        cx.notify();
                    }))),
            )
            .child(bot)
            .child(alerts.when(!self.enabled, |d| d.opacity(0.5)))
            .child(self.save_row(cx))
            // Setup steps are for whoever has not connected a bot yet.
            .when(token_len == 0, |d| d.child(guide))
    }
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

impl Render for TelegramPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.base.is_none() {
            return kit::group(t("בוט טלגרם", "Telegram bot")).child(kit::card().child(kit::empty(t("טוען…", "Loading…"))));
        }
        self.body(cx)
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
