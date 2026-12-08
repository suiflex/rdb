//! Parser dialects for SQL that is checked before it reaches a server.

use rdb_connstore::Engine;
use sqlparser::dialect::{
    ClickHouseDialect, Dialect, GenericDialect, MsSqlDialect, MySqlDialect, OracleDialect,
    PostgreSqlDialect, SQLiteDialect,
};

/// Dialects a statement must pass under before rdb treats it as checked.
///
/// The parser has to read quotes, escapes and comments the way the server
/// does: `GenericDialect` ends a MySQL string at `\'`, so text it sees as one
/// SELECT can carry a second statement. MySQL and MariaDB are checked under
/// `GenericDialect` as well, because a server running with
/// `NO_BACKSLASH_ESCAPES` does end the string there.
pub fn sql_dialects(engine: Engine) -> &'static [&'static (dyn Dialect + Sync)] {
    match engine {
        Engine::MySql | Engine::MariaDb => &[&MySqlDialect {}, &GenericDialect {}],
        Engine::Postgres => &[&PostgreSqlDialect {}],
        Engine::Sqlite => &[&SQLiteDialect {}],
        Engine::Mssql => &[&MsSqlDialect {}],
        Engine::Clickhouse => &[&ClickHouseDialect {}],
        Engine::Oracle => &[&OracleDialect {}],
        // No CQL dialect in sqlparser; Cassandra's quoting matches standard SQL.
        Engine::Cassandra | Engine::Redis | Engine::Valkey | Engine::Mongo => &[&GenericDialect {}],
    }
}
