//! One metadata record per distinct array path. These records outlive
//! document deletion but share the index cleanup and rebuild namespace.
use super::*;
use crate::wildcard::Paths;
use sha2::{Digest, Sha256};

impl Tree<'_, '_> {
    fn path_key(&self, path: &[u8]) -> Vec<u8> {
        let mut key = self.key(MULTIKEY_KIND, None);
        key.push(1);
        // Field names are not limited to the storage backend's key length.
        key.extend(Sha256::digest(path));
        key
    }

    pub(super) fn remember_arrays(&mut self, paths: &Paths) -> Result<()> {
        for path in paths {
            let key = self.path_key(path.as_bytes());
            match self.get(&key)? {
                Some(bytes) if bytes != path.as_bytes() => return Err(invalid()),
                Some(_) => (),
                None => self.transaction.put(self.table, &key, path.as_bytes())?,
            }
        }
        Ok(())
    }

    pub(crate) fn wildcard_array(&mut self, path: &bson::FieldName) -> Result<bool> {
        match self.get(&self.path_key(path.as_bytes()))? {
            Some(bytes) if bytes != path.as_bytes() => Err(invalid()),
            Some(_) => Ok(true),
            None => Ok(false),
        }
    }

    pub(crate) fn wildcard_paths(&mut self) -> Result<Paths> {
        let prefix = self.key(MULTIKEY_KIND, None);
        let mut start = prefix.clone();
        start.push(1);
        let mut end = prefix;
        end.push(2);
        let mut paths = Paths::new();
        loop {
            let page = self.transaction.scan(self.table, &start, Some(&end), 256)?;
            for (key, value) in &page {
                if *key != self.path_key(value)
                    || !paths.insert(bson::FieldName::from(value.as_slice()))
                {
                    return Err(invalid());
                }
            }
            if page.len() < 256 {
                return Ok(paths);
            }
            start = page.last().unwrap().0.clone();
            start.push(0);
        }
    }
}
