//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct Lists;

impl Lists {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Lists
    }
}

impl Render for Lists {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("lists", t("lists", "lists"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
