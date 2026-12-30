//! SQL dialect data shared by the UI and drivers.
//!
//! [`DriverDialect`] carries the engine-specific SQL data the app needs (today the built-in
//! function list offered by completion) without the app matching on the engine id.

/// The SQL dialect family a driver speaks.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum DriverDialect {
    /// MySQL / MariaDB.
    Mysql,
    /// Microsoft SQL Server (T-SQL).
    SqlServer,
    /// SQLite.
    Sqlite,
    /// PostgreSQL.
    Postgres,
    /// Oracle Database.
    Oracle,
    /// ClickHouse (the SQL dialect of its HTTP interface).
    ClickHouse,
    /// IBM Db2 (SQL:2008 `OFFSET … FETCH NEXT` paging, double-quoted identifiers).
    Db2,
    /// A dialect we have no specific data for yet.
    #[default]
    Generic,
}

impl DriverDialect {
    /// The characters this dialect wraps an identifier in: `` ` `` for MySQL/SQLite/ClickHouse,
    /// `[`/`]` for SQL Server, `"` for PostgreSQL/Oracle and the generic dialect.
    pub fn identifier_quote(self) -> (char, char) {
        match self {
            DriverDialect::Mysql | DriverDialect::Sqlite | DriverDialect::ClickHouse => ('`', '`'),
            DriverDialect::SqlServer => ('[', ']'),
            DriverDialect::Postgres
            | DriverDialect::Oracle
            | DriverDialect::Db2
            | DriverDialect::Generic => ('"', '"'),
        }
    }

    /// Quote `name` as an identifier in this dialect, doubling any embedded closing quote. Used by
    /// the SQL-dump writer to build portable `INSERT` column/table names.
    pub fn quote_identifier(self, name: &str) -> String {
        let (open, close) = self.identifier_quote();
        let mut quoted = String::with_capacity(name.len() + 2);
        quoted.push(open);
        for ch in name.chars() {
            if ch == close {
                quoted.push(close);
            }
            quoted.push(ch);
        }
        quoted.push(close);
        quoted
    }

    /// Quote a possibly schema-qualified table name, one identifier at a time, so
    /// `public.users` becomes `"public"."users"` rather than a single quoted name containing a
    /// dot. Used by previews that render table names outside a driver.
    pub fn quote_table_name(self, name: &str) -> String {
        name.split('.')
            .map(|part| self.quote_identifier(part))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// A `DROP TABLE` statement that succeeds when the table is absent.
    ///
    /// `DROP TABLE IF EXISTS` is SQL Server 2016+; SQL Server uses an `OBJECT_ID` guard instead so
    /// the generated sync scripts also run on SQL Server 2008 R2 / 2012 / 2014. The other engines
    /// all understand `IF EXISTS`.
    pub fn drop_table_if_exists_sql(self, table: &str) -> String {
        let qualified = self.quote_table_name(table);
        match self {
            DriverDialect::SqlServer => format!(
                "IF OBJECT_ID(N'{}', N'U') IS NOT NULL DROP TABLE {qualified}",
                qualified.replace('\'', "''")
            ),
            _ => format!("DROP TABLE IF EXISTS {qualified}"),
        }
    }

    /// Whether `LIMIT`/`OFFSET` + `FETCH` pagination needs an `ORDER BY`: SQL Server and Oracle
    /// reject `OFFSET … FETCH NEXT` without one, while MySQL/SQLite/PostgreSQL page without it.
    pub fn paging_needs_order(self) -> bool {
        matches!(self, DriverDialect::SqlServer | DriverDialect::Oracle)
    }

    /// The statement(s) that switch foreign-key enforcement for a whole import session, or `None`
    /// when the engine needs per-table statements (SQL Server, PostgreSQL) or has no safe form
    /// (Oracle). Written around a SQL dump / extracted script so table data can be imported in any
    /// order.
    pub fn session_foreign_keys_sql(self, enable: bool) -> Option<&'static str> {
        match self {
            DriverDialect::Mysql => Some(if enable {
                "SET FOREIGN_KEY_CHECKS=1;"
            } else {
                "SET FOREIGN_KEY_CHECKS=0;"
            }),
            // The pragma is a no-op inside a transaction, so the script must run it outside one.
            DriverDialect::Sqlite => Some(if enable {
                "PRAGMA foreign_keys=ON;"
            } else {
                "PRAGMA foreign_keys=OFF;"
            }),
            _ => None,
        }
    }

