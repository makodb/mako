use super::Store;
use std::{ops::Deref, sync::Arc};

/// Own the store past listener teardown. A participant can still hold a
/// temporary reference after replying, so dropping an Arc alone cannot join it.
pub struct TestStore(pub Arc<Store>);

impl Deref for TestStore {
    type Target = Arc<Store>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TestStore {
    fn drop(&mut self) {
        self.0.shutdown();
        self.0.log.shutdown();
    }
}
