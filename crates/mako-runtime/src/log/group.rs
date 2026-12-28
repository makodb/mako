//! One host and commit order. A command advances exactly one application's
//! dense history. Host no-ops advance only the shared position.
use super::*;
use sha2::{Digest, Sha256};

mod checkpoint;

const TAG: &[u8; 8] = b"MAKOGRP1";
pub(super) const HEADER: usize = TAG.len() + 8;

pub(super) fn envelope(id: u64, command: &[u8]) -> Vec<u8> {
    [TAG.as_slice(), &id.to_be_bytes(), command].concat()
}

fn decode(bytes: &[u8]) -> std::result::Result<(u64, &[u8]), String> {
    let (id, body) = bytes
        .strip_prefix(TAG)
        .and_then(|rest| rest.split_first_chunk::<8>())
        .ok_or("invalid database command envelope")?;
    Ok((u64::from_be_bytes(*id), body))
}

struct Cursor {
    position: Position,
    local: BTreeMap<u64, Position>,
    recovering: bool,
}
struct Machine {
    states: BTreeMap<u64, Arc<State>>,
    catalog: [u8; 32],
    cursor: Mutex<Cursor>,
}

impl StateMachine for Machine {
    fn applied_position(&self) -> std::result::Result<Position, String> {
        Ok(self.cursor.lock().position)
    }

    fn verify_recovered(&self, committed: Position) -> std::result::Result<(), String> {
        let mut cursor = self.cursor.lock();
        if cursor.position != committed {
            return Err("group replay incomplete".into());
        }
        for (&id, state) in &self.states {
            if state.applied_position()? != cursor.local[&id] {
                return Err(format!("database {id} exceeds committed history"));
            }
        }
        cursor.recovering = false;
        Ok(())
    }

    fn apply(&self, p: Position, bytes: Option<&[u8]>) -> std::result::Result<(), String> {
        let mut cursor = self.cursor.lock();
        if cursor.position.index.checked_add(1) != Some(p.index)
            || p.term == 0
            || p.term < cursor.position.term
        {
            return Err("invalid group log position".into());
        }
        if let Some(bytes) = bytes {
            let (id, body) = decode(bytes)?;
            let state = self
                .states
                .get(&id)
                .ok_or("unknown database in group log")?;
            let local = Position {
                index: cursor.local[&id]
                    .index
                    .checked_add(1)
                    .ok_or("database index exhausted")?,
                term: p.term,
            };
            // A crash can leave each working image a different distance ahead
            // of the last checkpoint. Authenticate the overlap without applying
            // earlier transaction transitions to newer metadata.
            let present = if cursor.recovering {
                let index = state.index.lock();
                if local.index <= index.position.index {
                    if index.fingerprints.get(&local.index)
                        != Some(&(local.term, Sha256::digest(body).into()))
                    {
                        return Err(format!("database {id} diverges from group log"));
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if !present {
                state.apply_at_host(local, Some(body), p.index)?;
            }
            cursor.local.insert(id, local);
        }
        cursor.position = p;
        Ok(())
    }

    fn create_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.capture(path, p)
    }
    fn validate_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.validate(path, p)
    }
    fn publish_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.install(path, p)
    }
}

pub(crate) struct Application {
    pub log: Arc<Log<Mode>>,
    pub handle: crate::node::Handle,
    pub persistent: Arc<dyn mako_storage_api::PersistentApplication>,
}

pub(crate) fn journal_identity(root: &Path) -> Result<[u8; 32]> {
    rebuild::journal_identity(&root.join("log"))
}

fn prepare(catalog: [u8; 32], applications: &BTreeMap<u64, Application>) -> Result<Arc<Machine>> {
    let mut states = BTreeMap::new();
    let fault = Arc::new(AtomicBool::new(false));
    for (&id, app) in applications {
        if app.persistent.initial_state_id().map_err(engine)? != [0; 32] {
            return Err(storage("database groups cannot adopt preloaded data"));
        }
        let state = State::prepare(
            &app.handle.store,
            app.handle.schema.clone(),
            wire::encode(&(TAG, catalog, id))?,
            app.persistent.clone(),
            MaterializationOptions::default(),
            true,
            fault.clone(),
        )?;
        states.insert(id, state);
    }
    Ok(Arc::new(Machine {
        catalog,
        cursor: Mutex::new(Cursor {
            position: Position::default(),
            local: states.keys().map(|&id| (id, Position::default())).collect(),
            recovering: true,
        }),
        states,
    }))
}

