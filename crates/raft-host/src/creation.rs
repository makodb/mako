//! The application publishes this description with its local ID before
//! selecting any data. It covers settings that the Raft header alone cannot
//! authenticate until the journal directory has been published.
use crate::{
    bootstrap_core::{self, Disk, Journal, Record, Settings, Step},
    inspection::invalid,
    Config, JournalPlacement, Membership, NewGroup, Peer,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

// Creation can start before the journal parent exists. Resolve the part that
// already exists and append the rest as mkdir would. This gives the same
// result on either side of the first parent directory publication.
fn resolved_directory(path: &Path) -> io::Result<PathBuf> {
    for ancestor in path.ancestors() {
        let mut resolved = match ancestor.canonicalize() {
            Ok(directory) => directory,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for component in path.strip_prefix(ancestor).unwrap().components() {
            match component {
                Component::ParentDir => {
                    resolved.pop();
                }
                _ => resolved.push(component),
            }
        }
        return Ok(resolved);
    }
    Err(io::Error::other("cannot locate journal parent"))
}

fn journal_path(directory: &Path, root: &Path) -> io::Result<Vec<u8>> {
    fn relative<'a>(path: &'a Path, root: &Path) -> &'a [u8] {
        path.strip_prefix(root)
            .unwrap_or(path)
            .as_os_str()
            .as_encoded_bytes()
    }
    let path = std::path::absolute(directory)?;
    let root = std::path::absolute(root)?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("journal needs a name"))?;
    let target = resolved_directory(path.parent().unwrap())?.join(name);
    // Bind both the requested location and its parent destination. A link
    // to an existing journal itself is checked under the target's lease.
    crate::wire::encode(&(
        relative(&path, &root),
        relative(&target, &resolved_directory(&root)?),
    ))
    .map_err(invalid)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Founding {
    pub group: u64,
    pub node: u16,
    setting: u64,
    namespace: Option<u64>,
    voters: Vec<Peer>,
    local: Option<(String, String, String)>,
    sync: bool,
    path: Vec<u8>,
    placement: String,
    pub application: Vec<u8>,
    format: String,
}

impl Founding {
    // Keep paths within a stopped backup relative to its root. Do not follow
    // the journal link here. The reader separately locks the resolved target
    // and authenticates its header, native ID and complete applied receipt.
    pub fn new(
        cfg: &Config,
        placement: &JournalPlacement,
        root: &Path,
        application: Vec<u8>,
        assigned: Option<u64>,
    ) -> io::Result<Self> {
        let mut cfg = cfg.clone();
        cfg.normalize_addresses().map_err(invalid)?;
        let mut members = Membership::bootstrap(cfg.peers.clone()).map_err(invalid)?;
        let founder = members.original(cfg.node);
        let group = match (assigned, founder) {
            (Some(id), _) => id,
            (None, true) => NewGroup::allocate()?.id(),
            (None, false) => cfg.group,
        };
        if group == 0 || cfg.node == u16::MAX || (!founder && cfg.namespace.is_some()) {
            return Err(invalid("missing or invalid founding authority"));
        }
        let local = if founder {
            // A voter with no other initial members may be readdressed.
            members.voters[0].address.clear();
            members.voters[0].endpoint.clear();
            None
        } else {
            Some((
                cfg.listen.clone(),
                cfg.address.clone(),
                cfg.endpoint.clone(),
            ))
        };
        let placement = match placement {
            JournalPlacement::Local => String::new(),
            #[cfg(feature = "s3-sim")]
            JournalPlacement::Simulation(base) | JournalPlacement::ReopenSimulation(base) => {
                base.identity()
            }
        };
        let path = journal_path(&cfg.directory, root)?;
        Ok(Self {
            group,
            node: cfg.node,
            setting: cfg.group,
            namespace: cfg.namespace,
            voters: members.voters,
            local,
            sync: cfg.sync_writes,
            path,
            placement,
            application,
            format: crate::durable::AUTHORITY_FORMAT.into(),
        })
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        crate::wire::encode(self).map_err(invalid)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let saved: Self = crate::wire::decode(bytes)
            .map_err(|_| invalid("invalid database creation mode or parent group format"))?;
        saved.check_format()?;
        Ok(saved)
    }

    fn check_format(&self) -> io::Result<()> {
        if self.format != crate::durable::AUTHORITY_FORMAT {
            return Err(invalid("unsupported database creation format"));
        }
        Ok(())
    }

    /// Offline enrollment has no network peers of its own. The journal
    /// inspection still authenticates the recorded bootstrap membership.
    pub fn first_voters(&self) -> &[Peer] {
        &self.voters
    }

