//! Immutable source files and cached logical objects for isolated SQL test cases.
mod catalog;
mod import;
mod template;

use mako_kv::Backend;
use mako_sql::Database;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqltest::{parser::ast::DatabaseLocation, BackendError};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

const MAX_INPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Import into a private template namespace, using only the public KV contract.
pub(crate) struct Provider<'a> {
    pub backend: Arc<dyn Backend>,
    pub directory: &'a Path,
    pub next: &'a AtomicU64,
}
pub(crate) struct Destination {
    pub backend: Arc<dyn Backend>,
    pub id: u64,
    pub readonly: bool,
}
pub(crate) fn allocate_id(next: &AtomicU64) -> Result<u64, BackendError> {
    next.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| error("corpus namespaces exhausted"))
}
pub(crate) fn namespace(id: u64) -> [u8; 16] {
    let mut namespace = *b"corpus00________";
    namespace[8..].copy_from_slice(&id.to_be_bytes());
    namespace
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    database: String,
    wal: Option<String>,
}
fn error(message: impl std::fmt::Display) -> BackendError {
    BackendError::CreateDatabase(format!("SQLite fixture: {message}"))
}
fn wal_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push("-wal");
    PathBuf::from(name)
}
fn hash(path: &Path) -> Result<String, BackendError> {
    let mut file = File::open(path).map_err(error)?;
    let metadata = file.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.len() > MAX_INPUT_BYTES {
        return Err(error("input must be a regular file no larger than 128 MiB"));
    }
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0; 32768];
    loop {
        let n = file.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > MAX_INPUT_BYTES {
            return Err(error("input grew beyond 128 MiB"));
        }
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
impl Fingerprint {
    fn read(path: &Path) -> Result<Self, BackendError> {
        let wal = wal_path(path);
        Ok(Self {
            database: hash(path)?,
            wal: if wal.try_exists().map_err(error)? {
                Some(hash(&wal)?)
            } else {
                None
            },
        })
    }
}
fn copy_file(source: &Path, target: &Path) -> Result<(), BackendError> {
    let input = File::open(source).map_err(error)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(error)?;
    let count = std::io::copy(&mut input.take(MAX_INPUT_BYTES + 1), &mut output).map_err(error)?;
    if count > MAX_INPUT_BYTES {
        return Err(error("copied input exceeds 128 MiB"));
    }
    output.sync_all().map_err(error)
}
fn copy_input(source: &Path, target: &Path, fingerprint: &Fingerprint) -> Result<(), BackendError> {
    copy_file(source, target)?;
    if fingerprint.wal.is_some() {
        copy_file(&wal_path(source), &wal_path(target))?;
    }
    if Fingerprint::read(target)? != *fingerprint {
        return Err(error(
            "source changed while its fixture snapshot was copied",
        ));
    }
    Ok(())
}
struct Cached {
    source: Fingerprint,
    id: u64,
    template: template::Template,
}
#[derive(Default)]
struct Entries {
    paths: HashMap<PathBuf, Arc<Cached>>,
    bytes: usize,
}
pub(crate) struct Cache {
    defaults: Option<PathBuf>,
    entries: Mutex<Entries>,
}
impl Cache {
    pub fn new(defaults: Option<PathBuf>) -> Self {
        Self {
            defaults,
            entries: Mutex::new(Entries::default()),
        }
    }
    pub fn source(&self, location: &DatabaseLocation) -> Result<Option<PathBuf>, BackendError> {
        let path = match location {
            DatabaseLocation::Memory | DatabaseLocation::TempFile => return Ok(None),
            DatabaseLocation::Path(path) => path.clone(),
            DatabaseLocation::Default | DatabaseLocation::DefaultNoRowidAlias => {
                let parent = self.defaults.as_ref().ok_or_else(|| {
                    BackendError::NotAvailable(
                        "MAKO_SQL_CORPUS_DEFAULTS must name the generated SQLite fixture directory"
                            .into(),
                    )
                })?;
                parent.join(if matches!(location, DatabaseLocation::Default) {
                    "database.db"
                } else {
                    "database-no-rowidalias.db"
                })
            }
        };
        path.canonicalize().map(Some).map_err(error)
    }
    pub fn prepare(
        &self,
        provider: &Provider<'_>,
        source: &Path,
        destination: Destination,
        log: &mut dyn Write,
    ) -> Result<[u8; 16], BackendError> {
        let fingerprint = Fingerprint::read(source)?;
        let cached = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| error("fixture cache poisoned"))?;
            if let Some(cached) = entries.paths.get(source) {
                if cached.source != fingerprint {
                    return Err(error(
                        "fixture input changed after its template was imported",
                    ));
                }
                cached.clone()
            } else {
                let started = Instant::now();
                let template_id = allocate_id(provider.next)?;
                let directory = provider.directory.join(format!("fixture-{template_id}"));
                std::fs::create_dir(&directory).map_err(error)?;
                let input = directory.join("input.sqlite");
                copy_input(source, &input, &fingerprint)?;
                if Fingerprint::read(source)? != fingerprint {
                    return Err(error(
                        "source changed while its fixture snapshot was copied",
                    ));
                }
                // Retain the original DB/WAL bytes separately. SQLite can create
                // or remove sidecars while inspecting the private load copy.
                let load = directory.join("load");
                std::fs::create_dir(&load).map_err(error)?;
                let load = load.join("input.sqlite");
                copy_input(&input, &load, &fingerprint)?;
                let database = Database::new(provider.backend.clone(), 1, namespace(template_id));
                let imported = import::load(
                    &load,
                    &database,
                    provider.backend.as_ref(),
                    namespace(template_id),
                )?;
                let template =
                    template::Template::capture(provider.backend.as_ref(), namespace(template_id))?;
                if Fingerprint::read(source)? != fingerprint {
                    return Err(error("fixture input changed during import"));
                }
                if entries.bytes + template.bytes > MAX_CACHE_BYTES {
                    return Err(error("fixture cache exceeds 64 MiB of logical data"));
                }
                let record = json!({"source":source,"database_sha256":fingerprint.database,
                    "wal_sha256":fingerprint.wal,"template_id":template_id,
                    "tables":imported.tables,"rows":imported.rows,"user_version":imported.user_version,
                    "application_id":imported.application_id,"schema_version":imported.schema_version,
                    "page_size":imported.page_size,"materialized":imported.materialized,
                    "objects":template.objects(),"bytes":template.bytes,
                    "import_elapsed_ms":started.elapsed().as_millis()});
                std::fs::write(
                    directory.join("import.json"),
                    serde_json::to_vec_pretty(&record).map_err(error)?,
                )
                .map_err(error)?;
                entries.bytes += template.bytes;
                let cached = Arc::new(Cached {
                    source: fingerprint,
                    id: template_id,
                    template,
                });
                entries.paths.insert(source.to_path_buf(), cached.clone());
                cached
            }
        };
        let started = Instant::now();
        // Only immutable SQL handles may see the imported namespace. Writable
        // cases receive private copies, including when they run alongside readers.
        let shared_readonly =
            destination.readonly && Arc::ptr_eq(&provider.backend, &destination.backend);
        let namespace = if shared_readonly {
            namespace(cached.id)
        } else {
            let namespace = namespace(destination.id);
            cached
                .template
                .copy_to(destination.backend.as_ref(), namespace)?;
            namespace
        };
        writeln!(
            log,
            "{}",
            json!({"source":source,"template_id":cached.id,
            "database_sha256":cached.source.database,"wal_sha256":cached.source.wal,
            "objects":cached.template.objects(),"bytes":cached.template.bytes,
            "shared_readonly":shared_readonly,
            "copied_objects":if shared_readonly {0} else {cached.template.objects()},
            "prepare_elapsed_ms":started.elapsed().as_millis()})
        )
        .map_err(error)?;
        Ok(namespace)
    }
}

#[cfg(all(test, feature = "native"))]
pub(crate) mod tests;
