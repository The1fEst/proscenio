use std::cell::RefCell;
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Finish,
    Cancel,
}

#[derive(Clone, Default)]
pub struct ScrollCapture {
    status: Rc<RefCell<Option<String>>>,
    listeners: Rc<Listeners>,
    commands: Rc<Listeners<Command>>,
}

impl ScrollCapture {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.status.borrow().is_some()
    }

    pub fn status(&self) -> String {
        self.status.borrow().clone().unwrap_or_default()
    }

    pub fn set_status(&self, status: Option<&str>) {
        if self.status.borrow().as_deref() == status {
            return;
        }
        self.status.replace(status.map(str::to_owned));
        self.listeners.notify();
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn subscribe_commands(&self, listener: impl Fn(Command) + 'static) -> Subscription {
        self.commands.add_with(move |command| listener(*command))
    }

    pub fn finish(&self) {
        self.commands.notify_with(&Command::Finish);
    }

    pub fn cancel(&self) {
        self.commands.notify_with(&Command::Cancel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn listeners_hear_each_change_of_status_once() {
        let capture = ScrollCapture::new();
        let heard_count = Rc::new(Cell::new(0));
        let _subscription = capture.subscribe({
            let heard_count = heard_count.clone();
            move || heard_count.set(heard_count.get() + 1)
        });
        assert!(!capture.is_active());
        capture.set_status(Some("120 px"));
        capture.set_status(Some("120 px"));
        assert!(capture.is_active());
        assert_eq!(capture.status(), "120 px");
        capture.set_status(None);
        capture.set_status(None);
        assert!(!capture.is_active());
        assert_eq!(heard_count.get(), 2);
    }

    #[test]
    fn commands_reach_the_subscriber() {
        let capture = ScrollCapture::new();
        let heard = Rc::new(RefCell::new(Vec::new()));
        let _subscription = capture.subscribe_commands({
            let heard = heard.clone();
            move |command| heard.borrow_mut().push(command)
        });
        capture.finish();
        capture.cancel();
        assert_eq!(*heard.borrow(), [Command::Finish, Command::Cancel]);
    }
}
