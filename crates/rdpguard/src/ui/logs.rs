//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct Logs;

impl Logs {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Logs
    }
}

impl Render for Logs {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("logs", t("logs", "logs"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
