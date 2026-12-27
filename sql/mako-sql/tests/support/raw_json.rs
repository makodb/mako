//! JSON byte values through Mako records, expression indexes and transactions.
use super::*;

#[test]
fn sql_json_raw_keys_and_values_survive_index_lookup_and_rollback() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE docs(id INTEGER PRIMARY KEY,doc TEXT CHECK(json_valid(doc)));
         CREATE UNIQUE INDEX docs_key ON docs(json_extract(doc,'$.k'));
         INSERT INTO docs VALUES
           (1,CAST(x'7b226b223a22ff222c22fe223a2280227d' AS TEXT)),
           (2,json_object('k',CAST(x'fe' AS TEXT)));",
    )
    .unwrap();
    let peer = db.connect().unwrap();
    assert_eq!(
        query(
            &peer,
            "SELECT id,hex(json_extract(doc,'$.k')) FROM docs ORDER BY json_extract(doc,'$.k')"
        ),
        vec![vec![json!(2), json!("FE")], vec![json!(1), json!("FF")]]
    );
    assert_eq!(
        query(&peer, "SELECT id FROM docs INDEXED BY docs_key WHERE json_extract(doc,'$.k')=CAST(x'ff' AS TEXT)"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(
            &peer,
            "SELECT hex(key),hex(value),hex(fullkey) FROM docs,json_each(doc) WHERE docs.id=1"
        ),
        vec![
            vec![json!("6B"), json!("FF"), json!("242E6B")],
            vec![json!("FE"), json!("80"), json!("242E22FE22")],
        ]
    );
    let select = "SELECT hex(json_extract(doc,CAST(x'242efe' AS TEXT))) FROM docs WHERE id=1";
    conn.execute("BEGIN; UPDATE docs SET doc=json_set(doc,CAST(x'242efe' AS TEXT),CAST(x'c080' AS TEXT)) WHERE id=1")
        .unwrap();
    assert_eq!(query(&conn, select), vec![vec![json!("C080")]]);
    assert_eq!(query(&peer, select), vec![vec![json!("80")]]);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, select), vec![vec![json!("80")]]);
    conn.execute("UPDATE docs SET doc=json_set(doc,CAST(x'242efe' AS TEXT),CAST(x'eda080' AS TEXT)) WHERE id=1")
        .unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), select),
        vec![vec![json!("EDA080")]]
    );
    let error = conn
        .execute("UPDATE docs SET doc=json_set(doc,'$.k',CAST(x'ff' AS TEXT)) WHERE id=2")
        .unwrap_err();
    assert_eq!(error.sqlite_result_code(), 19);
    assert_eq!(
        query(
            &db.connect().unwrap(),
            "SELECT id,hex(json_extract(doc,'$.k')) FROM docs ORDER BY id"
        ),
        vec![vec![json!(1), json!("FF")], vec![json!(2), json!("FE")]]
    );
}
