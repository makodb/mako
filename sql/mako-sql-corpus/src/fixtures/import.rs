//! Typed import of immutable SQLite test fixtures.
use mako_sql::{Connection, Database, JournalPolicy, Numeric, Statement, Value};
use rusqlite::{types::ValueRef, Connection as Sqlite, OpenFlags};
use sqltest::BackendError;
use std::{num::NonZeroUsize, path::Path};

#[derive(Debug)]
pub(super) struct Imported {
    pub tables: usize,
    pub rows: usize,
    pub user_version: i64,
    pub application_id: i64,
    pub schema_version: i64,
    pub page_size: i64,
    pub materialized: bool,
}
fn fixture(error: impl std::fmt::Display) -> BackendError {
    BackendError::CreateDatabase(format!("SQLite fixture import: {error}"))
}
fn sql_error(conn: &Connection, error: mako_sql::LimboError) -> BackendError {
    fixture(match conn.last_storage_error() {
        Some(storage) => format!("{error}; {storage}"),
        None => error.to_string(),
    })
}
fn run(conn: &Connection, sql: impl AsRef<str>) -> Result<(), BackendError> {
    conn.execute(sql.as_ref()).map_err(|e| sql_error(conn, e))
}
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn scalar(conn: &Sqlite, sql: &str) -> Result<i64, BackendError> {
    conn.query_row(sql, [], |row| row.get(0)).map_err(fixture)
}
fn sql_scalar(conn: &Connection, sql: &str) -> Result<i64, BackendError> {
    let mut statement = conn.prepare(sql).map_err(|e| sql_error(conn, e))?;
    let value = statement
        .run_one_step_blocking(|| Ok(()), || Ok(()))
        .map_err(|e| sql_error(conn, e))?
        .ok_or_else(|| fixture("missing metadata row"))?
        .get::<i64>(0)
        .map_err(|e| sql_error(conn, e))?;
    if statement
        .run_one_step_blocking(|| Ok(()), || Ok(()))
        .map_err(|e| sql_error(conn, e))?
        .is_some()
    {
        return Err(fixture("multiple metadata rows"));
    }
    Ok(value)
}
fn typed(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::Numeric(Numeric::Integer(n)),
        ValueRef::Real(n) => Value::from_f64(n),
        ValueRef::Text(bytes) => Value::Text(turso_core::types::Text::from_bytes(bytes.to_vec())),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

// Setup batches remain private until the complete fixture is returned. They
// never divide a transaction issued by the SQL test itself.
fn copy_rows(
    source: &Sqlite,
    destination: &Connection,
    table: &str,
) -> Result<usize, BackendError> {
    let mut info = source
        .prepare("SELECT name,hidden FROM pragma_table_xinfo(?1) ORDER BY cid")
        .map_err(fixture)?;
    let columns: Vec<(String, i64)> = info
        .query_map([table], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(fixture)?
        .collect::<rusqlite::Result<_>>()
        .map_err(fixture)?;
    let rowid = ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|alias| {
            !columns
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(alias))
        })
        .ok_or_else(|| {
            BackendError::NotAvailable(format!("fixture table {table:?} shadows every rowid alias"))
        })?;
    let mut names = vec![ident(rowid)];
    names.extend(
        columns
            .iter()
            .filter(|(_, hidden)| *hidden == 0)
            .map(|(name, _)| ident(name)),
    );
    let list = names.join(",");
    let query = format!(
        "SELECT {list} FROM {} ORDER BY {}",
        ident(table),
        ident(rowid)
    );
    let mut select = source.prepare(&query).map_err(fixture)?;
    let mut rows = select.query([]).map_err(fixture)?;
    let row_limit = (512 / names.len()).clamp(1, 128);
    let mut batch = Vec::new();
    let mut batch_bytes = 0usize;
    let mut total = 0usize;
    let mut prepared = None;
    while let Some(row) = rows.next().map_err(fixture)? {
        let mut bytes = 0;
        for i in 0..names.len() {
            bytes += match row.get_ref(i).map_err(fixture)? {
                ValueRef::Text(b) | ValueRef::Blob(b) => b.len(),
                _ => 8,
            };
        }
        if bytes > mako_sql_storage::MAX_RECORD_BYTES {
            return Err(BackendError::NotAvailable(
                "fixture row exceeds the logical record budget".into(),
            ));
        }
        if !batch.is_empty() && batch_bytes + bytes > 1024 * 1024 {
            insert_batch(
                destination,
                table,
                &list,
                names.len(),
                &mut batch,
                &mut prepared,
            )?;
            batch_bytes = 0;
        }
        for i in 0..names.len() {
            batch.push(typed(row.get_ref(i).map_err(fixture)?));
        }
        total += 1;
        batch_bytes += bytes;
        if batch.len() / names.len() >= row_limit {
            insert_batch(
                destination,
                table,
                &list,
                names.len(),
                &mut batch,
                &mut prepared,
            )?;
            batch_bytes = 0;
        }
    }
    if !batch.is_empty() {
        insert_batch(
            destination,
            table,
            &list,
            names.len(),
            &mut batch,
            &mut prepared,
        )?;
    }

    Ok(total)
}

