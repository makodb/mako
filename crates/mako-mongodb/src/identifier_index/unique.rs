//! Report duplicate record groups while preserving index and record order.
use super::*;

fn append_identifier(
    tree: &mut Tree<'_, '_>,
    entry: &Entry,
    ids: &mut Vec<Bson>,
    first_group: bool,
    size: &mut usize,
) -> Result<bool> {
    let document = tree.document(entry)?;
    let identifier = document.get("_id").ok_or_else(invalid)?.clone();
    *size += crate::codec::encode(&doc! {"_id":identifier.clone()})?.len() - 5;
    if *size > crate::MAX_BSON_BYTES / 2 {
        if first_group && ids.is_empty() {
            ids.push(identifier);
        }
        return Ok(false);
    }
    ids.push(identifier);
    Ok(true)
}

impl Tree<'_, '_> {
    pub fn check_conversion(&mut self) -> Result<()> {
        if self.pattern.is_none() {
            return Err(invalid());
        }
        let bounds = crate::index_bounds::Bounds::range(
            crate::index_bounds::Endpoint::new(Vec::<u8>::new(), true),
            crate::index_bounds::Endpoint::new(vec![255], true),
        );
        let mut previous: Option<(Vec<u8>, Entry)> = None;
        let mut groups = Vec::new();
        let mut ids = Vec::new();
        let mut size = 0;
        let mut truncated = false;
        self.visit_entries(&bounds, None, false, true, |tree, key, entry, _| {
            crate::session_cache::check_interrupt()?;
            let key = key
                .get(..key.len().checked_sub(12).ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            if let Some((previous_key, previous_entry)) = &previous {
                if previous_key == key {
                    if ids.is_empty()
                        && !append_identifier(
                            tree,
                            previous_entry,
                            &mut ids,
                            groups.is_empty(),
                            &mut size,
                        )?
                    {
                        truncated = true;
                        return Ok(false);
                    }
                    if !append_identifier(tree, entry, &mut ids, groups.is_empty(), &mut size)? {
                        truncated = true;
                        return Ok(false);
                    }
                } else if !ids.is_empty() {
                    groups.push(Bson::Document(doc! {"ids":std::mem::take(&mut ids)}));
                }
            }
            previous = Some((key.to_vec(), entry.clone()));
            Ok(true)
        })?;
        if !ids.is_empty() {
            groups.push(Bson::Document(doc! {"ids":ids}));
        }
        if groups.is_empty() {
            return Ok(());
        }
        let message = if truncated {
            "Cannot convert the index to unique. Too many conflicting documents were detected. Please resolve them and rerun collMod."
        } else {
            "Cannot convert the index to unique. Please resolve conflicting documents before running collMod again."
        };
        Err(Error::new(359, "CannotConvertIndexToUnique", message)
            .with_details(doc! {"violations":groups}))
    }
}
