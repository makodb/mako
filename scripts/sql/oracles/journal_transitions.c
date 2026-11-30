#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

static int code(sqlite3 *db, const char *sql) {
    return sqlite3_exec(db, sql, 0, 0, 0);
}
static void run(sqlite3 *db, const char *sql) {
    int rc = code(db, sql);
    if (rc) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}
static sqlite3_stmt *row(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = 0;
    assert(sqlite3_prepare_v2(db, sql, -1, &s, 0) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_ROW);
    return s;
}
static void mode(sqlite3 *db, const char *sql, const char *expected) {
    sqlite3_stmt *s = row(db, sql);
    assert(strcmp((const char *)sqlite3_column_text(s, 0), expected) == 0);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
}
static void value(sqlite3 *db, const char *sql, int expected) {
    sqlite3_stmt *s = row(db, sql);
    assert(sqlite3_column_int(s, 0) == expected);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
}
static sqlite3 *open_db(const char *base, unsigned serial, int wal) {
    char *path = sqlite3_mprintf("%s-%u", base, serial);
    assert(path);
    sqlite3 *db = 0;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    sqlite3_free(path);
    sqlite3_extended_result_codes(db, 1);
    mode(db, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE", wal ? "wal" : "delete");
    run(db, "CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)");
    return db;
}
static sqlite3 *peer(sqlite3 *a) {
    sqlite3 *b = 0;
    assert(sqlite3_open(sqlite3_db_filename(a, "main"), &b) == SQLITE_OK);
    sqlite3_extended_result_codes(b, 1);
    return b;
}
static unsigned prepare_and_joined_cursors(const char *base, unsigned serial) {
    unsigned start = serial;
    const char *sql[] = {"PRAGMA journal_mode", "SELECT 1", "SELECT * FROM t", "SELECT 1", "SELECT * FROM t"};
    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned i = 0; i < 5; ++i) {
            sqlite3 *a = open_db(base, serial++, wal);
            mode(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL", wal ? "delete" : "wal");
            sqlite3_stmt *s = 0;
            assert(sqlite3_prepare_v2(a, sql[i], -1, &s, 0) == SQLITE_OK);
            if (i >= 3) assert(sqlite3_step(s) == SQLITE_ROW);
            assert(sqlite3_txn_state(a, "main") == (i == 4 ? SQLITE_TXN_READ : SQLITE_TXN_NONE));
            sqlite3 *b = peer(a);
            const char *change = wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE";
            assert(code(b, change) == (i == 4 ? SQLITE_BUSY : SQLITE_OK));
            assert(sqlite3_finalize(s) == SQLITE_OK);
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            if (i == 4) {
                // Only the table read after entering WAL leaves idle membership.
                assert(code(b, change) == (wal ? SQLITE_OK : SQLITE_BUSY));
            }
            assert(sqlite3_close(a) == SQLITE_OK);
            mode(b, change, wal ? "wal" : "delete");
            assert(sqlite3_close(b) == SQLITE_OK);
        }
        sqlite3 *a = open_db(base, serial++, wal);
        sqlite3_stmt *transition = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
        sqlite3_stmt *reader = row(a, "SELECT * FROM t");
        assert(sqlite3_finalize(transition) == SQLITE_OK);
        assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ);
        sqlite3 *b = peer(a);
        const char *change = wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE";
        assert(code(b, change) == SQLITE_BUSY);
        assert(sqlite3_finalize(reader) == SQLITE_OK);
        // A reader joined to the header transition never engages WAL membership.
        mode(b, change, wal ? "wal" : "delete");
        assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    }
    assert(serial == start + 12);
    puts("PASS preparation and joined cursors distinguish WAL membership");
    return serial;
}

