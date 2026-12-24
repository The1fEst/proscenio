use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::core::process::Running;

thread_local! {
    static SWITCHES: RefCell<Vec<Weak<InhibitorSwitch>>> = RefCell::default();
}

pub trait Inhibition {
    fn release(self: Box<Self>, on_released: Box<dyn FnOnce()>);
}

pub type Guard = Box<dyn Inhibition>;

pub struct InhibitorGuard(pub Running);

impl Inhibition for InhibitorGuard {
    fn release(mut self: Box<Self>, on_released: Box<dyn FnOnce()>) {
        self.0.stop_then(on_released);
    }
}

impl Drop for InhibitorGuard {
    fn drop(&mut self) {
        self.0.stop();
    }
}

pub struct InhibitorSwitch {
    start: Box<dyn Fn() -> Option<Guard>>,
    guard: RefCell<Option<Guard>>,
    is_wanted: Cell<bool>,
    is_paused: Cell<bool>,
}

impl InhibitorSwitch {
    pub fn new(start: impl Fn() -> Option<Guard> + 'static) -> Rc<Self> {
        let switch = Rc::new(InhibitorSwitch {
            start: Box::new(start),
            guard: RefCell::new(None),
            is_wanted: Cell::new(false),
            is_paused: Cell::new(false),
        });
        SWITCHES.with_borrow_mut(|switches| {
            switches.retain(|switch| switch.strong_count() > 0);
            switches.push(Rc::downgrade(&switch));
        });
        switch
    }

    pub fn set_held(&self, should_hold: bool) -> bool {
        self.is_wanted.set(should_hold);
        if !should_hold {
            self.guard.take();
            return true;
        }
        if self.is_paused.get() {
            return true;
        }
        if self.guard.borrow().is_none() {
            let guard = (self.start)();
            self.guard.replace(guard);
        }
        self.guard.borrow().is_some()
    }

    fn pause(&self, on_released: Box<dyn FnOnce()>) {
        self.is_paused.set(true);
        match self.guard.take() {
            Some(guard) => guard.release(on_released),
            None => on_released(),
        }
    }

    fn resume(&self) {
        if self.is_paused.replace(false) {
            self.set_held(self.is_wanted.get());
        }
    }
}

fn list_switches() -> Vec<Rc<InhibitorSwitch>> {
    SWITCHES.with_borrow(|switches| switches.iter().filter_map(Weak::upgrade).collect())
}

pub fn pause_all(on_released: impl FnOnce() + 'static) {
    let switches = list_switches();
    let pending_count = Rc::new(Cell::new(switches.len() + 1));
    let on_released = Rc::new(Cell::new(Some(on_released)));
    let count_down = move || {
        pending_count.set(pending_count.get() - 1);
        if pending_count.get() == 0
            && let Some(on_released) = on_released.take()
        {
            on_released();
        }
    };
    for switch in switches {
        switch.pause(Box::new(count_down.clone()));
    }
    count_down();
}

pub fn resume_all() {
    for switch in list_switches() {
        switch.resume();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Releases = Rc<RefCell<Vec<Box<dyn FnOnce()>>>>;

    struct FakeGuard {
        guard_count: Rc<Cell<u32>>,
        releases: Releases,
    }

    impl Inhibition for FakeGuard {
        fn release(self: Box<Self>, on_released: Box<dyn FnOnce()>) {
            self.releases.borrow_mut().push(on_released);
        }
    }

    impl Drop for FakeGuard {
        fn drop(&mut self) {
            self.guard_count.set(self.guard_count.get() - 1);
        }
    }

    fn build_switch(guard_count: &Rc<Cell<u32>>, releases: &Releases) -> Rc<InhibitorSwitch> {
        let (guard_count, releases) = (guard_count.clone(), releases.clone());
        InhibitorSwitch::new(move || {
            guard_count.set(guard_count.get() + 1);
            Some(Box::new(FakeGuard {
                guard_count: guard_count.clone(),
                releases: releases.clone(),
            }))
        })
    }

    #[test]
    fn a_pause_ends_only_after_every_held_inhibitor_has_exited() {
        let (guard_count, releases) = (Rc::default(), Releases::default());
        let first_switch = build_switch(&guard_count, &releases);
        let second_switch = build_switch(&guard_count, &releases);
        let _idle_switch = build_switch(&guard_count, &releases);
        first_switch.set_held(true);
        second_switch.set_held(true);
        let is_released = Rc::new(Cell::new(false));
        pause_all({
            let is_released = is_released.clone();
            move || is_released.set(true)
        });
        for release in releases.take() {
            assert!(!is_released.get());
            release();
        }
        assert!(is_released.get());
    }

    #[test]
    fn a_resume_takes_again_only_the_inhibitors_still_asked_for() {
        let (guard_count, releases) = (Rc::default(), Releases::default());
        let kept_switch = build_switch(&guard_count, &releases);
        let ended_switch = build_switch(&guard_count, &releases);
        kept_switch.set_held(true);
        ended_switch.set_held(true);
        pause_all(|| {});
        assert!(kept_switch.set_held(true));
        ended_switch.set_held(false);
        assert_eq!(guard_count.get(), 0);
        resume_all();
        assert_eq!(guard_count.get(), 1);
    }
}
