//! SQLite parsing with typed errors for the Mako Rust and CLI interfaces.
use std::{ops::Range, sync::Arc};
use turso_core::{ast, Dialect, LimboError, Result};
use turso_sqlite::SqliteDialect;

pub(crate) struct Sqlite;
impl Dialect for Sqlite {
    fn application_functions_override_builtins(&self) -> bool {
        SqliteDialect.application_functions_override_builtins()
    }
    fn elides_unused_subquery_results(&self) -> bool {
        SqliteDialect.elides_unused_subquery_results()
    }
    fn eager_schema_refresh_on_prepare(&self) -> bool {
        SqliteDialect.eager_schema_refresh_on_prepare()
    }
    fn name(&self) -> &'static str {
        SqliteDialect.name()
    }
    fn format_error(&self, error: LimboError) -> LimboError {
        // Turso's default SQLite formatter discards constraint subtypes for its
        // legacy Rust error variants. Keep the original kind and message so
        // sqlite_extended_result_code can distinguish UNIQUE, NOT NULL, etc.
        // This runs after execution/undo; it never changes conflict handling.
        error
    }
    fn parse(&self, sql: &str) -> Result<(Option<ast::Cmd>, usize)> {
        SqliteDialect.parse(sql)
    }
    fn parse_for_prepare(
        &self,
        sql: &str,
        max_bytes: usize,
        max_expr_depth: usize,
        max_variables: usize,
        constant_functions: &(dyn Fn(&str, usize) -> bool + Sync),
        check_table: &(dyn Fn(&ast::QualifiedName, bool, bool) -> Result<bool> + Sync),
    ) -> (Result<Option<ast::Cmd>>, usize) {
        SqliteDialect.parse_for_prepare(
            sql,
            max_bytes,
            max_expr_depth,
            max_variables,
            constant_functions,
            check_table,
        )
    }

    fn parse_limited(
        &self,
        sql: &str,
        max_bytes: usize,
        max_expr_depth: usize,
        max_variables: usize,
        constant_functions: &(dyn Fn(&str, usize) -> bool + Sync),
    ) -> (Result<Option<ast::Cmd>>, usize) {
        SqliteDialect.parse_limited(
            sql,
            max_bytes,
            max_expr_depth,
            max_variables,
            constant_functions,
        )
    }
    fn parse_internal(&self, sql: &str) -> Result<(Option<ast::Cmd>, usize)> {
        SqliteDialect.parse_internal(sql)
    }
    fn parse_internal_with_functions(
        &self,
        sql: &str,
        functions: &(dyn Fn(&str, usize) -> bool + Sync),
    ) -> Result<(Option<ast::Cmd>, usize)> {
        SqliteDialect.parse_internal_with_functions(sql, functions)
    }
    fn parse_internal_column_definition(&self, sql: &str) -> Result<ast::ColumnDefinition> {
        SqliteDialect.parse_internal_column_definition(sql)
    }
    fn parameter_marker_ranges(&self, sql: &str) -> Result<Vec<Range<usize>>> {
        SqliteDialect.parameter_marker_ranges(sql)
    }
    fn trigger_command_spans(&self, sql: &str) -> Result<Vec<Range<usize>>> {
        SqliteDialect.trigger_command_spans(sql)
    }
    fn format_schema_sql(&self, input: &str, canonical: String) -> Result<String> {
        SqliteDialect.format_schema_sql(input, canonical)
    }
    fn format_altered_column_sql(
        &self,
        original: &str,
        input: &str,
        canonical: String,
    ) -> Result<String> {
        SqliteDialect.format_altered_column_sql(original, input, canonical)
    }
    fn format_renamed_schema_sql(
        &self,
        original: &str,
        statement: &ast::Stmt,
        force_quotes: bool,
    ) -> Result<String> {
        SqliteDialect.format_renamed_schema_sql(original, statement, force_quotes)
    }
    fn get_internal_dialect(&self) -> Arc<dyn Dialect> {
        Arc::new(Self)
    }
}
