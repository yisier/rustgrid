//! Table-data export writers for RustGrid: `.xlsx`, `.csv`, `.sql` and `.txt`.
//!
//! The app decodes table rows into engine-agnostic [`CellValue`]s through
//! [`rustgrid_core::Connection`] and feeds them in pages, so memory stays bounded for every
//! format except `.xlsx` (rust_xlsxwriter has no streaming writer and buffers the workbook).
//! CSV, SQL and text stream straight through a [`BufWriter`].
//!
//! Formatting lives here rather than in the UI so a new output format is a change to one crate.
//! The SQL writer is parameterised by [`SqlDialect`] because identifier quoting and string
//! escaping differ per engine; only MySQL is implemented today (the one compiled-in driver).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Format, Workbook, Worksheet, XlsxError};
use rustgrid_core::CellValue;

/// Cell strings Excel accepts; longer ones would make `write_string` fail.
const XLSX_MAX_CELL_CHARS: usize = 32_767;
/// Rows per `INSERT` statement in the SQL writer.
const SQL_BATCH_ROWS: usize = 500;
/// Byte budget per `INSERT` statement, keeping it under the server's `max_allowed_packet`.
const SQL_BATCH_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("export I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("spreadsheet error: {0}")]
    Xlsx(#[from] XlsxError),
}

pub type Result<T> = std::result::Result<T, ExportError>;

/// The output file kinds offered by the export wizard's first page, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Xlsx,
    Csv,
    Sql,
    Txt,
}

impl ExportFormat {
    /// Every format, in the order P1 presents them.
    pub const ALL: [ExportFormat; 4] = [
        ExportFormat::Xlsx,
        ExportFormat::Csv,
        ExportFormat::Sql,
        ExportFormat::Txt,
    ];

    /// The file extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Xlsx => "xlsx",
            ExportFormat::Csv => "csv",
            ExportFormat::Sql => "sql",
            ExportFormat::Txt => "txt",
        }
    }

    /// The i18n key of the format's P1 label.
    pub fn label_key(self) -> &'static str {
        match self {
            ExportFormat::Xlsx => "export.format.xlsx",
            ExportFormat::Csv => "export.format.csv",
            ExportFormat::Sql => "export.format.sql",
            ExportFormat::Txt => "export.format.txt",
        }
    }
}

/// The per-run options gathered on the wizard's options page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    /// Whether the header row (CSV/TXT/XLSX) or column list (SQL) is included.
    pub include_header: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            include_header: true,
        }
    }
}

/// How a SQL script quotes identifiers and string literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SqlDialect {
    #[default]
    MySql,
    Postgres,
    Oracle,
}

impl SqlDialect {
    fn quote_identifier(self, name: &str) -> String {
        match self {
            SqlDialect::MySql => format!("`{}`", name.replace('`', "``")),
            SqlDialect::Postgres | SqlDialect::Oracle => {
                format!("\"{}\"", name.replace('"', "\"\""))
            }
        }
    }

