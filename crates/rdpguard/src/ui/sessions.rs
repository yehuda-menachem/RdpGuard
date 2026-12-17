//! TODO: screen not written yet.
use super::{kit, t};
use gpui::{Context, Window, prelude::*};

pub struct Sessions;

impl Sessions {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Sessions
    }
}

impl Render for Sessions {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        kit::page("sessions", t("sessions", "sessions"), None, kit::empty(t("בבנייה", "Coming soon")))
    }
}
