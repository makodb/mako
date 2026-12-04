//! References retain their variable name for canonical planner serialization.
use bson::FieldPath;
#[derive(Clone)]
pub(crate) struct Reference {
    pub name: bson::FieldName,
    pub parts: Vec<bson::FieldName>,
}

impl std::ops::Deref for Reference {
    type Target = Vec<bson::FieldName>;

    fn deref(&self) -> &Self::Target {
        &self.parts
    }
}

impl Reference {
    pub fn serialized(&self) -> bson::FieldName {
        let mut bytes = Vec::new();
        if self.name == "CURRENT" && !self.parts.is_empty() {
            bytes.push(b'$');
            bytes.extend_from_slice(self.parts.join_names(".").as_bytes());
        } else {
            bytes.extend_from_slice(b"$$");
            bytes.extend_from_slice(self.name.as_bytes());
            if !self.parts.is_empty() {
                bytes.push(b'.');
                bytes.extend_from_slice(self.parts.join_names(".").as_bytes());
            }
        }
        bytes.into()
    }
}
