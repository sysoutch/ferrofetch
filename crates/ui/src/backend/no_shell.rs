//! What the app's own page talks to when the shell's global is missing: nothing. Every
//! command fails with `NO_ENGINE` and no event ever comes, so the page shows its
//! failed-start screen. There is deliberately no demo data to fall back on here: lists
//! that look real but are not the user's would be worse than an error.

use async_trait::async_trait;
use ferrofetch_shared::{Countdown, EngineEvent};
use serde_json::Value;

use super::{check_command, Backend, NO_ENGINE};

pub struct NoShell;

#[async_trait(?Send)]
impl Backend for NoShell {
    async fn call(&self, cmd: &'static str, _args: Value) -> Result<Value, String> {
        check_command(cmd);
        Err(NO_ENGINE.to_string())
    }

    fn on_event(&self, _f: Box<dyn Fn(EngineEvent)>) {}

    fn on_countdown(&self, _f: Box<dyn Fn(Countdown)>) {}
}