    /// Render one value as a SQL literal. `column_type` is only consulted by the Oracle dialect,
    /// which wraps a temporal value in `TO_DATE`/`TO_TIMESTAMP` so the script does not depend on
    /// the session's NLS settings.
    fn literal(self, value: &CellValue, column_type: Option<&str>) -> String {
        if self == SqlDialect::Oracle
            && let CellValue::Text(text) = value
            && let Some(column_type) = column_type
            && let Some(literal) = oracle_temporal_literal(text, column_type)
        {
            return literal;
        }
        match self {
            SqlDialect::MySql => match value {
                CellValue::Null => "NULL".to_string(),
                CellValue::Bool(value) => u8::from(*value).to_string(),
                CellValue::Int(value) => value.to_string(),
                CellValue::Uint(value) => value.to_string(),
                CellValue::Float(value) => {
                    if value.is_finite() {
                        value.to_string()
                    } else {
                        "NULL".to_string()
                    }
                }
                CellValue::Text(text) => quote_mysql_string(text),
                CellValue::Bytes(bytes) => {
                    let mut hex = String::with_capacity(bytes.len() * 2 + 2);
                    hex.push_str("0x");
                    for byte in bytes {
                        hex.push_str(&format!("{byte:02X}"));
                    }
                    hex
                }
                CellValue::Geometry { wkt, srid } => match srid {
                    Some(srid) => format!("ST_GeomFromText({}, {srid})", quote_mysql_string(wkt)),
                    None => format!("ST_GeomFromText({})", quote_mysql_string(wkt)),
                },
            },
            SqlDialect::Postgres => match value {
                CellValue::Null => "NULL".to_string(),
                CellValue::Bool(value) => {
                    if *value {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }
                }
                CellValue::Int(value) => value.to_string(),
                CellValue::Uint(value) => value.to_string(),
                CellValue::Float(value) => {
                    if value.is_finite() {
                        value.to_string()
                    } else {
                        "NULL".to_string()
                    }
                }
                CellValue::Text(text) => quote_postgres_string(text),
                CellValue::Bytes(bytes) => {
                    let mut hex = String::with_capacity(bytes.len() * 2 + 3);
                    hex.push_str("'\\x");
                    for byte in bytes {
                        hex.push_str(&format!("{byte:02x}"));
                    }
                    hex.push('\'');
                    hex
                }
                CellValue::Geometry { wkt, srid } => {
                    let ewkt = match srid {
                        Some(srid) => format!("SRID={srid};{wkt}"),
                        None => wkt.clone(),
                    };
                    format!("ST_GeomFromEWKT({})", quote_postgres_string(&ewkt))
                }
            },
            SqlDialect::Oracle => match value {
                // Oracle has no SQL boolean literal; numbers are the portable representation.
                CellValue::Null => "NULL".to_string(),
                CellValue::Bool(value) => u8::from(*value).to_string(),
                CellValue::Int(value) => value.to_string(),
                CellValue::Uint(value) => value.to_string(),
                CellValue::Float(value) => {
                    if value.is_finite() {
                        value.to_string()
                    } else {
                        "NULL".to_string()
                    }
                }
                // Oracle stores the empty string as `NULL`, so render it that way.
                CellValue::Text(text) if text.is_empty() => "NULL".to_string(),
                CellValue::Text(text) => quote_oracle_string(text),
                CellValue::Bytes(bytes) => {
                    if bytes.is_empty() {
                        return "NULL".to_string();
                    }
                    let mut hex = String::with_capacity(bytes.len() * 2 + 10);
                    hex.push_str("HEXTORAW('");
                    for byte in bytes {
                        hex.push_str(&format!("{byte:02X}"));
                    }
                    hex.push_str("')");
                    hex
                }
                CellValue::Geometry { wkt, srid } => match srid {
                    Some(srid) => format!("SDO_GEOMETRY({}, {srid})", quote_oracle_string(wkt)),
                    None => format!("SDO_GEOMETRY({})", quote_oracle_string(wkt)),
                },
            },
        }
    }
}

/// Escape a string as an Oracle single-quoted literal (`''` for an embedded quote).
fn quote_oracle_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Wrap a driver-decoded temporal value as an NLS-independent Oracle literal. The Oracle driver
/// renders `DATE`/`TIMESTAMP` as text (`2025-01-02 03:04:05[.fraction][ +HH:MM]`; the older
/// `2025-01-02T03:04:05.123456789Z` form is accepted too). Returns `None` when the column is not
/// temporal or the text is not a recognizable datetime, so an ordinary string is still quoted.
fn oracle_temporal_literal(text: &str, column_type: &str) -> Option<String> {
    let base = column_type.trim().to_ascii_uppercase();
    let timestamp = base.starts_with("TIMESTAMP");
    if !timestamp && !base.starts_with("DATE") {
        return None;
    }
    let (datetime, offset) = split_iso_datetime(text)?;
    if timestamp {
        // The format below always ends in `.FF9`, while display text may omit the fraction or
        // trim trailing zeros, so pad it to exactly nine digits before wrapping.
        let datetime = pad_temporal_fraction(&datetime);
        return Some(match offset {
            Some(offset) => format!(
                "TO_TIMESTAMP_TZ('{datetime} {offset}', 'YYYY-MM-DD HH24:MI:SS.FF9 TZH:TZM')"
            ),
            None => format!("TO_TIMESTAMP('{datetime}', 'YYYY-MM-DD HH24:MI:SS.FF9')"),
        });
    }
    // A DATE has whole seconds; drop any (always-zero) fractional part.
    let date = datetime.split('.').next().unwrap_or(&datetime);
    Some(format!("TO_DATE('{date}', 'YYYY-MM-DD HH24:MI:SS')"))
}