    /// The statement that switches foreign-key enforcement for one table, with `table` already
    /// quoted. `None` for engines with a session switch, or without a safe per-table form.
    ///
    /// PostgreSQL disables the table's triggers, which include the foreign-key check triggers (it
    /// needs table ownership, not superuser). SQL Server uses its `NOCHECK`/`WITH CHECK` form.
    pub fn table_foreign_keys_sql(self, table: &str, enable: bool) -> Option<String> {
        match self {
            DriverDialect::Postgres => Some(format!(
                "ALTER TABLE {table} {} TRIGGER ALL;",
                if enable { "ENABLE" } else { "DISABLE" }
            )),
            DriverDialect::SqlServer => Some(if enable {
                format!("ALTER TABLE {table} WITH CHECK CHECK CONSTRAINT ALL;")
            } else {
                format!("ALTER TABLE {table} NOCHECK CONSTRAINT ALL;")
            }),
            _ => None,
        }
    }

    /// The paging clause a page of `limit` rows starting at `offset` uses, in this dialect's own
    /// syntax. Used by the grid's status line, so it matches the statement the driver ran.
    pub fn paging_clause(self, offset: u64, limit: u64) -> String {
        match self {
            DriverDialect::Mysql => format!("LIMIT {offset},{limit}"),
            DriverDialect::SqlServer | DriverDialect::Oracle | DriverDialect::Db2 => {
                format!("OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY")
            }
            DriverDialect::Sqlite
            | DriverDialect::Postgres
            | DriverDialect::ClickHouse
            | DriverDialect::Generic => {
                format!("LIMIT {limit} OFFSET {offset}")
            }
        }
    }

    /// The built-in function names completion offers for this dialect. Kept static so the editor
    /// can offer them without a database round-trip; engines without a curated list contribute
    /// theirs as they are added (their stored functions are still offered).
    pub fn builtin_functions(self) -> &'static [&'static str] {
        match self {
            DriverDialect::Mysql => MYSQL_FUNCTIONS,
            DriverDialect::SqlServer => SQLSERVER_FUNCTIONS,
            DriverDialect::Sqlite => SQLITE_FUNCTIONS,
            DriverDialect::Postgres => POSTGRES_FUNCTIONS,
            DriverDialect::Oracle => ORACLE_FUNCTIONS,
            DriverDialect::ClickHouse => CLICKHOUSE_FUNCTIONS,
            DriverDialect::Generic | DriverDialect::Db2 => &[],
        }
    }
}

