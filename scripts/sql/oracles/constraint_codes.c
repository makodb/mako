#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

static void run(sqlite3 *db,const char *sql) {
    int code=sqlite3_exec(db,sql,0,0,0);
    if (code) fprintf(stderr,"%s: %d %s\n",sql,code,sqlite3_errmsg(db));
    assert(code==SQLITE_OK);
}
struct Case { const char *sql; int extended; const char *message; };
static const struct Case cases[]={
    {"INSERT INTO t VALUES(1,'new','n',1)",SQLITE_CONSTRAINT_PRIMARYKEY,"UNIQUE constraint failed: t.id"},
    {"INSERT INTO t VALUES(2,'key','n',1)",SQLITE_CONSTRAINT_UNIQUE,"UNIQUE constraint failed: t.k"},
    {"INSERT INTO t VALUES(2,'new',NULL,1)",SQLITE_CONSTRAINT_NOTNULL,"NOT NULL constraint failed: t.n"},
    {"INSERT INTO t VALUES(2,'new','n',0)",SQLITE_CONSTRAINT_CHECK,"CHECK constraint failed: positive"},
    {"INSERT INTO guarded VALUES(1)",SQLITE_CONSTRAINT_TRIGGER,"blocked"},
    {"INSERT INTO strict_t VALUES('text')",SQLITE_CONSTRAINT_DATATYPE,"cannot store TEXT value in INTEGER column strict_t.v"},
    {"INSERT INTO child VALUES(42)",SQLITE_CONSTRAINT_FOREIGNKEY,"FOREIGN KEY constraint failed"},
};
static int scalar(sqlite3 *db,const char *sql) {
    sqlite3_stmt *s=0; assert(sqlite3_prepare_v2(db,sql,-1,&s,0)==SQLITE_OK);
    assert(sqlite3_step(s)==SQLITE_ROW); int v=sqlite3_column_int(s,0);
    assert(sqlite3_step(s)==SQLITE_DONE && sqlite3_finalize(s)==SQLITE_OK); return v;
}
int main(void) {
    assert(strcmp(sqlite3_libversion(),"3.50.4")==0);
    unsigned histories=0;
    for (unsigned prepared=0;prepared<2;++prepared) {
        for (unsigned i=0;i<sizeof(cases)/sizeof(cases[0]);++i) {
            sqlite3 *db=0; assert(sqlite3_open(":memory:",&db)==SQLITE_OK);
            assert(sqlite3_extended_result_codes(db,1)==SQLITE_OK);
            run(db,"PRAGMA foreign_keys=ON; CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT UNIQUE,n TEXT NOT NULL,c INTEGER CONSTRAINT positive CHECK(c>0)); INSERT INTO t VALUES(1,'key','n',1); CREATE TABLE marker(v); CREATE TABLE guarded(v); CREATE TRIGGER guard BEFORE INSERT ON guarded BEGIN SELECT RAISE(ABORT,'blocked'); END; CREATE TABLE strict_t(v INTEGER) STRICT; CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(v REFERENCES parent); BEGIN; INSERT INTO marker VALUES('prior')");
            const struct Case *c=&cases[i];
            sqlite3_stmt *s=0;
            int rc;
            if (prepared) {assert(sqlite3_prepare_v2(db,c->sql,-1,&s,0)==SQLITE_OK);rc=sqlite3_step(s);}
            else rc=sqlite3_exec(db,c->sql,0,0,0);
            assert(rc==c->extended && sqlite3_extended_errcode(db)==c->extended);
            assert((sqlite3_errcode(db)&255)==SQLITE_CONSTRAINT);
            if (strcmp(sqlite3_errmsg(db),c->message)) fprintf(stderr,"message %s: %s\n",c->sql,sqlite3_errmsg(db));
            assert(strcmp(sqlite3_errmsg(db),c->message)==0);
            assert(!sqlite3_get_autocommit(db));
            if (s) {assert(sqlite3_reset(s)==c->extended);assert(sqlite3_finalize(s)==SQLITE_OK);}
            run(db,"COMMIT");
            assert(scalar(db,"SELECT count(*) FROM marker")==1);
            assert(scalar(db,"SELECT count(*) FROM t")==1);
            assert(scalar(db,"SELECT count(*) FROM guarded")==0);
            assert(scalar(db,"SELECT count(*) FROM strict_t")==0);
            assert(scalar(db,"SELECT count(*) FROM child")==0);
            assert(sqlite3_close(db)==SQLITE_OK); ++histories;
        }
    }
    sqlite3 *db=0;assert(sqlite3_open(":memory:",&db)==SQLITE_OK);
    assert(sqlite3_extended_result_codes(db,1)==SQLITE_OK);
    run(db,"PRAGMA foreign_keys=ON; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE d(v REFERENCES p DEFERRABLE INITIALLY DEFERRED); BEGIN; INSERT INTO d VALUES(9)");
    sqlite3_stmt *s=0;assert(sqlite3_prepare_v2(db,"COMMIT",-1,&s,0)==SQLITE_OK);
    assert(sqlite3_step(s)==SQLITE_CONSTRAINT_FOREIGNKEY);
    assert(strcmp(sqlite3_errmsg(db),"FOREIGN KEY constraint failed")==0);
    assert(!sqlite3_get_autocommit(db));
    assert(sqlite3_reset(s)==SQLITE_CONSTRAINT_FOREIGNKEY);
    run(db,"INSERT INTO p VALUES(9)");
    assert(sqlite3_step(s)==SQLITE_DONE && sqlite3_finalize(s)==SQLITE_OK);
    assert(sqlite3_get_autocommit(db)); assert(scalar(db,"SELECT count(*) FROM d")==1);
    assert(sqlite3_close(db)==SQLITE_OK); ++histories;
    printf("PASS %u constraint code, message, reset and transaction histories\n",histories);
}
