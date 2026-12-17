//! Telegram bot: full remote control + alerts, via Bot API long polling.
//! OWNER: telegram agent. Contract below must keep its signatures.

use crate::ipc::{Request, Response};
use std::sync::Arc;

/// The same handler the pipe server uses: every bot command becomes a `Request`.
pub type Dispatch = Arc<dyn Fn(Request) -> Response + Send + Sync>;

/// Start the bot loop on a background thread. Re-reads settings every cycle, so enabling it or
/// changing the token in Settings takes effect without a restart.
pub fn spawn(_dispatch: Dispatch) {
    todo!()
}

/// Fire-and-forget alert to every allowed chat (no-op when the bot is disabled).
pub fn alert(_text: &str) {
    todo!()
}