static unsigned cache_guards_and_variants(const char *base, unsigned serial) {
    unsigned start = serial;
    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned active = 0; active < 4; ++active) {
            sqlite3 *a = open_db(base, serial++, wal);
            sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            run(a, "BEGIN; ROLLBACK");
            assert(sqlite3_finalize(s) == SQLITE_OK);
            sqlite3_stmt *live = 0;
            if (active == 1) run(a, "BEGIN");
            if (active == 2) live = row(a, "SELECT 1");
            if (active == 3) live = row(a, "PRAGMA journal_mode");
            int rc = code(a, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
            int guarded = active == 1 || active == 3;
            assert(rc == (guarded ? SQLITE_ERROR : SQLITE_OK));
            if (guarded) assert(strcmp(sqlite3_errmsg(a), wal ? "cannot change into wal mode from within a transaction" : "cannot change out of wal mode from within a transaction") == 0);
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            assert(sqlite3_get_autocommit(a) == (active != 1));
            if (live) assert(sqlite3_finalize(live) == SQLITE_OK);
            if (!sqlite3_get_autocommit(a)) run(a, "ROLLBACK");
            assert(sqlite3_close(a) == SQLITE_OK);
        }
    }
    const char *names[] = {"delete", "truncate", "persist", "memory"};
    for (unsigned variant = 0; variant < 4; ++variant) {
        sqlite3 *a = open_db(base, serial++, 0);
        char *sql = sqlite3_mprintf("PRAGMA journal_mode=%s", names[variant]);
        mode(a, sql, names[variant]);sqlite3_free(sql);
        sqlite3_stmt *s = row(a, "PRAGMA journal_mode=WAL");
        run(a, "BEGIN; ROLLBACK");
        assert(sqlite3_finalize(s) == SQLITE_OK);
        mode(a, "PRAGMA journal_mode", "wal");
        value(a, "SELECT sum(v) FROM t", 11);
        s = row(a, "PRAGMA journal_mode");
        assert(strcmp((const char *)sqlite3_column_text(s, 0), "delete") == 0);
        assert(sqlite3_finalize(s) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    }
    assert(serial == start + 12);
    puts("PASS cached policy guards and rollback variant refresh after undo");
    return serial;
}