pub(crate) fn start(
    config: Mode,
    journal: &JournalPlacement,
    catalog: [u8; 32],
    applications: &BTreeMap<u64, Application>,
) -> Result<()> {
    let machine = prepare(catalog, applications)?;
    let expiry = session::Timer::start(applications.values().map(|app| &app.handle.store.log))?;
    let (host, group) = Driver::start(config, catalog, machine.clone(), journal)?;
    let result = applications.iter().try_for_each(|(&id, app)| {
        if let Driver::Raft(raft) = &host {
            app.handle
                .store
                .raft
                .set(raft.clone())
                .map_err(|_| storage("Raft control already attached"))?;
        }
        let state = machine.states[&id].clone();
        state.persistent.complete_bootstrap().map_err(engine)?;
        let flusher = state
            .accelerated
            .then(|| materialization::Flusher::start(&state))
            .transpose()?;
        app.log
            .binding
            .set(Binding {
                host: host.clone(),
                state,
                group,
                scope: Scope::Database(id),
                flusher: Mutex::new(flusher),
                expiry: Mutex::new(Some(expiry.clone())),
            })
            .map_err(|_| storage("database log already started"))
    });
    if result.is_err() {
        host.shutdown();
    }
    result
}

/// Restore from the original stopped journal only. Groups start empty, so
/// replay from zero is sufficient when no checkpoint has been published.
/// No driver, election or client admission is started in the staging area.
#[cfg(feature = "s3-sim")]
pub(crate) fn rebuild_dirty(
    config: Mode,
    journal: &JournalPlacement,
    catalog: [u8; 32],
    root: &Path,
    members: BTreeMap<u64, crate::node::group::Member>,
) -> Result<(u64, u64)> {
    use crate::node::{group::StoragePlacement, EngineConfig};
    use raft_host::offline;
    let mode = match config {
        Mode::Local(mut c) => {
            c.initial_state = catalog;
            offline::Mode::Local(c)
        }
        Mode::Raft(mut c) => {
            c.initial_state = catalog;
            offline::Mode::Replicated(c)
        }
    };
    let log = offline::Log::open_with_placement(mode, journal).map_err(storage)?;
    let mut dirty = BTreeMap::new();
    for (&id, member) in &members {
        if let StoragePlacement::Simulation(base) = &member.placement {
            let path = root.join("databases").join(id.to_string());
            if let Some(locked) =
                sto_rocksdb::DirtyGeneration::lock(&path, base).map_err(storage)?
            {
                dirty.insert(id, locked);
            }
        }
    }
    if dirty.is_empty() {
        return Err(storage("no dirty simulated database generations"));
    }

    let stage = rebuild::Stage::new(root)?;
    let network = Arc::new(crate::rpc::Network::default());
    let mut applications = BTreeMap::new();
    for (id, mut member) in members {
        member.config.engine = EngineConfig::RocksDb {
            directory: stage.0.join(id.to_string()),
            masstree: false,
        };
        member.placement = StoragePlacement::Local;
        applications.insert(id, member.open(network.clone(), &JournalPlacement::Local)?);
    }
    let machine = prepare(catalog, &applications)?;
    let committed = log.recover(&*machine).map_err(storage)?;
    // Authenticate the whole reconstructed cut before touching any selector.
    // Keep the log locked until the final replacement has been published.
    let cut = stage.0.join("verified");
    machine.capture(&cut, committed).map_err(storage)?;
    machine.validate(&cut, committed).map_err(storage)?;
    for (id, locked) in dirty {
        let p = machine.states[&id].position()?;
        locked
            .replace(
                &checkpoint::image(&cut, id),
                sto_rocksdb::Position {
                    index: p.index,
                    term: p.term,
                },
            )
            .map_err(storage)?;
    }
    Ok((committed.index, committed.term))
}
