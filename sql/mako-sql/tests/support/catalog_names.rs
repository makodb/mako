use super::*;

fn catalog_names(conn: &Connection, table: &str, without_rowid: bool) {
    assert_eq!(
        query(conn, "SELECT name,tbl_name FROM sqlite_schema WHERE type='index' AND name='iXmIx' COLLATE NOCASE"),
        vec![vec![json!("IxMix"), json!(table)]]
    );
    assert_eq!(
        query(conn, &format!("PRAGMA table_list('{table}')")),
        vec![vec![
            json!("main"),
            json!(table),
            json!("table"),
            json!(3),
            json!(i32::from(without_rowid)),
            json!(0)
        ]]
    );
    let indexes = query(conn, &format!("PRAGMA index_list('{table}')"));
    let mut expected = vec![vec![
        json!(0),
        json!("IxMix"),
        json!(1),
        json!("c"),
        json!(1),
    ]];
    if without_rowid {
        expected.push(vec![
            json!(1),
            json!(format!("sqlite_autoindex_{table}_2")),
            json!(1),
            json!("pk"),
            json!(0),
        ]);
    }
    expected.push(vec![
        json!(expected.len()),
        json!(format!("sqlite_autoindex_{table}_1")),
        json!(1),
        json!("u"),
        json!(0),
    ]);
    assert_eq!(indexes, expected);
    assert_eq!(
        query(conn, "PRAGMA index_info('iXmIx')"),
        vec![vec![json!(0), json!(2), json!("B")]]
    );
    assert_eq!(
        query(
            conn,
            "SELECT name,tbl_name FROM sqlite_schema WHERE type='view' ORDER BY name"
        ),
        vec![
            vec![json!("AView"), json!("AView")],
            vec![json!("ZView"), json!("ZView")]
        ]
    );
}

#[test]
fn sql_catalog_spelling_and_dependent_views_survive_rename_undo_and_engine_restart() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (number, suffix) in ["", " WITHOUT ROWID"].into_iter().enumerate() {
        let db = Database::new(cluster.clone(), 1, (number as u128 + 60).to_be_bytes());
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE Camel(K INTEGER PRIMARY KEY,A TEXT UNIQUE,B INT){suffix}; CREATE TABLE Audit(V); CREATE UNIQUE INDEX IxMix ON cAmEl(B) WHERE B>0; CREATE VIEW ZView AS SELECT K,A,B FROM cAmEl; CREATE VIEW AView AS SELECT * FROM zViEw; CREATE TRIGGER TrMix AFTER INSERT ON cAmEl BEGIN INSERT INTO Audit VALUES(new.A); END; INSERT INTO Camel VALUES(1,'one',10)")).unwrap();
        catalog_names(&conn, "Camel", number == 1);
        assert_eq!(
            query(
                &conn,
                "SELECT name,tbl_name FROM sqlite_schema WHERE type='trigger'"
            ),
            vec![vec![json!("TrMix"), json!("cAmEl")]]
        );
        let original = query(
            &conn,
            "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name",
        );
        conn.execute("SAVEPOINT s; ALTER TABLE cAmEl RENAME TO Renamed; INSERT INTO Renamed VALUES(2,'undone',20)").unwrap();
        catalog_names(&conn, "Renamed", number == 1);
        conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
        assert_eq!(
            query(
                &conn,
                "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name"
            ),
            original
        );
        catalog_names(&conn, "Camel", number == 1);
        conn.execute(
            "ALTER TABLE cAmEl RENAME TO Renamed; INSERT INTO rEnAmEd VALUES(3,'three',30)",
        )
        .unwrap();
        catalog_names(&conn, "Renamed", number == 1);
        assert_eq!(
            query(
                &conn,
                "SELECT name,tbl_name FROM sqlite_schema WHERE type='trigger'"
            ),
            vec![vec![json!("TrMix"), json!("Renamed")]]
        );
        assert_eq!(
            query(&conn, "SELECT A FROM aViEw ORDER BY K"),
            vec![vec![json!("one")], vec![json!("three")]]
        );
        assert_clean(&conn);
    }
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("closed catalog-name connections retained the runtime"),
    };
    for number in 0..2 {
        let db = Database::new(cluster.clone(), 1, (number as u128 + 60).to_be_bytes());
        let conn = db.connect().unwrap();
        catalog_names(&conn, "Renamed", number == 1);
        conn.execute("INSERT INTO rEnAmEd VALUES(4,'four',40)")
            .unwrap();
        assert_eq!(
            query(&conn, "SELECT A FROM aViEw ORDER BY K"),
            vec![
                vec![json!("one")],
                vec![json!("three")],
                vec![json!("four")]
            ]
        );
        assert_eq!(
            query(&conn, "SELECT V FROM Audit ORDER BY rowid"),
            vec![
                vec![json!("one")],
                vec![json!("three")],
                vec![json!("four")]
            ]
        );
        conn.execute("DROP TRIGGER tRmIx; DROP VIEW aViEw; DROP VIEW zViEw; DROP INDEX iXmIx; DROP TABLE rEnAmEd").unwrap();
        assert_eq!(
            query(&conn, "SELECT type,name,tbl_name FROM sqlite_schema"),
            vec![vec![json!("table"), json!("Audit"), json!("Audit")]]
        );
        assert_clean(&conn);
    }
}