/// Common MySQL/MariaDB functions.
const MYSQL_FUNCTIONS: &[&str] = &[
    "ABS",
    "ACOS",
    "ADDDATE",
    "ADDTIME",
    "AES_DECRYPT",
    "AES_ENCRYPT",
    "ASCII",
    "ASIN",
    "ATAN",
    "ATAN2",
    "AVG",
    "BENCHMARK",
    "BIN",
    "BIN_TO_UUID",
    "BIT_AND",
    "BIT_LENGTH",
    "BIT_OR",
    "BIT_XOR",
    "CAST",
    "CEIL",
    "CEILING",
    "CHAR",
    "CHAR_LENGTH",
    "CHARACTER_LENGTH",
    "CHARSET",
    "COALESCE",
    "COERCIBILITY",
    "COLLATION",
    "COMPRESS",
    "CONCAT",
    "CONCAT_WS",
    "CONNECTION_ID",
    "CONV",
    "CONVERT",
    "CONVERT_TZ",
    "COS",
    "COT",
    "COUNT",
    "CRC32",
    "CUME_DIST",
    "CURDATE",
    "CURRENT_DATE",
    "CURRENT_ROLE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "CURTIME",
    "DATABASE",
    "DATE",
    "DATE_ADD",
    "DATE_FORMAT",
    "DATE_SUB",
    "DATEDIFF",
    "DAY",
    "DAYNAME",
    "DAYOFMONTH",
    "DAYOFWEEK",
    "DAYOFYEAR",
    "DEGREES",
    "DENSE_RANK",
    "ELT",
    "EXP",
    "EXPORT_SET",
    "EXTRACT",
    "FIELD",
    "FIND_IN_SET",
    "FIRST_VALUE",
    "FLOOR",
    "FORMAT",
    "FOUND_ROWS",
    "FROM_BASE64",
    "FROM_DAYS",
    "FROM_UNIXTIME",
    "GET_FORMAT",
    "GET_LOCK",
    "GREATEST",
    "GROUP_CONCAT",
    "HEX",
    "HOUR",
    "IF",
    "IFNULL",
    "INET6_ATON",
    "INET6_NTOA",
    "INET_ATON",
    "INET_NTOA",
    "INSERT",
    "INSTR",
    "IS_FREE_LOCK",
    "IS_IPV4",
    "IS_IPV6",
    "IS_USED_LOCK",
    "IS_UUID",
    "ISNULL",
    "JSON_ARRAY",
    "JSON_ARRAYAGG",
    "JSON_ARRAY_APPEND",
    "JSON_ARRAY_INSERT",
    "JSON_CONTAINS",
    "JSON_CONTAINS_PATH",
    "JSON_DEPTH",
    "JSON_EXTRACT",
    "JSON_INSERT",
    "JSON_KEYS",
    "JSON_LENGTH",
    "JSON_MERGE",
    "JSON_MERGE_PATCH",
    "JSON_MERGE_PRESERVE",
    "JSON_OBJECT",
    "JSON_OBJECTAGG",
    "JSON_OVERLAPS",
    "JSON_PRETTY",
    "JSON_QUOTE",
    "JSON_REMOVE",
    "JSON_REPLACE",
    "JSON_SEARCH",
    "JSON_SET",
    "JSON_STORAGE_FREE",
    "JSON_STORAGE_SIZE",
    "JSON_TYPE",
    "JSON_UNQUOTE",
    "JSON_VALID",
    "JSON_VALUE",
    "LAG",
    "LAST_DAY",
    "LAST_INSERT_ID",
    "LAST_VALUE",
    "LCASE",
    "LEAD",
    "LEAST",
    "LEFT",
    "LENGTH",
    "LN",
    "LOAD_FILE",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "LOCATE",
    "LOG",
    "LOG10",
    "LOG2",
    "LOWER",
    "LPAD",
    "LTRIM",
    "MAKEDATE",
    "MAKETIME",
    "MAX",
    "MD5",
    "MICROSECOND",
    "MID",
    "MIN",
    "MINUTE",
    "MOD",
    "MONTH",
    "MONTHNAME",
    "NAME_CONST",
    "NOW",
    "NTH_VALUE",
    "NTILE",
    "NULLIF",
    "OCT",
    "OCTET_LENGTH",
    "ORD",
    "PERCENT_RANK",
    "PERIOD_ADD",
    "PERIOD_DIFF",
    "PI",
    "POSITION",
    "POW",
    "POWER",
    "QUARTER",
    "QUOTE",
    "RADIANS",
    "RAND",
    "RANDOM_BYTES",
    "RANK",
    "REGEXP_INSTR",
    "REGEXP_LIKE",
    "REGEXP_REPLACE",
    "REGEXP_SUBSTR",
    "RELEASE_ALL_LOCKS",
    "RELEASE_LOCK",
    "REPEAT",
    "REPLACE",
    "REVERSE",
    "RIGHT",
    "ROUND",
    "ROW_COUNT",
    "ROW_NUMBER",
    "RPAD",
    "RTRIM",
    "SCHEMA",
    "SEC_TO_TIME",
    "SECOND",
    "SESSION_USER",
    "SHA1",
    "SHA2",
    "SIGN",
    "SIN",
    "SLEEP",
    "SOUNDEX",
    "SPACE",
    "SQRT",
    "STD",
    "STDDEV",
    "STDDEV_POP",
    "STDDEV_SAMP",
    "STR_TO_DATE",
    "SUBDATE",
    "SUBSTR",
    "SUBSTRING",
    "SUBSTRING_INDEX",
    "SUBTIME",
    "SUM",
    "SYSDATE",
    "SYSTEM_USER",
    "TAN",
    "TIME",
    "TIME_FORMAT",
    "TIME_TO_SEC",
    "TIMEDIFF",
    "TIMESTAMP",
    "TIMESTAMPADD",
    "TIMESTAMPDIFF",
    "TO_BASE64",
    "TO_DAYS",
    "TO_SECONDS",
    "TRIM",
    "TRUNCATE",
    "UCASE",
    "UNCOMPRESS",
    "UNCOMPRESSED_LENGTH",
    "UNHEX",
    "UNIX_TIMESTAMP",
    "UPPER",
    "USER",
    "UTC_DATE",
    "UTC_TIME",
    "UTC_TIMESTAMP",
    "UUID",
    "UUID_SHORT",
    "UUID_TO_BIN",
    "VALIDATE_PASSWORD_STRENGTH",
    "VAR_POP",
    "VAR_SAMP",
    "VARIANCE",
    "VERSION",
    "WEEK",
    "WEEKDAY",
    "WEEKOFYEAR",
    "WEIGHT_STRING",
    "YEAR",
    "YEARWEEK",
];

