#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
static int failures, calls;
static void observe(const char *name, int actual, int expected) {
    int pass=actual==expected; failures+=!pass;
    printf("{\"name\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%d}\n",name,actual,expected,pass); fflush(stdout);
}
static sqlite3_stmt *prepare(sqlite3 *db,const char *sql) {
    sqlite3_stmt *s=NULL; assert(sqlite3_prepare_v2(db,sql,-1,&s,NULL)==SQLITE_OK && s); return s;
}
static void execute(sqlite3 *db,const char *sql) { assert(sqlite3_exec(db,sql,NULL,NULL,NULL)==SQLITE_OK); }
static int scalar(sqlite3 *db,const char *sql) {
    sqlite3_stmt *s=prepare(db,sql); int rc=sqlite3_step(s); int v=rc==SQLITE_ROW?sqlite3_column_int(s,0):-999; assert(sqlite3_finalize(s)==SQLITE_OK); return v;
}
static void fail_first(sqlite3_context *ctx,int argc,sqlite3_value **argv) {
    (void)argc;(void)argv;
    if (++calls==1) sqlite3_result_error(ctx,"first call",-1); else sqlite3_result_int(ctx,42);
}
static void interrupt_first(sqlite3_context *ctx,int argc,sqlite3_value **argv) {
    (void)argc;(void)argv;
    if (++calls==1) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
    sqlite3_result_int(ctx,42);
}
int mako_sql_check_step_errors(const char *catalog_name) {
    failures=0; calls=0; sqlite3 *db=NULL,*peer=NULL;
    assert(sqlite3_open(catalog_name,&db)==SQLITE_OK); assert(sqlite3_open(catalog_name,&peer)==SQLITE_OK);
    execute(db,"PRAGMA journal_mode=WAL; CREATE TABLE step_error_t(id INTEGER PRIMARY KEY,v); INSERT INTO step_error_t VALUES(1,10)");
    sqlite3_stmt *s=prepare(db,"INSERT INTO step_error_t VALUES(?1,?2)");
    assert(sqlite3_bind_int(s,1,1)==SQLITE_OK && sqlite3_bind_int(s,2,20)==SQLITE_OK);
    observe("constraint_initial_step",sqlite3_step(s),SQLITE_CONSTRAINT);
    observe("constraint_repeated_step",sqlite3_step(s),SQLITE_CONSTRAINT);
    observe("constraint_repeated_finalize",sqlite3_finalize(s),SQLITE_CONSTRAINT);
    s=prepare(db,"INSERT INTO step_error_t VALUES(?1,?2)");assert(sqlite3_bind_int(s,1,1)==SQLITE_OK && sqlite3_bind_int(s,2,20)==SQLITE_OK);
    observe("constraint_retry_initial",sqlite3_step(s),SQLITE_CONSTRAINT);
    execute(db,"DELETE FROM step_error_t WHERE id=1");
    observe("constraint_retry_after_cause_removed",sqlite3_step(s),SQLITE_DONE);
    observe("constraint_retry_bindings_retained",scalar(db,"SELECT v FROM step_error_t WHERE id=1"),20);
    observe("constraint_retry_finalize",sqlite3_finalize(s),SQLITE_OK);
    execute(db,"INSERT OR REPLACE INTO step_error_t VALUES(1,20)");
    assert(sqlite3_create_function_v2(db,"fail_first",0,SQLITE_UTF8,NULL,fail_first,NULL,NULL,NULL)==SQLITE_OK);
    calls=0;s=prepare(db,"SELECT fail_first()");observe("callback_initial_error",sqlite3_step(s),SQLITE_ERROR);
    int rc=sqlite3_step(s);observe("callback_explicit_restart",rc,SQLITE_ROW);
    observe("callback_restart_value",rc==SQLITE_ROW?sqlite3_column_int(s,0):-999,42);
    observe("callback_restart_calls",calls,2);
    observe("callback_restart_finalize",sqlite3_finalize(s),SQLITE_OK);
    assert(sqlite3_create_function_v2(db,"interrupt_first",0,SQLITE_UTF8,NULL,interrupt_first,NULL,NULL,NULL)==SQLITE_OK);
    calls=0;s=prepare(db,"SELECT interrupt_first() UNION ALL SELECT 9");
    rc=sqlite3_step(s); if(rc==SQLITE_ROW)rc=sqlite3_step(s);
    observe("interrupted_execution",rc,SQLITE_INTERRUPT);
    rc=sqlite3_step(s);observe("interrupt_explicit_restart",rc,SQLITE_ROW);
    observe("interrupt_restart_value",rc==SQLITE_ROW?sqlite3_column_int(s,0):-999,42);
    observe("interrupt_restart_calls",calls,2);
    observe("interrupt_restart_finalize",sqlite3_finalize(s),SQLITE_OK);
    execute(db,"BEGIN IMMEDIATE");s=prepare(peer,"UPDATE step_error_t SET v=v+1");
    observe("busy_initial_step",sqlite3_step(s),SQLITE_BUSY);
    observe("busy_repeated_step",sqlite3_step(s),SQLITE_BUSY);
    execute(db,"ROLLBACK");observe("busy_explicit_retry",sqlite3_step(s),SQLITE_DONE);
    observe("busy_retry_changes_once",scalar(db,"SELECT v FROM step_error_t"),21);
    observe("busy_retry_finalize",sqlite3_finalize(s),SQLITE_OK);
    observe("close_peer",sqlite3_close(peer),SQLITE_OK);observe("close_database",sqlite3_close(db),SQLITE_OK);
    return failures?1:0;
}
