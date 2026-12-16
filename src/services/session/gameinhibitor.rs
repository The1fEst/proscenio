use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::listeners::Subscription;
use crate::core::{config, watch};
use crate::services::hyprland::games::Games;
use crate::services::session::start_inhibitor;

type Guard = Box<dyn Any>;

struct InhibitorGuard(crate::core::process::Running);

impl Drop for InhibitorGuard {
    fn drop(&mut self) {
        self.0.stop();
    }
}

pub struct GameInhibitor {
    games: Games,
    is_enabled: Box<dyn Fn() -> bool>,
    start: Box<dyn Fn() -> Option<Guard>>,
    guard: RefCell<Option<Guard>>,
    subscription: RefCell<Option<Subscription>>,
    watch: RefCell<Option<watch::Watch>>,
}

impl GameInhibitor {
    pub fn new(games: &Games) -> Rc<Self> {
        let inhibitor = Self::from_parts(
            games,
            Box::new(|| config::value_bool(config::GAMES_KEEP_SCREEN_ON, false)),
            Box::new(|| {
                start_inhibitor("Game on screen")
                    .map(|running| Box::new(InhibitorGuard(running)) as Guard)
            }),
        );
        inhibitor
            .watch
            .replace(Some(watch::config(config::GAMES_KEEP_SCREEN_ON, {
                let inhibitor = Rc::downgrade(&inhibitor);
                move || {
                    if let Some(inhibitor) = inhibitor.upgrade() {
                        inhibitor.follow();
                    }
                }
            })));
        inhibitor
    }

    fn from_parts(
        games: &Games,
        is_enabled: Box<dyn Fn() -> bool>,
        start: Box<dyn Fn() -> Option<Guard>>,
    ) -> Rc<Self> {
        let inhibitor = Rc::new(GameInhibitor {
            games: games.clone(),
            is_enabled,
            start,
            guard: RefCell::new(None),
            subscription: RefCell::new(None),
            watch: RefCell::new(None),
        });
        inhibitor.subscription.replace(Some(games.subscribe({
            let inhibitor = Rc::downgrade(&inhibitor);
            move || {
                if let Some(inhibitor) = inhibitor.upgrade() {
                    inhibitor.follow();
                }
            }
        })));
        inhibitor.follow();
        inhibitor
    }

    fn follow(&self) {
        let should_hold = (self.is_enabled)() && self.games.is_any_on_screen();
        let is_held = self.guard.borrow().is_some();
        match (should_hold, is_held) {
            (true, false) => {
                let guard = (self.start)();
                self.guard.replace(guard);
            }
            (false, true) => {
                self.guard.take();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::hyprland::games::Game;
    use std::cell::Cell;

    struct FakeGuard(Rc<Cell<u32>>);

    impl Drop for FakeGuard {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    fn build_game(monitor: Option<&str>) -> Game {
        Game {
            visible_monitor: monitor.map(str::to_owned),
            ..Game::default()
        }
    }

    struct Fixture {
        games: Games,
        is_enabled: Rc<Cell<bool>>,
        starts: Rc<Cell<u32>>,
        guards: Rc<Cell<u32>>,
        inhibitor: Rc<GameInhibitor>,
    }

    fn build_fixture(is_enabled: bool) -> Fixture {
        let games = Games::new_detached(Vec::new());
        let is_enabled = Rc::new(Cell::new(is_enabled));
        let starts = Rc::new(Cell::new(0));
        let guards = Rc::new(Cell::new(0));
        let inhibitor = GameInhibitor::from_parts(
            &games,
            Box::new({
                let is_enabled = is_enabled.clone();
                move || is_enabled.get()
            }),
            Box::new({
                let starts = starts.clone();
                let guards = guards.clone();
                move || {
                    starts.set(starts.get() + 1);
                    guards.set(guards.get() + 1);
                    Some(Box::new(FakeGuard(guards.clone())) as Guard)
                }
            }),
        );
        Fixture {
            games,
            is_enabled,
            starts,
            guards,
            inhibitor,
        }
    }

    #[test]
    fn the_inhibitor_is_held_exactly_while_a_game_is_on_screen() {
        let fixture = build_fixture(true);
        assert_eq!(fixture.guards.get(), 0);
        fixture.games.replace_all(vec![build_game(Some("DP-1"))]);
        assert_eq!((fixture.starts.get(), fixture.guards.get()), (1, 1));
        fixture
            .games
            .replace_all(vec![build_game(Some("DP-1")), build_game(Some("DP-2"))]);
        assert_eq!((fixture.starts.get(), fixture.guards.get()), (1, 1));
        fixture
            .games
            .replace_all(vec![build_game(None), build_game(Some("DP-2"))]);
        assert_eq!(fixture.guards.get(), 1);
        fixture
            .games
            .replace_all(vec![build_game(None), build_game(None)]);
        assert_eq!(fixture.guards.get(), 0);
        fixture.games.replace_all(vec![build_game(Some("DP-1"))]);
        assert_eq!((fixture.starts.get(), fixture.guards.get()), (2, 1));
        fixture.games.replace_all(Vec::new());
        assert_eq!(fixture.guards.get(), 0);
    }

    #[test]
    fn the_switch_alone_decides_whether_a_game_on_screen_holds_the_inhibitor() {
        let fixture = build_fixture(false);
        fixture.games.replace_all(vec![build_game(Some("DP-1"))]);
        assert_eq!(fixture.guards.get(), 0);
        fixture.is_enabled.set(true);
        fixture.inhibitor.follow();
        assert_eq!(fixture.guards.get(), 1);
        fixture.is_enabled.set(false);
        fixture.inhibitor.follow();
        assert_eq!(fixture.guards.get(), 0);
    }

    #[test]
    fn a_game_already_on_screen_holds_the_inhibitor_from_the_start() {
        let games = Games::new_detached(vec![build_game(Some("DP-1"))]);
        let guards = Rc::new(Cell::new(0));
        let _inhibitor = GameInhibitor::from_parts(
            &games,
            Box::new(|| true),
            Box::new({
                let guards = guards.clone();
                move || {
                    guards.set(guards.get() + 1);
                    Some(Box::new(FakeGuard(guards.clone())) as Guard)
                }
            }),
        );
        assert_eq!(guards.get(), 1);
    }
}
