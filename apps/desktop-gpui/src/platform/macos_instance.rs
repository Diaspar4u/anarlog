use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anlg_desktop_identity::Channel;

pub(super) const RESTART_PARENT_PID: &str = "ANARLOG_RESTART_PARENT_PID";

unsafe extern "C" {
    safe fn getppid() -> i32;
}

pub fn claim(directory: &Path, channel: Option<Channel>) -> io::Result<Option<File>> {
    let parent = getppid();
    let wait = (parent > 1
        && std::env::var(RESTART_PARENT_PID)
            .ok()
            .and_then(|value| value.parse().ok())
            == Some(parent))
    .then_some(Duration::from_secs(10));
    claim_with_wait(directory, channel, super::package::maintained_local(), wait)
}

fn claim_with_wait(
    directory: &Path,
    channel: Option<Channel>,
    maintained: bool,
    wait: Option<Duration>,
) -> io::Result<Option<File>> {
    let name = if maintained {
        ".anarlog-instance.lock".into()
    } else {
        let channel = channel.map_or("sandbox", Channel::name);
        format!(".anarlog-{channel}-instance.lock")
    };
    fs::create_dir_all(directory)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(name))?;
    let deadline = wait.map(|duration| Instant::now() + duration);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) => {
                let Some(deadline) = deadline else {
                    return Ok(None);
                };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Anarlog did not release the library before relaunch",
                    ));
                }
                thread::sleep(remaining.min(Duration::from_millis(50)));
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_launches_cannot_share_a_library_and_restarts_wait_for_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("first");
        let stable = Some(Channel::Stable);
        let nightly = Some(Channel::Nightly);
        let first = claim_with_wait(&profile, stable, true, None)
            .unwrap()
            .unwrap();
        assert!(
            claim_with_wait(&profile, nightly, true, None)
                .unwrap()
                .is_none()
        );
        assert!(
            claim_with_wait(&root.path().join("separate"), stable, true, None)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            claim_with_wait(&profile, stable, true, Some(Duration::from_millis(10)))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut,
        );
        thread::scope(|scope| {
            let replacement = scope
                .spawn(|| claim_with_wait(&profile, stable, true, Some(Duration::from_secs(2))));
            assert!(
                claim_with_wait(&profile, stable, true, None)
                    .unwrap()
                    .is_none()
            );
            drop(first);
            assert!(replacement.join().unwrap().unwrap().is_some());
        });
    }

    #[test]
    fn upstream_shared_library_allows_both_url_handlers_but_only_once_each() {
        let root = tempfile::tempdir().unwrap();
        let stable = || claim_with_wait(root.path(), Some(Channel::Stable), false, None).unwrap();
        let nightly = || claim_with_wait(root.path(), Some(Channel::Nightly), false, None).unwrap();
        let _stable = stable().unwrap();
        let _nightly = nightly().unwrap();
        assert!(stable().is_none());
        assert!(nightly().is_none());
    }
}