/// Common PostgreSQL functions.
const POSTGRES_FUNCTIONS: &[&str] = &[
    "ABS",
    "AGE",
    "ARRAY_AGG",
    "ARRAY_LENGTH",
    "ARRAY_TO_STRING",
    "AVG",
    "BOOL_AND",
    "BOOL_OR",
    "CEIL",
    "CEILING",
    "CHAR_LENGTH",
    "COALESCE",
    "CONCAT",
    "COUNT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATE_PART",
    "DATE_TRUNC",
    "DECODE",
    "DENSE_RANK",
    "ENCODE",
    "EXTRACT",
    "FLOOR",
    "FORMAT",
    "GENERATE_SERIES",
    "GREATEST",
    "JSON_AGG",
    "JSONB_AGG",
    "JSONB_BUILD_ARRAY",
    "JSONB_BUILD_OBJECT",
    "JSON_BUILD_OBJECT",
    "JSONB_OBJECT_AGG",
    "JSONB_SET",
    "LAG",
    "LEAD",
    "LEAST",
    "LEFT",
    "LENGTH",
    "LOWER",
    "LPAD",
    "LTRIM",
    "MAX",
    "MD5",
    "MIN",
    "NOW",
    "NULLIF",
    "NTH_VALUE",
    "NTILE",
    "PERCENT_RANK",
    "POSITION",
    "POWER",
    "RANDOM",
    "RANK",
    "REGEXP_MATCH",
    "REGEXP_REPLACE",
    "REPLACE",
    "REVERSE",
    "RIGHT",
    "ROUND",
    "ROW_NUMBER",
    "RPAD",
    "RTRIM",
    "SETSEED",
    "SPLIT_PART",
    "SQRT",
    "STRING_AGG",
    "STRPOS",
    "SUBSTRING",
    "SUM",
    "TO_CHAR",
    "TO_DATE",
    "TO_JSON",
    "TO_JSONB",
    "TO_NUMBER",
    "TO_TIMESTAMP",
    "TRANSACTION_TIMESTAMP",
    "TRIM",
    "UNNEST",
    "UPPER",
    "UUID_GENERATE_V4",
];

