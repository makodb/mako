#include <assert.h>
#include <stdio.h>
#include "sqlite3.h"
static void run(sqlite3 *db,const char *sql) {
    int rc=sqlite3_exec(db,sql,0,0,0);
    if(rc)fprintf(stderr,"%s: %d %s\n",sql,rc,sqlite3_errmsg(db));
    assert(rc==SQLITE_OK);
}
static int code(sqlite3 *db,const char *sql) { return sqlite3_exec(db,sql,0,0,0); }
static sqlite3_stmt *row(sqlite3 *db,const char *sql) {
    sqlite3_stmt *s=0;
    assert(sqlite3_prepare_v2(db,sql,-1,&s,0)==SQLITE_OK);
    assert(sqlite3_step(s)==SQLITE_ROW);
    return s;
}
int main(int argc,char **argv) {
    assert(argc==2);
    assert(sqlite3_libversion_number()==3050004);
    sqlite3 *a=0,*b=0;
    assert(sqlite3_open(argv[1],&a)==SQLITE_OK);
    assert(sqlite3_open(argv[1],&b)==SQLITE_OK);
    sqlite3_extended_result_codes(a,1);sqlite3_extended_result_codes(b,1);
    run(a,"PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)");
    run(a,"BEGIN IMMEDIATE");
    assert(code(b,"BEGIN IMMEDIATE")==SQLITE_BUSY);
    assert(sqlite3_get_autocommit(b));
    run(a,"UPDATE t SET v=11 WHERE id=1; COMMIT");
    run(b,"BEGIN IMMEDIATE; COMMIT");
    puts("PASS fresh failed BEGIN retries after foreign commit");
    sqlite3_stmt *s=row(b,"SELECT v FROM t ORDER BY id");
    assert(sqlite3_column_int(s,0)==11);
    run(a,"BEGIN IMMEDIATE");
    assert(code(b,"BEGIN IMMEDIATE")==SQLITE_BUSY);
    assert(sqlite3_get_autocommit(b));
    run(a,"UPDATE t SET v=21 WHERE id=2; COMMIT");
    assert(code(b,"BEGIN IMMEDIATE")==SQLITE_BUSY_SNAPSHOT);
    assert(sqlite3_get_autocommit(b));
    assert(sqlite3_step(s)==SQLITE_ROW);
    assert(sqlite3_column_int(s,0)==20);
    assert(sqlite3_finalize(s)==SQLITE_OK);
    run(b,"BEGIN IMMEDIATE; ROLLBACK");
    puts("PASS failed BEGIN preserves an existing reader and stale upgrade code");
    run(b,"BEGIN; SELECT * FROM t");
    int nested=code(b,"BEGIN IMMEDIATE");
    assert(nested==SQLITE_ERROR);
    assert(!sqlite3_get_autocommit(b));
    int competitor=code(a,"BEGIN IMMEDIATE");
    assert(competitor==SQLITE_BUSY);
    assert(sqlite3_txn_state(b,"main")==SQLITE_TXN_WRITE);
    puts("PASS nested IMMEDIATE acquires writer ownership before its nesting error");
    if(competitor==SQLITE_OK)run(a,"ROLLBACK");
    run(b,"ROLLBACK");
    s=row(b,"INSERT INTO t VALUES(3,30) RETURNING id");
    assert(sqlite3_get_autocommit(b));
    int active=code(b,"BEGIN IMMEDIATE");
    assert(active==SQLITE_OK);
    assert(!sqlite3_get_autocommit(b));
    assert(sqlite3_txn_state(b,"main")==SQLITE_TXN_WRITE);
    puts("PASS IMMEDIATE over active RETURNING retains the existing writer");
    assert(sqlite3_finalize(s)==SQLITE_OK);
    if(!sqlite3_get_autocommit(b))run(b,"ROLLBACK");
    run(b,"BEGIN; SELECT * FROM t");
    run(a,"BEGIN IMMEDIATE");
    assert(code(b,"BEGIN IMMEDIATE")==SQLITE_BUSY);
    assert(!sqlite3_get_autocommit(b));
    assert(sqlite3_txn_state(b,"main")==SQLITE_TXN_READ);
    run(a,"ROLLBACK");
    assert(code(b,"BEGIN IMMEDIATE")==SQLITE_ERROR);
    assert(sqlite3_txn_state(b,"main")==SQLITE_TXN_WRITE);
    assert(code(a,"BEGIN IMMEDIATE")==SQLITE_BUSY);
    run(b,"ROLLBACK");
    puts("PASS nested BEGIN reports contention before the nesting error");
    run(a,"BEGIN IMMEDIATE");
    assert(sqlite3_prepare_v2(b,"BEGIN IMMEDIATE",-1,&s,0)==SQLITE_OK);
    assert(sqlite3_step(s)==SQLITE_BUSY);
    assert(sqlite3_get_autocommit(b));
    run(a,"UPDATE t SET v=22 WHERE id=2; COMMIT");
    assert(sqlite3_step(s)==SQLITE_DONE);
    assert(!sqlite3_get_autocommit(b));
    assert(sqlite3_finalize(s)==SQLITE_OK);
    run(b,"COMMIT");
    puts("PASS the same prepared BEGIN retries after BUSY without reset");
    assert(sqlite3_close(b)==SQLITE_OK);assert(sqlite3_close(a)==SQLITE_OK);
}
