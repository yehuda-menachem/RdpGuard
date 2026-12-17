//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct Bans;

impl Bans {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Bans
    }
}

impl Render for Bans {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("bans", t("bans", "bans"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
