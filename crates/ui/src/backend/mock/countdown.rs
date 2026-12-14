//! The shell's when-finished countdown, played in the browser: a tick a second from
//! `ON_FINISH_COUNTDOWN_SECS` (or the seconds asked for) down to zero, then the closing
//! message. Nothing is ever run; what would have run is remembered for the console
//! (`__ferrofetchMock.countdownRan()`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use ferrofetch_shared::{Countdown, OnFinish, ON_FINISH_COUNTDOWN_SECS};
use leptos::prelude::{set_interval_with_handle, IntervalHandle};

const TICK: Duration = Duration::from_secs(1);

type Listener = Box<dyn Fn(Countdown)>;

#[derive(Default)]
pub struct MockCountdown {
    listeners: RefCell<Vec<Listener>>,
    timer: Cell<Option<IntervalHandle>>,
    /// The actions that reached zero, in order ("sleep", "shutdown").
    pub ran: RefCell<Vec<&'static str>>,
}

impl MockCountdown {
    pub fn listen(&self, f: Listener) {
        self.listeners.borrow_mut().push(f);
    }

    fn send(&self, countdown: Countdown) {
        for listener in self.listeners.borrow().iter() {
            listener(countdown);
        }
    }

    /// Starts a countdown for `action` (a running one is replaced).
    pub fn start(self: &Rc<Self>, action: OnFinish, seconds: Option<u32>) {
        if action == OnFinish::Nothing || action == OnFinish::Quit {
            return;
        }
        self.stop_timer();
        let left = Rc::new(Cell::new(seconds.unwrap_or(ON_FINISH_COUNTDOWN_SECS)));
        self.send(Countdown {
            action,
            seconds_left: left.get(),
        });
        let this = Rc::clone(self);
        let timer = set_interval_with_handle(
            move || {
                let now = left.get().saturating_sub(1);
                left.set(now);
                this.send(Countdown {
                    action,
                    seconds_left: now,
                });
                if now == 0 {
                    this.stop_timer();
                    this.ran.borrow_mut().push(name(action));
                    this.send(Countdown::NONE);
                }
            },
            TICK,
        )
        .ok();
        self.timer.set(timer);
    }

    /// `cancel_on_finish`: stops a countdown, and always closes the dialog.
    pub fn cancel(&self) {
        self.stop_timer();
        self.send(Countdown::NONE);
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.clear();
        }
    }
}

fn name(action: OnFinish) -> &'static str {
    match action {
        OnFinish::Sleep => "sleep",
        OnFinish::Shutdown => "shutdown",
        OnFinish::Quit => "quit",
        OnFinish::Nothing => "nothing",
    }
}

/// The action a console argument names; Shutdown when it names none.
pub fn action_named(kind: &str) -> OnFinish {
    match kind {
        "sleep" => OnFinish::Sleep,
        _ => OnFinish::Shutdown,
    }
}
