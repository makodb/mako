#include <assert.h>
#include <string.h>
int mako_sql_check_window_access(const char *, const char *);
int mako_sql_check_window_allocation(const char *, const char *);
int mako_sql_check_window_commit_visibility(const char *, const char *);
int mako_sql_check_window_nested_codes(const char *, const char *);
int mako_sql_check_window_nested_errors(const char *, const char *);
int mako_sql_check_window_nested_writes(const char *, const char *);
int mako_sql_check_window_ordinary_writes(const char *, const char *);
int mako_sql_check_window_ownership(const char *, const char *);
int mako_sql_check_window_queries(const char *, const char *);
int mako_sql_check_window_registration(const char *, const char *);
int mako_sql_check_window_retained_writer(const char *, const char *);
int mako_sql_check_window_value_allocation(const char *, const char *);
int mako_sql_check_window_values(const char *, const char *);
int mako_sql_check_window_writes(const char *, const char *);
int mako_sql_check_window(const char *catalog, const char *group) {
    if (!strcmp(group, "queries-1")) return mako_sql_check_window_queries(catalog, group);
    if (!strcmp(group, "queries-2")) return mako_sql_check_window_queries(catalog, group);
    if (!strcmp(group, "queries-3")) return mako_sql_check_window_queries(catalog, group);
    if (!strcmp(group, "queries-4")) return mako_sql_check_window_queries(catalog, group);
    if (!strcmp(group, "registration")) return mako_sql_check_window_registration(catalog, group);
    if (!strcmp(group, "allocation")) return mako_sql_check_window_allocation(catalog, group);
    if (!strcmp(group, "value-allocation")) return mako_sql_check_window_value_allocation(catalog, group);
    if (!strcmp(group, "writes")) return mako_sql_check_window_writes(catalog, group);
    if (!strcmp(group, "access-1")) return mako_sql_check_window_access(catalog, group);
    if (!strcmp(group, "access-2")) return mako_sql_check_window_access(catalog, group);
    if (!strcmp(group, "access-3")) return mako_sql_check_window_access(catalog, group);
    if (!strcmp(group, "access-4")) return mako_sql_check_window_access(catalog, group);
    if (!strcmp(group, "values")) return mako_sql_check_window_values(catalog, group);
    if (!strcmp(group, "ownership")) return mako_sql_check_window_ownership(catalog, group);
    if (!strcmp(group, "ownership-unsupported")) return mako_sql_check_window_ownership(catalog, group);
    if (!strcmp(group, "ownership-recursive")) return mako_sql_check_window_ownership(catalog, group);
    if (!strcmp(group, "nested-writes")) return mako_sql_check_window_nested_writes(catalog, group);
    if (!strcmp(group, "nested-errors-1")) return mako_sql_check_window_nested_errors(catalog, group);
    if (!strcmp(group, "nested-errors-2")) return mako_sql_check_window_nested_errors(catalog, group);
    if (!strcmp(group, "nested-codes-1")) return mako_sql_check_window_nested_codes(catalog, group);
    if (!strcmp(group, "nested-codes-2")) return mako_sql_check_window_nested_codes(catalog, group);
    if (!strcmp(group, "nested-codes-3")) return mako_sql_check_window_nested_codes(catalog, group);
    if (!strcmp(group, "nested-codes-4")) return mako_sql_check_window_nested_codes(catalog, group);
    if (!strcmp(group, "retained-writer")) return mako_sql_check_window_retained_writer(catalog, group);
    if (!strcmp(group, "commit-visibility")) return mako_sql_check_window_commit_visibility(catalog, group);
    if (!strcmp(group, "ordinary-writes")) return mako_sql_check_window_ordinary_writes(catalog, group);
    assert(0); return 1;
}
