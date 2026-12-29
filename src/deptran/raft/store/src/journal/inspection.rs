//! Read only the evidence needed by the application. A writable RocksDB open
//! can change the WAL, SST inventory and manifest before the first append.
use super::{
    invalid, Base, Identity, JournalPlacement, Recovered, FORMAT, KEY_AUTHORITY, KEY_DATABASE,
    KEY_FORMAT,
};
use crate::{rocks::RocksBase, SavedState};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

pub(super) fn policy(sync: bool) -> &'static [u8] {
    if sync {
        b"\nsync"
    } else {
        b"\nasync"
    }
}

// A link to a whole journal must take the destination's lease. Never create
// a missing lock file while inspecting a backup. In that case all openers
// lock the existing directory itself.
fn lock(path: &Path, new: bool) -> io::Result<File> {
    let name = path
        .file_name()
        .ok_or_else(|| invalid("journal needs a name"))?;
    let lease = path.with_file_name(format!(".{}.lock", name.to_string_lossy()));
    let file = if new {
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lease)?
    } else {
        match File::open(lease) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => File::open(path)?,
            other => other?,
        }
    };
    file.try_lock().map_err(|e| {
        let e = io::Error::from(e);
        io::Error::new(e.kind(), format!("log directory is locked: {e}"))
    })?;
    Ok(file)
}

struct Checked {
    path: PathBuf,
    lock: File,
    recovered: Recovered,
}

/// Only a fresh journal may be assigned a binding. Existing journals return
/// their binding together with the uninterrupted lease from inspection.
pub struct Binding {
    database: Vec<u8>,
    checked: Option<Checked>,
}

impl Binding {
    pub fn fresh(database: Vec<u8>) -> Self {
        Self {
            database,
            checked: None,
        }
    }

    pub fn database(&self) -> &[u8] {
        &self.database
    }
}

pub(super) fn acquire(
    path: &Path,
    binding: Option<Binding>,
) -> io::Result<(File, Option<Vec<u8>>, Option<Recovered>)> {
    let database = match binding {
        Some(Binding {
            database,
            checked: Some(checked),
        }) => {
            if path.canonicalize()? != checked.path {
                return Err(invalid("journal link changed during inspection"));
            }
            return Ok((checked.lock, Some(database), Some(checked.recovered)));
        }
        Some(binding) => Some(binding.database),
        None => None,
    };
    let new = !path.try_exists()?;
    let file = if new {
        lock(path, true).map_err(super::creating)?
    } else {
        lock(&path.canonicalize()?, false)?
    };
    if database.is_some() && path.try_exists()? {
        return Err(invalid("cannot bind an existing journal to a new database"));
    }
    Ok((file, database, None))
}

pub struct Inspection {
    base: RocksBase,
    database: Vec<u8>,
    checked: Checked,
}

impl Inspection {
    pub fn open(
        path: &Path,
        sync: bool,
        placement: &JournalPlacement,
        resolve: impl FnOnce(&[u8]) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let lock = lock(&path, false)?;
        if path.join("wal").try_exists()? {
            return Err(invalid("legacy journal format"));
        }
        // The native binding calls create_dir_all even for a read-only open.
        // Require a real base before entering it. A linked base alone would
        // have different locks and checkpoint files from the owning journal.
        let root = path.join("base");
        if !fs::symlink_metadata(&root)?.is_dir() || !fs::metadata(root.join("CURRENT"))?.is_file()
        {
            return Err(invalid("invalid journal base or CURRENT"));
        }
        let bound = placement.resolve(&path)?;
        let base = RocksBase::inspect_journal(&root, sync, &bound)?;
        let saved = base
            .get(KEY_AUTHORITY)?
            .ok_or_else(|| invalid("missing journal authority"))?;
        let saved = saved
            .strip_suffix(policy(sync))
            .ok_or_else(|| invalid("journal durability policy mismatch"))?;
        let (id, expected) = resolve(saved).map_err(invalid)?;
        if saved != expected || base.get(KEY_FORMAT)?.as_deref() != Some(FORMAT) {
            return Err(invalid("journal format or authority mismatch"));
        }
        let database = base
            .get(KEY_DATABASE)?
            .ok_or_else(|| invalid("missing journal database ID (unsupported storage format)"))?;
        let recovered = Recovered::read(&base, &id)?;
        if (recovered.state.snap_index == 0) != recovered.state.image.is_none()
            || recovered.state.snap_index == 0 && base.get(crate::base::KEY_SNAP)?.is_some()
        {
            return Err(invalid("invalid journal checkpoint authority"));
        }
        Ok(Self {
            base,
            database,
            checked: Checked {
                path,
                lock,
                recovered,
            },
        })
    }

    pub fn enrolled(&self, descriptor: [u8; 32]) -> io::Result<bool> {
        let key = [b"r".as_slice(), &descriptor].concat();
        Ok(self.base.get(&key)?.as_deref() == Some(&[1]))
    }
    pub fn sequence(&self) -> u64 {
        self.checked.recovered.sequence
    }

    pub fn state(&self) -> &SavedState<Vec<u8>> {
        &self.checked.recovered.state
    }

    pub fn database(&self) -> &[u8] {
        &self.database
    }

    pub fn into_binding(self) -> Binding {
        Binding {
            database: self.database,
            checked: Some(self.checked),
        }
    }

    pub fn entry(&self, index: u64) -> io::Result<(u64, &[u8])> {
        let state = self.state();
        if index <= state.snap_index || index > state.hard.commit {
            return Err(invalid(
                "journal index outside the retained committed range",
            ));
        }
        // Recovered::read verified every key and the committed upper bound.
        let (term, command) = &state.entries[(index - state.snap_index - 1) as usize];
        Ok((*term, command))
    }
}
