//! One file per listener. The owner provides a private log directory.
//! Rotation and appends are serialized by the global buffer lock.
use bson::{doc, Document};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct LogOptions {
    path: PathBuf,
    append: bool,
    reopen: bool,
}

impl LogOptions {
    pub(crate) fn parse(
        path: Option<&str>,
        mode: Option<&str>,
        append: bool,
        parsed: &mut Document,
    ) -> Result<Option<Self>, String> {
        let Some(path) = path else {
            if append || mode.is_some() {
                return Err("file logging options require --logpath".into());
            }
            return Ok(None);
        };
        let reopen = match mode {
            Some("reopen") if !append => return Err("reopen requires --logappend".into()),
            Some("reopen") => true,
            Some("rename") | None => false,
            _ => return Err("--logRotate requires rename or reopen".into()),
        };
        let mut settings = doc! {"destination": "file", "path": path};
        if append {
            settings.insert("logAppend", true);
        }
        if let Some(mode) = mode {
            settings.insert("logRotate", mode);
        }
        parsed.insert("systemLog", settings);
        Ok(Some(Self {
            path: path.into(),
            append,
            reopen,
        }))
    }

    pub(super) fn open(&self) -> io::Result<Active> {
        let file = match open(&self.path, self.append) {
            Ok(file) => file,
            Err(e) if !self.append && e.kind() == io::ErrorKind::AlreadyExists => {
                let old = open(&self.path, true)?;
                replace(&self.path, &old, &archive(&self.path)?)?
            }
            Err(e) => return Err(e),
        };
        Ok(Active {
            options: self.clone(),
            file,
        })
    }
}

pub(super) struct Active {
    options: LogOptions,
    file: File,
}

impl Active {
    pub(super) fn write(&mut self, entry: &str) -> io::Result<()> {
        writeln!(self.file, "{entry}")
    }

    pub(super) fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let path = &self.options.path;
        // Keep the open descriptor usable if creation or replacement fails.
        self.file = if self.options.reopen {
            open(path, true)?
        } else {
            replace(path, &self.file, &archive(path)?)?
        };
        Ok(())
    }
}

fn open(path: &Path, append: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true).create(true).create_new(!append);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular server log"));
    }
    Ok(file)
}

fn archive(path: &Path) -> io::Result<PathBuf> {
    let iso = bson::DateTime::now()
        .try_to_rfc3339_string()
        .map_err(io::Error::other)?;
    let seconds = iso
        .get(..19)
        .ok_or_else(|| io::Error::other("invalid UTC date"))?;
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(seconds.replace(':', "-"));
    Ok(name.into())
}

fn replace(path: &Path, current: &File, destination: &Path) -> io::Result<File> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let next = tempfile::NamedTempFile::new_in(dir)?;
    let named = fs::symlink_metadata(path)?;
    let opened = current.metadata()?;
    if !named.is_file() || !opened.is_file() {
        return Err(io::Error::other("invalid log destination"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (named.dev(), named.ino()) != (opened.dev(), opened.ino()) {
            return Err(io::Error::other("server log was moved externally"));
        }
    }
    // A hard link reserves the archive without overwriting a previous
    // rotation in the same second. Install the new log atomically.
    fs::hard_link(path, destination)?;
    next.persist(path).map_err(|e| {
        let _ = fs::remove_file(destination);
        e.error
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(dir: &Path, reopen: bool) -> LogOptions {
        LogOptions {
            path: dir.join("server.log"),
            append: true,
            reopen,
        }
    }

    #[test]
    fn log_rotation_collision_does_not_truncate_either_file() {
        let dir = tempfile::tempdir().unwrap();
        let config = options(dir.path(), false);
        let mut active = config.open().unwrap();
        active.write("old").unwrap();
        let archive = dir.path().join("server.log.2024-05-04T10-00-00");
        fs::write(&archive, b"important").unwrap();
        assert_eq!(
            replace(&config.path, &active.file, &archive)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        active.write("still logging").unwrap();
        assert_eq!(fs::read(&archive).unwrap(), b"important");
        assert_eq!(fs::read(&config.path).unwrap(), b"old\nstill logging\n");
    }

    #[test]
    fn log_rotation_rename_keeps_the_prior_startup_and_appends_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = options(dir.path(), false);
        fs::write(&config.path, b"old\n").unwrap();
        config.open().unwrap().write("appended").unwrap();
        config.append = false;
        let mut current = config.open().unwrap();
        current.write("fresh").unwrap();
        let archived: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|f| f != &config.path)
            .collect();
        assert_eq!(archived.len(), 1);
        assert_eq!(fs::read(&archived[0]).unwrap(), b"old\nappended\n");
        assert_eq!(fs::read(&config.path).unwrap(), b"fresh\n");
    }

    #[test]
    fn log_rotation_failed_reopen_keeps_the_original_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let config = options(dir.path(), true);
        let old = dir.path().join("external");
        let mut current = config.open().unwrap();
        fs::rename(&config.path, &old).unwrap();
        fs::create_dir(&config.path).unwrap();
        assert!(current.rotate().is_err());
        current.write("retained").unwrap();
        fs::remove_dir(&config.path).unwrap();
        current.rotate().unwrap();
        current.write("new").unwrap();
        assert_eq!(fs::read(old).unwrap(), b"retained\n");
        assert_eq!(fs::read(&config.path).unwrap(), b"new\n");
    }

    #[cfg(unix)]
    #[test]
    fn log_rotation_rejects_symlinks_and_external_replacement_in_rename_mode() {
        let dir = tempfile::tempdir().unwrap();
        let config = options(dir.path(), false);
        let external = dir.path().join("external");
        fs::write(&external, b"protected").unwrap();
        std::os::unix::fs::symlink(&external, &config.path).unwrap();
        assert!(config.open().is_err());
        fs::remove_file(&config.path).unwrap();
        let mut current = config.open().unwrap();
        fs::rename(&external, &config.path).unwrap();
        assert!(current.rotate().is_err());
        assert_eq!(fs::read(&config.path).unwrap(), b"protected");
    }

    #[test]
    fn log_rotation_cli_validates_combinations_before_opening() {
        let parse = |flags: &[&str]| {
            crate::startup::Startup::parse(
                ["mako-mongodb", "--dbpath", "store"]
                    .into_iter()
                    .chain(flags.iter().copied())
                    .map(str::to_owned)
                    .collect(),
            )
        };
        for args in [
            &["--logappend"][..],
            &["--logpath", ""],
            &["--logpath", "file", "--logRotate", "other"],
            &["--logpath", "file", "--logRotate", "reopen"],
            &["--logRotate", "rename"],
            &["--logpath", "file", "--logpath", "another"],
        ] {
            assert!(parse(args).is_err());
        }
        let startup = parse(&["--logRotate", "reopen", "--logappend", "--logpath", "file"])
            .unwrap()
            .unwrap();
        let parsed = startup.response.get_document("parsed").unwrap();
        assert_eq!(
            parsed.get_document("systemLog").unwrap(),
            &doc! {"path":"file","destination":"file","logRotate":"reopen","logAppend":true}
        );
    }
}