/// Split an ISO-ish datetime into `("YYYY-MM-DD HH:MM:SS[.f…]", Some("±HH:MM"))`, normalizing the
/// `T` separator to a space and expanding a bare date to midnight. `None` when the text is not a
/// plain ASCII datetime, so a genuine string is never rewritten.
fn split_iso_datetime(text: &str) -> Option<(String, Option<String>)> {
    let text = text.trim();
    if text.len() < 10 || !text.is_ascii() {
        return None;
    }
    let (body, offset) = if let Some(body) = text.strip_suffix('Z') {
        (body, Some("+00:00".to_string()))
    } else if let Some(index) = text[10..].find(['+', '-']) {
        let index = index + 10;
        (&text[..index], Some(text[index..].to_string()))
    } else {
        (text, None)
    };
    let body = body.trim();
    if body.len() < 10 {
        return None;
    }
    let normalized = body.replace('T', " ");
    let normalized = if normalized.len() == 10 {
        format!("{normalized} 00:00:00")
    } else {
        normalized
    };
    if !normalized
        .chars()
        .all(|character| character.is_ascii_digit() || " -:.".contains(character))
    {
        return None;
    }
    Some((normalized, offset))
}

/// Pad a `YYYY-MM-DD HH:MM:SS[.f…]` body to nine fractional digits for the `.FF9` literal formats.
fn pad_temporal_fraction(datetime: &str) -> String {
    let (base, fraction) = datetime.split_once('.').unwrap_or((datetime, ""));
    let mut digits: String = fraction
        .chars()
        .filter(char::is_ascii_digit)
        .take(9)
        .collect();
    while digits.len() < 9 {
        digits.push('0');
    }
    format!("{base}.{digits}")
}

/// Escape a string as a PostgreSQL standard-conforming single-quoted literal.
fn quote_postgres_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Escape a string as a MySQL single-quoted literal.
fn quote_mysql_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for character in value.chars() {
        match character {
            '\0' => out.push_str("\\0"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{1a}' => out.push_str("\\Z"),
            _ => out.push(character),
        }
    }
    out.push('\'');
    out
}

/// A streaming writer for one table's data. Callers feed pages of decoded rows through
/// [`TableWriter::write_rows`] and seal the file with [`TableWriter::finish`].
pub struct TableWriter {
    inner: Inner,
}

enum Inner {
    Xlsx(Box<XlsxSink>),
    Csv(TextSink),
    Txt(TextSink),
    Sql(SqlSink),
}

impl TableWriter {
    /// Create the output file and write any header the format/options call for.
    pub fn create(
        path: &Path,
        table: &str,
        columns: &[String],
        column_types: &[String],
        format: ExportFormat,
        options: ExportOptions,
        dialect: SqlDialect,
    ) -> Result<Self> {
        let inner = match format {
            ExportFormat::Xlsx => Inner::Xlsx(Box::new(XlsxSink::create(
                path,
                table,
                columns,
                options.include_header,
            )?)),
            ExportFormat::Csv => Inner::Csv(TextSink::create(
                path,
                columns,
                options.include_header,
                ',',
                false,
            )?),
            ExportFormat::Txt => Inner::Txt(TextSink::create(
                path,
                columns,
                options.include_header,
                '\t',
                true,
            )?),
            ExportFormat::Sql => Inner::Sql(SqlSink::create(
                path,
                table,
                columns,
                column_types,
                options.include_header,
                dialect,
            )?),
        };
        Ok(Self { inner })
    }

