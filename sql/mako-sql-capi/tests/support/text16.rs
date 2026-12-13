use super::*;

struct Input {
    id: i32,
    bytes: Vec<u8>,
    length: i32,
    value: String,
}

fn inputs() -> Vec<Input> {
    [false, true]
        .into_iter()
        .flat_map(|negative| {
            (2u8..=4).map(move |encoding| {
                let id = i32::from(encoding) + if negative { 10 } else { 0 };
                let value = format!("'Ω-{id}");
                let mut bytes: Vec<u8> = std::iter::once(0xfeff)
                    .chain(value.encode_utf16())
                    .flat_map(|unit| match encoding {
                        2 => unit.to_le_bytes(),
                        3 => unit.to_be_bytes(),
                        4 => unit.to_ne_bytes(),
                        _ => unreachable!(),
                    })
                    .collect();
                let length = if negative { -1 } else { bytes.len() as i32 };
                bytes.extend_from_slice(&[0, 0]);
                Input {
                    id,
                    bytes,
                    length,
                    value,
                }
            })
        })
        .collect()
}

fn check(db: *mut sqlite::sqlite3, inputs: &[Input]) {
    let statement = prepare(db, c"SELECT id,v FROM texts INDEXED BY by_value WHERE v=?1");
    for input in inputs {
        unsafe {
            assert_eq!(
                sqlite::sqlite3_bind_text16(
                    statement,
                    1,
                    input.bytes.as_ptr().cast(),
                    input.length,
                    None
                ),
                sqlite::SQLITE_OK
            );
            assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
            assert_eq!(sqlite::sqlite3_column_int(statement, 0), input.id);
            let length = sqlite::sqlite3_column_bytes(statement, 1) as usize;
            let bytes = sqlite::sqlite3_column_blob(statement, 1).cast::<u8>();
            assert!(!bytes.is_null());
            assert_eq!(
                std::slice::from_raw_parts(bytes, length),
                input.value.as_bytes()
            );
            assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_DONE);
            assert_eq!(sqlite::sqlite3_reset(statement), sqlite::SQLITE_OK);
        }
    }
    assert_eq!(
        unsafe { sqlite::sqlite3_finalize(statement) },
        sqlite::SQLITE_OK
    );
}

fn restart(journal: &str) {
    let cluster = Arc::new(support::Cluster::new_sql());
    let database = Database::new(cluster.clone(), 1, [62; 16]);
    database.initialize().unwrap();
    let registration = register(c"text16-restart", database).unwrap();
    let db = open(c"text16-restart", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, &format!("PRAGMA journal_mode={journal}"));
    execute(
        db,
        "CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT UNIQUE); CREATE INDEX by_value ON t(v)",
    );
    let inputs = inputs();
    let statement = prepare(db, c"INSERT INTO t VALUES(?1,?2)");
    for input in &inputs {
        unsafe {
            assert_eq!(
                sqlite::sqlite3_bind_int(statement, 1, input.id),
                sqlite::SQLITE_OK
            );
            assert_eq!(
                sqlite::sqlite3_bind_text16(
                    statement,
                    2,
                    input.bytes.as_ptr().cast(),
                    input.length,
                    None
                ),
                sqlite::SQLITE_OK
            );
            assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_DONE);
            assert_eq!(sqlite::sqlite3_reset(statement), sqlite::SQLITE_OK);
        }
    }
    assert_eq!(
        unsafe { sqlite::sqlite3_finalize(statement) },
        sqlite::SQLITE_OK
    );
    execute(db, "BEGIN; ALTER TABLE t RENAME TO texts; ALTER TABLE texts ADD COLUMN n INTEGER DEFAULT 7; COMMIT; SAVEPOINT s; UPDATE texts SET v='discarded' WHERE id=3; DELETE FROM texts WHERE id=14; ROLLBACK TO s; RELEASE s; BEGIN; DROP INDEX by_value; DELETE FROM texts; ROLLBACK");
    check(db, &inputs);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    drop(registration);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => cluster,
        Err(_) => panic!("closed C handles retained the Mako runtime"),
    };
    let database = Database::new(Arc::new(cluster.reopen()), 1, [62; 16]);
    database.initialize().unwrap();
    let registration = register(c"text16-restart", database).unwrap();
    let db = open(c"text16-restart", sqlite::SQLITE_OPEN_READWRITE);
    check(db, &inputs);
    assert_eq!(scalar(db, c"SELECT sum(n) FROM texts"), 42);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    drop(registration);
}

#[test]
fn wal_restart() {
    restart("WAL");
}

#[test]
fn rollback_restart() {
    restart("DELETE");
}
