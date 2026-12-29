//! The journal lease does not reserve every sibling name. Claim a directory
//! exclusively and leave an occupied name alone unless this creation owns it.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

const OWNER: &str = "PENDING-DATABASE";
const BASE: &str = "PENDING-BASE";

pub(super) fn pin_base(side: &Path) -> io::Result<()> {
    let id = fs::read(side.join("base/IDENTITY"))?;
    let mut file = File::create_new(side.join(BASE))?;
    file.write_all(&id)?;
    file.sync_all()
}

fn pin(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(m) if !m.is_file() || !(1..=128).contains(&m.len()) => Ok(None),
        Ok(_) => fs::read(path).map(Some),
    }
}

fn discard_private(path: &Path, id: &[u8]) -> io::Result<bool> {
    if id.is_empty() || !fs::symlink_metadata(path)?.is_dir() {
        return Ok(false);
    }
    let owner = path.join(OWNER);
    match fs::symlink_metadata(&owner) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() || m.len() != id.len() as u64 => return Ok(false),
        Ok(_) => {}
    }
    if fs::read(&owner)? != id {
        return Ok(false);
    }
    // Check *all* contents before removing anything. A second database may
    // have appeared inside our own interrupted stage. Never follow links or
    // recursively remove a tree, including anything added after this scan.
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        let kind = item.file_type()?;
        match item.file_name().to_str() {
            Some(OWNER) => {}
            Some("FORMAT" | "JOURNAL-S3" | BASE) if kind.is_file() => files.push(item.path()),
            Some("base" | "images") if kind.is_dir() => {
                if item.file_name() == "base" {
                    let Some(id) = pin(&path.join(BASE))? else {
                        return Ok(false);
                    };
                    if pin(&item.path().join("IDENTITY"))? != Some(id) {
                        return Ok(false);
                    }
                }
                for file in fs::read_dir(item.path())? {
                    let file = file?;
                    if item.file_name() != "base" || !file.file_type()?.is_file() {
                        return Ok(false);
                    }
                    files.push(file.path());
                }
                dirs.push(item.path());
            }
            _ => return Ok(false),
        }
    }
    for file in files {
        fs::remove_file(file)?;
    }
    for dir in dirs {
        fs::remove_dir(dir)?;
    }
    fs::remove_file(owner)?;
    fs::remove_dir(path)?;
    Ok(true)
}

pub(super) fn claim(parent: &Path, name: &str, database: Option<&[u8]>) -> io::Result<PathBuf> {
    let id = database.unwrap_or_default();
    let mut side = parent.join(format!(".{name}.creating"));
    for n in 1.. {
        match fs::create_dir(&side) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !discard_private(&side, id)? {
                    side = parent.join(format!(".{name}.creating-{n}"));
                    continue;
                }
                fs::create_dir(&side)?;
            }
            Err(e) => return Err(e),
        }
        let mut owner = File::create_new(side.join(OWNER))?;
        owner.write_all(id)?;
        owner.sync_all()?;
        return Ok(side);
    }
    unreachable!()
}

// No published journal can ever carry permission to discard it. A stop
// after this point may strand an unclaimed folder. The next attempt uses
// another exclusive name instead of guessing whether that folder is private.
pub(super) fn publish(side: &Path, path: &Path) -> io::Result<()> {
    fs::remove_file(side.join(OWNER))?;
    fs::remove_file(side.join(BASE))?;
    File::open(side)?.sync_all()?;
    crate::crash::crash_point("bootstrap.before-rename");
    fs::rename(side, path)
}
