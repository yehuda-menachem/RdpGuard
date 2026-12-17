//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct SettingsPage;

impl SettingsPage {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        SettingsPage
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("settings", t("settings", "settings"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