/// Common SQL Server (T-SQL) built-in functions.
const SQLSERVER_FUNCTIONS: &[&str] = &[
    "ABS",
    "ACOS",
    "APP_NAME",
    "ASCII",
    "ASIN",
    "ATAN",
    "ATN2",
    "AVG",
    "BINARY_CHECKSUM",
    "CAST",
    "CEILING",
    "CHAR",
    "CHARINDEX",
    "CHECKSUM",
    "CHECKSUM_AGG",
    "CHOOSE",
    "COL_LENGTH",
    "COL_NAME",
    "COLUMNPROPERTY",
    "CONCAT",
    "CONCAT_WS",
    "CONVERT",
    "COS",
    "COT",
    "COUNT",
    "COUNT_BIG",
    "CUME_DIST",
    "CURRENT_TIMESTAMP",
    "CURRENT_TIMEZONE",
    "CURRENT_TIMEZONE_ID",
    "DATABASEPROPERTYEX",
    "DATALENGTH",
    "DATE_BUCKET",
    "DATEADD",
    "DATEDIFF",
    "DATEDIFF_BIG",
    "DATEFROMPARTS",
    "DATENAME",
    "DATEPART",
    "DATETIME2FROMPARTS",
    "DATETIMEFROMPARTS",
    "DATETIMEOFFSETFROMPARTS",
    "DATETRUNC",
    "DAY",
    "DB_ID",
    "DB_NAME",
    "DEGREES",
    "DENSE_RANK",
    "DIFFERENCE",
    "EOMONTH",
    "ERROR_LINE",
    "ERROR_MESSAGE",
    "ERROR_NUMBER",
    "ERROR_PROCEDURE",
    "ERROR_SEVERITY",
    "ERROR_STATE",
    "EXP",
    "FIRST_VALUE",
    "FLOOR",
    "FORMAT",
    "GENERATE_SERIES",
    "GETDATE",
    "GETUTCDATE",
    "GREATEST",
    "GROUPING",
    "GROUPING_ID",
    "HASHBYTES",
    "HOST_ID",
    "HOST_NAME",
    "IDENT_CURRENT",
    "IDENT_INCR",
    "IDENT_SEED",
    "IIF",
    "ISDATE",
    "ISJSON",
    "ISNULL",
    "ISNUMERIC",
    "JSON_MODIFY",
    "JSON_PATH_EXISTS",
    "JSON_QUERY",
    "JSON_VALUE",
    "LAG",
    "LAST_VALUE",
    "LEAD",
    "LEAST",
    "LEFT",
    "LEN",
    "LOG",
    "LOG10",
    "LOWER",
    "LTRIM",
    "MAX",
    "MIN",
    "MONTH",
    "NCHAR",
    "NEWID",
    "NEWSEQUENTIALID",
    "NTILE",
    "NULLIF",
    "OBJECT_DEFINITION",
    "OBJECT_ID",
    "OBJECT_NAME",
    "OBJECT_SCHEMA_NAME",
    "OPENJSON",
    "PARSE",
    "PATINDEX",
    "PERCENT_RANK",
    "PERCENTILE_CONT",
    "PERCENTILE_DISC",
    "PI",
    "POWER",
    "QUOTENAME",
    "RADIANS",
    "RAND",
    "RANK",
    "REPLACE",
    "REPLICATE",
    "REVERSE",
    "RIGHT",
    "ROUND",
    "ROW_NUMBER",
    "ROWCOUNT_BIG",
    "RTRIM",
    "SCHEMA_ID",
    "SCHEMA_NAME",
    "SCOPE_IDENTITY",
    "SERVERPROPERTY",
    "SIGN",
    "SIN",
    "SOUNDEX",
    "SPACE",
    "SQL_VARIANT_PROPERTY",
    "SQRT",
    "SQUARE",
    "STDEV",
    "STDEVP",
    "STR",
    "STRING_AGG",
    "STRING_ESCAPE",
    "STRING_SPLIT",
    "STUFF",
    "SUBSTRING",
    "SUM",
    "SWITCHOFFSET",
    "SYSDATETIME",
    "SYSDATETIMEOFFSET",
    "SYSTEM_USER",
    "SYSUTCDATETIME",
    "TAN",
    "TIMEFROMPARTS",
    "TODATETIMEOFFSET",
    "TRANSLATE",
    "TRIM",
    "TRY_CAST",
    "TRY_CONVERT",
    "TRY_PARSE",
    "TYPE_ID",
    "TYPE_NAME",
    "UNICODE",
    "UPPER",
    "USER",
    "USER_ID",
    "USER_NAME",
    "VAR",
    "VARP",
    "YEAR",
];

/// Common SQLite built-in functions. SQLite's optional math functions are not part of the bundled
/// build (`SQLITE_ENABLE_MATH_FUNCTIONS` is off), so only the core scalar/aggregate/window, date,
/// JSON and JSONB functions are listed.
const SQLITE_FUNCTIONS: &[&str] = &[
    "ABS",
    "AVG",
    "CHANGES",
    "CHAR",
    "COALESCE",
    "CONCAT",
    "CONCAT_WS",
    "COUNT",
    "CUME_DIST",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATE",
    "DATETIME",
    "DENSE_RANK",
    "FIRST_VALUE",
    "FORMAT",
    "GLOB",
    "GROUP_CONCAT",
    "HEX",
    "IFNULL",
    "IIF",
    "INSTR",
    "JSON",
    "JSON_ARRAY",
    "JSON_ARRAY_LENGTH",
    "JSON_EACH",
    "JSON_ERROR_POSITION",
    "JSON_EXTRACT",
    "JSON_GROUP_ARRAY",
    "JSON_GROUP_OBJECT",
    "JSON_INSERT",
    "JSON_OBJECT",
    "JSON_PATCH",
    "JSON_QUOTE",
    "JSON_REMOVE",
    "JSON_REPLACE",
    "JSON_SET",
    "JSON_TREE",
    "JSON_TYPE",
    "JSON_VALID",
    "JSONB",
    "JSONB_ARRAY",
    "JSONB_EXTRACT",
    "JSONB_GROUP_ARRAY",
    "JSONB_GROUP_OBJECT",
    "JSONB_INSERT",
    "JSONB_OBJECT",
    "JSONB_PATCH",
    "JSONB_REMOVE",
    "JSONB_REPLACE",
    "JSONB_SET",
    "JULIANDAY",
    "LAG",
    "LAST_INSERT_ROWID",
    "LAST_VALUE",
    "LEAD",
    "LENGTH",
    "LIKELIHOOD",
    "LIKELY",
    "LOAD_EXTENSION",
    "LOWER",
    "LTRIM",
    "MAX",
    "MIN",
    "NTH_VALUE",
    "NTILE",
    "NULLIF",
    "OCTET_LENGTH",
    "PERCENT_RANK",
    "PRINTF",
    "QUOTE",
    "RANDOM",
    "RANDOMBLOB",
    "RANK",
    "REPLACE",
    "ROUND",
    "ROW_NUMBER",
    "RTRIM",
    "SQLITE_COMPILEOPTION_GET",
    "SQLITE_COMPILEOPTION_USED",
    "SQLITE_SOURCE_ID",
    "SQLITE_VERSION",
    "STRFTIME",
    "STRING_AGG",
    "SUBSTR",
    "SUBSTRING",
    "SUM",
    "TIME",
    "TIMEDIFF",
    "TOTAL",
    "TOTAL_CHANGES",
    "TRIM",
    "TYPEOF",
    "UNHEX",
    "UNICODE",
    "UNIXEPOCH",
    "UNLIKELY",
    "UPPER",
    "ZEROBLOB",
];

