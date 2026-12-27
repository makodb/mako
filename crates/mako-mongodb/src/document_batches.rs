//! Merge acknowledged writes from both range owners in the caller's
//! index space. The original command is validated before dispatch.
use super::*;
use crate::router::peer::Batch;

struct Group {
    remote: bool,
    positions: Vec<usize>,
}

fn groups(targets: &[bool], ordered: bool) -> Vec<Group> {
    let mut result = Vec::<Group>::new();
    for (index, &remote) in targets.iter().enumerate() {
        let previous = if ordered {
            result.last_mut().filter(|g| g.remote == remote)
        } else {
            result.iter_mut().find(|g| g.remote == remote)
        };
        if let Some(group) = previous {
            group.positions.push(index);
        } else {
            result.push(Group {
                remote,
                positions: vec![index],
            });
        }
    }
    result
}

fn invalid() -> Error {
    Error::new(
        96,
        "OperationFailed",
        "Invalid result for a write batch on a shard",
    )
}

fn count(doc: &Document, field: &str) -> Result<i64> {
    match doc.get(field) {
        Some(Bson::Int32(n)) if *n >= 0 => Ok(i64::from(*n)),
        Some(Bson::Int64(n)) if *n >= 0 => Ok(*n),
        _ => Err(invalid()),
    }
}

fn remap(
    reply: &Document,
    field: &str,
    positions: &[usize],
    out: &mut Vec<Document>,
) -> Result<()> {
    let Some(items) = reply.get(field) else {
        return Ok(());
    };
    let mut used = vec![false; positions.len()];
    for value in items.as_array().ok_or_else(invalid)? {
        let mut item = value.as_document().cloned().ok_or_else(invalid)?;
        let local = usize::try_from(count(&item, "index")?).map_err(|_| invalid())?;
        let original = *positions.get(local).ok_or_else(invalid)?;
        if std::mem::replace(&mut used[local], true)
            || field == "writeErrors"
                && (item.get_i32("code").is_err()
                    || item.get("errmsg").and_then(Bson::as_string_bytes).is_none())
            || field == "upserted" && !item.contains_key("_id")
        {
            return Err(invalid());
        }
        item.insert("index", i32::try_from(original).map_err(|_| invalid())?);
        out.push(item);
    }
    Ok(())
}

impl Context {
    fn write_here(&mut self, command: &Document, name: &str) -> Result<Document> {
        match name {
            "insert" => self.insert(command),
            "update" => self.update(command),
            "delete" => self.delete(command),
            _ => unreachable!("ordinary write"),
        }
    }

    pub(super) fn ordinary_write(&mut self, command: &Document, name: &str) -> Result<Document> {
        let field = match name {
            "insert" => "documents",
            "update" => "updates",
            "delete" => "deletes",
            _ => unreachable!("ordinary write"),
        };
        let Ok(items) = command.get_array(field) else {
            return self.write_here(command, name);
        };
        let store = Arc::clone(&self.engine.store);
        let Some(mut plan) = Batch::plan(&store, &mut self.worker, name, command, items)? else {
            return self.write_here(command, name);
        };
        let request = write_request::Request::parse(command, name)?;
        if !request.acknowledged {
            return Err(Error::unsupported(
                "A mixed-owner batch requires acknowledgment",
            ));
        }
        let ordered = request.ordered;
        let body: Document = command
            .iter()
            .filter(|(k, _)| k.as_str() != Some(field))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut n = 0_i64;
        let mut modified = 0_i64;
        let mut errors = Vec::new();
        let mut upserts = Vec::new();
        let mut concern = None;
        for group in groups(&plan.targets, ordered) {
            crate::operation::check_wait()?;
            let rows: Vec<_> = group.positions.iter().map(|i| items[*i].clone()).collect();
            let result = if group.remote {
                plan.send(&body, field, &rows)?
            } else {
                let mut local = body.clone();
                local.insert(field, rows);
                self.write_here(&local, name)?
            };
            if result.get_f64("ok") != Ok(1.0) && result.get_i32("ok") != Ok(1) {
                return Ok(result);
            }
            n = n.checked_add(count(&result, "n")?).ok_or_else(invalid)?;
            if name == "update" {
                modified = modified
                    .checked_add(count(&result, "nModified")?)
                    .ok_or_else(invalid)?;
                remap(&result, "upserted", &group.positions, &mut upserts)?;
            }
            remap(&result, "writeErrors", &group.positions, &mut errors)?;
            if concern.is_none() {
                concern = result.get("writeConcernError").cloned();
            }
            if ordered && !errors.is_empty() {
                break;
            }
        }
        errors.sort_by_key(|row| row.get_i32("index").unwrap());
        upserts.sort_by_key(|row| row.get_i32("index").unwrap());
        let mut reply =
            write_response(n, errors, (name == "update").then_some((modified, upserts)))?;
        if let Some(error) = concern {
            reply.insert("writeConcernError", error);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_preserves_the_caller_order_when_required() {
        let targets = [true, false, false, true, false];
        let grouped = |ordered| {
            groups(&targets, ordered)
                .into_iter()
                .map(|g| (g.remote, g.positions))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grouped(true),
            vec![
                (true, vec![0]),
                (false, vec![1, 2]),
                (true, vec![3]),
                (false, vec![4])
            ]
        );
        assert_eq!(
            grouped(false),
            vec![(true, vec![0, 3]), (false, vec![1, 2, 4])]
        );
    }

    #[test]
    fn preserve_original_upsert_and_error_positions_or_reject_the_reply() {
        for field in ["upserted", "writeErrors"] {
            let mut out = Vec::new();
            let item = |index: i32| doc! {"index":index,"_id":19,"code":11000,"errmsg":"duplicate"};
            let remapped = |entries: Vec<Document>, out: &mut Vec<Document>| {
                let mut reply = Document::new();
                reply.insert(field, entries);
                remap(&reply, field, &[2, 3, 7], out)
            };
            remapped(vec![item(2), item(0)], &mut out).unwrap();
            assert_eq!(out, vec![item(7), item(2)]);
            for invalid_items in [
                vec![item(-1)],
                vec![item(3)],
                vec![item(2), item(2)],
                vec![doc! {"index":1}],
            ] {
                assert!(remapped(invalid_items, &mut Vec::new()).is_err());
            }
        }
    }
}