    /// Append a page of rows.
    pub fn write_rows(&mut self, rows: &[Vec<CellValue>]) -> Result<()> {
        match &mut self.inner {
            Inner::Xlsx(sink) => sink.write_rows(rows),
            Inner::Csv(sink) => sink.write_rows(rows),
            Inner::Txt(sink) => sink.write_rows(rows),
            Inner::Sql(sink) => sink.write_rows(rows),
        }
    }

    /// Flush the remaining buffered data and close the file.
    pub fn finish(self) -> Result<()> {
        match self.inner {
            Inner::Xlsx(sink) => (*sink).finish(),
            Inner::Csv(sink) => sink.finish(),
            Inner::Txt(sink) => sink.finish(),
            Inner::Sql(sink) => sink.finish(),
        }
    }
}

/// One result set written into a multi-sheet `.xlsx` workbook by [`write_workbook`].
pub struct WorkbookSheet<'a> {
    /// The sheet title; sanitised and made unique within the workbook.
    pub name: &'a str,
    pub columns: &'a [String],
    pub rows: &'a [Vec<CellValue>],
}

/// Write several result sets into one `.xlsx` file, one worksheet per result. Used when a query
/// run produced multiple result sets and the user exports them together: Excel's sheet model is
/// the natural container, so the user gets one file instead of one file per result.
pub fn write_workbook(
    path: &Path,
    sheets: &[WorkbookSheet<'_>],
    options: ExportOptions,
) -> Result<()> {
    let mut workbook = Workbook::new();
    let header = Format::new().set_bold();
    let mut names: Vec<String> = Vec::with_capacity(sheets.len());
    for sheet in sheets {
        let worksheet = workbook.add_worksheet();
        worksheet.set_name(unique_sheet_name(sheet.name, &mut names))?;
        let mut row = 0u32;
        if options.include_header {
            for (col, name) in sheet.columns.iter().enumerate() {
                worksheet.write_string_with_format(row, col as u16, name, &header)?;
            }
            row += 1;
        }
        for cells in sheet.rows {
            for (col, value) in cells.iter().enumerate() {
                write_xlsx_cell(worksheet, row, col, value)?;
            }
            row += 1;
        }
        worksheet.autofit();
    }
    workbook.save(path)?;
    Ok(())
}

/// Write a `.xlsx` workbook. rust_xlsxwriter buffers every row until `save`, so this is the only
/// sink whose memory use grows with the table.
struct XlsxSink {
    path: PathBuf,
    workbook: Workbook,
    sheet: usize,
    next_row: u32,
}

impl XlsxSink {
    fn create(path: &Path, table: &str, columns: &[String], include_header: bool) -> Result<Self> {
        let mut workbook = Workbook::new();
        let next_row = {
            let worksheet = workbook.add_worksheet();
            worksheet.set_name(sheet_name(table))?;
            if include_header {
                let header = Format::new().set_bold();
                for (col, name) in columns.iter().enumerate() {
                    worksheet.write_string_with_format(0, col as u16, name, &header)?;
                }
                1
            } else {
                0
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            workbook,
            sheet: 0,
            next_row,
        })
    }

    fn write_rows(&mut self, rows: &[Vec<CellValue>]) -> Result<()> {
        let worksheet = self.workbook.worksheet_from_index(self.sheet)?;
        for row in rows {
            for (col, value) in row.iter().enumerate() {
                write_xlsx_cell(worksheet, self.next_row, col, value)?;
            }
            self.next_row += 1;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.workbook.worksheet_from_index(self.sheet)?.autofit();
        self.workbook.save(&self.path)?;
        Ok(())
    }
}

/// Write one cell, choosing the Excel type from the decoded value. `NULL` cells are left blank.
fn write_xlsx_cell(
    worksheet: &mut Worksheet,
    row: u32,
    col: usize,
    value: &CellValue,
) -> Result<()> {
    let col = col as u16;
    match value {
        CellValue::Null => {}
        CellValue::Bool(value) => {
            worksheet.write_boolean(row, col, *value)?;
        }
        CellValue::Int(value) => write_excel_integer(worksheet, row, col, *value)?,
        CellValue::Uint(value) => {
            if excel_integer_fits(*value) {
                worksheet.write_number(row, col, *value as f64)?;
            } else {
                worksheet.write_string(row, col, value.to_string())?;
            }
        }
        CellValue::Float(value) => {
            if value.is_finite() {
                worksheet.write_number(row, col, *value)?;
            }
        }
        CellValue::Text(value) => {
            worksheet.write_string(row, col, truncate(value))?;
        }
        CellValue::Bytes(_) | CellValue::Geometry { .. } => {
            worksheet.write_string(row, col, truncate(&value.as_display()))?;
        }
    }
    Ok(())
}

/// Excel stores numbers as doubles and only displays 15 significant decimal digits, so an integer
/// with more digits would be rounded (`...123456` turning into `...000000`). Integers up to
/// 15 digits stay numbers; longer ones are written as text so every digit survives.
const XLSX_MAX_EXACT_INTEGER: u64 = 999_999_999_999_999;

fn excel_integer_fits(value: u64) -> bool {
    value <= XLSX_MAX_EXACT_INTEGER
}

fn write_excel_integer(worksheet: &mut Worksheet, row: u32, col: u16, value: i64) -> Result<()> {
    if excel_integer_fits(value.unsigned_abs()) {
        worksheet.write_number(row, col, value as f64)?;
    } else {
        worksheet.write_string(row, col, value.to_string())?;
    }
    Ok(())
}

/// An Excel sheet name: invalid characters replaced, capped at 31 characters.
fn sheet_name(table: &str) -> String {
    let cleaned: String = table
        .chars()
        .map(|character| {
            if "[]:*?/\\".contains(character) {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    let name = if trimmed.is_empty() {
        "Sheet1".to_string()
    } else {
        trimmed.to_string()
    };
    name.chars().take(31).collect()
}

/// Make `name` a valid, case-insensitively unique Excel sheet name. Excel rejects duplicates and
/// matches names case-insensitively, so `结果1` / `结果1` would make `save` fail.
fn unique_sheet_name(name: &str, used: &mut Vec<String>) -> String {
    let base = sheet_name(name);
    let mut candidate = base.clone();
    let mut number = 2u32;
    while used
        .iter()
        .any(|seen| seen.eq_ignore_ascii_case(&candidate))
    {
        let suffix = format!(" ({number})");
        let keep = 31usize.saturating_sub(suffix.chars().count());
        candidate = format!("{}{}", base.chars().take(keep).collect::<String>(), suffix);
        number += 1;
    }
    used.push(candidate.clone());
    candidate
}

fn truncate(value: &str) -> String {
    value.chars().take(XLSX_MAX_CELL_CHARS).collect()
}

/// Write delimiter-separated text (CSV with RFC 4180 quoting, or tab-separated plain text).
struct TextSink {
    out: BufWriter<File>,
    delimiter: char,
    /// Plain text keeps one record per line, so it replaces rather than quotes special characters.
    plain: bool,
}

impl TextSink {
    fn create(
        path: &Path,
        columns: &[String],
        include_header: bool,
        delimiter: char,
        plain: bool,
    ) -> Result<Self> {
        let mut sink = Self {
            out: file_writer(path)?,
            delimiter,
            plain,
        };
        if include_header {
            let cells: Vec<String> = columns.to_vec();
            sink.write_row(&cells)?;
        }
        Ok(sink)
    }

    fn write_rows(&mut self, rows: &[Vec<CellValue>]) -> Result<()> {
        for row in rows {
            let cells: Vec<String> = row.iter().map(text_cell).collect();
            self.write_row(&cells)?;
        }
        Ok(())
    }

    fn write_row(&mut self, cells: &[String]) -> Result<()> {
        for (index, cell) in cells.iter().enumerate() {
            if index > 0 {
                write!(self.out, "{}", self.delimiter)?;
            }
            if self.plain {
                write!(self.out, "{}", escape_plain(cell))?;
            } else {
                write!(self.out, "{}", escape_csv(cell, self.delimiter))?;
            }
        }
        writeln!(self.out)?;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.out.flush()?;
        Ok(())
    }
}

/// RFC 4180 CSV escaping: quote when the field contains the delimiter, a quote or a line break.
fn escape_csv(value: &str, delimiter: char) -> String {
    if value.contains(delimiter)
        || value.contains('"')
        || value.contains('\n')
        || value.contains('\r')
    {
        let escaped = value.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

/// Keep one plain-text record on one line by replacing the delimiter and line breaks with spaces.
fn escape_plain(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

/// The text representation of a cell for CSV/TXT: `NULL` is an empty field, everything else is its
/// display form (bytes as uppercase hex).
fn text_cell(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        other => other.as_display(),
    }
}

/// Write an engine-flavoured SQL script: a table comment, then batched multi-row `INSERT`s.
struct SqlSink {
    out: BufWriter<File>,
    table: String,
    columns: Vec<String>,
    /// Column engine types, parallel to `columns`; the Oracle dialect wraps temporal values.
    column_types: Vec<String>,
    dialect: SqlDialect,
    include_columns: bool,
    batch: Vec<String>,
    batch_bytes: usize,
}

impl SqlSink {
    fn create(
        path: &Path,
        table: &str,
        columns: &[String],
        column_types: &[String],
        include_columns: bool,
        dialect: SqlDialect,
    ) -> Result<Self> {
        let mut out = file_writer(path)?;
        writeln!(out, "-- Table: {table}")?;
        Ok(Self {
            out,
            table: table.to_string(),
            columns: columns.to_vec(),
            column_types: column_types.to_vec(),
            dialect,
            include_columns,
            batch: Vec::new(),
            batch_bytes: 0,
        })
    }

    fn write_rows(&mut self, rows: &[Vec<CellValue>]) -> Result<()> {
        for row in rows {
            let values: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    self.dialect
                        .literal(value, self.column_types.get(index).map(String::as_str))
                })
                .collect();
            let literal = format!("({})", values.join(", "));
            let bytes = literal.len() + 2;
            let full = !self.batch.is_empty()
                && (self.batch.len() >= SQL_BATCH_ROWS
                    || self.batch_bytes + bytes > SQL_BATCH_BYTES);
            if full {
                self.flush()?;
            }
            self.batch.push(literal);
            self.batch_bytes += bytes;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.batch.is_empty() {
            return Ok(());
        }
        let target = self.dialect.quote_identifier(&self.table);
        if self.include_columns && !self.columns.is_empty() {
            let columns = self
                .columns
                .iter()
                .map(|column| self.dialect.quote_identifier(column))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(self.out, "INSERT INTO {target} ({columns}) VALUES")?;
        } else {
            writeln!(self.out, "INSERT INTO {target} VALUES")?;
        }
        writeln!(self.out, "{}", self.batch.join(",\n"))?;
        writeln!(self.out, ";")?;
        self.batch.clear();
        self.batch_bytes = 0;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.flush()?;
        self.out.flush()?;
        Ok(())
    }
}

fn file_writer(path: &Path) -> Result<BufWriter<File>> {
    Ok(BufWriter::new(File::create(path)?))
}

/// Derive a default output path for `table` in `directory`.
pub fn default_output_path(directory: &str, table: &str, format: ExportFormat) -> String {
    let file = format!("{}.{}", sanitize_file_stem(table), format.extension());
    Path::new(directory)
        .join(file)
        .to_string_lossy()
        .into_owned()
}

/// Strip path separators and other characters that cannot appear in a file name.
pub fn sanitize_file_stem(table: &str) -> String {
    let cleaned: String = table
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => character,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "table".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(extension: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("rustgrid-export-{unique}.{extension}"))
    }

    fn columns() -> Vec<String> {
        vec!["id".to_string(), "name".to_string()]
    }

    fn rows() -> Vec<Vec<CellValue>> {
        vec![
            vec![CellValue::Int(1), CellValue::Text("a,b".to_string())],
            vec![CellValue::Null, CellValue::Text("say \"hi\"".to_string())],
        ]
    }

    fn write(format: ExportFormat, options: ExportOptions) -> (PathBuf, String) {
        let path = temp_file(format.extension());
        let mut writer = TableWriter::create(
            &path,
            "users",
            &columns(),
            &[],
            format,
            options,
            SqlDialect::MySql,
        )
        .unwrap();
        writer.write_rows(&rows()).unwrap();
        writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        (path, text)
    }

    #[test]
    fn sql_spatial_literals_use_the_engine_constructor() {
        let geometry = CellValue::geometry("POINT(1 2)", Some(4326));
        assert_eq!(
            SqlDialect::MySql.literal(&geometry, Some("geometry")),
            "ST_GeomFromText('POINT(1 2)', 4326)"
        );
        assert_eq!(
            SqlDialect::Postgres.literal(&geometry, Some("geometry")),
            "ST_GeomFromEWKT('SRID=4326;POINT(1 2)')"
        );
        assert_eq!(
            SqlDialect::MySql.literal(&CellValue::geometry("POINT(3 4)", None), Some("geometry")),
            "ST_GeomFromText('POINT(3 4)')"
        );
    }

    #[test]
    fn text_export_writes_wkt_for_geometry() {
        let mut path = temp_file("csv");
        let mut writer = TableWriter::create(
            &path,
            "places",
            &["location".to_string()],
            &[],
            ExportFormat::Csv,
            ExportOptions::default(),
            SqlDialect::MySql,
        )
        .unwrap();
        writer
            .write_rows(&[vec![CellValue::geometry("POINT(1 2)", Some(4326))]])
            .unwrap();
        writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "location\nPOINT(1 2)\n");
        std::fs::remove_file(&mut path).ok();
    }

    #[test]
    fn csv_quotes_and_headers() {
        let (path, text) = write(ExportFormat::Csv, ExportOptions::default());
        assert_eq!(text, "id,name\n1,\"a,b\"\n,\"say \"\"hi\"\"\"\n");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn csv_without_headers() {
        let (path, text) = write(
            ExportFormat::Csv,
            ExportOptions {
                include_header: false,
            },
        );
        assert_eq!(text.lines().count(), 2);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn sql_batches_and_escapes() {
        let (path, text) = write(ExportFormat::Sql, ExportOptions::default());
        assert!(text.contains("-- Table: users"));
        assert!(text.contains("INSERT INTO `users` (`id`, `name`) VALUES"));
        assert!(text.contains("(1, 'a,b')"));
        assert!(text.contains("(NULL, 'say \\\"hi\\\"')"));
        assert!(text.trim_end().ends_with(';'));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn oracle_sql_wraps_temporal_literals() {
        let path = temp_file("sql");
        let columns = vec![
            "id".to_string(),
            "hired".to_string(),
            "stamp".to_string(),
            "note".to_string(),
        ];
        let types = vec![
            "NUMBER".to_string(),
            "DATE".to_string(),
            "TIMESTAMP".to_string(),
            "VARCHAR2".to_string(),
        ];
        let mut writer = TableWriter::create(
            &path,
            "emp",
            &columns,
            &types,
            ExportFormat::Sql,
            ExportOptions::default(),
            SqlDialect::Oracle,
        )
        .unwrap();
        writer
            .write_rows(&[vec![
                CellValue::Int(1),
                CellValue::Text("2025-01-02T00:00:00.000000000Z".to_string()),
                CellValue::Text("2025-01-02T03:04:05.123456789+08:30".to_string()),
                // A VARCHAR2 that merely looks like a datetime must stay quoted.
                CellValue::Text("2025-01-02T03:04:05".to_string()),
            ]])
            .unwrap();
        writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("TO_DATE('2025-01-02 00:00:00', 'YYYY-MM-DD HH24:MI:SS')"));
        assert!(text.contains(
            "TO_TIMESTAMP_TZ('2025-01-02 03:04:05.123456789 +08:30', 'YYYY-MM-DD HH24:MI:SS.FF9 TZH:TZM')"
        ));
        assert!(text.contains("'2025-01-02T03:04:05'"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn txt_is_tab_delimited_and_single_line() {
        let path = temp_file("txt");
        let mut writer = TableWriter::create(
            &path,
            "users",
            &columns(),
            &[],
            ExportFormat::Txt,
            ExportOptions::default(),
            SqlDialect::MySql,
        )
        .unwrap();
        writer
            .write_rows(&[vec![
                CellValue::Int(1),
                CellValue::Text("a\tb\nc".to_string()),
            ]])
            .unwrap();
        writer.finish().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "id\tname\n1\ta b c\n"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn xlsx_writes_a_non_empty_workbook() {
        let path = temp_file("xlsx");
        let mut writer = TableWriter::create(
            &path,
            "users",
            &columns(),
            &[],
            ExportFormat::Xlsx,
            ExportOptions::default(),
            SqlDialect::MySql,
        )
        .unwrap();
        writer.write_rows(&rows()).unwrap();
        writer.finish().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn oracle_temporal_literal_accepts_trimmed_display_text() {
        assert_eq!(
            oracle_temporal_literal("2026-03-27 17:37:52", "DATE").as_deref(),
            Some("TO_DATE('2026-03-27 17:37:52', 'YYYY-MM-DD HH24:MI:SS')")
        );
        assert_eq!(
            oracle_temporal_literal("2026-03-27 17:37:52", "TIMESTAMP(6)").as_deref(),
            Some(
                "TO_TIMESTAMP('2026-03-27 17:37:52.000000000', \
                 'YYYY-MM-DD HH24:MI:SS.FF9')"
            )
        );
        assert_eq!(
            oracle_temporal_literal("2026-03-27 17:37:52.5", "TIMESTAMP(6)").as_deref(),
            Some(
                "TO_TIMESTAMP('2026-03-27 17:37:52.500000000', \
                 'YYYY-MM-DD HH24:MI:SS.FF9')"
            )
        );
        assert_eq!(
            oracle_temporal_literal("2026-03-27 17:37:52 +08:30", "TIMESTAMP(6) WITH TIME ZONE")
                .as_deref(),
            Some(
                "TO_TIMESTAMP_TZ('2026-03-27 17:37:52.000000000 +08:30', \
                 'YYYY-MM-DD HH24:MI:SS.FF9 TZH:TZM')"
            )
        );
    }

    #[test]
    fn xlsx_keeps_long_integers_out_of_excel_numbers() {
        // 15 digits still fit Excel's exact numeric range and stay numbers.
        assert!(excel_integer_fits(999_999_999_999_999));
        assert!(excel_integer_fits(0));
        // 16+ digits are rounded by Excel; they are written as text instead.
        assert!(!excel_integer_fits(1_000_000_000_000_000));
        assert!(!excel_integer_fits(123_456_789_012_345_678));
        assert!(!excel_integer_fits(u64::MAX));
    }

    #[test]
    fn workbook_writes_one_sheet_per_result() {
        let path = temp_file("xlsx");
        let first_rows = rows();
        let second_rows = vec![vec![CellValue::Int(2), CellValue::Text("b".to_string())]];
        let first_columns = columns();
        let second_columns = columns();
        write_workbook(
            &path,
            &[
                WorkbookSheet {
                    name: "Result 1",
                    columns: &first_columns,
                    rows: &first_rows,
                },
                WorkbookSheet {
                    name: "Result 1",
                    columns: &second_columns,
                    rows: &second_rows,
                },
            ],
            ExportOptions::default(),
        )
        .unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn default_paths_are_sanitized() {
        let path = default_output_path("C:\\out", "a/b", ExportFormat::Csv);
        assert!(path.ends_with("a_b.csv"));
    }
}
