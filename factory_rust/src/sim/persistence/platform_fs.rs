// Platform filesystem helpers for the F08 snapshot/journal lifecycle (step 2).
//
// Thin, focused wrappers around the durability primitives the atomic-replacement
// path needs: an atomic rename and a parent-directory fsync. The Luanti server
// target is Unix-like; the directory-fsync path uses the Unix idiom (open the
// directory, `sync_all`) with a portable no-op fallback elsewhere.

use std::fs;
use std::io;
use std::path::Path;

/// Atomically rename `src` over `dst`. Both must live in the same directory so
/// the rename is atomic on the same filesystem.
pub fn atomic_rename(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)
}

/// fsync a directory so renames, creates and unlinks inside it are durable.
///
/// On Unix this opens the directory and `sync_all()`s it, the standard idiom for
/// making a directory entry durable. Other platforms lack a portable directory
/// fsync; the fallback is a no-op (the server target is Unix-like).
#[cfg(unix)]
pub fn fsync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
pub fn fsync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}
