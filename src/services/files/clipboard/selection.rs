use super::entry::EntryId;

#[derive(Clone, Debug, PartialEq)]
enum State {
    Empty,
    PendingCapture {
        capture_number: u64,
        has_lost_source: bool,
    },
    Foreign {
        entry: Option<EntryId>,
    },
    Abandoned {
        entry: EntryId,
    },
    Own {
        entry: EntryId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OfferKind {
    Own,
    Unread,
    Data,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    StartCapture(u64),
    FinishCapture,
    RestoreEntry,
}

pub struct SelectionTracker {
    state: State,
    own_entry: Option<EntryId>,
    capture_count: u64,
}

impl SelectionTracker {
    pub fn new(last_entry: Option<EntryId>) -> Self {
        SelectionTracker {
            state: State::Foreign { entry: last_entry },
            own_entry: None,
            capture_count: 0,
        }
    }

    pub fn apply_offer(&mut self, kind: OfferKind) -> Option<Action> {
        match kind {
            OfferKind::Own => {
                self.state = match self.own_entry.clone() {
                    Some(entry) => State::Own { entry },
                    None => State::Foreign { entry: None },
                };
                None
            }
            OfferKind::Unread => {
                self.state = State::Foreign { entry: None };
                None
            }
            OfferKind::Data => {
                self.capture_count += 1;
                self.state = State::PendingCapture {
                    capture_number: self.capture_count,
                    has_lost_source: false,
                };
                Some(Action::StartCapture(self.capture_count))
            }
        }
    }

    pub fn apply_empty(&mut self) -> Option<Action> {
        match &mut self.state {
            State::PendingCapture {
                has_lost_source, ..
            } => {
                *has_lost_source = true;
                Some(Action::FinishCapture)
            }
            State::Foreign { entry: Some(entry) } => {
                self.state = State::Abandoned {
                    entry: entry.clone(),
                };
                Some(Action::RestoreEntry)
            }
            State::Abandoned { .. } => None,
            // The shell still offers its copy, so only a deliberate clear can have emptied the selection.
            State::Own { .. } => {
                self.state = State::Empty;
                None
            }
            State::Foreign { entry: None } | State::Empty => {
                self.state = State::Empty;
                None
            }
        }
    }

    pub fn apply_capture(
        &mut self,
        finished_number: u64,
        entry: Option<EntryId>,
    ) -> Option<Action> {
        let State::PendingCapture {
            capture_number,
            has_lost_source,
        } = self.state
        else {
            return None;
        };
        if capture_number != finished_number {
            return None;
        }
        if !has_lost_source {
            self.state = State::Foreign { entry };
            return None;
        }
        match entry {
            Some(entry) => {
                self.state = State::Abandoned { entry };
                Some(Action::RestoreEntry)
            }
            None => {
                self.state = State::Empty;
                None
            }
        }
    }

    pub fn own(&mut self, entry: EntryId) {
        self.own_entry = Some(entry.clone());
        self.state = State::Own { entry };
    }

    pub fn disown(&mut self) {
        self.own_entry = None;
    }

    pub fn abandoned_entry(&self) -> Option<&EntryId> {
        match &self.state {
            State::Abandoned { entry } => Some(entry),
            _ => None,
        }
    }

    pub fn restorable_entry(&self) -> Option<&EntryId> {
        match &self.state {
            State::Abandoned { entry } | State::Own { entry } => Some(entry),
            State::Foreign { entry } => entry.as_ref(),
            State::Empty | State::PendingCapture { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.state == State::Empty
    }

    pub fn forget_capture(&mut self) {
        if let State::PendingCapture {
            has_lost_source, ..
        } = self.state
        {
            self.state = if has_lost_source {
                State::Empty
            } else {
                State::Foreign { entry: None }
            };
        }
    }

    pub fn forget_abandoned(&mut self) {
        if matches!(self.state, State::Abandoned { .. }) {
            self.state = State::Empty;
        }
    }

    pub fn forget(&mut self, is_forgotten: impl Fn(&EntryId) -> bool) -> bool {
        if self.restorable_entry().is_some_and(&is_forgotten) {
            self.state = match self.state {
                State::Foreign { .. } => State::Foreign { entry: None },
                _ => State::Empty,
            };
        }
        self.own_entry
            .take_if(|entry| is_forgotten(entry))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follow_capture(tracker: &mut SelectionTracker, entry: Option<&EntryId>) -> Option<Action> {
        let Some(Action::StartCapture(capture_number)) = tracker.apply_offer(OfferKind::Data)
        else {
            panic!("data is captured");
        };
        tracker.apply_capture(capture_number, entry.cloned())
    }

    fn create_ids<const COUNT: usize>() -> [EntryId; COUNT] {
        std::array::from_fn(|_| EntryId::generate().unwrap())
    }

    #[test]
    fn a_stored_copy_is_restored_once_its_source_is_gone() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        assert_eq!(follow_capture(&mut tracker, Some(&id)), None);
        assert_eq!(tracker.abandoned_entry(), None);
        assert_eq!(tracker.apply_empty(), Some(Action::RestoreEntry));
        assert_eq!(tracker.abandoned_entry(), Some(&id));
        tracker.own(id.clone());
        assert_eq!(tracker.abandoned_entry(), None);
        assert_eq!(tracker.apply_offer(OfferKind::Own), None);
        assert_eq!(tracker.restorable_entry(), Some(&id));
    }

    #[test]
    fn clearing_the_shells_own_offer_is_respected() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.own(id);
        tracker.apply_offer(OfferKind::Own);
        assert_eq!(tracker.apply_empty(), None);
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn a_source_gone_during_the_capture_is_replaced_once_the_capture_ends() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.apply_offer(OfferKind::Data);
        assert_eq!(tracker.apply_empty(), Some(Action::FinishCapture));
        assert_eq!(
            tracker.apply_capture(1, Some(id.clone())),
            Some(Action::RestoreEntry)
        );
        assert_eq!(tracker.abandoned_entry(), Some(&id));

        tracker.apply_offer(OfferKind::Data);
        tracker.apply_empty();
        assert_eq!(tracker.apply_capture(2, None), None);
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn a_capture_of_a_replaced_selection_changes_nothing() {
        let [older_id, newer_id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.apply_offer(OfferKind::Data);
        tracker.apply_offer(OfferKind::Data);
        assert_eq!(tracker.apply_capture(1, Some(older_id)), None);
        assert_eq!(tracker.apply_capture(2, Some(newer_id.clone())), None);
        assert_eq!(tracker.restorable_entry(), Some(&newer_id));
    }

    #[test]
    fn nothing_older_comes_back_after_a_secret_or_an_unstored_copy() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        follow_capture(&mut tracker, Some(&id));
        assert_eq!(tracker.apply_offer(OfferKind::Unread), None);
        assert_eq!(tracker.apply_empty(), None);
        follow_capture(&mut tracker, Some(&id));
        follow_capture(&mut tracker, None);
        assert_eq!(tracker.apply_empty(), None);
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn the_entry_of_the_last_run_is_restored_only_into_an_empty_selection() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(Some(id.clone()));
        assert_eq!(tracker.apply_empty(), Some(Action::RestoreEntry));
        assert_eq!(tracker.abandoned_entry(), Some(&id));

        let mut tracker = SelectionTracker::new(Some(id));
        tracker.apply_offer(OfferKind::Unread);
        assert_eq!(tracker.apply_empty(), None);
    }

    #[test]
    fn an_offer_made_over_a_newer_copy_is_recognized_as_the_shells() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.own(id.clone());
        tracker.apply_offer(OfferKind::Data);
        assert_eq!(tracker.apply_offer(OfferKind::Own), None);
        assert_eq!(tracker.restorable_entry(), Some(&id));
        tracker.disown();
        tracker.apply_offer(OfferKind::Own);
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn a_deleted_entry_is_never_restored() {
        let [id, other_id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        follow_capture(&mut tracker, Some(&id));
        assert!(!tracker.forget(|entry| *entry == other_id));
        assert!(!tracker.forget(|entry| *entry == id));
        assert_eq!(tracker.apply_empty(), None);
        tracker.own(id.clone());
        assert!(tracker.forget(|entry| *entry == id));
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn an_offer_forgotten_before_its_echo_is_withdrawn_and_does_not_come_back() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.own(id.clone());
        assert_eq!(tracker.apply_empty(), None);
        assert!(tracker.forget(|entry| *entry == id));
        assert_eq!(tracker.apply_offer(OfferKind::Own), None);
        assert_eq!(tracker.restorable_entry(), None);
    }

    #[test]
    fn a_forgotten_capture_is_not_restored() {
        let [id] = create_ids();
        let mut tracker = SelectionTracker::new(None);
        tracker.apply_offer(OfferKind::Data);
        tracker.apply_empty();
        tracker.forget_capture();
        assert_eq!(tracker.apply_capture(1, Some(id)), None);
        assert_eq!(tracker.abandoned_entry(), None);
    }
}
