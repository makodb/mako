//! Walk the user-supplied namespace references. A read of a stored view
//! only requires find on that view. Its source and pipeline are checked
//! when the view definition is installed.
use super::{access::Access, *};

fn namespace<'a>(value: &'a Bson, db: &'a str) -> Option<(&'a str, &'a str)> {
    if let Some(name) = value.as_str() {
        return Some((db, name));
    }
    let doc = value.as_document()?;
    Some((doc.get_str("db").unwrap_or(db), doc.get_str("coll").ok()?))
}

impl Access {
    fn list_catalog(&self, db: &str, collection: Option<&str>) -> bool {
        use super::privilege::Resource;
        if collection.is_none() && !self.cluster("listDatabases") {
            return false;
        }
        ["listCollections", "listIndexes"]
            .into_iter()
            .all(|action| {
                if let Some(name) = collection {
                    return self.requirement(db, name, action);
                }
                // The admin form addresses ordinary collections, stored scripts
                // and time-series buckets across databases.
                let mut normal = false;
                let mut scripts = false;
                let mut buckets = false;
                for grant in self.inherited.grants.iter().filter(|g| g.allows(action)) {
                    match &grant.resource {
                        Resource::Any => return true,
                        Resource::Namespace { db, collection } if db.is_empty() => {
                            normal |= collection.is_empty();
                            scripts |= collection == "system.js";
                        }
                        Resource::Buckets { db, collection }
                            if db.is_none() && collection.is_empty() =>
                        {
                            buckets = true
                        }
                        _ => (),
                    }
                }
                normal && scripts && buckets
            })
    }

    pub fn aggregate(&self, c: &Document, db: &str, bypass: bool) -> bool {
        let Ok(stages) = c.get_array("pipeline") else {
            return false;
        };
        let Some(input) = c.get("aggregate") else {
            return false;
        };
        let collection = match input {
            Bson::String(v) => Some(v.as_str()),
            _ if crate::key::numeric_i64(input).ok() == Some(Some(1)) => None,
            _ => return false,
        };
        let first = stages
            .first()
            .and_then(Bson::as_document)
            .and_then(|s| s.keys().next())
            .and_then(bson::FieldName::as_str);
        let action = match first {
            Some("$changeStream") => {
                let scope = if db == "admin" && collection.is_none() {
                    ""
                } else {
                    db
                };
                if !["find", "changeStream"]
                    .into_iter()
                    .all(|action| self.ns(scope, collection.unwrap_or_default(), action))
                {
                    return false;
                }
                ""
            }
            Some("$listCatalog") => {
                if !self.list_catalog(db, collection) {
                    return false;
                }
                ""
            }
            Some("$collStats") => "collStats",
            Some("$indexStats") => "indexStats",
            Some("$planCacheStats") => "planCacheRead",
            Some("$listSearchIndexes") => "listSearchIndexes",
            Some("$listSessions") if db == "config" && collection == Some("system.sessions") => "",
            _ => "find",
        };
        if let Some(coll) = collection {
            if !action.is_empty() && !self.requirement(db, coll, action) {
                return false;
            }
        }
        self.pipeline(db, stages, bypass)
    }

    pub fn definition(&self, db: &str, source: &str, stages: &[Bson]) -> bool {
        self.requirement(db, source, "find") && self.pipeline(db, stages, false)
    }

    fn pipeline(&self, db: &str, stages: &[Bson], bypass: bool) -> bool {
        let mut pending = vec![(db, stages)];
        while let Some((db, stages)) = pending.pop() {
            for stage in stages {
                let Some(doc) = stage.as_document() else {
                    return false;
                };
                let Some((key, operand)) = doc.iter().next() else {
                    return false;
                };
                if doc.len() != 1 {
                    return false;
                }
                match key.as_str() {
                    Some("$lookup" | "$graphLookup") => {
                        let Some(spec) = operand.as_document() else {
                            return false;
                        };
                        let mut foreign = db;
                        if let Some(from) = spec.get("from") {
                            let Some((source, name)) = namespace(from, db) else {
                                return false;
                            };
                            if !self.requirement(source, name, "find") {
                                return false;
                            }
                            foreign = source;
                        }
                        if let Ok(nested) = spec.get_array("pipeline") {
                            pending.push((foreign, nested))
                        }
                    }
                    Some("$unionWith") => {
                        if let Some(coll) = operand.as_str() {
                            if !self.requirement(db, coll, "find") {
                                return false;
                            }
                        } else if let Some(spec) = operand.as_document() {
                            if let Ok(coll) = spec.get_str("coll") {
                                if !self.requirement(db, coll, "find") {
                                    return false;
                                }
                            }
                            if let Ok(nested) = spec.get_array("pipeline") {
                                pending.push((db, nested))
                            }
                        } else {
                            return false;
                        }
                    }
                    Some("$facet") => {
                        let Some(branches) = operand.as_document() else {
                            return false;
                        };
                        for (_, branch) in branches {
                            let Some(nested) = branch.as_array() else {
                                return false;
                            };
                            pending.push((db, nested))
                        }
                    }
                    Some("$merge" | "$out") => {
                        let merge = key == "$merge";
                        let target = if merge {
                            operand
                                .as_document()
                                .and_then(|o| o.get("into"))
                                .unwrap_or(operand)
                        } else {
                            operand
                        };
                        let Some((dest, name)) = namespace(target, db) else {
                            return false;
                        };
                        if !self.write(dest, name, "insert", false, bypass)
                            || !self.ns(dest, name, if merge { "update" } else { "remove" })
                        {
                            return false;
                        }
                    }
                    Some("$currentOp")
                        if operand
                            .as_document()
                            .is_some_and(|s| s.get_bool("allUsers") == Ok(true))
                            && !self.cluster("inprog") =>
                    {
                        return false
                    }
                    Some("$listClusterCatalog") if !self.cluster("listClusterCatalog") => {
                        return false
                    }
                    Some("$queryStats") => {
                        let transform = operand
                            .as_document()
                            .is_some_and(|opts| opts.contains_key("transformIdentifiers"));
                        if !self.cluster("queryStatsRead")
                            || (transform && !self.cluster("queryStatsReadTransformed"))
                        {
                            return false;
                        }
                    }
                    Some("$querySettings") if !self.cluster("querySettings") => return false,
                    Some("$listSampledQueries") if !self.cluster("listSampledQueries") => {
                        return false
                    }
                    Some("$operationMetrics") if !self.cluster("operationMetrics") => return false,
                    Some("$shardedDataDistribution")
                        if !self.cluster("shardedDataDistribution") =>
                    {
                        return false
                    }
                    _ => (),
                }
            }
        }
        true
    }
}

pub(crate) fn check_view(db: &str, definition: &crate::view::Definition) -> Result<()> {
    if super::access::permitted(|a| a.definition(db, &definition.source, &definition.pipeline)) {
        Ok(())
    } else {
        Err(super::access::denied_command(db, "view"))
    }
}