// Reuse a bounded VALUES program across equally sized batches. Opening cursors
// once per batch avoids a complete statement lifecycle for every imported row.
fn insert_batch(
    destination: &Connection,
    table: &str,
    columns: &str,
    width: usize,
    values: &mut Vec<Value>,
    prepared: &mut Option<(usize, Statement)>,
) -> Result<(), BackendError> {
    let count = values.len();
    if prepared.as_ref().is_none_or(|(size, _)| *size != count) {
        let tuples = (0..count / width)
            .map(|row| {
                let parameters = (row * width + 1..=(row + 1) * width)
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("({parameters})")
            })
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("INSERT INTO {}({columns}) VALUES {tuples}", ident(table));
        *prepared = Some((
            count,
            destination
                .prepare(sql)
                .map_err(|e| sql_error(destination, e))?,
        ));
    }
    let (_, statement) = prepared.as_mut().expect("batch program");
    for (i, value) in values.drain(..).enumerate() {
        statement
            .bind_at(NonZeroUsize::new(i + 1).unwrap(), value)
            .map_err(|e| sql_error(destination, e))?;
    }
    if statement
        .run_one_step_blocking(|| Ok(()), || Ok(()))
        .map_err(|e| sql_error(destination, e))?
        .is_some()
    {
        return Err(fixture("fixture INSERT unexpectedly returned a row"));
    }
    statement.reset().map_err(|e| sql_error(destination, e))
}

