/* Compile SQLite's Tcl binding against exactly one SQLite API provider. */
#include <sqlite3.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>

#ifdef MAKO_MODEL
extern int mako_fixture_model_register(const char *, const uint8_t *);
extern int mako_fixture_model_close(void);

/* Missing C APIs must stop the test, even if its Tcl code catches errors. */
static _Noreturn void unavailable(const char *name) {
    fprintf(stderr, "unsupported Tcl binding call: %s\n", name);
    exit(77);
}
#define sqlite3_commit_hook(...) unavailable("sqlite3_commit_hook")
#define sqlite3_update_hook(...) unavailable("sqlite3_update_hook")
#define sqlite3_rollback_hook(...) unavailable("sqlite3_rollback_hook")
#define sqlite3_wal_hook(...) unavailable("sqlite3_wal_hook")
#define sqlite3_trace(...) unavailable("sqlite3_trace")
#define sqlite3_profile(...) unavailable("sqlite3_profile")
#define sqlite3_file_control(...) unavailable("sqlite3_file_control")
#define sqlite3_enable_load_extension(...) unavailable("sqlite3_enable_load_extension")
#define sqlite3_sourceid() (unavailable("sqlite3_sourceid"), "")
#endif

#include "tclsqlite.c"
#include "test_helpers.inc"

#ifdef MAKO_MODEL
static int catalog(void *data, Tcl_Interp *interp, int argc, Tcl_Obj *const *argv) {
    static uint64_t next;
    uint8_t id[16] = {0x74};
    if (argc != 1) return TCL_ERROR;
    ++next;
    memcpy(id + 1, &next, sizeof(next));
    Tcl_Obj *name = Tcl_ObjPrintf("tcl-%lld", (long long)next);
    Tcl_SetObjResult(interp, name);
    if (mako_fixture_model_register(Tcl_GetString(name), id) != SQLITE_OK)
        unavailable("model registration");
    return TCL_OK;
}

static int finish(void *data, Tcl_Interp *interp, int argc, Tcl_Obj *const *argv) {
    if (argc != 1) return TCL_ERROR;
    if (mako_fixture_model_close() != SQLITE_OK) unavailable("model contract");
    return TCL_OK;
}
#endif

static int connection_info(void *data, Tcl_Interp *interp, int argc, Tcl_Obj *const *argv) {
    Tcl_CmdInfo info;
    if (argc != 2 || !Tcl_GetCommandInfo(interp, Tcl_GetString(argv[1]), &info)
            || info.deleteProc != DbDeleteCmd) {
        Tcl_SetResult(interp, "expected a database handle", TCL_STATIC);
        return TCL_ERROR;
    }
    SqliteDb *db = info.deleteData;
    if (data) {
        int rc = !strcmp(data, "extended") ? sqlite3_extended_errcode(db->db)
                                          : sqlite3_errcode(db->db);
        Tcl_SetObjResult(interp, Tcl_NewStringObj(sqlite3ErrName(rc), -1));
        return TCL_OK;
    }
    char ptr[48];
    snprintf(ptr, sizeof(ptr), "%p", (void *)db->db);
    Tcl_SetObjResult(interp, Tcl_NewStringObj(ptr, -1));
    return TCL_OK;
}

int Regression_Init(Tcl_Interp *interp) {
    if (Sqlite3_Init(interp) != TCL_OK) return TCL_ERROR;
    Tcl_CreateObjCommand(interp, "fpnum_compare", fpnum_compare, NULL, NULL);
    Tcl_CreateObjCommand(interp, "sqlite3_connection_pointer", connection_info, NULL, NULL);
    Tcl_CreateObjCommand(interp, "sqlite3_extended_errcode", connection_info, "extended", NULL);
    Tcl_CreateObjCommand(interp, "sqlite3_errcode", connection_info, "primary", NULL);
#ifdef MAKO_MODEL
    Tcl_CreateObjCommand(interp, "mako_catalog", catalog, NULL, NULL);
    Tcl_CreateObjCommand(interp, "mako_finish", finish, NULL, NULL);
#endif
    return TCL_OK;
}
