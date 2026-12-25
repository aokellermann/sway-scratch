//! Keeps a scratch from being started twice while its window hasn't appeared yet.

use crate::plan::Target;
use std::fs::{File, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};
use swayipc::Connection;

const WINDOW_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Returns `None` if another process is already starting the target.
/// The lock is released when the file is dropped or the process exits.
pub fn lock(target: Target) -> io::Result<Option<File>> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?
        .join("sway-scratch");
    lock_in(&dir, target)
}

fn lock_in(dir: &Path, target: Target) -> io::Result<Option<File>> {
    std::fs::create_dir_all(dir)?;
    // names can contain any character, so hash them to get a valid file name
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    let file = File::create(dir.join(format!("{:016x}.lock", hasher.finish())))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Blocks until the target has a window. Gives up after a timeout, or if sway goes away.
pub fn wait_for_window(connection: &mut Connection, target: Target) {
    let start = Instant::now();
    while start.elapsed() < WINDOW_TIMEOUT {
        match connection.get_tree() {
            Ok(tree) if !target.is_in(&tree) => sleep(POLL_INTERVAL),
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_per_target() {
        let dir = std::env::temp_dir().join(format!("sway-scratch-test-{}", std::process::id()));
        let first = lock_in(&dir, Target::AppId("a/b")).unwrap().unwrap();
        assert!(lock_in(&dir, Target::AppId("a/b")).unwrap().is_none());
        assert!(lock_in(&dir, Target::Class("a/b")).unwrap().is_some());
        // not just dropped, because a child process forked by another test at this moment
        // would keep the lock alive until it execs
        first.unlock().unwrap();
        assert!(lock_in(&dir, Target::AppId("a/b")).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
