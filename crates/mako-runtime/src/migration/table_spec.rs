//! Preserve the existing binary schema for raw tables. SQL ownership extends
//! the placement discriminator, so old readers reject it instead of silently
//! treating SQL records as raw data. Human-readable configs use a separate field.
use super::{Kind, TableAccess, TableSpec};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Human {
    id: u64,
    name: String,
    kind: Kind,
    warehouse: bool,
    initial_owner: u32,
    #[serde(default)]
    access: TableAccess,
}

#[derive(Serialize, Deserialize)]
enum Placement {
    // These first three discriminants are the original Kind encoding.
    Governed,
    Replicated,
    Static,
    SqlGoverned,
    SqlReplicated,
    SqlStatic,
}
#[derive(Serialize, Deserialize)]
struct Binary {
    id: u64,
    name: String,
    kind: Placement,
    warehouse: bool,
    initial_owner: u32,
}
impl Serialize for TableSpec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            Human {
                id: self.id,
                name: self.name.clone(),
                kind: self.kind,
                warehouse: self.warehouse,
                initial_owner: self.initial_owner,
                access: self.access,
            }
            .serialize(serializer)
        } else {
            let kind = match (self.kind, self.access) {
                (Kind::Governed, TableAccess::Raw) => Placement::Governed,
                (Kind::Replicated, TableAccess::Raw) => Placement::Replicated,
                (Kind::Static, TableAccess::Raw) => Placement::Static,
                (Kind::Governed, TableAccess::Sql) => Placement::SqlGoverned,
                (Kind::Replicated, TableAccess::Sql) => Placement::SqlReplicated,
                (Kind::Static, TableAccess::Sql) => Placement::SqlStatic,
            };
            Binary {
                id: self.id,
                name: self.name.clone(),
                kind,
                warehouse: self.warehouse,
                initial_owner: self.initial_owner,
            }
            .serialize(serializer)
        }
    }
}
impl<'de> Deserialize<'de> for TableSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let value = Human::deserialize(deserializer)?;
            Ok(Self {
                id: value.id,
                name: value.name,
                kind: value.kind,
                warehouse: value.warehouse,
                initial_owner: value.initial_owner,
                access: value.access,
            })
        } else {
            let value = Binary::deserialize(deserializer)?;
            let (kind, access) = match value.kind {
                Placement::Governed => (Kind::Governed, TableAccess::Raw),
                Placement::Replicated => (Kind::Replicated, TableAccess::Raw),
                Placement::Static => (Kind::Static, TableAccess::Raw),
                Placement::SqlGoverned => (Kind::Governed, TableAccess::Sql),
                Placement::SqlReplicated => (Kind::Replicated, TableAccess::Sql),
                Placement::SqlStatic => (Kind::Static, TableAccess::Sql),
            };
            Ok(Self {
                id: value.id,
                name: value.name,
                kind,
                warehouse: value.warehouse,
                initial_owner: value.initial_owner,
                access,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, encode};

    #[derive(Serialize, Deserialize)]
    struct Legacy {
        id: u64,
        name: String,
        kind: Kind,
        warehouse: bool,
        initial_owner: u32,
    }

    #[test]
    fn raw_table_schema_keeps_legacy_bytes_and_sql_requires_a_new_reader() {
        for kind in [Kind::Governed, Kind::Static, Kind::Replicated] {
            let legacy = Legacy {
                id: 7,
                name: "arbitrary\0binary-name".into(),
                kind,
                warehouse: false,
                initial_owner: 3,
            };
            let bytes = encode(&legacy).unwrap();
            let mut current: TableSpec = decode(&bytes).unwrap();
            assert_eq!(current.access, TableAccess::Raw);
            assert_eq!(encode(&current).unwrap(), bytes);
            current.access = TableAccess::Sql;
            let sql_bytes = encode(&current).unwrap();
            assert_ne!(sql_bytes, bytes);
            assert!(decode::<Legacy>(&sql_bytes).is_err());
            assert_eq!(decode::<TableSpec>(&sql_bytes).unwrap(), current);
        }
    }

    #[test]
    fn old_json_defaults_to_raw_and_sql_role_round_trips() {
        let json =
            r#"{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}"#;
        let mut spec: TableSpec = serde_json::from_str(json).unwrap();
        assert_eq!(spec.access, TableAccess::Raw);
        spec.access = TableAccess::Sql;
        assert_eq!(
            serde_json::from_value::<TableSpec>(serde_json::to_value(&spec).unwrap()).unwrap(),
            spec
        );
        assert!(super::super::Schema::new(vec![spec.clone()], 1, 0).is_ok());
        spec.warehouse = true;
        assert!(super::super::Schema::new(vec![spec.clone()], 1, 1).is_err());
        spec.warehouse = false;
        spec.kind = Kind::Replicated;
        assert!(super::super::Schema::new(vec![spec], 1, 0).is_err());
    }
}
