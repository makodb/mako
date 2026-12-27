//! Database-qualified identities and authentication origin constraints.
use super::*;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct Name {
    pub db: String,
    pub name: String,
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.db)
    }
}

impl Name {
    pub(super) fn new(db: &str, name: &str) -> Self {
        Self {
            db: db.into(),
            name: name.into(),
        }
    }
    pub(super) fn role(&self) -> Document {
        doc! {"role":&self.name,"db":&self.db}
    }

    pub(super) fn parse(value: &Bson, db: &str, field: &str, kind: &str) -> Result<Self> {
        if let Some(name) = value.as_str() {
            return Ok(Self::new(db, name));
        }
        let info = value.as_document().ok_or_else(|| {
            Error::bad_value(format!("{kind} must be either a string or an object"))
        })?;
        let string = |key: &str| -> Result<&str> {
            let value = info.get(key).ok_or_else(|| {
                Error::bad_value(format!("{kind} must contain a field named: {key}"))
            })?;
            value.as_str().ok_or_else(|| {
                Error::bad_value(format!(
                    "{kind} must contain a string field named: {key}. But, has type {}",
                    crate::command::bson_type_name(value)
                ))
            })
        };
        let name = string(field)?;
        let db = string("db")?;
        Ok(Self::new(db, name))
    }

    pub(super) fn roles(values: &[Bson], db: &str) -> Result<Vec<Name>> {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for value in values {
            if value.as_str().is_none() && value.as_document().is_none() {
                return Err(Error::bad_value(
                    "Role name must be either a document or string",
                ));
            }
            let name = Self::parse(value, db, "role", "RoleName")?;
            if seen.insert(name.clone()) {
                names.push(name);
            }
        }
        Ok(names)
    }

    pub(super) fn missing(&self) -> Error {
        Error::new(31, "RoleNotFound", format!("Could not find role: {self}"))
    }
}

pub(super) fn role_array(roles: &[Name]) -> Vec<Document> {
    roles.iter().map(Name::role).collect()
}

pub(super) fn restrictions(values: &[Bson], path: &str) -> Result<Vec<Document>> {
    let mut parsed = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if null(value) {
            continue;
        }
        let rule = value
            .as_document()
            .ok_or_else(|| wrong_type(&format!("{path}.{index}"), value, "object"))?;
        let mut item = Document::new();
        for (key, value) in rule {
            let Some(key @ ("clientSource" | "serverAddress")) = key.as_str() else {
                return Err(unknown(path, key));
            };
            if null(value) {
                continue;
            }
            let strings = string_list(value, &format!("{path}.{key}"))?;
            item.insert(key, strings);
        }
        let mut ordered = Document::new();
        for key in ["clientSource", "serverAddress"] {
            if let Some(value) = item.remove(key) {
                ordered.insert(key, value);
            }
        }
        parsed.push(ordered);
    }
    Ok(parsed)
}

pub(super) fn string_list<'a>(value: &'a Bson, path: &str) -> Result<Vec<&'a str>> {
    let items = value
        .as_array()
        .ok_or_else(|| wrong_type(path, value, "array"))?;
    items
        .iter()
        .enumerate()
        .filter(|(_, value)| !null(value))
        .map(|(index, value)| {
            value
                .as_str()
                .ok_or_else(|| wrong_type(&format!("{path}.{index}"), value, "string"))
        })
        .collect()
}
