use crate::{Membership, Position, StateMachine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

pub(crate) const MEMBERSHIP: &str = "RAFT-HOST-MEMBERSHIP";
pub(crate) const MANIFEST: &str = "RAFT-HOST-MANIFEST";

/// The group admits jobs to one FIFO application worker. Reject superseded
/// messages here, before a chunk can clear staging or Finish can take it.
/// Keep the high-water mark even after Finish to reject a delayed Begin.
#[derive(Default)]
pub(crate) struct Transfers {
    latest: Option<(u64, u64, u64)>,
    active: Option<(u16, Position)>,
}

impl Transfers {
    pub fn accept(&mut self, sender: u16, generation: u64, request: &crate::wire::Request) -> bool {
        use crate::wire::Request::*;
        match *request {
            SnapshotBegin {
                term,
                transfer,
                position,
                ..
            } => {
                let id = (term, generation, transfer);
                if transfer == 0 || self.latest.is_some_and(|last| id <= last) {
                    return false;
                }
                self.latest = Some(id);
                self.active = Some((sender, position));
                true
            }
            SnapshotChunk {
                term,
                transfer,
                position,
                ..
            }
            | SnapshotFinish {
                term,
                transfer,
                position,
            } => {
                if self.latest != Some((term, generation, transfer))
                    || self.active != Some((sender, position))
                {
                    return false;
                }
                if matches!(request, SnapshotFinish { .. }) {
                    self.active = None;
                }
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct FileEntry {
    pub name: String,
    pub length: u64,
    pub digest: [u8; 32],
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub group: u64,
    pub initial_state: [u8; 32],
    pub position: Position,
    pub seal: crate::history::Seal,
    pub files: Vec<FileEntry>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Reference {
    pub group: u64,
    pub position: Position,
    pub generation: String,
    pub digest: [u8; 32],
    pub replaced: Vec<[u8; 32]>,
}
#[derive(Clone)]
pub(crate) struct Image {
    pub reference: Reference,
    pub directory: PathBuf,
    // A read-only inspection and its writer share one immutable generation.
    // Only startup can reuse its check. Each transfer checks the source anew.
    lease: Arc<OnceLock<()>>,
}
pub(crate) enum Retirement {
    Superseded,
    Unpublished,
}
fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

impl Image {
    pub(crate) fn from_journal(
        fs: &dyn raft_store::StoreFs,
        root: &Path,
        group: u64,
        position: Position,
        name: &str,
    ) -> io::Result<(Self, Manifest)> {
        let bytes = raft_store::images::read_checked(fs, &root.join("images"), name)?;
        let reference: Reference = crate::wire::decode(&bytes).map_err(invalid)?;
        if reference.group != group || reference.position != position {
            return Err(invalid("journal checkpoint authority mismatch"));
        }
        safe_name(&reference.generation).map_err(invalid)?;
        let image = Self {
            directory: root.join("checkpoints").join(&reference.generation),
            reference,
            lease: Arc::default(),
        };
        let manifest = image.inspect()?;
        Ok((image, manifest))
    }

    pub fn exclusively_retained(&self) -> bool {
        Arc::strong_count(&self.lease) == 1
    }
    pub fn retire(self, fs: &dyn raft_store::StoreFs, root: &Path, kind: Retirement) -> Result<(), String> {
        if !self.exclusively_retained() {
            return Err("attempted to retire an image in transit".into());
        }
        fs::remove_dir_all(&self.directory).map_err(err)?;
        // A retry at the same cut can already own the position-based
        // reference. An unpublished attempt owns only its private directory.
        if matches!(kind, Retirement::Superseded) {
            let p = self.reference.position;
            fs.remove_file(&root.join("images").join(raft_store::images::name(p.index, p.term))).map_err(err)?;
        }
        fs.sync_dir(&root.join("checkpoints")).map_err(err)?;
        if matches!(kind, Retirement::Superseded) {
            fs.sync_dir(&root.join("images")).map_err(err)?;
            crate::runtime::checkpoint_point(self.reference.group, "checkpoint.collected");
        }
        Ok(())
    }
    pub fn manifest(&self) -> Result<Manifest, String> {
        self.manifest_checked().map_err(err)
    }
    pub(crate) fn manifest_checked(&self) -> io::Result<Manifest> {
        let path = self.directory.join(MANIFEST);
        if hash_file(&path)?.1 != self.reference.digest {
            return Err(invalid("checkpoint manifest digest mismatch"));
        }
        let manifest: Manifest = bincode::deserialize_from(io::BufReader::new(File::open(path)?))
            .map_err(|error| match *error {
                bincode::ErrorKind::Io(e) if e.kind() != io::ErrorKind::UnexpectedEof => e,
                malformed => invalid(malformed),
            })?;
        if manifest.group != self.reference.group || manifest.position != self.reference.position {
            return Err(invalid("checkpoint group/position mismatch"));
        }
        Ok(manifest)
    }
    pub(crate) fn read_membership(&self, manifest: &Manifest) -> io::Result<Membership> {
        let entry = manifest.files.iter().find(|f| f.name == MEMBERSHIP)
            .ok_or_else(|| invalid("Raft checkpoint lacks membership"))?;
        let bytes = fs::read(self.directory.join(MEMBERSHIP))?;
        if bytes.len() as u64 != entry.length || digest_bytes(&bytes) != entry.digest {
            return Err(invalid("checkpoint file RAFT-HOST-MEMBERSHIP corrupt"));
        }
        let membership: Membership = crate::wire::decode(&bytes).map_err(invalid)?;
        membership.validate().map_err(invalid)?;
        if membership.index > self.reference.position.index {
            return Err(invalid("checkpoint membership exceeds snapshot cut"));
        }
        Ok(membership)
    }
    /// Opening the journal needs the cut, seal and membership, even when
    /// the working state already covers the checkpoint. Always check the
    /// entire namespace and every length before handing off the lease.
    fn inspect(&self) -> io::Result<Manifest> {
        if !fs::symlink_metadata(&self.directory)?.is_dir() {
            return Err(invalid("checkpoint path is not a directory"));
        }
        let manifest = self.manifest_checked()?;
        let mut names = std::collections::BTreeSet::new();
        for entry in &manifest.files {
            safe_name(&entry.name).map_err(invalid)?;
            if entry.name == MANIFEST || !names.insert(entry.name.clone()) {
                return Err(invalid("duplicate/reserved checkpoint file"));
            }
            if regular_file(&self.directory.join(&entry.name))?.len() != entry.length {
                return Err(invalid(format!("checkpoint file {} corrupt", entry.name)));
            }
        }
        let mut actual_names = std::collections::BTreeSet::new();
        inventory(&self.directory, &self.directory, &mut actual_names)?;
        actual_names.remove(MANIFEST);
        if actual_names != names {
            return Err(invalid("checkpoint has unmanifested files"));
        }
        #[cfg(test)]
        INSPECTIONS.set(INSPECTIONS.get() + 1);
        Ok(manifest)
    }

    pub fn validate(&self) -> io::Result<Manifest> {
        let manifest = self.inspect()?;
        for entry in &manifest.files {
            self.verify_file(entry)?;
        }
        #[cfg(test)]
        VALIDATIONS.set(VALIDATIONS.get() + 1);
        Ok(manifest)
    }

    pub(crate) fn verify_file(&self, entry: &FileEntry) -> io::Result<()> {
        if hash_file(&self.directory.join(&entry.name))? != (entry.length, entry.digest) {
            return Err(invalid(format!("checkpoint file {} corrupt", entry.name)));
        }
        Ok(())
    }

    pub fn verify_recovery(&self) -> io::Result<()> {
        if self.lease.get().is_none() {
            self.validate()?;
            let _ = self.lease.set(());
        }
        Ok(())
    }
}
pub(crate) struct Frozen {
    group: u64,
    position: Position,
    seal: crate::history::Seal,
    initial_state: [u8; 32],
    directory: PathBuf,
    generation: String,
    membership: Membership,
    finished: bool,
}

impl Drop for Frozen {
    fn drop(&mut self) {
        // A private attempt that never reached the reference writer cannot
        // have an owner. Do not let automatic retries accumulate directories.
        if !self.finished {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

fn new_generation(root: &Path, position: Position) -> Result<(String, PathBuf), String> {
    let checkpoints = root.join("checkpoints");
    fs::create_dir_all(&checkpoints).map_err(err)?;
    // A failed attempt may leave a complete or partial unpublished directory.
    // Give every attempt its own name so recovery can retry the same cut without
    // deleting an artifact that might still be referenced by durable authority.
    let mut nonce = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut nonce))
        .map_err(err)?;
    let generation = format!(
        "{}-{}-{:x}",
        position.index,
        position.term,
        u128::from_ne_bytes(nonce)
    );
    let directory = checkpoints.join(&generation);
    if directory.exists() {
        return Err("checkpoint generation already exists".into());
    }
    Ok((generation, directory))
}

pub(crate) fn freeze(
    root: &Path,
    group: u64,
    position: Position,
    machine: &dyn StateMachine,
    membership: &Membership,
    initial_state: [u8; 32],
    seal: crate::history::Seal,
) -> Result<Frozen, String> {
    let (generation, directory) = new_generation(root, position)?;
    let frozen = Frozen { group, position, directory, generation, seal, initial_state,
        membership: membership.clone(), finished: false };
    crate::runtime::checkpoint_point(group, "checkpoint.before-freeze");
    machine.create_checkpoint(&frozen.directory, position)?;
    crate::runtime::checkpoint_point(group, "checkpoint.frozen");
    Ok(frozen)
}

impl Frozen {
pub fn finish(mut self, machine: &dyn StateMachine, previous: Option<&Image>) -> Result<Image, String> {
    let directory = self.directory.clone();
    let position = self.position;
    let group = self.group;
    machine.seal_checkpoint(&directory, position, self.seal.fingerprint)?;
    crate::runtime::checkpoint_point(group, "checkpoint.sealed");
    machine.validate_frozen(&directory, position)?;
    crate::runtime::checkpoint_point(group, "checkpoint.validated");
    {
        let mut membership_file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(directory.join(MEMBERSHIP))
            .map_err(err)?;
        membership_file
            .write_all(&crate::wire::encode(&self.membership)?)
            .map_err(err)?;
    }
    let mut files = Vec::new();
    let previous = previous
        .filter(|image| image.reference.group == group && image.reference.position.index < position.index)
        .and_then(Previous::inspect);
    collect(&directory, &directory, &mut files, previous.as_ref())?;
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let manifest = Manifest {
        group,
        initial_state: self.initial_state,
        position,
        seal: self.seal,
        files,
    };
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(directory.join(MANIFEST))
        .map_err(err)?;
    bincode::serialize_into(&mut file, &manifest).map_err(err)?;
    crate::runtime::checkpoint_point(group, "checkpoint.manifest");
    file.sync_all().map_err(err)?;
    sync_generation(&directory)?;
    crate::runtime::checkpoint_point(group, "checkpoint.synced");
    let (_, digest) = hash_file(&directory.join(MANIFEST)).map_err(err)?;
    self.finished = true;
    Ok(Image {
        directory,
        reference: Reference {
            group,
            position,
            generation: self.generation.clone(),
            digest,
            replaced: Vec::new(),
        },
        lease: Arc::default(),
    })
}
}
/// Both locally frozen and received images become restart authority.
/// Cover the first creation of checkpoints/ too, outside the freeze gate.
fn sync_generation(directory: &Path) -> Result<(), String> {
    let checkpoints = directory.parent().ok_or("missing checkpoint root")?;
    sync_tree(directory)?;
    sync_dir(checkpoints)?;
    sync_dir(checkpoints.parent().ok_or("missing journal directory")?)
}

/// Borrow the published generation through the end of collection. Even if
/// its manifest vanished or changed after open, we can hash the new cut.
struct Previous<'a> {
    directory: &'a Path,
    tables: BTreeMap<String, (u64, [u8; 32])>,
}

impl<'a> Previous<'a> {
    fn inspect(image: &'a Image) -> Option<Self> {
        let manifest = image.inspect().ok()?;
        let tables = manifest.files.into_iter()
            .filter(|entry| entry.name.ends_with(".sst"))
            .map(|entry| (entry.name, (entry.length, entry.digest)))
            .collect();
        Some(Self { directory: &image.directory, tables })
    }

    fn linked_table(&self, name: &str, path: &Path) -> Option<(u64, [u8; 32])> {
        let &(length, digest) = self.tables.get(name)?;
        // File numbers can repeat, and comparing with a saved inode number
        // after unlink would permit inode reuse. Pin the old regular file
        // while checking the other link. A copy, even a reflink, must hash.
        let old = File::open(self.directory.join(name)).ok()?;
        let before = old.metadata().ok()?;
        let after = regular_file(path).ok()?;
        (before.is_file() && before.nlink() > 1 && before.len() == length
            && after.len() == length && before.dev() == after.dev() && before.ino() == after.ino())
            .then_some((length, digest))
    }
}

fn collect(
    root: &Path, directory: &Path, files: &mut Vec<FileEntry>, previous: Option<&Previous<'_>>,
) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(err)? {
        let entry = entry.map_err(err)?;
        let ty = entry.file_type().map_err(err)?;
        if ty.is_dir() {
            collect(root, &entry.path(), files, previous)?;
        } else if ty.is_file() {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .map_err(err)?
                .to_str()
                .ok_or("non UTF-8 checkpoint filename")?
                .to_owned();
            safe_name(&name)?;
            if name == MANIFEST {
                return Err("reserved checkpoint filename".into());
            }
            let (length, digest) = match previous.and_then(|old| old.linked_table(&name, &path)) {
                Some(expected) => expected,
                None => hash_file(&path).map_err(err)?,
            };
            files.push(FileEntry {
                name,
                length,
                digest,
            });
        } else {
            return Err("checkpoint contains symlink or special file".into());
        }
    }
    Ok(())
}
pub(crate) fn safe_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 4096
        || !Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("invalid checkpoint relative filename".into());
    }
    Ok(())
}
fn regular_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(invalid("checkpoint path is not a regular file"));
    }
    Ok(metadata)
}

fn digest_bytes(bytes: &[u8]) -> [u8; 32] {
    #[cfg(test)]
    HASHED_BYTES.set(HASHED_BYTES.get() + bytes.len());
    Sha256::digest(bytes).into()
}

pub(crate) fn hash_file(path: &Path) -> io::Result<(u64, [u8; 32])> {
    regular_file(path)?;
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 1 << 20];
    let mut digest = Sha256::new();
    let mut length = 0u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        #[cfg(test)]
        HASHED_BYTES.set(HASHED_BYTES.get() + count);
        length = length
            .checked_add(count as u64)
            .ok_or_else(|| invalid("checkpoint file length overflow"))?;
    }
    Ok((length, digest.finalize().into()))
}
struct ReceivingFile {
    name: String,
    handle: File,
    written: u64,
    digest: Sha256,
}
pub(crate) struct Incoming {
    pub image: Image,
    open_file: Option<ReceivingFile>,
    received: std::collections::BTreeMap<String, (u64, [u8; 32])>,
    private: bool,
}
impl Drop for Incoming {
    fn drop(&mut self) {
        // Each failed transfer may have a different cut. Do not retain an
        // unbounded number of partial copies until restart.
        let _ = self.discard();
    }
}
impl Incoming {
    pub fn discard(&mut self) -> Result<(), String> {
        if self.private {
            self.open_file.take();
            fs::remove_dir_all(&self.image.directory).map_err(err)?;
            self.private = false;
        }
        Ok(())
    }
    pub fn begin(
        root: &Path,
        group: u64,
        position: Position,
        digest: [u8; 32],
    ) -> Result<Self, String> {
        // An earlier transfer at this cut may still be queued for cleanup.
        let (generation, directory) = new_generation(root, position)?;
        fs::create_dir(&directory).map_err(err)?;
        Ok(Self {
            image: Image {
                directory,
                reference: Reference {
                    group,
                    position,
                    generation,
                    digest,
                    replaced: Vec::new(),
                },
                lease: Arc::default(),
            },
            open_file: None,
            received: std::collections::BTreeMap::new(),
            private: true,
        })
    }
    pub fn chunk(
        &mut self,
        file: String,
        offset: u64,
        bytes: &[u8],
        last: bool,
    ) -> Result<(), String> {
        safe_name(&file)?;
        if self.open_file.is_none() {
            if offset != 0 {
                return Err("checkpoint chunk starts with a gap".into());
            }
            let path = self.image.directory.join(&file);
            fs::create_dir_all(path.parent().ok_or("checkpoint file missing parent")?)
                .map_err(err)?;
            let handle = OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .open(path)
                .map_err(err)?;
            self.open_file = Some(ReceivingFile {
                name: file.clone(),
                handle,
                written: 0,
                digest: Sha256::new(),
            });
        }
        let current = self.open_file.as_mut().unwrap();
        if current.name != file || current.written != offset {
            return Err("out-of-order checkpoint chunk".into());
        }
        current.handle.write_all(bytes).map_err(err)?;
        current.digest.update(bytes);
        current.written = current
            .written
            .checked_add(bytes.len() as u64)
            .ok_or("checkpoint length overflow")?;
        if last {
            let completed = self.open_file.take().unwrap();
            self.received.insert(
                completed.name,
                (completed.written, completed.digest.finalize().into()),
            );
            // Chunk acknowledgements mean volatile transfer progress, never
            // durable snapshot installation. Flush the entire private generation
            // in Finish, not on a final-chunk RPC with a heartbeat-sized deadline.
        }
        Ok(())
    }
    fn validate_received(&self) -> Result<(), String> {
        if self.open_file.is_some() {
            return Err("unfinished checkpoint file".into());
        }
        if self.received.get(MANIFEST).map(|entry| entry.1) != Some(self.image.reference.digest) {
            return Err("checkpoint manifest missing or corrupt".into());
        }
        let manifest = self.image.manifest()?;
        let mut names = std::collections::BTreeSet::new();
        for entry in &manifest.files {
            safe_name(&entry.name)?;
            if entry.name == MANIFEST || !names.insert(entry.name.clone()) {
                return Err("duplicate/reserved checkpoint file".into());
            }
            if self.received.get(&entry.name) != Some(&(entry.length, entry.digest)) {
                return Err(format!("checkpoint file {} missing or corrupt", entry.name));
            }
            let metadata =
                fs::symlink_metadata(self.image.directory.join(&entry.name)).map_err(err)?;
            if !metadata.is_file() || metadata.len() != entry.length {
                return Err(format!(
                    "checkpoint file {} changed during staging",
                    entry.name
                ));
            }
        }
        let mut actual = std::collections::BTreeSet::new();
        inventory(&self.image.directory, &self.image.directory, &mut actual).map_err(err)?;
        actual.remove(MANIFEST);
        if actual != names || self.received.len() != names.len() + 1 {
            return Err("checkpoint has missing or unmanifested files".into());
        }
        Ok(())
    }
    pub fn finish(
        mut self, machine: &dyn StateMachine,
        authorize: impl FnOnce(&Manifest, &Membership) -> bool,
    ) -> Result<Option<Image>, String> {
        // Files remain private and have one writer. Hashing each received
        // chunk avoids a second whole-checkpoint read on the staging RPC.
        // Recovery independently hashes a persisted image before restoring it.
        self.validate_received()?;
        let manifest = self.image.manifest()?;
        let members = self.image.read_membership(&manifest).map_err(err)?;
        // No call into the application (including private generation
        // staging) is allowed before validating the committed directory.
        if !authorize(&manifest, &members) {
            self.discard()?;
            return Ok(None);
        }
        sync_generation(&self.image.directory)?;
        machine.validate_origin(
            &self.image.directory, self.image.reference.position, manifest.initial_state,
            manifest.seal.fingerprint,
        )?;
        machine.validate_checkpoint(&self.image.directory, self.image.reference.position)?;
        self.image.reference.replaced = machine.install_keys()?;
        self.private = false;
        Ok(Some(self.image.clone()))
    }
}
/// Send one file with a fixed memory bound, even when it exceeds the RPC frame
/// limit or the machine's address space. An empty file still gets a final chunk.
pub(crate) fn stream_file(
    path: &Path,
    chunk_bytes: usize,
    mut send: impl FnMut(u64, Vec<u8>, bool) -> Result<(), String>,
) -> Result<(), String> {
    let mut file = File::open(path).map_err(err)?;
    let length = file.seek(SeekFrom::End(0)).map_err(err)?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    let mut offset = 0;
    loop {
        let count = (length - offset).min(chunk_bytes as u64) as usize;
        let mut bytes = vec![0u8; count];
        file.read_exact(&mut bytes).map_err(err)?;
        let end = offset + count as u64;
        send(offset, bytes, end == length)?;
        offset = end;
        if offset == length {
            return Ok(());
        }
    }
}
/// Names emitted by freeze (including old deterministic names), by
/// RocksDB while linking a frozen directory, or by Incoming::begin.
/// Never treat an arbitrary directory ending in .tmp as ours.
pub(crate) fn checkpoint_artifact(name: &str) -> bool {
    fn positive(s: &str) -> bool {
        !s.starts_with(['0', '+']) && s.parse::<u64>().is_ok()
    }
    let incoming = name.strip_prefix("incoming-");
    let generation = incoming.unwrap_or_else(|| name.strip_suffix(".tmp").unwrap_or(name));
    let mut parts = generation.split('-');
    if !parts.next().is_some_and(positive) || !parts.next().is_some_and(positive) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(nonce) => {
            incoming.is_none()
                && parts.next().is_none()
                && (1..=32).contains(&nonce.len())
                && (nonce == "0" || !nonce.starts_with('0'))
                && nonce
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }
    }
}

