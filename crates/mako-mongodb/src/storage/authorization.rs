//! Authorization records use a private key space. They are never exposed
//! as ordinary CRUD documents, aggregation sources, indexes or profiler data.
use super::*;
use crate::authorization::Name;

const ROLE: u8 = 14;
const USER: u8 = 15;

fn key(kind: u8, name: &Name) -> Result<Vec<u8>> {
    if name.db.contains('\0') || name.name.contains('\0') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    let mut key = vec![kind];
    key.extend_from_slice(name.db.as_bytes());
    key.push(0);
    key.extend_from_slice(name.name.as_bytes());
    if key.len() > MAX_KEY_BYTES {
        return Err(Error::bad_value("authorization name is too long"));
    }
    Ok(key)
}

impl DocumentTransaction<'_> {
    pub(crate) fn has_authorization_records(&mut self) -> Result<bool> {
        Ok(!self
            .inner
            .scan(self.table, &[ROLE], Some(&[USER + 1]), 1)?
            .is_empty())
    }

    fn visit_authorization(
        &mut self,
        kind: u8,
        mut visit: impl FnMut(Document) -> Result<()>,
    ) -> Result<()> {
        // Use a bounded cursor in both snapshot reads and catalog writes.
        let mut start = vec![kind];
        loop {
            crate::session_cache::check_interrupt()?;
            let rows = self.inner.scan(self.table, &start, Some(&[kind + 1]), 16)?;
            let done = rows.len() < 16;
            for (key, value) in rows {
                start = exclusive_after(&key);
                visit(crate::codec::decode(&value)?)?;
            }
            if done {
                return Ok(());
            }
        }
    }

    fn save_authorization(
        &mut self,
        kind: u8,
        name: &Name,
        value: Option<&Document>,
    ) -> Result<()> {
        // Recheck the bootstrap exception in the serializing transaction.
        // Two local clients racing to create the first account cannot both win.
        crate::authorization::access::ensure_bootstrap(self)?;
        let key = key(kind, name)?;
        if let Some(value) = value {
            let bytes = crate::codec::encode(value)?;
            if bytes.len() > MAX_BSON_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "authorization document exceeds 16 MiB",
                ));
            }
            self.inner.put(self.table, &key, &bytes)?;
        } else {
            self.inner.delete(self.table, &key)?;
        }
        Ok(())
    }

    pub(crate) fn visit_roles(&mut self, visit: impl FnMut(Document) -> Result<()>) -> Result<()> {
        self.visit_authorization(ROLE, visit)
    }

    pub(crate) fn visit_users(&mut self, visit: impl FnMut(Document) -> Result<()>) -> Result<()> {
        self.visit_authorization(USER, visit)
    }

    pub(crate) fn user(&mut self, name: &Name) -> Result<Option<Document>> {
        let key = key(USER, name)?;
        self.inner
            .get(self.table, &key)?
            .map(|bytes| crate::codec::decode(&bytes))
            .transpose()
    }

    pub(crate) fn save_user(&mut self, name: &Name, user: Option<&Document>) -> Result<()> {
        self.save_authorization(USER, name, user)
    }

    pub(crate) fn save_role(&mut self, name: &Name, role: Option<&Document>) -> Result<()> {
        self.save_authorization(ROLE, name, role)
    }
}
