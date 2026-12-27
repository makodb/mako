//! Physical placement belongs to a single journal. The format marker fences
//! older hosts before the first native table can become a remote reference.
use super::FORMAT;
use std::{fs, io, path::Path};

#[derive(Clone, Debug, Default)]
pub enum JournalPlacement {
    #[default]
    Local,
    #[cfg(feature = "s3-sim")]
    Simulation(mako_rocksdb_cloud::Simulator),
    /// Recovery can reopen a bound source but must never initiate a cutover.
    #[cfg(feature = "s3-sim")]
    ReopenSimulation(mako_rocksdb_cloud::Simulator),
}

const BINDING: &str = "JOURNAL-S3";

impl JournalPlacement {
    pub fn existing_only(&self) -> Self {
        match self {
            Self::Local => Self::Local,
            #[cfg(feature = "s3-sim")]
            Self::Simulation(s) | Self::ReopenSimulation(s) => Self::ReopenSimulation(s.clone()),
        }
    }

    /// Read-only check for node startup. RocksLog repeats it under the
    /// directory lock before choosing the physical reader.
    pub fn preflight(&self, path: &Path, create: bool, sync: bool) -> Result<(), String> {
        if !sync && !matches!(self, Self::Local) {
            return Err("journal table tiering requires synchronous WAL writes".into());
        }
        if !path.try_exists().map_err(|e| e.to_string())? {
            #[cfg(feature = "s3-sim")]
            if matches!(self, Self::ReopenSimulation(_)) {
                return Err("cannot create a journal during recovery".into());
            }
            return if create {
                Ok(())
            } else {
                Err("log missing; creation must be explicit".into())
            };
        }
        self.resolve(path).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Local is also returned for an existing journal that has not yet
    /// opted in. First open it using its original reader and check authority.
    pub(super) fn resolve(&self, path: &Path) -> io::Result<Self> {
        let version = fs::read(path.join("FORMAT"))?;
        #[cfg(feature = "s3-sim")]
        if version == FORMAT {
            match self {
                Self::ReopenSimulation(_) => {
                    return Err(io::Error::other(
                        "offline recovery cannot change journal placement",
                    ))
                }
                Self::Simulation(base) => {
                    // Before any native open can recreate a missing IDENTITY.
                    binding(path, base)?;
                }
                Self::Local => {}
            }
        }
        if version == FORMAT && !path.join(BINDING).try_exists()? {
            return Ok(Self::Local);
        }
        match self {
            Self::Local => Err(io::Error::other(
                "unsupported log directory format or missing journal placement",
            )),
            #[cfg(feature = "s3-sim")]
            Self::Simulation(base) | Self::ReopenSimulation(base) => {
                let marker = fs::read_to_string(path.join(BINDING))?;
                let (url, _) = marker
                    .split_once('\n')
                    .ok_or_else(|| io::Error::other("invalid journal binding"))?;
                let suffix = url.rsplit('/').next().unwrap_or_default();
                if suffix.len() != 34
                    || !suffix.starts_with("j-")
                    || !suffix[2..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(io::Error::other("invalid journal namespace"));
                }
                let bound = base.child(suffix).map_err(io::Error::other)?;
                if marker != binding(path, &bound)? {
                    return Err(io::Error::other(
                        "journal location or native identity mismatch",
                    ));
                }
                if version == FORMAT {
                    // A crash between publishing the binding and switching
                    // FORMAT. No remote writer could have started yet.
                    return Ok(Self::Local);
                }
                if version != version_for(&marker).as_bytes() {
                    return Err(io::Error::other(
                        "journal marker checksum or format mismatch",
                    ));
                }
                Ok(Self::Simulation(bound))
            }
        }
    }

    pub(super) fn fresh(&self) -> io::Result<Self> {
        match self {
            Self::Local => Ok(Self::Local),
            #[cfg(feature = "s3-sim")]
            Self::ReopenSimulation(_) => Err(io::Error::other(
                "recovery cannot publish new journal storage",
            )),
            #[cfg(feature = "s3-sim")]
            Self::Simulation(scope) => {
                let suffix = format!("j-{:032x}", nonce()?);
                Ok(Self::Simulation(
                    scope.child(&suffix).map_err(io::Error::other)?,
                ))
            }
        }
    }

    // A new directory is private until the outer rename. For upgrades the
    // old FORMAT remains valid until the binding and its parent are synced.
    pub(super) fn publish(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Local => {
                use io::Write;
                let mut f = fs::File::create_new(path.join("FORMAT"))?;
                f.write_all(FORMAT)?;
                f.sync_all()
            }
            #[cfg(feature = "s3-sim")]
            Self::ReopenSimulation(_) => Err(io::Error::other(
                "recovery cannot publish new journal storage",
            )),
            #[cfg(feature = "s3-sim")]
            Self::Simulation(scope) => {
                let marker = binding(path, scope)?;
                publish_file(path, BINDING, &marker)?;
                publish_file(path, "FORMAT", &version_for(&marker))
            }
        }
    }
}

#[cfg(feature = "s3-sim")]
fn nonce() -> io::Result<u128> {
    use io::Read;
    let mut random = [0; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(u128::from_ne_bytes(random))
}

#[cfg(feature = "s3-sim")]
fn binding(path: &Path, scope: &mako_rocksdb_cloud::Simulator) -> io::Result<String> {
    let id = fs::read_to_string(path.join("base/IDENTITY"))?;
    if id.trim().is_empty() || id.len() > 128 || !path.join("base/CURRENT").is_file() {
        return Err(io::Error::other(
            "missing native journal identity or CURRENT",
        ));
    }
    Ok(format!("{}\n{}\n", scope.identity(), id.trim_end()))
}

#[cfg(feature = "s3-sim")]
fn version_for(marker: &str) -> String {
    format!(
        "mako-rocks-log/s3-tables-v1/{:08x}",
        crate::crc::crc32c(marker.as_bytes())
    )
}

#[cfg(feature = "s3-sim")]
fn publish_file(root: &Path, name: &str, value: &str) -> io::Result<()> {
    use io::Write;
    let tmp = root.join(format!(".{name}.{:032x}", nonce()?));
    let mut file = fs::File::create_new(&tmp)?;
    file.write_all(value.as_bytes())?;
    file.sync_all()?;
    fs::rename(tmp, root.join(name))?;
    fs::File::open(root)?.sync_all()
}