pub(crate) fn cleanup(root: &Path, keep: Option<&Image>, sync_writes: bool) -> Result<(), String> {
    let directory = root.join("checkpoints");
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&directory).map_err(err)? {
        let entry = entry.map_err(err)?;
        if entry.file_type().map_err(err)?.is_dir()
            && entry.file_name().to_str().is_some_and(checkpoint_artifact)
            && keep.is_none_or(|image| image.directory != entry.path())
        {
            fs::remove_dir_all(entry.path()).map_err(err)?;
        }
    }
    if sync_writes {
        sync_dir(&directory)?;
    }
    Ok(())
}
fn sync_tree(directory: &Path) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(err)? {
        let entry = entry.map_err(err)?;
        if entry.file_type().map_err(err)?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            File::open(entry.path())
                .map_err(err)?
                .sync_all()
                .map_err(err)?;
        }
    }
    sync_dir(directory)
}
fn sync_dir(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if FAIL_SYNC.with_borrow(|failure| failure.as_deref() == Some(path)) {
        return Err("injected checkpoint directory sync failure".into());
    }
    File::open(path).map_err(err)?.sync_all().map_err(err)
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn inventory(
    root: &Path,
    directory: &Path,
    names: &mut std::collections::BTreeSet<String>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            inventory(root, &entry.path(), names)?;
        } else if ty.is_file() {
            names.insert(
                entry
                    .path()
                    .strip_prefix(root)
                    .map_err(invalid)?
                    .to_str()
                    .ok_or_else(|| invalid("non UTF-8 checkpoint path"))?
                    .to_owned(),
            );
        } else {
            return Err(invalid("checkpoint contains symlink or special file"));
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    pub(crate) static INSPECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static HASHED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FAIL_SYNC: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    #[test]
    fn a_new_transfer_supersedes_every_message_of_the_previous_one() {
        use crate::wire::Request::*;
        let position = Position { index: 11, term: 1 };
        let begin = |transfer| SnapshotBegin {
            term: 3,
            transfer,
            position,
            digest: [0; 32],
            fingerprint: Some([1; 32]),
        };
        let chunk = |transfer| SnapshotChunk {
            term: 3,
            transfer,
            position,
            file: "rows".into(),
            offset: 0,
            bytes: vec![],
            last: true,
        };
        let finish = |transfer| SnapshotFinish {
            term: 3,
            transfer,
            position,
        };
        let mut transfers = Transfers::default();
        assert!(transfers.accept(2, 7, &begin(15)));
        assert!(transfers.accept(2, 8, &begin(1)));
        assert!(!transfers.accept(2, 7, &begin(16)));
        assert!(!transfers.accept(2, 7, &chunk(15)));
        assert!(!transfers.accept(2, 7, &finish(15)));
        assert!(!transfers.accept(3, 8, &chunk(1)));
        assert!(transfers.accept(2, 8, &begin(2)));
        assert!(!transfers.accept(2, 8, &finish(1)));
        assert!(transfers.accept(2, 8, &chunk(2)));
        assert!(transfers.accept(2, 8, &finish(2)));
        assert!(!transfers.accept(2, 8, &begin(2)));
        assert!(!transfers.accept(2, 8, &chunk(2)));
        assert!(!transfers.accept(2, 8, &finish(2)));
    }

    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "raft-checkpoint-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn staged(root: &Path) -> Incoming {
        let position = Position {
            index: 1u64 << 40,
            term: 1u64 << 35,
        };
        let manifest = Manifest {
            group: 1u64 << 50,
            seal: crate::history::Seal::default(),
            initial_state: [0; 32],
            position,
            files: vec![FileEntry {
                name: "table.sst".into(),
                length: 4,
                digest: Sha256::digest(b"rows").into(),
            }],
        };
        let bytes = bincode::serialize(&manifest).unwrap();
        let digest = Sha256::digest(&bytes).into();
        let mut incoming = Incoming::begin(root, manifest.group, position, digest).unwrap();
        incoming.chunk(MANIFEST.into(), 0, &bytes, true).unwrap();
        incoming
    }

    #[test]
    fn only_a_live_link_to_an_immutable_manifest_table_can_skip_hashing() {
        let root = Directory::new();
        let mut incoming = staged(&root.0);
        incoming.chunk("table.sst".into(), 0, b"rows", true).unwrap();
        let image = &mut incoming.image;
        let old = image.directory.join("table.sst");
        let marker = image.directory.join("CURRENT");
        fs::write(&marker, b"data").unwrap();
        let mut manifest = image.manifest().unwrap();
        manifest.files.push(FileEntry {
            name: "CURRENT".into(),
            length: 4,
            digest: Sha256::digest(b"data").into(),
        });
        let bytes = bincode::serialize(&manifest).unwrap();
        fs::write(image.directory.join(MANIFEST), &bytes).unwrap();
        image.reference.digest = Sha256::digest(&bytes).into();

        let new = Directory::new();
        let table = new.0.join("table.sst");
        fs::hard_link(&old, &table).unwrap();
        fs::hard_link(&marker, new.0.join("CURRENT")).unwrap();
        let collected = |previous: Option<&Previous<'_>>, hashed| {
            HASHED_BYTES.set(0);
            let mut files = Vec::new();
            collect(&new.0, &new.0, &mut files, previous).unwrap();
            assert_eq!(HASHED_BYTES.get(), hashed);
            assert_eq!(files.len(), 2);
            files.into_iter().find(|f| f.name == "table.sst").unwrap().digest
        };
        let prior = Previous::inspect(image).unwrap();
        let expected = manifest.files[0].digest;
        assert_eq!(collected(None, 8), expected);
        assert_eq!(collected(Some(&prior), 4), expected);

        // Carry the original expectation forward even across undetected
        // in-place damage. A fresh hash would bless the damaged bytes.
        fs::write(&table, b"evil").unwrap();
        assert_eq!(collected(Some(&prior), 4), expected);
        assert!(image.validate().is_err());
        fs::write(&table, b"rows").unwrap();
        fs::remove_file(&table).unwrap();
        fs::copy(&old, &table).unwrap();
        assert_eq!(collected(Some(&prior), 8), expected);
        fs::remove_file(&table).unwrap();
        fs::hard_link(&old, &table).unwrap();
        fs::write(image.directory.join(MANIFEST), b"invalid").unwrap();
        assert!(Previous::inspect(image).is_none());
        fs::write(image.directory.join(MANIFEST), bytes).unwrap();
        // A cached manifest alone cannot authorize a recycled file number.
        fs::remove_file(&old).unwrap();
        assert!(Previous::inspect(image).is_none());
        assert_eq!(collected(Some(&prior), 8), expected);
        fs::write(&old, b"fake").unwrap();
        assert_eq!(collected(Some(&prior), 8), expected);
        fs::remove_file(&old).unwrap();
        fs::hard_link(&table, &old).unwrap();
        fs::write(&table, b"longer").unwrap();
        assert_ne!(collected(Some(&prior), 10), expected);
    }

    #[test]
    fn incoming_damage_stops_before_authorization_or_application_staging() {
        let root = Directory::new();
        let mut incoming = staged(&root.0);
        incoming.chunk("table.sst".into(), 0, b"evil", true).unwrap();
        let result = incoming.finish(&crate::offline::tests::Machine::default(), |_, _| {
            panic!("corrupt image reached authorization")
        });
        assert_eq!(result.err().as_deref(), Some("checkpoint file table.sst missing or corrupt"));
    }

    #[test]
    fn first_checkpoint_needs_both_parent_syncs_on_sender_and_receiver() {
        let machine = crate::offline::tests::Machine::default();
        let at = Position { index: 1, term: 1 };
        machine.apply(at, Some(b"rows")).unwrap();
        let members = Membership::bootstrap(vec![crate::Peer {
            id: 1,
            address: "127.0.0.1:1".into(),
            endpoint: String::new(),
        }])
        .unwrap();
        let local = |root: &Path| {
            freeze(root, 9, at, &machine, &members, [0; 32], Default::default())
                .unwrap()
                .finish(&machine, None)
        };
        let source = Directory::new();
        let image = local(&source.0).unwrap();
        let receive = |root: &Path| {
            let mut copy = Incoming::begin(root, 9, at, image.reference.digest).unwrap();
            for name in [MANIFEST, MEMBERSHIP, "state"] {
                let bytes = fs::read(image.directory.join(name)).unwrap();
                copy.chunk(name.into(), 0, &bytes, true).unwrap();
            }
            copy.finish(&machine, |_, seen| *seen == members)
        };
        for incoming in [false, true] {
            for parent in ["checkpoints", ""] {
                let root = Directory::new();
                FAIL_SYNC.set(Some(root.0.join(parent)));
                let result = if incoming {
                    receive(&root.0)
                } else {
                    local(&root.0).map(Some)
                };
                FAIL_SYNC.set(None);
                assert_eq!(
                    result.err().as_deref(),
                    Some("injected checkpoint directory sync failure")
                );
                assert!(fs::read_dir(root.0.join("checkpoints"))
                    .unwrap()
                    .next()
                    .is_none());
                assert!(receive(&root.0).unwrap().unwrap().validate().is_ok());
            }
        }
    }

    #[test]
    fn abandoned_transfers_reclaim_their_private_files() {
        let root = Directory::new();
        let mut partial = staged(&root.0);
        partial.chunk("table.sst".into(), 0, b"ro", false).unwrap();
        let path = partial.image.directory.clone();
        assert!(path.join("table.sst").is_file());
        drop(partial);
        assert!(!path.exists());
    }
    #[test]
    fn retiring_an_unpublished_transfer_cannot_remove_a_retry_at_the_same_cut() {
        let root = Directory::new();
        let mut first = staged(&root.0);
        // As after successful validation, the host owns the private image.
        first.private = false;
        let old = first.image.clone();
        drop(first);
        let directory = old.directory.clone();
        let second = staged(&root.0);
        let p = second.image.reference.position;
        assert_eq!(p, old.reference.position);
        assert_ne!(directory, second.image.directory);
        let images = root.0.join("images");
        fs::create_dir(&images).unwrap();
        let storage = raft_store::RealFs::with_sync_writes(true);
        let name = raft_store::images::write(&storage, &images, p.index, p.term, b"retry").unwrap();
        // The worker must recheck exclusivity, even for a private attempt.
        assert!(old.clone().retire(&storage, &root.0, Retirement::Unpublished).is_err());
        assert!(directory.is_dir());
        old.retire(&storage, &root.0, Retirement::Unpublished).unwrap();
        assert!(!directory.exists());
        assert!(second.image.directory.join(MANIFEST).is_file());
        assert_eq!(raft_store::images::read_checked(&storage, &images, &name).unwrap(), b"retry");
    }
    #[test]
    fn corrupt_or_unmanifested_files_never_become_eligible_for_publication() {
        let root = Directory::new();
        let mut incoming = staged(&root.0);
        incoming
            .chunk("table.sst".into(), 0, b"rows", true)
            .unwrap();
        assert!(incoming.image.validate().is_ok());
        fs::write(incoming.image.directory.join("extra.sst"), b"untrusted").unwrap();
        assert!(incoming.image.validate().is_err());
        fs::remove_file(incoming.image.directory.join("extra.sst")).unwrap();
        fs::write(incoming.image.directory.join("table.sst"), b"evil").unwrap();
        assert!(incoming.image.validate().is_err());
    }
    #[test]
    fn incremental_file_hashes_validate_streamed_contents_and_inventory() {
        let root = Directory::new();
        let mut incoming = staged(&root.0);
        assert!(incoming.validate_received().is_err());
        incoming.chunk("table.sst".into(), 0, b"ro", false).unwrap();
        assert!(incoming.validate_received().is_err());
        incoming.chunk("table.sst".into(), 2, b"ws", true).unwrap();
        assert!(incoming.validate_received().is_ok());
        fs::write(incoming.image.directory.join("extra.sst"), b"unmanifested").unwrap();
        assert!(incoming.validate_received().is_err());
        drop(incoming);
        let mut corrupt = staged(&root.0);
        corrupt.chunk("table.sst".into(), 0, b"evil", true).unwrap();
        assert!(corrupt.validate_received().is_err());
    }
    #[test]
    fn chunk_protocol_rejects_gaps_reordering_and_path_escape() {
        let root = Directory::new();
        let mut incoming = staged(&root.0);
        assert!(incoming.chunk("../outside".into(), 0, b"x", true).is_err());
        assert!(incoming
            .chunk("table.sst".into(), 1, b"rows", true)
            .is_err());
        incoming.chunk("table.sst".into(), 0, b"ro", false).unwrap();
        assert!(incoming.chunk("table.sst".into(), 0, b"ro", false).is_err());
        assert!(incoming.chunk("other.sst".into(), 2, b"ws", true).is_err());
        incoming.chunk("table.sst".into(), 2, b"ws", true).unwrap();
        assert!(incoming.image.validate().is_ok());
        let stream = incoming.image.clone();
        assert!(!incoming.image.exclusively_retained());
        drop(stream);
        assert!(incoming.image.exclusively_retained());
    }
}
