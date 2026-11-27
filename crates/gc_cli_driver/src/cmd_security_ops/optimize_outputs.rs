use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

// Keep both handles open across admission and publication. Comparing pathname
// strings misses hard links and host-specific aliases, especially for new names.
pub(super) fn write_pair(
    (wasm, bytes): (&Path, &[u8]),
    (source, text): (&Path, &[u8]),
) -> Result<()> {
    if wasm == source {
        bail!("--emit-wasm and --out must name distinct files");
    }
    let mut module = Destination::open(wasm).with_context(|| format!("open {}", wasm.display()))?;
    let mut core =
        Destination::open(source).with_context(|| format!("open {}", source.display()))?;
    if same_file(&module.file, &core.file)? {
        bail!("--emit-wasm and --out must name distinct files");
    }
    module
        .write(bytes)
        .with_context(|| format!("write {}", wasm.display()))?;
    core.write(text)
        .with_context(|| format!("write {}", source.display()))?;
    Ok(())
}

struct Destination {
    file: File,
    // Only an entry exclusively created by this invocation can be rolled back.
    created: Option<PathBuf>,
}

impl Destination {
    fn open(path: &Path) -> io::Result<Self> {
        let mut path = path.to_owned();
        for _ in 0..40 {
            match OpenOptions::new().write(true).open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        file,
                        created: None,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            // Resolve a dangling link before exclusive creation. Some WASI
            // hosts follow the link during create_new, so recording the link
            // itself would leave its newly created target behind on refusal.
            match fs::read_link(&path) {
                Ok(target) => {
                    path.pop();
                    path.push(target);
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => continue,
                Err(error) => return Err(error),
            }
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        file,
                        created: Some(path),
                    });
                }
                // Another opener created the entry. Retry without truncation.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "output path did not resolve to a stable file",
        ))
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.file.metadata()?.is_file() {
            self.file.set_len(0)?;
        }
        self.file.write_all(bytes)?;
        self.created = None;
        Ok(())
    }
}

impl Drop for Destination {
    fn drop(&mut self) {
        if let Some(path) = &self.created
            && let Ok(metadata) = fs::symlink_metadata(path)
            && metadata.is_file()
            && metadata.len() == 0
            && let Ok(current) = OpenOptions::new().write(true).open(path)
            && same_file(&self.file, &current).unwrap_or(false)
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(unix)]
fn same_file(left: &File, right: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let left = left.metadata()?;
    let right = right.metadata()?;
    Ok((left.dev(), left.ino()) == (right.dev(), right.ino()))
}

#[cfg(target_os = "wasi")]
fn same_file(left: &File, right: &File) -> io::Result<bool> {
    let left = rustix::fs::fstat(left)?;
    let right = rustix::fs::fstat(right)?;
    Ok((left.st_dev, left.st_ino) == (right.st_dev, right.st_ino))
}

#[cfg(windows)]
fn same_file(left: &File, right: &File) -> io::Result<bool> {
    use same_file::Handle;
    Ok(Handle::from_file(left.try_clone()?)? == Handle::from_file(right.try_clone()?)?)
}
