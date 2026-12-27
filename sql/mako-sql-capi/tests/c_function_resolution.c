#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef struct { int calls; int result; } Payload;
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv;
    Payload *p = sqlite3_user_data(ctx);
    p->calls++;
    if (p->result == -9999) sqlite3_result_null(ctx);
    else sqlite3_result_int(ctx, p->result);
}
/* Expected observations come from the pinned SQLite 3.50.4 reference. */
typedef struct { const char *name; int value; } Expected;
static const Expected expected[] = {
    {"resolution.override.abs.before.prepare", 0},
    {"resolution.override.abs.before.terminal", 101},
    {"resolution.override.abs.before.rows", 1},
    {"resolution.override.abs.before.value", 5},
    {"resolution.override.abs.before.calls", 0},
    {"resolution.override.install.ABS.1", 0},
    {"resolution.override.abs.after.prepare", 0},
    {"resolution.override.abs.after.terminal", 101},
    {"resolution.override.abs.after.rows", 3},
    {"resolution.override.abs.after.value", 123},
    {"resolution.override.abs.after.calls", 3},
    {"resolution.override.install.abs.2", 0},
    {"resolution.override.abs.two.prepare", 0},
    {"resolution.override.abs.two.terminal", 101},
    {"resolution.override.abs.two.rows", 1},
    {"resolution.override.abs.two.value", 456},
    {"resolution.override.abs.two.calls", 1},
    {"resolution.override.abs.remove", 0},
    {"resolution.override.abs.removed.prepare", 1},
    {"resolution.override.abs.removed.terminal", 1},
    {"resolution.override.abs.removed.rows", 0},
    {"resolution.override.abs.removed.value", -999},
    {"resolution.override.abs.removed.calls", 0},
    {"resolution.override.install.coalesce.-1", 0},
    {"resolution.override.coalesce.override.prepare", 0},
    {"resolution.override.coalesce.override.terminal", 101},
    {"resolution.override.coalesce.override.rows", 1},
    {"resolution.override.coalesce.override.value", 123},
    {"resolution.override.coalesce.override.calls", 1},
    {"resolution.override.install.length.-1", 0},
    {"resolution.override.length.variadic.prepare", 0},
    {"resolution.override.length.variadic.terminal", 101},
    {"resolution.override.length.variadic.rows", 1},
    {"resolution.override.length.variadic.value", 456},
    {"resolution.override.length.variadic.calls", 1},
    {"resolution.override.length.two.prepare", 0},
    {"resolution.override.length.two.terminal", 101},
    {"resolution.override.length.two.rows", 1},
    {"resolution.override.length.two.value", 456},
    {"resolution.override.length.two.calls", 1},
    {"resolution.override.length.remove_variadic", 0},
    {"resolution.override.length.removed_variadic.prepare", 1},
    {"resolution.override.length.removed_variadic.terminal", 1},
    {"resolution.override.length.removed_variadic.rows", 0},
    {"resolution.override.length.removed_variadic.value", -999},
    {"resolution.override.length.removed_variadic.calls", 0},
    {"resolution.override.install.count.0", 0},
    {"resolution.override.install.count.1", 0},
    {"resolution.override.count.star.prepare", 0},
    {"resolution.override.count.star.terminal", 101},
    {"resolution.override.count.star.rows", 3},
    {"resolution.override.count.star.value", 123},
    {"resolution.override.count.star.calls", 3},
    {"resolution.override.count.one.prepare", 0},
    {"resolution.override.count.one.terminal", 101},
    {"resolution.override.count.one.rows", 3},
    {"resolution.override.count.one.value", 123},
    {"resolution.override.count.one.calls", 3},
    {"resolution.override.install.sum.1", 0},
    {"resolution.override.sum.scalar.prepare", 0},
    {"resolution.override.sum.scalar.terminal", 101},
    {"resolution.override.sum.scalar.rows", 3},
    {"resolution.override.sum.scalar.value", 456},
    {"resolution.override.sum.scalar.calls", 3},
    {"resolution.override.sum.grouped.prepare", 0},
    {"resolution.override.sum.grouped.terminal", 101},
    {"resolution.override.sum.grouped.rows", 3},
    {"resolution.override.sum.grouped.value", 456},
    {"resolution.override.sum.grouped.calls", 3},
    {"resolution.override.install.min.1", 0},
    {"resolution.override.min.scalar.prepare", 0},
    {"resolution.override.min.scalar.terminal", 101},
    {"resolution.override.min.scalar.rows", 3},
    {"resolution.override.min.scalar.value", 123},
    {"resolution.override.min.scalar.calls", 3},
    {"resolution.override.install.row_number.0", 0},
    {"resolution.override.row_number.scalar.prepare", 0},
    {"resolution.override.row_number.scalar.terminal", 101},
    {"resolution.override.row_number.scalar.rows", 3},
    {"resolution.override.row_number.scalar.value", 456},
    {"resolution.override.row_number.scalar.calls", 3},
    {"resolution.override.row_number.window.prepare", 1},
    {"resolution.override.row_number.window.terminal", 1},
    {"resolution.override.row_number.window.rows", 0},
    {"resolution.override.row_number.window.value", -999},
    {"resolution.override.row_number.window.calls", 0},
    {"resolution.override.install.like.2", 0},
    {"resolution.override.like.call.prepare", 0},
    {"resolution.override.like.call.terminal", 101},
    {"resolution.override.like.call.rows", 1},
    {"resolution.override.like.call.value", 123},
    {"resolution.override.like.call.calls", 1},
    {"resolution.override.like.operator.prepare", 0},
    {"resolution.override.like.operator.terminal", 101},
    {"resolution.override.like.operator.rows", 1},
    {"resolution.override.like.operator.value", 123},
    {"resolution.override.like.operator.calls", 1},
    {"resolution.override.like.where.prepare", 0},
    {"resolution.override.like.where.terminal", 101},
    {"resolution.override.like.where.rows", 3},
    {"resolution.override.like.where.value", 3},
    {"resolution.override.like.where.calls", 3},
    {"resolution.override.like.constant_rows.prepare", 0},
    {"resolution.override.like.constant_rows.terminal", 101},
    {"resolution.override.like.constant_rows.rows", 3},
    {"resolution.override.like.constant_rows.value", 123},
    {"resolution.override.like.constant_rows.calls", 3},
    {"resolution.override.install.glob.2", 0},
    {"resolution.override.glob.null_result.prepare", 0},
    {"resolution.override.glob.null_result.terminal", 101},
    {"resolution.override.glob.null_result.rows", 3},
    {"resolution.override.glob.null_result.value", 1},
    {"resolution.override.glob.null_result.calls", 3},
    {"resolution.override.glob.null_where.prepare", 0},
    {"resolution.override.glob.null_where.terminal", 101},
    {"resolution.override.glob.null_where.rows", 3},
    {"resolution.override.glob.null_where.value", 3},
    {"resolution.override.glob.null_where.calls", 3},
    {"resolution.override.install.ifnull.2", 0},
    {"resolution.override.ifnull.override.prepare", 0},
    {"resolution.override.ifnull.override.terminal", 101},
    {"resolution.override.ifnull.override.rows", 1},
    {"resolution.override.ifnull.override.value", 456},
    {"resolution.override.ifnull.override.calls", 1},
    {"resolution.override.install.upper.1", 0},
    {"resolution.override.upper.retained.step", 100},
    {"resolution.override.upper.retained.value", 123},
    {"resolution.override.close", 0},
    {"resolution.active.install.abs.1", 5},
    {"resolution.active.install.abs.2", 0},
    {"resolution.active.active.upper.remove", 5},
    {"resolution.active.install.coalesce.-1", 0},
    {"resolution.active.install.coalesce.2", 0},
    {"resolution.active.install.length.-1", 0},
    {"resolution.active.active.abs_two.remove", 5},
    {"resolution.active.active.abs.preserved.prepare", 0},
    {"resolution.active.active.abs.preserved.terminal", 101},
    {"resolution.active.active.abs.preserved.rows", 1},
    {"resolution.active.active.abs.preserved.value", 5},
    {"resolution.active.active.abs.preserved.calls", 0},
    {"resolution.active.active.upper.preserved.prepare", 0},
    {"resolution.active.active.upper.preserved.terminal", 101},
    {"resolution.active.active.upper.preserved.rows", 1},
    {"resolution.active.active.upper.preserved.value", 1},
    {"resolution.active.active.upper.preserved.calls", 0},
    {"resolution.active.active.coalesce.new_arity.prepare", 0},
    {"resolution.active.active.coalesce.new_arity.terminal", 101},
    {"resolution.active.active.coalesce.new_arity.rows", 1},
    {"resolution.active.active.coalesce.new_arity.value", 123},
    {"resolution.active.active.coalesce.new_arity.calls", 1},
    {"resolution.active.active.length.new_arity.prepare", 0},
    {"resolution.active.active.length.new_arity.terminal", 101},
    {"resolution.active.active.length.new_arity.rows", 1},
    {"resolution.active.active.length.new_arity.value", 456},
    {"resolution.active.active.length.new_arity.calls", 1},
    {"resolution.active.deleted.abs", 0},
    {"resolution.active.install.ABS.1", 0},
    {"resolution.active.deleted.reinstalled.prepare", 0},
    {"resolution.active.deleted.reinstalled.terminal", 101},
    {"resolution.active.deleted.reinstalled.rows", 1},
    {"resolution.active.deleted.reinstalled.value", 123},
    {"resolution.active.deleted.reinstalled.calls", 1},
    {"resolution.active.install.probe.-1", 0},
    {"resolution.active.missing.exact.remove", 0},
    {"resolution.active.missing.exact.keeps_variadic.prepare", 0},
    {"resolution.active.missing.exact.keeps_variadic.terminal", 101},
    {"resolution.active.missing.exact.keeps_variadic.rows", 1},
    {"resolution.active.missing.exact.keeps_variadic.value", 456},
    {"resolution.active.missing.exact.keeps_variadic.calls", 1},
    {"resolution.active.missing.builtin_arity.remove", 0},
    {"resolution.active.missing.builtin_arity.keeps_builtin.prepare", 0},
    {"resolution.active.missing.builtin_arity.keeps_builtin.terminal", 101},
    {"resolution.active.missing.builtin_arity.keeps_builtin.rows", 1},
    {"resolution.active.missing.builtin_arity.keeps_builtin.value", 1},
    {"resolution.active.missing.builtin_arity.keeps_builtin.calls", 0},
    {"resolution.active.close", 0},
    {"resolution.active_shapes.install.abs.-1", 0},
    {"resolution.active_shapes.install.abs.0", 0},
    {"resolution.active_shapes.install.abs.1", 5},
    {"resolution.active_shapes.install.abs.2", 0},
    {"resolution.active_shapes.install.abs.3", 0},
    {"resolution.active_shapes.install.abs.4", 0},
    {"resolution.active_shapes.install.coalesce.-1", 0},
    {"resolution.active_shapes.install.coalesce.0", 0},
    {"resolution.active_shapes.install.coalesce.1", 0},
    {"resolution.active_shapes.install.coalesce.2", 0},
    {"resolution.active_shapes.install.coalesce.3", 0},
    {"resolution.active_shapes.install.coalesce.4", 0},
    {"resolution.active_shapes.install.iif.-1", 0},
    {"resolution.active_shapes.install.iif.0", 0},
    {"resolution.active_shapes.install.iif.1", 0},
    {"resolution.active_shapes.install.iif.2", 0},
    {"resolution.active_shapes.install.iif.3", 0},
    {"resolution.active_shapes.install.iif.4", 0},
    {"resolution.active_shapes.install.if.-1", 0},
    {"resolution.active_shapes.install.if.0", 0},
    {"resolution.active_shapes.install.if.1", 0},
    {"resolution.active_shapes.install.if.2", 0},
    {"resolution.active_shapes.install.if.3", 0},
    {"resolution.active_shapes.install.if.4", 0},
    {"resolution.active_shapes.install.concat.-1", 0},
    {"resolution.active_shapes.install.concat.0", 0},
    {"resolution.active_shapes.install.concat.1", 0},
    {"resolution.active_shapes.install.concat.2", 0},
    {"resolution.active_shapes.install.concat.3", 0},
    {"resolution.active_shapes.install.concat.4", 0},
    {"resolution.active_shapes.install.concat_ws.-1", 0},
    {"resolution.active_shapes.install.concat_ws.0", 0},
    {"resolution.active_shapes.install.concat_ws.1", 0},
    {"resolution.active_shapes.install.concat_ws.2", 0},
    {"resolution.active_shapes.install.concat_ws.3", 0},
    {"resolution.active_shapes.install.concat_ws.4", 0},
    {"resolution.active_shapes.install.min.-1", 0},
    {"resolution.active_shapes.install.min.0", 0},
    {"resolution.active_shapes.install.min.1", 5},
    {"resolution.active_shapes.install.min.2", 0},
    {"resolution.active_shapes.install.min.3", 0},
    {"resolution.active_shapes.install.min.4", 0},
    {"resolution.active_shapes.install.max.-1", 0},
    {"resolution.active_shapes.install.max.0", 0},
    {"resolution.active_shapes.install.max.1", 5},
    {"resolution.active_shapes.install.max.2", 0},
    {"resolution.active_shapes.install.max.3", 0},
    {"resolution.active_shapes.install.max.4", 0},
    {"resolution.active_shapes.install.printf.-1", 5},
    {"resolution.active_shapes.install.printf.0", 0},
    {"resolution.active_shapes.install.printf.1", 0},
    {"resolution.active_shapes.install.printf.2", 0},
    {"resolution.active_shapes.install.printf.3", 0},
    {"resolution.active_shapes.install.printf.4", 0},
    {"resolution.active_shapes.install.format.-1", 5},
    {"resolution.active_shapes.install.format.0", 0},
    {"resolution.active_shapes.install.format.1", 0},
    {"resolution.active_shapes.install.format.2", 0},
    {"resolution.active_shapes.install.format.3", 0},
    {"resolution.active_shapes.install.format.4", 0},
    {"resolution.active_shapes.install.char.-1", 5},
    {"resolution.active_shapes.install.char.0", 0},
    {"resolution.active_shapes.install.char.1", 0},
    {"resolution.active_shapes.install.char.2", 0},
    {"resolution.active_shapes.install.char.3", 0},
    {"resolution.active_shapes.install.char.4", 0},
    {"resolution.active_shapes.install.date.-1", 5},
    {"resolution.active_shapes.install.date.0", 0},
    {"resolution.active_shapes.install.date.1", 0},
    {"resolution.active_shapes.install.date.2", 0},
    {"resolution.active_shapes.install.date.3", 0},
    {"resolution.active_shapes.install.date.4", 0},
    {"resolution.active_shapes.install.strftime.-1", 5},
    {"resolution.active_shapes.install.strftime.0", 0},
    {"resolution.active_shapes.install.strftime.1", 0},
    {"resolution.active_shapes.install.strftime.2", 0},
    {"resolution.active_shapes.install.strftime.3", 0},
    {"resolution.active_shapes.install.strftime.4", 0},
    {"resolution.active_shapes.install.count.-1", 0},
    {"resolution.active_shapes.install.count.0", 5},
    {"resolution.active_shapes.install.count.1", 5},
    {"resolution.active_shapes.install.count.2", 0},
    {"resolution.active_shapes.install.count.3", 0},
    {"resolution.active_shapes.install.count.4", 0},
    {"resolution.active_shapes.install.sum.-1", 0},
    {"resolution.active_shapes.install.sum.0", 0},
    {"resolution.active_shapes.install.sum.1", 5},
    {"resolution.active_shapes.install.sum.2", 0},
    {"resolution.active_shapes.install.sum.3", 0},
    {"resolution.active_shapes.install.sum.4", 0},
    {"resolution.active_shapes.install.avg.-1", 0},
    {"resolution.active_shapes.install.avg.0", 0},
    {"resolution.active_shapes.install.avg.1", 5},
    {"resolution.active_shapes.install.avg.2", 0},
    {"resolution.active_shapes.install.avg.3", 0},
    {"resolution.active_shapes.install.avg.4", 0},
    {"resolution.active_shapes.install.group_concat.-1", 0},
    {"resolution.active_shapes.install.group_concat.0", 0},
    {"resolution.active_shapes.install.group_concat.1", 5},
    {"resolution.active_shapes.install.group_concat.2", 5},
    {"resolution.active_shapes.install.group_concat.3", 0},
    {"resolution.active_shapes.install.group_concat.4", 0},
    {"resolution.active_shapes.install.string_agg.-1", 0},
    {"resolution.active_shapes.install.string_agg.0", 0},
    {"resolution.active_shapes.install.string_agg.1", 0},
    {"resolution.active_shapes.install.string_agg.2", 5},
    {"resolution.active_shapes.install.string_agg.3", 0},
    {"resolution.active_shapes.install.string_agg.4", 0},
    {"resolution.active_shapes.install.length.-1", 0},
    {"resolution.active_shapes.install.length.0", 0},
    {"resolution.active_shapes.install.length.1", 5},
    {"resolution.active_shapes.install.length.2", 0},
    {"resolution.active_shapes.install.length.3", 0},
    {"resolution.active_shapes.install.length.4", 0},
    {"resolution.active_shapes.install.substr.-1", 0},
    {"resolution.active_shapes.install.substr.0", 0},
    {"resolution.active_shapes.install.substr.1", 0},
    {"resolution.active_shapes.install.substr.2", 5},
    {"resolution.active_shapes.install.substr.3", 5},
    {"resolution.active_shapes.install.substr.4", 0},
    {"resolution.active_shapes.install.substring.-1", 0},
    {"resolution.active_shapes.install.substring.0", 0},
    {"resolution.active_shapes.install.substring.1", 0},
    {"resolution.active_shapes.install.substring.2", 5},
    {"resolution.active_shapes.install.substring.3", 5},
    {"resolution.active_shapes.install.substring.4", 0},
    {"resolution.active_shapes.install.like.-1", 0},
    {"resolution.active_shapes.install.like.0", 0},
    {"resolution.active_shapes.install.like.1", 0},
    {"resolution.active_shapes.install.like.2", 5},
    {"resolution.active_shapes.install.like.3", 5},
    {"resolution.active_shapes.install.like.4", 0},
    {"resolution.active_shapes.install.glob.-1", 0},
    {"resolution.active_shapes.install.glob.0", 0},
    {"resolution.active_shapes.install.glob.1", 0},
    {"resolution.active_shapes.install.glob.2", 5},
    {"resolution.active_shapes.install.glob.3", 0},
    {"resolution.active_shapes.install.glob.4", 0},
    {"resolution.active_shapes.install.trim.-1", 0},
    {"resolution.active_shapes.install.trim.0", 0},
    {"resolution.active_shapes.install.trim.1", 5},
    {"resolution.active_shapes.install.trim.2", 5},
    {"resolution.active_shapes.install.trim.3", 0},
    {"resolution.active_shapes.install.trim.4", 0},
    {"resolution.active_shapes.install.lower.-1", 0},
    {"resolution.active_shapes.install.lower.0", 0},
    {"resolution.active_shapes.install.lower.1", 5},
    {"resolution.active_shapes.install.lower.2", 0},
    {"resolution.active_shapes.install.lower.3", 0},
    {"resolution.active_shapes.install.lower.4", 0},
    {"resolution.active_shapes.install.ifnull.-1", 0},
    {"resolution.active_shapes.install.ifnull.0", 0},
    {"resolution.active_shapes.install.ifnull.1", 0},
    {"resolution.active_shapes.install.ifnull.2", 5},
    {"resolution.active_shapes.install.ifnull.3", 0},
    {"resolution.active_shapes.install.ifnull.4", 0},
    {"resolution.active_shapes.close", 0},
    {"resolution.override_schema.install.abs.1", 0},
    {"resolution.override_schema.overridden.index", 1},
    {"resolution.override_schema.overridden.partial", 1},
    {"resolution.override_schema.overridden.generated", 1},
    {"resolution.override_schema.overridden.virtual_generated", 1},
    {"resolution.override_schema.overridden.check", 0},
    {"resolution.override_schema.overridden.check_insert", 0},
    {"resolution.override_schema.ordinary.generated", 0},
    {"resolution.override_schema.close", 0},
};
static unsigned observed;
static int failures;
static const char *scope;
static void observe(const char *name, int value) {
    char full_name[240];
    snprintf(full_name, sizeof full_name, "resolution.%s.%s", scope, name);
    assert(observed < sizeof expected / sizeof expected[0]);
    const Expected *reference = &expected[observed++];
    assert(strcmp(full_name, reference->name) == 0);
    int pass = value == reference->value;
    failures += !pass;
    printf("{\"name\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%d}\n", full_name, value, reference->value, pass);
}
static void install(sqlite3 *db, const char *name, int argc, int flags, Payload *p) {
    char label[160];
    snprintf(label, sizeof label, "install.%s.%d", name, argc);
    observe(label, sqlite3_create_function_v2(db, name, argc, SQLITE_UTF8 | flags,
            p, scalar, NULL, NULL, NULL));
}
static void execute(sqlite3 *db, const char *name, const char *sql) {
    observe(name, sqlite3_exec(db, sql, NULL, NULL, NULL));
}
static void query(sqlite3 *db, const char *name, const char *sql, Payload *p) {
    sqlite3_stmt *stmt = NULL;
    int rows = 0, value = -999, before = p ? p->calls : 0;
    int rc = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
    char key[160];
    snprintf(key, sizeof key, "%s.prepare", name); observe(key, rc);
    if (rc == SQLITE_OK) {
        while ((rc = sqlite3_step(stmt)) == SQLITE_ROW) {
            rows++;
            value = sqlite3_column_int(stmt, 0);
        }
    }
    snprintf(key, sizeof key, "%s.terminal", name); observe(key, rc);
    snprintf(key, sizeof key, "%s.rows", name); observe(key, rows);
    snprintf(key, sizeof key, "%s.value", name); observe(key, value);
    snprintf(key, sizeof key, "%s.calls", name); observe(key, p ? p->calls - before : 0);
    sqlite3_finalize(stmt);
}
static int run_suite(const char *name, const char *catalog_name) {
    scope = name;
    sqlite3 *db = NULL;
    assert(sqlite3_open(catalog_name, &db) == SQLITE_OK);
    assert(sqlite3_exec(db, "CREATE TABLE function_resolution_t(x);INSERT INTO function_resolution_t VALUES(1),(2),(3)", NULL, NULL, NULL) == SQLITE_OK);
    Payload a = {0,123}, b = {0,456};
    if (!strcmp(name, "override")) {
        query(db, "abs.before", "SELECT abs(-5)", &a);
        install(db, "ABS", 1, 0, &a);
        query(db, "abs.after", "SELECT abs(-5) FROM function_resolution_t", &a);
        install(db, "abs", 2, 0, &b);
        query(db, "abs.two", "SELECT abs(1,2)", &b);
        observe("abs.remove", sqlite3_create_function_v2(db, "abs", 1, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        query(db, "abs.removed", "SELECT abs(-5)", &a);
        install(db, "coalesce", -1, 0, &a);
        query(db, "coalesce.override", "SELECT coalesce(NULL,9)", &a);
        install(db, "length", -1, 0, &b);
        query(db, "length.variadic", "SELECT length('abc')", &b);
        query(db, "length.two", "SELECT length(1,2)", &b);
        observe("length.remove_variadic", sqlite3_create_function_v2(db, "length", -1, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        query(db, "length.removed_variadic", "SELECT length('abc')", &b);
        install(db, "count", 0, 0, &a);
        install(db, "count", 1, 0, &a);
        query(db, "count.star", "SELECT count(*) FROM function_resolution_t", &a);
        query(db, "count.one", "SELECT count(x) FROM function_resolution_t", &a);
        install(db, "sum", 1, 0, &b);
        query(db, "sum.scalar", "SELECT sum(x) FROM function_resolution_t", &b);
        query(db, "sum.grouped", "SELECT sum(x) FROM function_resolution_t GROUP BY x", &b);
        install(db, "min", 1, 0, &a);
        query(db, "min.scalar", "SELECT min(x) FROM function_resolution_t", &a);
        install(db, "row_number", 0, 0, &b);
        query(db, "row_number.scalar", "SELECT row_number() FROM function_resolution_t", &b);
        query(db, "row_number.window", "SELECT row_number() OVER () FROM function_resolution_t", &b);
        install(db, "like", 2, 0, &a);
        query(db, "like.call", "SELECT like('z%','abc')", &a);
        query(db, "like.operator", "SELECT 'abc' LIKE 'z%'", &a);
        query(db, "like.where", "SELECT x FROM function_resolution_t WHERE x LIKE '2%' ORDER BY x", &a);
        query(db, "like.constant_rows", "SELECT 'abc' LIKE 'z%' FROM function_resolution_t", &a);
        b.result = -9999;
        install(db, "glob", 2, 0, &b);
        query(db, "glob.null_result", "SELECT ('abc' GLOB '*') IS NULL FROM function_resolution_t", &b);
        query(db, "glob.null_where", "SELECT x FROM function_resolution_t WHERE ('abc' GLOB '*') IS NULL ORDER BY x", &b);
        b.result = 456;
        install(db, "ifnull", 2, 0, &b);
        query(db, "ifnull.override", "SELECT ifnull(NULL,7)", &b);
        sqlite3_stmt *prepared = NULL;
        assert(sqlite3_prepare_v2(db, "SELECT upper('abc')", -1, &prepared, NULL) == SQLITE_OK);
        install(db, "upper", 1, 0, &a);
        observe("upper.retained.step", sqlite3_step(prepared));
        observe("upper.retained.value", sqlite3_column_int(prepared, 0));
        sqlite3_finalize(prepared);
    } else if (!strcmp(name, "active_shapes")) {
        const char *names[] = {"abs", "coalesce", "iif", "if", "concat", "concat_ws", "min", "max", "printf", "format", "char", "date", "strftime", "count", "sum", "avg", "group_concat", "string_agg", "length", "substr", "substring", "like", "glob", "trim", "lower", "ifnull"};
        for (unsigned i = 0; i < sizeof names / sizeof names[0]; i++) {
            for (int n = -1; n <= 4; n++) {
                sqlite3 *other = NULL;
                sqlite3_stmt *running = NULL;
                assert(sqlite3_open(catalog_name, &other) == SQLITE_OK);
                assert(sqlite3_prepare_v2(other, "SELECT 1 UNION ALL SELECT 2", -1, &running, NULL) == SQLITE_OK);
                assert(sqlite3_step(running) == SQLITE_ROW);
                install(other, names[i], n, 0, &a);
                sqlite3_finalize(running);
                assert(sqlite3_close(other) == SQLITE_OK);
            }
        }
    } else if (!strcmp(name, "active")) {
        sqlite3_stmt *running = NULL;
        assert(sqlite3_prepare_v2(db, "SELECT x FROM function_resolution_t", -1, &running, NULL) == SQLITE_OK);
        assert(sqlite3_step(running) == SQLITE_ROW);
        install(db, "abs", 1, 0, &a);
        install(db, "abs", 2, 0, &b);
        observe("active.upper.remove", sqlite3_create_function_v2(db, "upper", 1, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        install(db, "coalesce", -1, 0, &a);
        install(db, "coalesce", 2, 0, &a);
        install(db, "length", -1, 0, &b);
        observe("active.abs_two.remove", sqlite3_create_function_v2(db, "abs", 2, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        sqlite3_finalize(running);
        query(db, "active.abs.preserved", "SELECT abs(-5)", &a);
        query(db, "active.upper.preserved", "SELECT upper('abc')='ABC'", &a);
        query(db, "active.coalesce.new_arity", "SELECT coalesce(NULL,5)", &a);
        query(db, "active.length.new_arity", "SELECT length('abc')", &b);
        observe("deleted.abs", sqlite3_create_function_v2(db, "abs", 1, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        assert(sqlite3_prepare_v2(db, "SELECT x FROM function_resolution_t", -1, &running, NULL) == SQLITE_OK);
        assert(sqlite3_step(running) == SQLITE_ROW);
        install(db, "ABS", 1, 0, &a);
        sqlite3_finalize(running);
        query(db, "deleted.reinstalled", "SELECT abs(-5)", &a);
        install(db, "probe", -1, 0, &b);
        observe("missing.exact.remove", sqlite3_create_function_v2(db, "probe", 2, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        query(db, "missing.exact.keeps_variadic", "SELECT probe(1,2)", &b);
        observe("missing.builtin_arity.remove", sqlite3_create_function_v2(db, "lower", 2, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL));
        query(db, "missing.builtin_arity.keeps_builtin", "SELECT lower('ABC')='abc'", &a);
    } else if (!strcmp(name, "override_schema")) {
        install(db, "abs", 1, 0, &a);
        execute(db, "overridden.index", "CREATE INDEX abs_idx ON function_resolution_t(abs(x))");
        execute(db, "overridden.partial", "CREATE INDEX abs_partial ON function_resolution_t(x) WHERE abs(x)>0");
        execute(db, "overridden.generated", "CREATE TABLE function_resolution_ga(x,y GENERATED ALWAYS AS (abs(x)) STORED)");
        execute(db, "overridden.virtual_generated", "CREATE TABLE function_resolution_gv(x,y GENERATED ALWAYS AS (abs(x)) VIRTUAL)");
        execute(db, "overridden.check", "CREATE TABLE function_resolution_ck(x CHECK(abs(x)>0))");
        execute(db, "overridden.check_insert", "INSERT INTO function_resolution_ck VALUES(5)");
        execute(db, "ordinary.generated", "CREATE TABLE function_resolution_gb(x,y GENERATED ALWAYS AS (length(x)) STORED)");
    } else return 2;
    assert(sqlite3_exec(db, "DROP TABLE IF EXISTS function_resolution_gb; DROP TABLE IF EXISTS function_resolution_ck; DROP TABLE IF EXISTS function_resolution_ga; DROP TABLE IF EXISTS function_resolution_gv; DROP TABLE function_resolution_t", NULL, NULL, NULL) == SQLITE_OK);
    observe("close", sqlite3_close(db));
    return 0;
}

int mako_sql_check_function_resolution(const char *catalog_name) {
    failures = 0;
    observed = 0;
    assert(run_suite("override", catalog_name) == 0);
    assert(run_suite("active", catalog_name) == 0);
    assert(run_suite("active_shapes", catalog_name) == 0);
    assert(run_suite("override_schema", catalog_name) == 0);
    assert(observed == sizeof expected / sizeof expected[0]);
    return failures ? 1 : 0;
}