static unsigned joined_readers_write_without_wal_membership(const char *base, unsigned serial) {
    unsigned start = serial;
    for (int wal = 0; wal < 2; ++wal) {
        for (int other_reader = 0; other_reader < 2; ++other_reader) {
            sqlite3 *a = open_db(base, serial++, wal);
            sqlite3_stmt *transition = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            sqlite3_stmt *reader = row(a, "SELECT * FROM t");
            assert(sqlite3_finalize(transition) == SQLITE_OK);
            sqlite3 *b = peer(a);
            sqlite3_stmt *foreign = other_reader ? row(b, "SELECT * FROM t") : 0;
            int rc = code(a, "INSERT INTO t VALUES(2)");
            assert(rc == (other_reader ? SQLITE_BUSY : SQLITE_OK));
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ && sqlite3_get_autocommit(a));
            if (foreign) assert(sqlite3_finalize(foreign) == SQLITE_OK);
            assert(sqlite3_finalize(reader) == SQLITE_OK);
            rc = code(b, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
            assert(rc == SQLITE_OK);
            value(b, "SELECT sum(v) FROM t", other_reader ? 11 : 13);
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    assert(serial == start + 4);
    puts("PASS writes through joined readers retain rollback concurrency without WAL membership");
    return serial;
}

static unsigned header_rows_and_schema(const char *base, unsigned serial) {
    for (unsigned finish=0;finish<3;++finish) {
        sqlite3 *a=open_db(base,serial++,1);
        sqlite3_stmt *s=row(a,"PRAGMA journal_mode=DELETE");
        run(a,"INSERT INTO t VALUES(2); CREATE TABLE marker(v); INSERT INTO marker VALUES(7)");
        if (finish==0) assert(sqlite3_step(s)==SQLITE_DONE);
        if (finish==1) run(a,"BEGIN; ROLLBACK");
        if (finish==2) {sqlite3_interrupt(a);assert(sqlite3_step(s)==SQLITE_INTERRUPT);assert(sqlite3_reset(s)==SQLITE_INTERRUPT);}
        assert(sqlite3_finalize(s)==SQLITE_OK);
        sqlite3 *b=peer(a);
        mode(b,"PRAGMA journal_mode",finish?"wal":"delete");
        value(b,"SELECT sum(v) FROM t",finish?11:13);
        value(b,"SELECT count(*) FROM sqlite_schema WHERE name='marker'",finish?0:1);
        if (!finish) value(b,"SELECT v FROM marker",7);
        assert(sqlite3_close(b)==SQLITE_OK && sqlite3_close(a)==SQLITE_OK);
    }
    puts("PASS header, rows and schema share commit and undo");
    return serial;
}

int main(int argc, char **argv) {
    assert(argc == 2 && sqlite3_libversion_number() == 3050004);
    unsigned serial = 0;
    const char *accesses[] = {"", "PRAGMA journal_mode", "SELECT 1", "SELECT * FROM t", "prepare", "BEGIN; SELECT * FROM t"};
    for (int wal = 0; wal < 2; ++wal) {
        const char *change = wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL";
        const char *after = wal ? "delete" : "wal";
        for (unsigned i = 0; i < sizeof(accesses)/sizeof(*accesses); ++i) {
            sqlite3 *a = open_db(argv[1], serial++, wal), *b = peer(a);
            sqlite3_stmt *s = 0;
            if (i == 4) assert(sqlite3_prepare_v2(b, "SELECT * FROM t", -1, &s, 0) == SQLITE_OK);
            else if (accesses[i][0]) run(b, accesses[i]);
            int blocked = (wal && i != 0) || i == 5;
            if (blocked) assert(code(a, change) == SQLITE_BUSY);
            else mode(a, change, after);
            assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            // Refused changes leave no Pending gate against other readers.
            sqlite3 *c = peer(a);
            value(c, "SELECT sum(v) FROM t", 11);
            assert(sqlite3_close(c) == SQLITE_OK);
            if (s) assert(sqlite3_finalize(s) == SQLITE_OK);
            if (!sqlite3_get_autocommit(b)) run(b, "ROLLBACK");
            assert(sqlite3_close(b) == SQLITE_OK);
            mode(a, change, after);
            b = peer(a); mode(b, "PRAGMA journal_mode", after);
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS idle WAL peers block leaving WAL; idle rollback peers permit entering WAL");

    sqlite3 *a = open_db(argv[1], serial++, 0), *b = peer(a);
    value(b, "SELECT count(*) FROM t", 2);
    mode(a, "PRAGMA journal_mode=WAL", "wal");
    mode(b, "PRAGMA journal_mode", "delete");
    value(b, "SELECT count(*) FROM t", 2);
    mode(b, "PRAGMA journal_mode", "wal");
    assert(code(a, "PRAGMA journal_mode=DELETE") == SQLITE_BUSY);
    assert(sqlite3_close(b) == SQLITE_OK);
    mode(a, "PRAGMA journal_mode=DELETE", "delete");
    assert(sqlite3_close(a) == SQLITE_OK);
    puts("PASS idle rollback connection refreshes its cached policy on storage access");

    const char *states[] = {"", "BEGIN", "BEGIN; SELECT * FROM t", "BEGIN IMMEDIATE", "BEGIN IMMEDIATE; UPDATE t SET v=2", "SAVEPOINT s; SELECT * FROM t", "read", "returning", "prepared", "literal", "unchanged_returning", "journal", "modified_journal"};
    for (int wal = 0; wal < 2; ++wal) {
        const char *change = wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL";
        const char *before = wal ? "wal" : "delete", *after = wal ? "delete" : "wal";
        for (unsigned i = 0; i < sizeof(states)/sizeof(*states); ++i) {
            a = open_db(argv[1], serial++, wal);
            sqlite3_stmt *s = 0;
            if (i >= 6) {
                const char *sql = i == 7 ? "UPDATE t SET v=2 RETURNING v" : i == 9 ? "SELECT 1" : i == 10 ? "UPDATE t SET v=v RETURNING v" : i >= 11 ? "PRAGMA journal_mode" : "SELECT * FROM t";
                assert(sqlite3_prepare_v2(a, sql, -1, &s, 0) == SQLITE_OK);
                if (i != 8) assert(sqlite3_step(s) == SQLITE_ROW);
                if (i == 12) run(a, "INSERT INTO t VALUES(2)");
            } else if (states[i][0]) run(a, states[i]);
            int autocommit = sqlite3_get_autocommit(a), txn = sqlite3_txn_state(a, "main");
            int modified = i == 4 || i == 7 || i == 12;
            int allowed = i == 0 || i == 8 || i == 9;
            if (modified || allowed) mode(a, change, modified ? before : after);
            else {
                assert(code(a, change) == SQLITE_ERROR);
                assert(strcmp(sqlite3_errmsg(a), wal ? "cannot change out of wal mode from within a transaction" : "cannot change into wal mode from within a transaction") == 0);
            }
            assert(sqlite3_get_autocommit(a) == autocommit && sqlite3_txn_state(a, "main") == txn);
            mode(a, "PRAGMA journal_mode", allowed ? after : before);
            if (s) assert(sqlite3_finalize(s) == SQLITE_OK);
            if (!sqlite3_get_autocommit(a)) run(a, "ROLLBACK");
            value(a, "SELECT sum(v) FROM t", i == 7 ? 4 : i == 12 ? 13 : 11);
            mode(a, change, after);
            assert(sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS active transaction refusal, modified-write precedence and literal cursor exception");

    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned finish = 0; finish < 3; ++finish) {
            a = open_db(argv[1], serial++, wal);
            sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            const char *after = wal ? "delete" : "wal";
            assert(strcmp((const char *)sqlite3_column_text(s, 0), after) == 0);
            assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
            b = peer(a);
            assert(code(b, "PRAGMA journal_mode") == SQLITE_BUSY);
            assert(code(b, "SELECT * FROM t") == SQLITE_BUSY);
            mode(a, "PRAGMA journal_mode", after);
            run(a, "INSERT INTO t VALUES(2)");
            assert(code(b, "SELECT * FROM t") == SQLITE_BUSY);
            if (finish == 0) assert(sqlite3_step(s) == SQLITE_DONE);
            if (finish == 1) assert(sqlite3_reset(s) == SQLITE_OK);
            assert(sqlite3_finalize(s) == SQLITE_OK);
            assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            mode(b, "PRAGMA journal_mode", after);
            value(b, "SELECT sum(v) FROM t", 13);
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS mode row retains exclusive transaction and later writes until Done, reset or finalize");


    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned undo = 0; undo < 3; ++undo) {
            a = open_db(argv[1], serial++, wal);
            const char *before = wal ? "wal" : "delete", *after = wal ? "delete" : "wal";
            sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            run(a, "INSERT INTO t VALUES(2)");
            if (undo == 0) {
                sqlite3_interrupt(a);
                assert(sqlite3_step(s) == SQLITE_INTERRUPT);
            } else {
                run(a, "BEGIN; ROLLBACK");
                if (undo == 1) assert(sqlite3_step(s) == SQLITE_DONE);
            }
            assert(sqlite3_finalize(s) == (undo == 0 ? SQLITE_INTERRUPT : SQLITE_OK));
            assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            mode(a, "PRAGMA journal_mode", after);
            b = peer(a); mode(b, "PRAGMA journal_mode", before);
            value(b, "SELECT sum(v) FROM t", 11);
            assert(sqlite3_close(b) == SQLITE_OK);
            // The setting's cache survives undo; the next storage access
            // refreshes it from the restored durable header.
            value(a, "SELECT sum(v) FROM t", 11);
            mode(a, "PRAGMA journal_mode", before);
            assert(sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS undo restores the durable policy and rows but refreshes the local mode only on storage access");

    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned finish = 0; finish < 3; ++finish) {
            for (unsigned writes = 0; writes < 2; ++writes) {
                a = open_db(argv[1], serial++, wal);
                sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
                if (writes) run(a, "INSERT INTO t VALUES(2)");
                if (finish == 0) assert(sqlite3_step(s) == SQLITE_DONE);
                else if (finish == 1) run(a, "BEGIN; ROLLBACK");
                else { sqlite3_interrupt(a); assert(sqlite3_step(s) == SQLITE_INTERRUPT); }
                assert(sqlite3_finalize(s) == (finish == 2 ? SQLITE_INTERRUPT : SQLITE_OK));
                mode(a, "PRAGMA journal_mode", wal ? "delete" : "wal");
                b = peer(a);
                int global_wal = finish == 0 ? !wal : wal;
                mode(b, "PRAGMA journal_mode", global_wal ? "wal" : "delete");
                mode(b, global_wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL", global_wal ? "delete" : "wal");
                if (!global_wal) mode(b, "PRAGMA journal_mode=DELETE", "delete");
                // A completed transition alone leaves no engaged WAL handle
                // on a, even when it changed the header to WAL successfully.
                value(b, "SELECT count(*) FROM t", finish == 0 && writes ? 3 : 2);
                assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
            }
        }
    }
    puts("PASS a transition leaves WAL membership disengaged until later storage access");
    for (int wal = 0; wal < 2; ++wal) {
        for (int same = 0; same < 2; ++same) {
            a = open_db(argv[1], serial++, wal);
            sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            run(a, "BEGIN; ROLLBACK");
            assert(sqlite3_finalize(s) == SQLITE_OK);
            int requested_wal = wal ^ same;
            s = row(a, requested_wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
            assert(strcmp((const char *)sqlite3_column_text(s, 0), requested_wal ? "wal" : "delete") == 0);
            assert(sqlite3_get_autocommit(a));
            // Repeating the cached mode does not repair the rolled-back header.
            // Changing back to the already durable mode opens only a read.
            assert(sqlite3_txn_state(a, "main") == (same ? SQLITE_TXN_NONE : SQLITE_TXN_READ));
            assert(sqlite3_finalize(s) == SQLITE_OK);
            b = peer(a);
            int rc = code(b, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
            // The read-only return to an already-WAL header engages membership.
            assert(rc == (wal && !same ? SQLITE_BUSY : SQLITE_OK));
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS cached and durable mode disagreement distinguishes no transaction, read and write transitions");

    a = open_db(argv[1], serial++, 1); b = peer(a);
    mode(b, "PRAGMA journal_mode", "wal");
    assert(code(a, "PRAGMA journal_mode=DELETE") == SQLITE_BUSY);
    assert(sqlite3_close(b) == SQLITE_OK);
    b = peer(a);
    assert(code(b, "PRAGMA journal_mode=DELETE") == SQLITE_BUSY);
    assert(sqlite3_close(a) == SQLITE_OK);
    mode(b, "PRAGMA journal_mode=DELETE", "delete");
    assert(sqlite3_close(b) == SQLITE_OK);
    puts("PASS a refused leave-WAL request preserves its original connection membership");
    assert(serial == 68);
    serial = prepare_and_joined_cursors(argv[1], serial);
    serial = cache_guards_and_variants(argv[1], serial);
    assert(serial == 92);
    serial = joined_readers_write_without_wal_membership(argv[1], serial);
    assert(serial == 96);
    serial = header_rows_and_schema(argv[1], serial);
    assert(serial == 99);
    return 0;
}