/// Common Oracle SQL/PL-SQL functions.
const ORACLE_FUNCTIONS: &[&str] = &[
    "ABS",
    "ADD_MONTHS",
    "AVG",
    "CAST",
    "CEIL",
    "COALESCE",
    "CONCAT",
    "COUNT",
    "CUME_DIST",
    "CURRENT_DATE",
    "CURRENT_TIMESTAMP",
    "DECODE",
    "DENSE_RANK",
    "DUMP",
    "EMPTY_BLOB",
    "EMPTY_CLOB",
    "EXTRACT",
    "FIRST_VALUE",
    "FLOOR",
    "GREATEST",
    "INITCAP",
    "INSTR",
    "LAG",
    "LAST_DAY",
    "LAST_VALUE",
    "LEAD",
    "LEAST",
    "LENGTH",
    "LISTAGG",
    "LN",
    "LOWER",
    "LPAD",
    "LTRIM",
    "MAX",
    "MIN",
    "MOD",
    "MONTHS_BETWEEN",
    "NEXT_DAY",
    "NTH_VALUE",
    "NTILE",
    "NULLIF",
    "NVL",
    "NVL2",
    "PERCENT_RANK",
    "POWER",
    "RANK",
    "REGEXP_INSTR",
    "REGEXP_LIKE",
    "REGEXP_REPLACE",
    "REGEXP_SUBSTR",
    "REPLACE",
    "ROUND",
    "ROW_NUMBER",
    "RPAD",
    "RTRIM",
    "SIGN",
    "SQRT",
    "SUBSTR",
    "SUM",
    "SYS_CONTEXT",
    "SYS_GUID",
    "SYSDATE",
    "SYSTIMESTAMP",
    "TO_CHAR",
    "TO_CLOB",
    "TO_DATE",
    "TO_LOB",
    "TO_NCHAR",
    "TO_NUMBER",
    "TO_TIMESTAMP",
    "TRANSLATE",
    "TRIM",
    "TRUNC",
    "UPPER",
];

