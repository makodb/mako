//! References retain their variable name for canonical planner serialization.
#[derive(Clone)]
pub(crate) struct Reference {
    pub name: String,
    pub parts: Vec<String>,
}

impl std::ops::Deref for Reference {
    type Target = Vec<String>;

    fn deref(&self) -> &Self::Target {
        &self.parts
    }
}

impl Reference {
    pub fn serialized(&self) -> String {
        if self.name == "CURRENT" && !self.parts.is_empty() {
            format!("${}", self.parts.join("."))
        } else if self.parts.is_empty() {
            format!("$${}", self.name)
        } else {
            format!("$${}.{}", self.name, self.parts.join("."))
        }
    }
}
