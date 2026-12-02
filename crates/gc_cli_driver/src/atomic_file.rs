use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(not(target_os = "wasi"))]
pub(crate) fn platform_process_id() -> u32 {
    std::process::id()
}

#[cfg(target_os = "wasi")]
pub(crate) fn platform_process_id() -> u32 {
    0
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_staged(path, bytes, |file, tmp| {
        drop(file);
        fs::rename(tmp, path)
    })
}

pub(crate) fn write_atomic_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_staged(path, bytes, |file, tmp| {
        file.sync_all()?;
        drop(file);
        fs::hard_link(tmp, path)?;
        // The link publishes the file. Temporary-name cleanup cannot undo that commit.
        let _ = fs::remove_file(tmp);
        Ok(())
    })
}

fn write_staged(
    path: &Path,
    bytes: &[u8],
    publish: impl FnOnce(fs::File, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let (tmp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let name = format!(".genesis-tmp-{}-{id}", platform_process_id());
        if path
            .file_name()
            .is_some_and(|target| target.eq_ignore_ascii_case(OsStr::new(&name)))
        {
            continue;
        }
        let tmp = parent.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(bytes).and_then(|()| publish(file, &tmp));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
