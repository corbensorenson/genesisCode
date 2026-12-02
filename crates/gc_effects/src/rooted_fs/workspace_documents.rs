use super::*;

/// Directory capability for the CLI workspace transaction. Each component is
/// opened without following links, including staging and journal directories.
pub struct WorkspaceDocuments(Dir);

impl WorkspaceDocuments {
    pub fn open(root: &Path) -> io::Result<Self> {
        Ok(Self(FsRoot::open(root)?.directory))
    }

    pub fn directory(&self, relative: &str, create: bool) -> io::Result<Self> {
        let mut current = self.0.try_clone()?;
        for component in Path::new(relative).components() {
            let Component::Normal(name) = component else {
                return Err(denied("expected a relative workspace directory"));
            };
            current = match current.open_dir_nofollow(name) {
                Ok(directory) => directory,
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    match current.create_dir(name) {
                        Ok(()) => Self::sync(&current)?,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(error),
                    }
                    current.open_dir_nofollow(name)?
                }
                Err(error) => return Err(error),
            };
        }
        Ok(Self(current))
    }

    fn parent(&self, relative: &str, create: bool) -> io::Result<(Dir, OsString)> {
        let path = Path::new(relative);
        let leaf = path
            .file_name()
            .ok_or_else(|| denied("expected a workspace filename"))?;
        let parent = path
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(|| denied("expected a relative workspace filename"))?;
        Ok((self.directory(parent, create)?.0, leaf.to_owned()))
    }

    pub fn open_file(&self, relative: &str, write: bool) -> io::Result<std::fs::File> {
        let (parent, leaf) = self.parent(relative, false)?;
        if !parent.symlink_metadata(&leaf)?.is_file() {
            return Err(denied("workspace entry must be a regular file"));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(write).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = parent.open_with(leaf, &options)?.into_std();
        if !file.metadata()?.is_file() {
            return Err(denied("workspace entry must be a regular file"));
        }
        Ok(file)
    }

    pub fn remove_file(&self, relative: &str) -> io::Result<()> {
        let (parent, leaf) = match self.parent(relative, false) {
            Ok(entry) => entry,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        match parent.remove_file_or_symlink(leaf) {
            Ok(()) => Self::sync(&parent),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn sync(directory: &Dir) -> io::Result<()> {
        #[cfg(unix)]
        return directory.open(".")?.into_std().sync_all();
        #[cfg(not(unix))]
        {
            let _ = directory;
            Ok(())
        }
    }

    pub fn sync_directory(&self, relative: &str) -> io::Result<()> {
        Self::sync(&self.directory(relative, false)?.0)
    }

    pub fn create_file(&self, relative: &str, bytes: &[u8]) -> io::Result<()> {
        let (parent, leaf) = self.parent(relative, false)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut file = parent.open_with(leaf, &options)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Self::sync(&parent)
    }

    pub fn rename_file(&self, relative: &str, destination: &Self, target: &str) -> io::Result<()> {
        let (from, source) = self.parent(relative, false)?;
        let (to, target) = destination.parent(target, true)?;
        from.rename(source, &to, target)?;
        Self::sync(&to)?;
        Self::sync(&from)
    }

    pub fn link_file(&self, relative: &str, target: &str) -> io::Result<()> {
        let (from, source) = self.parent(relative, false)?;
        let (to, target) = self.parent(target, false)?;
        from.hard_link(source, &to, target)?;
        Self::sync(&to)
    }
}
