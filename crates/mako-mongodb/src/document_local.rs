//! Route ordinary local collections to a database owned solely by this
//! member. Monitoring, authorization and session checkout remain scoped to
//! the incoming connection. Both catalogs share the same cursor registry.
use super::*;

fn private(name: &str) -> bool {
    !matches!(name, crate::replica::OPLOG | "system.replset")
}

pub(super) fn selects_local(name: &str, command: &Document) -> bool {
    match name {
        "dataSize" | "datasize" => command
            .get_str(name)
            .ok()
            .and_then(|ns| ns.strip_prefix("local."))
            .is_some_and(private),
        "renameCollection" => command
            .get_str(name)
            .is_ok_and(|ns| ns.starts_with("local.")),
        "bulkWrite" => command.get_array("nsInfo").is_ok_and(|entries| {
            !entries.is_empty()
                && entries.iter().all(|e| {
                    e.as_document()
                        .and_then(|info| info.get_str("ns").ok())
                        .is_some_and(|ns| ns.starts_with("local."))
                })
        }),
        _ if command.get_str("$db") != Ok("local") => false,
        "explain" => command.get_document(name).is_ok_and(|inner| {
            inner
                .values()
                .next()
                .and_then(Bson::as_str)
                .is_some_and(private)
        }),
        "getMore" => command.get_str("collection").is_ok_and(private),
        "listIndexes"
        | "createIndexes"
        | "dropIndexes"
        | "deleteIndexes"
        | "reIndex"
        | "collMod"
        | "validate"
        | "compact"
        | "convertToCapped"
        | "cloneCollectionAsCapped"
        | "find"
        | "insert"
        | "update"
        | "delete"
        | "findAndModify"
        | "findandmodify"
        | "distinct"
        | "count"
        | "aggregate"
        | "mapReduce"
        | "mapreduce"
        | "create"
        | "drop"
        | "collStats"
        | "planCacheClear"
        | "planCacheClearFilters"
        | "planCacheListFilters"
        | "planCacheSetFilter" => command.get_str(name).is_ok_and(private),
        _ => false,
    }
}

pub(super) fn rename_boundary(name: &str, command: &Document) -> Result<()> {
    if name == "renameCollection" {
        if let (Ok(from), Ok(to)) = (command.get_str(name), command.get_str("to")) {
            if from.starts_with("local.") != to.starts_with("local.") {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "Cannot rename collections across a replicated and an unreplicated database",
                ));
            }
        }
    }
    Ok(())
}

impl Context {
    pub(super) fn with_local<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let engine = &self.engine;
        let store = engine
            .store
            .member_local()
            .expect("private collection storage");
        let worker = store.attach_worker()?;
        let local = Arc::new(Engine {
            store: Arc::clone(store),
            profiler: Arc::clone(&engine.profiler),
            sessions: Arc::clone(&engine.sessions),
            cursors: Arc::clone(&engine.cursors),
            parameters: Arc::clone(&engine.parameters),
            test_commands: engine.test_commands.clone(),
        });
        // Keep the original worker available for a terminal $out or $merge.
        // A thread can attach only one worker to a given STO runtime.
        let previous = (
            std::mem::replace(&mut self.engine, local),
            std::mem::replace(&mut self.worker, worker),
        );
        self.replicated = Some(Box::new(previous));
        let result = run(self);
        (self.engine, self.worker) = *self.replicated.take().expect("replicated context");
        result
    }

    pub(super) fn local_command(
        &mut self,
        command: &Document,
        name: &str,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Result<Document> {
        let node = self.engine.store.replica.get().expect("replica member");
        let read = node.initialized()
            && (name == "getMore"
                || (matches!(name, "find" | "aggregate" | "count" | "distinct")
                    && command.contains_key("readConcern")));
        let mut reply = self.with_local(|ctx| {
            if read {
                ctx.member_read(command, name, raw, sequences, connection)
            } else {
                Ok(ctx.run_command(command, raw, sequences, connection))
            }
        })?;
        if name == "bulkWrite" && reply.get_f64("ok") == Ok(1.0) {
            reply.insert(
                "opTime",
                doc! {"ts":bson::Timestamp{time:0,increment:0},"t":-1_i64},
            );
        }
        Ok(reply)
    }
}