pub(super) fn load(
    path: &Path,
    database: &Database,
    backend: &dyn mako_kv::Backend,
    namespace: [u8; 16],
) -> Result<Imported, BackendError> {
    let source =
        Sqlite::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(fixture)?;
    // This read-only copy can contain a legacy malformed view definition.
    // Keep page integrity checks, then copy each view's original catalog text.
    source
        .execute_batch("PRAGMA writable_schema=ON; BEGIN")
        .map_err(fixture)?;
    let integrity: String = source
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(fixture)?;
    if integrity != "ok" {
        return Err(BackendError::NotAvailable(format!(
            "SQLite file-corruption fixture has no logical import: {integrity}"
        )));
    }
    let policy: String = source
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(fixture)?;
    database
        .initialize_with_policy(if policy == "wal" {
            JournalPolicy::Wal
        } else {
            JournalPolicy::Rollback
        })
        .map_err(super::super::open_error)?;
    let mut destination = database.connect().map_err(super::super::open_error)?;
    let result = load_schema_and_rows(&source, &mut destination, database, backend, namespace);
    if let Err(operation) = result {
        let uncertain = destination.last_storage_error().is_some_and(|e| {
            matches!(
                e.kind(),
                mako_kv::ErrorKind::UnknownCommit | mako_kv::ErrorKind::CommittedFailure
            )
        });
        if !uncertain && !destination.get_auto_commit() {
            if let Err(cleanup) = run(&destination, "ROLLBACK") {
                return Err(fixture(format!("{operation}; cleanup failed: {cleanup}")));
            }
        }
        return Err(operation);
    }
    source.execute_batch("ROLLBACK").map_err(fixture)?;
    result
}
fn load_schema_and_rows(
    source: &Sqlite,
    destination: &mut Connection,
    database: &Database,
    backend: &dyn mako_kv::Backend,
    namespace: [u8; 16],
) -> Result<Imported, BackendError> {
    let page_size = scalar(source, "PRAGMA page_size")?;
    let materialized = scalar(source, "PRAGMA page_count")? != 0;
    run(destination, format!("PRAGMA page_size={page_size}"))?;
    let views = read_views(source)?;
    let mut schema = source
        .prepare("SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL AND type != 'view' ORDER BY rowid")
        .map_err(fixture)?;
    let schema: Vec<(String, String, String)> = schema
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(fixture)?
        .collect::<rusqlite::Result<_>>()
        .map_err(fixture)?;
    let mut tables = Vec::new();
    let mut sequence = false;
    for (kind, name, sql) in &schema {
        if kind != "table" {
            continue;
        }
        if name == "sqlite_sequence" {
            sequence = true;
            continue;
        }
        if name.starts_with("sqlite_") {
            return Err(BackendError::NotAvailable(format!(
                "fixture internal table {name:?} is not mapped"
            )));
        }
        let (kind, without_rowid): (String, i64) = source
            .query_row(
                "SELECT type,wr FROM pragma_table_list WHERE schema='main' AND name=?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(fixture)?;
        if kind != "table" || without_rowid != 0 {
            return Err(BackendError::NotAvailable(format!(
                "fixture table {name:?} requires {kind}/WITHOUT ROWID import"
            )));
        }
        run(destination, sql)?;
        tables.push(name);
    }
    // Creating indexes while tables are empty bounds setup transaction growth.
    for (kind, _, sql) in &schema {
        if kind == "index" {
            run(destination, sql)?;
        }
    }
    let mut count = 0;
    for table in &tables {
        count += copy_rows(source, destination, table)?;
    }
    if sequence {
        run(destination, "DELETE FROM sqlite_sequence")?;
        copy_rows(source, destination, "sqlite_sequence")?;
    }
    super::catalog::append_views(
        backend,
        namespace,
        page_size.try_into().map_err(fixture)?,
        &views,
    )?;
    if !views.is_empty() {
        // Load the preserved catalog through the ordinary SQL schema loader.
        // No connection with the earlier cached schema escapes fixture setup.
        *destination = database.connect().map_err(super::super::open_error)?;
    }
    // Imported rows must not execute the fixture's triggers a second time.
    for (kind, _, sql) in &schema {
        if kind == "trigger" {
            run(destination, sql)?;
        }
    }
    let user_version = scalar(source, "PRAGMA user_version")?;
    let application_id = scalar(source, "PRAGMA application_id")?;
    let schema_version = scalar(source, "PRAGMA schema_version")?;
    if materialized {
        run(
            destination,
            format!("PRAGMA user_version={user_version}; PRAGMA application_id={application_id}; PRAGMA schema_version={schema_version}"),
        )?;
    } else if user_version != 0
        || application_id != 0
        || schema_version != 0
        || !schema.is_empty()
        || !views.is_empty()
    {
        return Err(fixture(
            "unmaterialized SQLite fixture contains persistent metadata",
        ));
    }
    // Writing even a zero-valued cookie would materialize an empty source and
    // prevent later page-size selection. Preserve that state in cloned fixtures.
    let actual_size = sql_scalar(destination, "PRAGMA page_size")?;
    if actual_size != page_size {
        return Err(fixture(format!(
            "fixture page size {page_size} was not preserved; actual value is {actual_size}"
        )));
    }
    // A silently ignored setter must not publish a fixture with other metadata.
    let actual = sql_scalar(destination, "PRAGMA schema_version")?;
    if actual != schema_version {
        return Err(BackendError::NotAvailable(format!(
            "fixture schema_version {schema_version} was not preserved after assignment; actual value is {actual}"
        )));
    }
    Ok(Imported {
        tables: tables.len(),
        rows: count,
        user_version,
        application_id,
        schema_version,
        page_size,
        materialized,
    })
}

fn read_views(source: &Sqlite) -> Result<Vec<super::catalog::ViewRow>, BackendError> {
    let mut statement = source.prepare("SELECT name,tbl_name,rootpage,sql FROM sqlite_schema WHERE type='view' AND sql IS NOT NULL ORDER BY rowid").map_err(fixture)?;
    let mut rows = statement.query([]).map_err(fixture)?;
    let mut views = Vec::new();
    while let Some(row) = rows.next().map_err(fixture)? {
        if row.get::<_, i64>(2).map_err(fixture)? != 0 {
            return Err(fixture("view catalog row owns a physical root page"));
        }
        let ValueRef::Text(sql) = row.get_ref(3).map_err(fixture)? else {
            return Err(fixture("view catalog SQL is not TEXT"));
        };
        views.push(super::catalog::ViewRow {
            name: row.get(0).map_err(fixture)?,
            table: row.get(1).map_err(fixture)?,
            sql: sql.to_vec(),
        });
    }
    Ok(views)
}
