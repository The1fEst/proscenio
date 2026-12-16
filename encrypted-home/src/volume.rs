use crate::commands;
use crate::runner::CommandRunner;
use crate::{EncryptedHome, HomeError};

pub fn close_home(home: &EncryptedHome, runner: &dyn CommandRunner) -> Result<(), HomeError> {
    let _lock = home.lock()?;
    close_volume(home, runner)
}

pub(crate) fn close_volume(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
) -> Result<(), HomeError> {
    if !home.has_mapping()? {
        return Ok(());
    }
    // Stopping the mount unit instead would end the sessions that require it. At shutdown its stop
    // job waits for the user's systemd manager, and so for this process.
    if home.is_mounted()?
        && !runner
            .run(&commands::unmount(home.mount_point()))?
            .is_success
    {
        return Err(HomeError::FailedUnmount);
    }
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

    #[test]
    fn closing_undoes_what_is_open() {
        let describe = |is_mapped: bool, is_mounted: bool, failing_command| {
            let machine = FakeMachine::new("hunter2");
            if is_mapped {
                machine.create_mapping();
            }
            if is_mounted {
                machine.mount("/home/bea", "home-bea");
            }
            machine.failing_command.set(failing_command);
            let result = close_home(&machine.home(), &machine);
            let result = result.map_err(|error| format!("{error:?}"));
            (result, machine.take_commands().join(", "))
        };
        assert_eq!(describe(false, false, None), (Ok(()), String::new()));
        assert_eq!(describe(true, false, None), (Ok(()), "detach".to_owned()));
        assert_eq!(
            describe(true, true, None),
            (Ok(()), "unmount, detach".to_owned())
        );
        assert_eq!(
            describe(true, true, Some("unmount")),
            (Err("FailedUnmount".to_owned()), "unmount".to_owned())
        );
        assert_eq!(
            describe(true, true, Some("detach")),
            (Err("FailedDetach".to_owned()), "unmount, detach".to_owned())
        );
    }
}
