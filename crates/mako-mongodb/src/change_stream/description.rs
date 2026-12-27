//! Convert version 2 oplog diffs to update descriptions. Numeric path
//! components denote indexes only inside an array. Expanded events retain
//! the literal components of ambiguous dotted paths.
use super::*;

#[derive(Default)]
struct Description {
    path: Vec<Bson>,
    updated: Document,
    removed: Vec<Bson>,
    truncated: Vec<Bson>,
    paths: Document,
}

fn name(path: &[Bson]) -> (String, bool) {
    let mut dotted = String::new();
    let mut ambiguous = false;
    for (i, part) in path.iter().enumerate() {
        if i != 0 {
            dotted.push('.');
        }
        match part {
            Bson::String(key) => {
                ambiguous |= key.contains('.')
                    || (i != 0 && key.parse::<u32>().is_ok_and(|n| n.to_string() == *key));
                dotted.push_str(key);
            }
            Bson::Int32(index) => dotted.push_str(&index.to_string()),
            _ => unreachable!(),
        }
    }
    (dotted, ambiguous)
}

impl Description {
    fn field(&mut self) -> String {
        let (dotted, ambiguous) = name(&self.path);
        if ambiguous {
            self.paths.insert(&dotted, self.path.clone());
        }
        dotted
    }

    fn walk(&mut self, delta: &Document) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        let array = delta.get_bool("a") == Ok(true);
        for (field, v) in delta {
            let part = field.as_str().ok_or_else(malformed)?;
            if array {
                match part {
                    "a" => continue,
                    "l" => {
                        let field = self.field();
                        self.truncated.push(doc! {"field":field,"newSize":v}.into());
                    }
                    _ => {
                        let n = part
                            .get(1..)
                            .and_then(|i| i.parse::<i32>().ok())
                            .ok_or_else(malformed)?;
                        self.path.push(n.into());
                        if part.starts_with('s') {
                            self.walk(v.as_document().ok_or_else(malformed)?)?;
                        } else {
                            let key = self.field();
                            self.updated.insert(key, v.clone());
                        }
                        self.path.pop();
                    }
                }
            } else if let Some(child) = part.strip_prefix('s') {
                self.path.push(child.into());
                self.walk(v.as_document().ok_or_else(malformed)?)?;
                self.path.pop();
            } else {
                for (field, value) in v.as_document().ok_or_else(malformed)? {
                    self.path.push(field.as_str().ok_or_else(malformed)?.into());
                    let key = self.field();
                    if part == "d" {
                        self.removed.push(key.into());
                    } else {
                        self.updated.insert(key, value.clone());
                    }
                    self.path.pop();
                }
            }
        }
        Ok(())
    }
}

pub(super) fn update(delta: &Document, expanded: bool) -> Result<Document> {
    let mut fields = Description::default();
    fields.walk(delta)?;
    let mut doc = doc! {"updatedFields":fields.updated,"removedFields":fields.removed,"truncatedArrays":fields.truncated};
    if expanded {
        doc.insert("disambiguatedPaths", fields.paths);
    }
    Ok(doc)
}
