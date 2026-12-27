use super::*;

fn input(encoding: u8) -> Vec<u8> {
    let text = format!("'Ω-{encoding}");
    if encoding == 1 {
        return text.into_bytes();
    }
    std::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(|unit| match encoding {
            2 => unit.to_le_bytes(),
            3 => unit.to_be_bytes(),
            4 => unit.to_ne_bytes(),
            _ => unreachable!(),
        })
        .collect()
}

fn check(db: *mut sqlite::sqlite3, inputs: &[Vec<u8>]) {
    let statement = prepare(db, c"SELECT id,v FROM texts INDEXED BY by_value WHERE v=?1");
    for (position, bytes) in inputs.iter().enumerate() {
        let encoding = position as u8 + 1;
        unsafe {
            assert_eq!(
                sqlite::sqlite3_bind_text64(
                    statement,
                    1,
                    bytes.as_ptr().cast(),
                    bytes.len() as u64,
                    None,
                    encoding,
                ),
                sqlite::SQLITE_OK
            );
            assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
            assert_eq!(
                sqlite::sqlite3_column_int(statement, 0),
                i32::from(encoding)
            );
            let length = sqlite::sqlite3_column_bytes(statement, 1) as usize;
            let data = sqlite::sqlite3_column_blob(statement, 1).cast::<u8>();
            assert!(!data.is_null());
            assert_eq!(
                std::slice::from_raw_parts(data, length),
                format!("'Ω-{encoding}").as_bytes()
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
    let database = Database::new(cluster.clone(), 1, [61; 16]);
    database.initialize().unwrap();
    let registration = register(c"text64-restart", database).unwrap();
    let db = open(c"text64-restart", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, &format!("PRAGMA journal_mode={journal}"));
    execute(
        db,
        "CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT UNIQUE); CREATE INDEX by_value ON t(v)",
    );
    let inputs: Vec<_> = (1..=4).map(input).collect();
    let statement = prepare(db, c"INSERT INTO t VALUES(?1,?2)");
    for (position, bytes) in inputs.iter().enumerate() {
        let encoding = position as u8 + 1;
        unsafe {
            assert_eq!(
                sqlite::sqlite3_bind_int(statement, 1, i32::from(encoding)),
                sqlite::SQLITE_OK
            );
            assert_eq!(
                sqlite::sqlite3_bind_text64(
                    statement,
                    2,
                    bytes.as_ptr().cast(),
                    bytes.len() as u64,
                    None,
                    encoding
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
    execute(db, "BEGIN; ALTER TABLE t RENAME TO texts; ALTER TABLE texts ADD COLUMN n INTEGER DEFAULT 7; COMMIT; SAVEPOINT s; UPDATE texts SET v='discarded' WHERE id=2; DELETE FROM texts WHERE id=4; ROLLBACK TO s; RELEASE s; BEGIN; DROP INDEX by_value; DELETE FROM texts; ROLLBACK");
    check(db, &inputs);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    drop(registration);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => cluster,
        Err(_) => panic!("closed C handles retained the Mako runtime"),
    };
    let cluster = Arc::new(cluster.reopen());
    let database = Database::new(cluster, 1, [61; 16]);
    database.initialize().unwrap();
    let registration = register(c"text64-restart", database).unwrap();
    let db = open(c"text64-restart", sqlite::SQLITE_OPEN_READWRITE);
    check(db, &inputs);
    assert_eq!(scalar(db, c"SELECT sum(n) FROM texts"), 28);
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
