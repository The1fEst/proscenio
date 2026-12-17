use std::mem::discriminant;

use crate::commands;
use crate::holders::HolderTerminator;
use crate::runner::CommandRunner;
use crate::{EncryptedHome, HomeError};

const MAX_MOUNT_COUNT: usize = 64;
const MAX_ROUND_COUNT: usize = 8;

pub fn close_home(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    terminator: &mut dyn HolderTerminator,
) -> Result<(), HomeError> {
    let _lock = home.lock()?;
    let mut result = close_mapping(home, runner);
    for _ in 0..MAX_ROUND_COUNT {
        let failure = match &result {
            Err(error @ (HomeError::FailedUnmount | HomeError::FailedDetach)) => {
                discriminant(error)
            }
            _ => break,
        };
        let Ok(has_signaled) = terminator.end_holders(home) else {
            break;
        };
        result = close_mapping(home, runner);
        let is_stuck = result
            .as_ref()
            .is_err_and(|error| discriminant(error) == failure);
        if is_stuck && !has_signaled {
            break;
        }
    }
    result
}

// A service that is ended may be restarted at once, which can mount the home again. So each attempt
// starts with the mounts.
fn close_mapping(home: &EncryptedHome, runner: &dyn CommandRunner) -> Result<(), HomeError> {
    if !home.has_mapping()? {
        return Ok(());
    }
    // Stopping the mount unit instead would end the sessions that require it. At shutdown its stop
    // job waits for user-runtime-dir@.service, and so for this process.
    let mut busy_mount_points = Vec::new();
    for _ in 0..MAX_MOUNT_COUNT {
        let Some(mount_point) = home.find_mount_point(&busy_mount_points)? else {
            break;
        };
        if !runner.run(&commands::unmount(&mount_point))?.is_success {
            busy_mount_points.push(mount_point);
        }
    }
    if !busy_mount_points.is_empty() {
        return Err(HomeError::FailedUnmount);
    }
    detach(home, runner)
}

pub(crate) fn close_volume(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
) -> Result<(), HomeError> {
    if !home.has_mapping()? {
        return Ok(());
    }
    if home.is_mounted()?
        && !runner
            .run(&commands::unmount(home.mount_point()))?
            .is_success
    {
        return Err(HomeError::FailedUnmount);
    }
    detach(home, runner)
}

fn detach(home: &EncryptedHome, runner: &dyn CommandRunner) -> Result<(), HomeError> {
    if runner
        .run(&commands::detach(&home.mapping_name()))?
        .is_success
    {
        Ok(())
    } else {
        Err(HomeError::FailedDetach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::FakeMachine;
    use std::io;

    type Round = fn(&FakeMachine) -> bool;

    struct FakeTerminator<'a> {
        machine: &'a FakeMachine,
        rounds: &'a [Round],
        round_count: usize,
    }

    impl HolderTerminator for FakeTerminator<'_> {
        fn end_holders(&mut self, _home: &EncryptedHome) -> io::Result<bool> {
            assert!(self.machine.is_locked());
            let round = self.rounds.get(self.round_count).or(self.rounds.last());
            self.round_count += 1;
            Ok(round.is_some_and(|round| round(self.machine)))
        }
    }

    fn close(machine: &FakeMachine, rounds: &[Round]) -> (Result<(), String>, String, usize) {
        let mut terminator = FakeTerminator {
            machine,
            rounds,
            round_count: 0,
        };
        let result = close_home(&machine.home(), machine, &mut terminator);
        (
            result.map_err(|error| format!("{error:?}")),
            machine.take_commands().join(", "),
            terminator.round_count,
        )
    }

    #[test]
    fn closing_undoes_what_is_open() {
        for (is_mapped, is_mounted, failing_command, expected_result, expected_commands) in [
            (false, false, None, Ok(()), ""),
            (true, false, None, Ok(()), "detach"),
            (true, true, None, Ok(()), "unmount, detach"),
            (
                true,
                true,
                Some("unmount"),
                Err("FailedUnmount"),
                "unmount, unmount",
            ),
            (
                true,
                true,
                Some("detach"),
                Err("FailedDetach"),
                "unmount, detach, detach",
            ),
        ] {
            let machine = FakeMachine::new("hunter2");
            if is_mapped {
                machine.create_mapping();
            }
            if is_mounted {
                machine.mount("/home/bea", "home-bea");
            }
            machine.failing_command.set(failing_command);
            let (result, commands, _) = close(&machine, &[]);
            assert_eq!(result, expected_result.map_err(str::to_owned));
            assert_eq!(commands, expected_commands);
        }
    }

    #[test]
    fn closing_goes_on_while_programs_that_hold_the_home_are_found() {
        let release: Round = |machine| {
            machine.failing_command.set(None);
            true
        };
        let hold: Round = |_| true;
        let hold_partition: Round = |machine| {
            machine.failing_command.set(Some("detach"));
            false
        };
        let mount_again: Round = |machine| {
            machine.failing_command.set(None);
            machine.mount("/home/bea", "home-bea");
            true
        };
        for (rounds, is_closed, expected_commands, expected_round_count) in [
            (&[release][..], true, "unmount, unmount, detach", 1),
            (
                &[hold, release],
                true,
                "unmount, unmount, unmount, detach",
                2,
            ),
            (
                &[hold_partition, release],
                true,
                "unmount, unmount, detach, detach",
                2,
            ),
            (
                &[hold_partition, mount_again],
                true,
                "unmount, unmount, detach, unmount, detach",
                2,
            ),
            (
                &[hold],
                false,
                "unmount, unmount, unmount, unmount, unmount, unmount, unmount, unmount, unmount",
                MAX_ROUND_COUNT,
            ),
        ] {
            let machine = FakeMachine::new("hunter2");
            machine.create_mapping();
            machine.mount("/home/bea", "home-bea");
            machine.failing_command.set(Some("unmount"));
            let (result, commands, round_count) = close(&machine, rounds);
            assert_eq!(
                (result.is_ok(), commands.as_str(), round_count),
                (is_closed, expected_commands, expected_round_count)
            );
        }
    }

    #[test]
    fn every_mount_of_the_home_is_removed_and_no_other() {
        let machine = FakeMachine::new("hunter2");
        machine.create_mapping();
        machine.mount("/home/bea", "home-bea");
        machine.add_mount("91 28 0:60 /Music /srv/bea\\040music rw - btrfs SOURCE rw");
        machine.add_mount("92 28 0:99 / /home/ann/trap rw - fuse.trap SOURCE rw");
        machine.failing_command.set(Some("unmount"));
        let release: Round = |machine| {
            machine.failing_command.set(None);
            true
        };
        let commands = "unmount, unmount, unmount, unmount, detach".to_owned();
        assert_eq!(close(&machine, &[release]), (Ok(()), commands, 1));
    }
}
