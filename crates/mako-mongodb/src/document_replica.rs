//! Admission before initialization and replies for single-member deployments.
//! Authentication and authorization have already run on the original command.
use super::*;
use crate::replica::Node;

impl Context {
    pub(super) fn run_member_command(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
        connection: i64,
    ) -> Document {
        let _member = crate::replica::Scope::enter();
        let name = match command::command_name(command) {
            Ok(name) => name,
            Err(err) => return err.response(),
        };
        let engine = Arc::clone(&self.engine);
        let store = &engine.store;
        let node = store.replica.get().unwrap();
        let write = matches!(
            name,
            "insert" | "update" | "delete" | "bulkWrite" | "findAndModify" | "findandmodify"
        );
        let local = command.get_str("$db") == Ok("local");
        let mut reply = if let Some(entry) =
            crate::deployment_command::lookup(name).filter(|_| Node::handles(name))
        {
            let _session_scope = crate::session_cache::Scope::new(Arc::clone(&engine.sessions));
            entry
                .execute_member(
                    command,
                    raw,
                    sequences,
                    Some((node, store, &mut self.worker)),
                )
                .unwrap_or_else(|err| err.response())
        } else if !node.initialized()
            && !local
            && (write
                || matches!(
                    name,
                    "find"
                        | "count"
                        | "aggregate"
                        | "distinct"
                        | "getMore"
                        | "listCollections"
                        | "listIndexes"
                        | "create"
                        | "createIndexes"
                        | "drop"
                        | "dropDatabase"
                        | "dropIndexes"
                        | "collMod"
                        | "renameCollection"
                        | "applyOps"
                        | "mapReduce"
                ))
        {
            return node.unavailable(
                write
                    || matches!(
                        name,
                        "create"
                            | "createIndexes"
                            | "drop"
                            | "dropDatabase"
                            | "dropIndexes"
                            | "collMod"
                            | "renameCollection"
                            | "applyOps"
                            | "mapReduce"
                    ),
            );
        } else if local
            && ((name == "dropDatabase")
                || command.values().next().and_then(Bson::as_str) == Some("system.replset")
                    && (write || matches!(name, "drop" | "create" | "collMod")))
        {
            Error::new(
                20,
                "IllegalOperation",
                "replica set configuration must be changed with replica set commands",
            )
            .response()
        } else if node.initialized() && command.contains_key("txnNumber") {
            self.run_numbered(node, command, name)
                .unwrap_or_else(|err| err.response())
        } else {
            let mut reply = self.run_command(command, raw, sequences, connection);
            if matches!(name, "hello" | "isMaster" | "ismaster") && reply.get_f64("ok") == Ok(1.0) {
                if let Err(e) = node.hello(command, name, &mut reply) {
                    reply = e.response();
                }
            }
            reply
        };
        if node.initialized() {
            node.append_times(&mut reply, write && !local);
        }
        reply
    }
}