    pub fn check(&self, request: &Self, pending: bool) -> io::Result<()> {
        // Group manifests embed the record directly, bypassing decode().
        self.check_format()?;
        if self.path != request.path || (pending && self.placement != request.placement) {
            return Err(invalid("database journal directory or placement mismatch"));
        }
        if self.application != request.application {
            return Err(invalid(
                "database schema, group catalog or placement mismatch",
            ));
        }
        if self.node != request.node
            || self.group != request.group
            || self.sync != request.sync
            || (pending && self != request)
        {
            return Err(invalid("database founding authority mismatch (founder, group, server, initial voters, addresses or mode)"));
        }
        Ok(())
    }

    pub(crate) fn allocation(&self, directory: &Path) -> Option<NewGroup> {
        (self.voters.len() == 1 && self.voters[0].id == self.node)
            .then(|| NewGroup::recorded(self.group, directory))
    }
}

/// Compaction, snapshots and a journal SST placement change retain this ID.
/// A second journal created from the same pending database and first no-op
/// has a different native ID even when the complete applied receipt agrees.
pub fn journal_identity(directory: &Path) -> io::Result<[u8; 32]> {
    let id = fs::read(directory.join("base/IDENTITY"))?;
    if id.is_empty() || id.len() > 128 {
        return Err(invalid("invalid native journal identity"));
    }
    Ok(Sha256::digest(id).into())
}

struct Encoded {
    stable: Vec<u8>,
    initial: Vec<u8>,
    roster: Vec<u8>,
}

impl Encoded {
    fn view(&self, config: &Founding) -> Settings<'_> {
        Settings {
            group: config.group,
            node: config.node,
            bytes: &self.stable,
            initial: &self.initial,
            roster: &self.roster,
        }
    }
}

impl Founding {
    pub(crate) fn direct(&self) -> bool {
        self.setting == 0 && self.namespace.is_some()
    }

    fn settings(&self) -> io::Result<Encoded> {
        Ok(Encoded {
            stable: crate::wire::encode(&(self.sync, &self.path, &self.application))
                .map_err(invalid)?,
            initial: crate::wire::encode(&(self.setting, self.namespace, &self.placement))
                .map_err(invalid)?,
            roster: crate::wire::encode(&(&self.voters, &self.local)).map_err(invalid)?,
        })
    }
}

/// Evidence read under the application's controller lease. The request is
/// independently constructed from this invocation's configuration.
pub struct Bootstrap {
    pub(crate) saved: Founding,
    pub(crate) request: Founding,
    pub(crate) root: PathBuf,
    pub(crate) database: Vec<u8>,
    pub(crate) pin: Option<[u8; 32]>,
    pub pending: bool,
}

impl Bootstrap {
    pub fn new(
        root: &Path,
        saved: &Founding,
        request: &Founding,
        database: &[u8],
        pending: bool,
        pin: Option<[u8; 32]>,
    ) -> Self {
        Self {
            root: root.to_owned(),
            saved: saved.clone(),
            request: request.clone(),
            database: database.to_vec(),
            pending,
            pin,
        }
    }

    pub(crate) fn decide(
        &self,
        create: bool,
        data: Option<&[u8]>,
        applied: u64,
        journal: Option<Journal<'_>>,
    ) -> io::Result<Step> {
        let saved = self.saved.settings()?;
        let requested = self.request.settings()?;
        let record = (self.pending || data.is_some()).then_some(Record {
            id: &self.database,
            settings: saved.view(&self.saved),
            direct: self.saved.direct(),
        });
        let step = bootstrap_core::decide(Disk {
            create,
            request: requested.view(&self.request),
            record,
            pin: self.pin.as_ref().map(|p| p.as_slice()),
            marker: self.pending,
            data,
            applied,
            direct: self.request.direct(),
            journal,
        });
        if step == Step::Refuse {
            // Preserve the precise path or membership diagnostic.
            self.saved.check(&self.request, self.pending)?;
            if journal.is_some_and(|j| j.membership == 0) && saved.roster != requested.roster {
                return Err(invalid(
                    "database founding authority mismatch (initial voters or addresses)",
                ));
            }
        }
        Ok(step)
    }

    /// Missing local selectors are never an implicit permission to create.
    pub fn plan_data(&self, create: bool) -> io::Result<()> {
        match self.decide(create, None, 0, None)? {
            Step::Create | Step::ResumeData => Ok(()),
            _ => Err(invalid(
                "invalid data bootstrap state or missing creation permission",
            )),
        }
    }

    pub fn require_new_journal(&self, data: &[u8], applied: u64) -> io::Result<()> {
        if self.decide(false, Some(data), applied, None)? == Step::CreateJournal {
            Ok(())
        } else {
            Err(invalid(
                "established or applied data without its journal authority",
            ))
        }
    }
}