/// Common ClickHouse functions. Function names in ClickHouse are case-sensitive, so these keep
/// their canonical spelling rather than an upper-cased one.
const CLICKHOUSE_FUNCTIONS: &[&str] = &[
    "abs",
    "accurateCast",
    "any",
    "anyLast",
    "argMax",
    "argMin",
    "arrayConcat",
    "arrayElement",
    "arrayFilter",
    "arrayJoin",
    "arrayMap",
    "arrayStringConcat",
    "assumeNotNull",
    "avg",
    "cast",
    "cityHash64",
    "coalesce",
    "concat",
    "count",
    "countIf",
    "currentDatabase",
    "currentUser",
    "dateAdd",
    "dateDiff",
    "dictGet",
    "empty",
    "endsWith",
    "formatDateTime",
    "formatReadableQuantity",
    "formatReadableSize",
    "fromUnixTimestamp",
    "generateUUIDv4",
    "groupArray",
    "groupUniqArray",
    "has",
    "hostName",
    "if",
    "ifNull",
    "indexOf",
    "isFinite",
    "isNaN",
    "isNotNull",
    "isNull",
    "JSONExtract",
    "JSONExtractInt",
    "JSONExtractString",
    "lag",
    "lead",
    "length",
    "lower",
    "map",
    "mapContains",
    "mapKeys",
    "mapValues",
    "max",
    "median",
    "min",
    "neighbor",
    "now",
    "nullIf",
    "position",
    "quantile",
    "rank",
    "replaceAll",
    "round",
    "row_number",
    "runningDifference",
    "splitByChar",
    "startsWith",
    "stddevPop",
    "substring",
    "sum",
    "sumIf",
    "sipHash64",
    "toDate",
    "toDateTime",
    "toDateTime64",
    "toDecimal64",
    "toFixedString",
    "toFloat64",
    "toInt64",
    "toStartOfDay",
    "toStartOfHour",
    "toStartOfMonth",
    "toStartOfWeek",
    "toStartOfYear",
    "toString",
    "toUInt64",
    "toUnixTimestamp",
    "toYYYYMM",
    "toYYYYMMDD",
    "today",
    "trimBoth",
    "tuple",
    "uniq",
    "uniqExact",
    "upper",
    "uptime",
    "varPop",
    "version",
    "visitParamExtractString",
    "windowFunnel",
    "xxHash64",
    "yesterday",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_server_drop_table_uses_an_object_id_guard() {
        assert_eq!(
            DriverDialect::SqlServer.drop_table_if_exists_sql("dbo.users"),
            "IF OBJECT_ID(N'[dbo].[users]', N'U') IS NOT NULL DROP TABLE [dbo].[users]"
        );
        assert_eq!(
            DriverDialect::SqlServer.drop_table_if_exists_sql("dbo.it's"),
            "IF OBJECT_ID(N'[dbo].[it''s]', N'U') IS NOT NULL DROP TABLE [dbo].[it's]"
        );
        assert_eq!(
            DriverDialect::Mysql.drop_table_if_exists_sql("shop.users"),
            "DROP TABLE IF EXISTS `shop`.`users`"
        );
        assert_eq!(
            DriverDialect::Postgres.drop_table_if_exists_sql("public.users"),
            "DROP TABLE IF EXISTS \"public\".\"users\""
        );
    }

    #[test]
    fn each_dialect_offers_its_own_builtin_functions() {
        assert!(
            DriverDialect::Mysql
                .builtin_functions()
                .contains(&"JSON_EXTRACT")
        );
        assert!(
            DriverDialect::SqlServer
                .builtin_functions()
                .contains(&"GETDATE")
        );
        assert!(
            DriverDialect::Sqlite
                .builtin_functions()
                .contains(&"STRFTIME")
        );
        assert!(DriverDialect::Postgres.builtin_functions().contains(&"NOW"));
        assert!(
            DriverDialect::Oracle
                .builtin_functions()
                .contains(&"SYSDATE")
        );
        assert!(
            DriverDialect::ClickHouse
                .builtin_functions()
                .contains(&"toStartOfDay")
        );
        assert!(DriverDialect::Generic.builtin_functions().is_empty());
    }

    #[test]
    fn foreign_key_switches_match_the_engine() {
        assert_eq!(
            DriverDialect::Mysql.session_foreign_keys_sql(false),
            Some("SET FOREIGN_KEY_CHECKS=0;")
        );
        assert_eq!(
            DriverDialect::Sqlite.session_foreign_keys_sql(true),
            Some("PRAGMA foreign_keys=ON;")
        );
        assert!(
            DriverDialect::Postgres
                .session_foreign_keys_sql(false)
                .is_none()
        );
        assert_eq!(
            DriverDialect::Postgres
                .table_foreign_keys_sql("\"public\".\"users\"", true)
                .as_deref(),
            Some("ALTER TABLE \"public\".\"users\" ENABLE TRIGGER ALL;")
        );
        assert!(
            DriverDialect::SqlServer
                .table_foreign_keys_sql("[dbo].[users]", false)
                .is_some_and(|sql| sql.contains("NOCHECK CONSTRAINT ALL"))
        );
        assert!(
            DriverDialect::Oracle
                .table_foreign_keys_sql("\"S\".\"T\"", false)
                .is_none()
        );
    }
}
