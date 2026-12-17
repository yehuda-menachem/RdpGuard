//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct Diag;

impl Diag {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Diag
    }
}

impl Render for Diag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("diag", t("diag", "diag"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
