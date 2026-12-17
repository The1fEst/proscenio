use gtk4::glib;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use crate::core::i18n::{tr, trf};
use crate::core::process;
use crate::panels::settings::content::Context;
use crate::platform::system::mayidopermissions::{self as permissions, Event, Failure};

const LOG_LIMIT: usize = 50;
const OWNER: &str = "mayido";

type Listener = Box<dyn Fn(&Update)>;

pub enum Update {
    LogChanged,
    GrantsChanged,
    Failure(Failure),
}

#[derive(Default)]
struct EventLog {
    lines: VecDeque<String>,
}

impl EventLog {
    fn push(&mut self, time: &str, line: &str) {
        self.lines.push_front(format!("{time}  {line}"));
        self.lines.truncate(LOG_LIMIT);
    }

    fn text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        lines.join("\n")
    }
}

pub struct Watcher {
    log: RefCell<EventLog>,
    process: RefCell<Option<process::Running>>,
    id: Cell<u64>,
    listener: RefCell<Option<Listener>>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn describe_event(event: &Event) -> String {
    match event {
        Event::Request { app, kinds } => trf("%1 asked for %2 input", &[app, kinds]),
        Event::Grant { app, choice } => trf("Decision for %1: %2", &[app, choice]),
        Event::Revoke { app, reason } => trf("Revoked %1: %2", &[app, reason]),
        Event::Deny { app, reason } if app.is_empty() => trf("Denied: %1", &[reason]),
        Event::Deny { app, reason } => trf("Denied %1: %2", &[app, reason]),
        Event::Timeout { app } => trf("The prompt for %1 timed out", &[app]),
    }
}

impl Watcher {
    pub fn find_or_create(context: &Context) -> Rc<Watcher> {
        let existing_watcher = context
            .shared
            .borrow()
            .as_ref()
            .and_then(|(_, shared)| shared.clone().downcast::<Watcher>().ok());
        if let Some(watcher) = existing_watcher {
            return watcher;
        }
        let watcher = Rc::new(Watcher {
            log: RefCell::default(),
            process: RefCell::new(None),
            id: Cell::new(0),
            listener: RefCell::new(None),
        });
        let shared: Rc<dyn Any> = watcher.clone();
        context.shared.replace(Some((OWNER, shared)));
        watcher
    }

    pub fn listen(&self, listener: impl Fn(&Update) + 'static) {
        self.listener.replace(Some(Box::new(listener)));
    }

    pub fn log_text(&self) -> String {
        let log = self.log.borrow();
        if log.lines.is_empty() {
            return tr("No events yet");
        }
        log.text()
    }

    pub fn start(self: &Rc<Self>) {
        if self.process.borrow().is_some() {
            return;
        }
        let Some(mut running) = process::start(permissions::build_watch_command()) else {
            self.notify(&Update::Failure(Failure::Other(String::new())));
            return;
        };
        let Some(stdout) = running.child.stdout.take() else {
            running.stop();
            self.notify(&Update::Failure(Failure::Other(String::new())));
            return;
        };
        let id = self.id.get() + 1;
        self.id.set(id);
        let this = Rc::downgrade(self);
        process::lines(stdout, move |line| {
            if let Some(this) = this.upgrade() {
                this.receive(id, line);
            }
        });
        self.process.replace(Some(running));
    }

    fn stop(&self) {
        self.id.set(self.id.get() + 1);
        if let Some(mut running) = self.process.take() {
            running.stop();
        }
    }

    fn notify(&self, update: &Update) {
        if let Some(listener) = self.listener.borrow().as_ref() {
            listener(update);
        }
    }

    fn append_log(&self, line: &str) {
        let time = glib::DateTime::now_local()
            .ok()
            .and_then(|time| time.format("%H:%M:%S").ok())
            .unwrap_or_default();
        self.log.borrow_mut().push(&time, line);
        self.notify(&Update::LogChanged);
    }

    fn receive(&self, id: u64, line: Option<&str>) {
        if self.id.get() != id {
            return;
        }
        let Some(line) = line else {
            if self.process.take().is_some() {
                self.append_log(&tr("The event stream ended"));
            }
            return;
        };
        if let Some(event) = permissions::parse_event(line) {
            self.append_log(&describe_event(&event));
            if event.is_grant_change() {
                self.notify(&Update::GrantsChanged);
            }
            return;
        }
        if let Some(failure) = permissions::parse_failure(line) {
            self.notify(&Update::Failure(failure));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_lists_the_newest_events_first_and_keeps_the_last_fifty() {
        let mut log = EventLog::default();
        for number in 0..LOG_LIMIT + 5 {
            log.push("12:00:00", &number.to_string());
        }
        let text = log.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), LOG_LIMIT);
        assert_eq!(lines[0], "12:00:00  54");
        assert_eq!(lines[LOG_LIMIT - 1], "12:00:00  5");
    }
}
