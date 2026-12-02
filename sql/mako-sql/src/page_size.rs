use super::*;

#[derive(Clone, Copy)]
pub(super) struct FormatState {
    pub cached: u32,
    pub fixed: bool,
    pub observed: bool,
    pub materialized: bool,
    pub maximum_pages: u32,
}
impl Default for FormatState {
    fn default() -> Self {
        Self {
            cached: 4096,
            fixed: false,
            observed: false,
            materialized: false,
            maximum_pages: mako_sql_storage::MAX_PAGE_COUNT,
        }
    }
}
impl FormatState {
    pub(super) fn observe(&mut self, stored: Option<u32>) {
        if let Some(size) = stored {
            self.cached = size;
            self.fixed = true;
        }
        // A full rollback can restore an unmaterialized database. SQLite
        // keeps the connection's local choice fixed even after that rollback.
        self.observed = true;
    }
}

impl Database {
    pub(super) fn read_page_size(&self) -> mako_sql_storage::Result<Option<u32>, Failure> {
        let kv = |error| mako_sql_storage::Error::Backend(Failure::Kv(error));
        let scope = SqlScope::new(self.table, self.catalog.scope_prefix()).map_err(kv)?;
        let read = self
            .backend
            .read_sql_metadata(scope, &self.catalog.header_key())
            .map_err(kv)?;
        Catalog::page_size_from_header(read.value.as_deref())
    }
}

impl Session {
    pub(super) fn cached_page_size(&self, requested: Option<u32>) -> Result<u32> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        assert!(
            state.catalog(self.catalog_id).format.observed,
            "connect must read SQL format metadata"
        );
        if !state.catalog(self.catalog_id).format.fixed {
            if let Some(size) =
                requested.filter(|size| size.is_power_of_two() && (512..=65536).contains(size))
            {
                state.catalog(self.catalog_id).format.cached = size;
            }
        }
        Ok(state.catalog(self.catalog_id).format.cached)
    }

    pub(super) fn materialize_format(
        &self,
        writer: &mut Writer,
        format: &mut FormatState,
    ) -> mako_sql_storage::Result<(), Failure> {
        writer.maximum_pages = format.maximum_pages;
        let stored = self.database.catalog.page_size(writer)?;
        let size = self
            .database
            .catalog
            .materialize_page_size(writer, format.cached)?;
        format.observe(Some(size));
        format.materialized |= stored.is_none();
        Ok(())
    }

    pub(super) fn materialize_current_format(&self, state: &mut State) -> Result<()> {
        self.select_catalog(state)?;
        let mut format = state.catalog(self.catalog_id).format;
        let Source::Active(writer) = &mut state.source else {
            unreachable!("format materialization needs an admitted writer");
        };
        self.materialize_format(writer, &mut format)
            .map_err(|error| {
                state.storage_error(&error);
                sql_error(error)
            })?;
        state.catalog(self.catalog_id).format = format;
        Ok(())
    }

    pub(super) fn maximum_page_count(&self, requested: u32) -> Result<u32> {
        let mut state = self.lock_state()?;
        self.capture(&mut state)?;
        let result = match &mut state.source {
            Source::Active(writer) => self.database.catalog.page_usage(writer),
            Source::Retained(reader) => self.database.catalog.page_usage(reader),
            Source::Empty => unreachable!("captured allocation view"),
        };
        let usage = result.map_err(|error| {
            state.storage_error(&error);
            sql_error(error)
        })?;
        let format = &mut state.catalog(self.catalog_id).format;
        if requested != 0 {
            format.maximum_pages = requested.min(mako_sql_storage::MAX_PAGE_COUNT);
        }
        format.maximum_pages = format.maximum_pages.max(usage.allocated);
        let limit = format.maximum_pages;
        if let Source::Active(writer) = &mut state.source {
            writer.maximum_pages = limit;
        }
        Ok(limit)
    }
}
