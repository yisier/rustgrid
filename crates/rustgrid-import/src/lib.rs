//! Source-file readers for RustGrid's Import Wizard.
//!
//! The wizard needs a source's table names (to auto-match fields) and their data rows (to write
//! into the destination table), with every cell rendered as text. The readers live here rather
//! than in the UI so adding another source format is a change to one crate; the app only depends
//! on [`SourceKind`], [`SheetData`] and [`ColumnDef`](rustgrid_core::ColumnDef).
//!
//! Excel workbooks (`.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`) are read through `calamine` with
//! its `dates` feature, so date-formatted cells arrive as dates instead of serial numbers. CSV
//! (comma) and text (tab) are read with a small delimiter-aware parser that understands RFC 4180
//! quoting; both decode as UTF-8, falling back to GB18030 for legacy Chinese files.

use std::collections::HashSet;
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use rustgrid_core::{ColumnDef, DriverDialect, TableSchema, map_schema};

/// A source-file error, rendered to the user by the wizard.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("could not open the file: {0}")]
    Open(String),

    #[error("could not read the file: {0}")]
    Read(String),
}

pub type Result<T> = std::result::Result<T, ImportError>;

/// The source formats the Import Wizard can read, in the order it offers them. A workbook has one
/// table per worksheet; a delimited text file has a single table named after the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Excel,
    Csv,
    Text,
}

impl SourceKind {
    /// The source's table names: a workbook's worksheets, or the file stem for delimited text.
    pub fn tables(self, path: &Path) -> Result<Vec<String>> {
        match self {
            SourceKind::Excel => sheet_names(path),
            SourceKind::Csv | SourceKind::Text => Ok(vec![file_stem(path)]),
        }
    }

    /// Read one of [`SourceKind::tables`]. For delimited text `table` is only a label and the whole
    /// file is read.
    pub fn read(self, path: &Path, table: &str) -> Result<SheetData> {
        match self {
            SourceKind::Excel => read_sheet(path, table),
            // CSV is defined as comma-separated; TXT has no fixed delimiter, so detect it.
            SourceKind::Csv => read_delimited(path, Some(b',')),
            SourceKind::Text => read_delimited(path, None),
        }
    }
}

/// One source table's header and data rows. Every cell is text; `None` is an empty cell.
#[derive(Debug, Clone, Default)]
pub struct SheetData {
    /// The column names, taken from the first non-empty row. Empty headers are named
    /// `column_N` and duplicates are suffixed so the names are usable as table columns.
    pub headers: Vec<String>,
    /// The data rows, each padded/truncated to `headers.len()`. Fully empty rows are dropped.
    pub rows: Vec<Vec<Option<String>>>,
}

/// The worksheet names of a workbook, in workbook order.
pub fn sheet_names(path: &Path) -> Result<Vec<String>> {
    let workbook =
        open_workbook_auto(path).map_err(|error| ImportError::Open(error.to_string()))?;
    Ok(workbook.sheet_names().to_vec())
}

/// Read one worksheet's header and data rows.
pub fn read_sheet(path: &Path, sheet: &str) -> Result<SheetData> {
    let mut workbook =
        open_workbook_auto(path).map_err(|error| ImportError::Open(error.to_string()))?;
    let range = workbook
        .worksheet_range(sheet)
        .map_err(|error| ImportError::Read(error.to_string()))?;

    let raw = range
        .rows()
        .map(|row| row.iter().map(cell_to_string).collect())
        .collect();
    Ok(build_sheet(raw))
}

/// Read a delimited text file. `delimiter` is `None` to auto-detect the field delimiter.
fn read_delimited(path: &Path, delimiter: Option<u8>) -> Result<SheetData> {
    let bytes = std::fs::read(path).map_err(|error| ImportError::Open(error.to_string()))?;
    let text = decode_text(&bytes);
    let delimiter = delimiter.unwrap_or_else(|| detect_delimiter(&text));
    Ok(build_sheet(parse_delimited(&text, delimiter)))
}

/// The candidates tried when a text file's field delimiter is not fixed.
const DELIMITER_CANDIDATES: [u8; 4] = *b"\t,;|";
/// Non-empty lines sampled when detecting the delimiter, keeping detection cheap on large files.
const DELIMITER_SAMPLE_LINES: usize = 50;

/// Guess a text file's field delimiter by trying each candidate and keeping the one that splits
/// the sample into the most consistent number of columns per line. Falls back to a tab, so a
/// single-column file stays one column.
fn detect_delimiter(text: &str) -> u8 {
    let sample: Vec<&str> = text
        .split(['\r', '\n'])
        .filter(|line| !line.trim().is_empty())
        .take(DELIMITER_SAMPLE_LINES)
        .collect();
    if sample.is_empty() {
        return b'\t';
    }
    let sample = sample.join("\n");

    let mut best = (b'\t', 0usize);
    for candidate in DELIMITER_CANDIDATES {
        // Count lines per column count, ignoring single-column lines (no delimiter of this kind).
        let mut counts: Vec<usize> = parse_delimited(&sample, candidate)
            .iter()
            .map(Vec::len)
            .filter(|&columns| columns > 1)
            .collect();
        if counts.is_empty() {
            continue;
        }
        counts.sort_unstable();
        let (mut modal, mut modal_count) = (0usize, 0usize);
        let mut index = 0;
        while index < counts.len() {
            let mut end = index;
            while end < counts.len() && counts[end] == counts[index] {
                end += 1;
            }
            if end - index > modal_count {
                modal_count = end - index;
                modal = counts[index];
            }
            index = end;
        }
        let score = modal_count * modal;
        if score > best.1 {
            best = (candidate, score);
        }
    }
    best.0
}

/// Decode file bytes as UTF-8, falling back to GB18030 so legacy Chinese CSV/TXT files stay
/// readable. A UTF-8 BOM is stripped.
fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    }
}

/// Parse delimited text into rows of optional cells. Understands RFC 4180 quoting (`"` quoting,
/// `""` escapes, embedded delimiters/newlines) and treats an empty field as `None` (SQL `NULL`).
fn parse_delimited(text: &str, delimiter: u8) -> Vec<Vec<Option<String>>> {
    let delimiter = delimiter as char;
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut row: Vec<Option<String>> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(character) = chars.next() {
        if in_quotes {
            if character == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(character);
            }
        } else if character == '"' && field.is_empty() {
            in_quotes = true;
        } else if character == delimiter {
            row.push(take_cell(&mut field));
        } else if character == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(take_cell(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if character == '\n' {
            row.push(take_cell(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(character);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(take_cell(&mut field));
        rows.push(row);
    }
    rows
}

/// Take the current field as a cell, mapping an empty field to `None`.
fn take_cell(field: &mut String) -> Option<String> {
    if field.is_empty() {
        None
    } else {
        Some(std::mem::take(field))
    }
}

/// The table name a delimited file imports as: its file stem, else `import`.
fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.trim().is_empty())
        .unwrap_or_else(|| "import".to_string())
}

/// Turn raw rows into a [`SheetData`]: the first non-empty row is the header, later rows are data,
/// padded/truncated to the header width, with fully empty rows dropped.
fn build_sheet(mut raw: Vec<Vec<Option<String>>>) -> SheetData {
    let mut iter = raw.drain(..);
    let headers = loop {
        match iter.next() {
            Some(row) if row.iter().any(Option::is_some) => break normalise_headers(row),
            Some(_) => continue,
            None => return SheetData::default(),
        }
    };

    let mut rows = Vec::new();
    for mut row in iter {
        row.resize(headers.len(), None);
        row.truncate(headers.len());
        if row.iter().all(Option::is_none) {
            continue;
        }
        rows.push(row);
    }
    SheetData { headers, rows }
}

/// Turn a raw header row into usable column names: blank cells become `column_N` and duplicates
/// get a numeric suffix, so the names can be used verbatim as table columns.
fn normalise_headers(raw: Vec<Option<String>>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    raw.into_iter()
        .enumerate()
        .map(|(index, value)| {
            let mut name = value
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| format!("column_{}", index + 1));
            if !seen.insert(name.clone()) {
                let mut suffix = 2;
                loop {
                    let candidate = format!("{name}_{suffix}");
                    if seen.insert(candidate.clone()) {
                        name = candidate;
                        break;
                    }
                    suffix += 1;
                }
            }
            name
        })
        .collect()
}

/// Render one cell as text. Dates become `YYYY-MM-DD` (date-only) or `YYYY-MM-DD HH:MM:SS`;
/// booleans become `1`/`0` so they read as numbers into any destination column.
fn cell_to_string(cell: &Data) -> Option<String> {
    match cell {
        Data::Empty => None,
        Data::String(value) => {
            if value.is_empty() {
                None
            } else {
                Some(value.clone())
            }
        }
        Data::Int(value) => Some(value.to_string()),
        Data::Float(value) => Some(format_float(*value)),
        Data::Bool(value) => Some(if *value { "1" } else { "0" }.to_string()),
        Data::DateTime(value) => Some(excel_datetime_to_string(value)),
        Data::DateTimeIso(value) => Some(value.clone()),
        Data::DurationIso(value) => Some(value.clone()),
        Data::Error(_) => None,
    }
}

/// Format a float without a trailing `.0` for whole numbers.
fn format_float(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

/// Format an Excel date/time cell. Time-only cells (`[hh]:mm:ss`) render as `HH:MM:SS`.
fn excel_datetime_to_string(value: &calamine::ExcelDateTime) -> String {
    if value.is_duration() {
        let seconds = (value.as_f64() * 86_400.0).round() as i64;
        let seconds = seconds.rem_euclid(86_400);
        return format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        );
    }
    let (year, month, day, hour, minute, second, _milli) = value.to_ymd_hms_milli();
    if hour == 0 && minute == 0 && second == 0 {
        format!("{year:04}-{month:02}-{day:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
    }
}

/// Defaults for an inferred decimal column (`decimal(20,6)`, the usual money column), widened
/// when the values need more integer digits or fractional places.
const INFER_DECIMAL_PRECISION: u32 = 20;
const INFER_DECIMAL_SCALE: u32 = 6;
/// The narrowest decimal ceiling among the supported engines (SQL Server, Oracle and ODBC engines
/// cap DECIMAL at 38 digits). Values needing more precision stay text instead of being truncated
/// on the destination engine.
const INFER_DECIMAL_MAX_PRECISION: u32 = 38;

/// The coarse type inferred for one source column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnKind {
    Integer,
    Decimal { precision: u32, scale: u32 },
    Date,
    DateTime,
    Time,
    Bool,
    Text,
}

/// Infer a destination [`ColumnDef`] per source column from a worksheet's data, for a table the
/// wizard creates, rendered in `target`'s own SQL types (PostgreSQL `timestamp`, SQL Server
/// `datetime2`, Oracle `NUMBER`, ...). Every column is nullable; the caller marks a primary key
/// if it wants one.
pub fn infer_columns(
    headers: &[String],
    rows: &[Vec<Option<String>>],
    target: DriverDialect,
) -> Vec<ColumnDef> {
    // Classify into a dialect-neutral shape using MySQL's type names, then let the portable
    // schema mapper translate that into the destination engine's vocabulary, so importing into
    // PostgreSQL never writes MySQL's `datetime`/`longtext`/`tinyint(1)` into its DDL.
    let columns: Vec<ColumnDef> = headers
        .iter()
        .enumerate()
        .map(|(index, name)| {
            // Scan the whole sheet, not just a leading sample: a decimal or text value late in
            // the data would otherwise be inserted into an inferred `bigint` column and rejected
            // by strict engines such as PostgreSQL (22P02).
            let values = rows
                .iter()
                .filter_map(|row| row.get(index))
                .filter_map(|cell| cell.as_deref());
            let (kind, max_length) = infer_kind(values);
            let mut column = ColumnDef {
                name: name.clone(),
                nullable: true,
                ..Default::default()
            };
            match kind {
                ColumnKind::Integer => column.data_type = "bigint".to_string(),
                ColumnKind::Decimal { precision, scale } => {
                    column.data_type = "decimal".to_string();
                    column.length = precision.to_string();
                    column.decimals = scale.to_string();
                }
                ColumnKind::Date => column.data_type = "date".to_string(),
                ColumnKind::DateTime => column.data_type = "datetime".to_string(),
                ColumnKind::Time => column.data_type = "time".to_string(),
                ColumnKind::Bool => {
                    column.data_type = "tinyint".to_string();
                    column.length = "1".to_string();
                }
                ColumnKind::Text => {
                    if max_length <= 255 {
                        column.data_type = "varchar".to_string();
                        column.length = "255".to_string();
                    } else {
                        column.data_type = "longtext".to_string();
                    }
                }
            }
            column
        })
        .collect();
    map_schema(
        &TableSchema {
            columns,
            ..Default::default()
        },
        DriverDialect::Mysql,
        target,
    )
    .columns
}

/// Classify a set of sample values: all integers, all decimals, all dates/datetimes, all times,
/// all booleans, or text. An empty sample is text. Also returns the longest value so text columns
/// can choose between `varchar` and `longtext`. A column mixing date-only and date+time values
/// becomes a datetime column (the time is preserved; midnight dates still fit).
fn infer_kind<'a>(values: impl Iterator<Item = &'a str>) -> (ColumnKind, usize) {
    let mut any = false;
    let mut integer = true;
    let mut decimal = true;
    let mut boolean = true;
    let mut date_like = true;
    let mut any_time = false;
    let mut time_only = true;
    let mut max_length = 0usize;
    let mut decimal_integer_digits = 0usize;
    let mut decimal_scale = 0usize;

    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        any = true;
        max_length = max_length.max(value.chars().count());
        if integer && !is_integer(value) {
            integer = false;
        }
        if decimal {
            match decimal_shape(value) {
                Some(shape) => {
                    decimal_integer_digits = decimal_integer_digits.max(shape.integer_digits);
                    decimal_scale = decimal_scale.max(shape.scale);
                }
                None => decimal = false,
            }
        }
        if boolean && !is_bool(value) {
            boolean = false;
        }
        if time_only && !is_time(value) {
            time_only = false;
        }
        match datetime_kind(value) {
            Some(true) => {}
            Some(false) => any_time = true,
            None => date_like = false,
        }
    }

    if !any {
        return (ColumnKind::Text, max_length);
    }
    // Keep `decimal(20,6)` for ordinary values, widening the precision and scale when the sample
    // needs more digits so inserting the values never overflows the declared column.
    let scale = decimal_scale.max(INFER_DECIMAL_SCALE as usize);
    let precision =
        (INFER_DECIMAL_PRECISION as usize).max(decimal_integer_digits.saturating_add(scale));
    let kind = if integer {
        ColumnKind::Integer
    } else if decimal && precision <= INFER_DECIMAL_MAX_PRECISION as usize {
        ColumnKind::Decimal {
            precision: precision as u32,
            scale: scale as u32,
        }
    } else if date_like {
        if any_time {
            ColumnKind::DateTime
        } else {
            ColumnKind::Date
        }
    } else if time_only {
        ColumnKind::Time
    } else if boolean {
        ColumnKind::Bool
    } else {
        ColumnKind::Text
    };
    (kind, max_length)
}

/// Whether `value` is an integer that can be stored losslessly. Values with a leading zero
/// (`007`, postal codes) stay text so the digits survive.
fn is_integer(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || digits.len() > 19 {
        return false;
    }
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return false;
    }
    value.parse::<i64>().is_ok()
}

/// How many digits a decimal literal needs to be stored exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DecimalShape {
    /// Significant digits before the decimal point (leading zeros excluded).
    integer_digits: usize,
    /// Digits after the decimal point needed to write the value exactly.
    scale: usize,
}

/// The digit shape of a decimal literal; `None` when `value` is not a plain decimal number.
///
/// A leading `+`, a leading-zero integer code (`007`) and whole numbers outside the `bigint`
/// range (`30002025010433576707`) return `None` so those columns stay text and keep every digit:
/// a wider-than-`i64` ID is not a quantity, and a fixed-precision decimal cannot hold it without
/// overflowing.
fn decimal_shape(value: &str) -> Option<DecimalShape> {
    if value.starts_with('+') {
        return None;
    }
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(index) => {
            let exponent = unsigned[index + 1..].parse::<i64>().ok()?;
            (
                &unsigned[..index],
                Some(exponent.clamp(-1_000_000, 1_000_000)),
            )
        }
        None => (unsigned, None),
    };
    let (integer_part, fraction_part) = match mantissa.split_once('.') {
        Some((integer_part, fraction_part)) => (integer_part, Some(fraction_part)),
        None => (mantissa, None),
    };
    let digits_only = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits_only(integer_part) || fraction_part.is_some_and(|fraction| !digits_only(fraction)) {
        return None;
    }
    let fraction_len = fraction_part.map_or(0, str::len);
    if integer_part.len() + fraction_len == 0 {
        return None;
    }
    // A plain whole number that does not fit `i64` (including leading-zero codes) stays text.
    if fraction_part.is_none() && exponent.is_none() && !is_integer(value) {
        return None;
    }

    let mut integer_digits = integer_part.trim_start_matches('0').len();
    let mut scale = fraction_len as i64 - exponent.unwrap_or(0);
    if scale < 0 {
        integer_digits = integer_digits.saturating_add((-scale) as usize);
        scale = 0;
    }
    // Cap the counts just past the decimal ceiling: anything larger falls back to text anyway.
    let cap = INFER_DECIMAL_MAX_PRECISION as usize + 1;
    Some(DecimalShape {
        integer_digits: integer_digits.min(cap),
        scale: (scale as usize).min(cap),
    })
}

/// Whether `value` is a boolean literal.
fn is_bool(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "yes" | "no"
    )
}

/// Classify a date-like value: `Some(true)` for date only, `Some(false)` for date+time, `None`
/// when it is not a date. Accepts `YYYY-MM-DD[ HH:MM[:SS]]` and `YYYY/MM/DD` with `:`/`-` times.
fn datetime_kind(value: &str) -> Option<bool> {
    let (date, time) = match value.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (value, None),
    };
    if !is_date(date) {
        return None;
    }
    match time {
        Some(time) if is_time(time) => Some(false),
        Some(_) => None,
        None => Some(true),
    }
}

/// Whether `value` is `YYYY-MM-DD` or `YYYY/MM/DD` with a real calendar date.
fn is_date(value: &str) -> bool {
    if value.starts_with(['-', '+', '/']) {
        return false;
    }
    let separator = if value.contains('/') { "/" } else { "-" };
    let mut parts = value.split(separator);
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if year.len() != 4 || month.is_empty() || day.is_empty() {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return false;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day).is_some()
}

/// Whether `value` is `HH:MM` or `HH:MM:SS`, optionally with trailing fractional seconds and a
/// `Z` or numeric timezone offset.
fn is_time(value: &str) -> bool {
    let value = value.trim();
    let value = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix('z'))
        .unwrap_or(value);
    let value = match value.rfind(['+', '-']) {
        Some(index) if index > 0 => &value[..index],
        _ => value,
    };
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return false;
    }
    parts.iter().all(|part| {
        let (whole, fraction) = part.split_once('.').unwrap_or((part, ""));
        !whole.is_empty()
            && whole.bytes().all(|byte| byte.is_ascii_digit())
            && (fraction.is_empty() || fraction.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_and_duplicate_headers_are_made_unique() {
        let headers = normalise_headers(vec![
            None,
            Some("  a  ".to_string()),
            Some("a".to_string()),
            Some(String::new()),
        ]);
        assert_eq!(headers, vec!["column_1", "a", "a_2", "column_4"]);
    }

    #[test]
    fn infers_numeric_date_and_text_columns() {
        let headers: Vec<String> = ["id", "price", "when", "code"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let cell = |value: &str| Some(value.to_string());
        let rows = vec![
            vec![cell("1"), cell("1.5"), cell("2024-01-02"), cell("007")],
            vec![cell("2"), cell("2.25"), cell("2024-03-04"), cell("x")],
        ];
        let columns = infer_columns(&headers, &rows, DriverDialect::Mysql);
        assert_eq!(columns[0].data_type, "bigint");
        assert_eq!(columns[1].data_type, "decimal");
        assert_eq!(columns[2].data_type, "date");
        // A leading-zero code stays text even though the other values are mixed.
        assert_eq!(columns[3].data_type, "varchar");
        assert!(columns.iter().all(|column| column.nullable));
    }

    #[test]
    fn an_empty_column_is_text() {
        let columns = infer_columns(
            &["note".to_string()],
            &[vec![None], vec![None]],
            DriverDialect::Mysql,
        );
        assert_eq!(columns[0].data_type, "varchar");
    }

    #[test]
    fn datetime_and_boolean_are_detected() {
        let headers: Vec<String> = ["at", "flag"].iter().map(|name| name.to_string()).collect();
        let rows = vec![
            vec![
                Some("2024-01-02 03:04:05".to_string()),
                Some("true".to_string()),
            ],
            vec![
                Some("2024-01-03 04:05:06".to_string()),
                Some("false".to_string()),
            ],
        ];
        let columns = infer_columns(&headers, &rows, DriverDialect::Mysql);
        assert_eq!(columns[0].data_type, "datetime");
        assert_eq!(columns[1].data_type, "tinyint");
        assert_eq!(columns[1].length, "1");
    }

    #[test]
    fn inferred_types_use_the_target_engines_names() {
        let headers: Vec<String> = ["id", "price", "at", "day", "flag", "code", "long_note"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let long = "x".repeat(300);
        let rows = vec![
            vec![
                Some("1".to_string()),
                Some("1.5".to_string()),
                Some("2024-01-02 03:04:05".to_string()),
                Some("2024-01-02".to_string()),
                Some("true".to_string()),
                Some("abc".to_string()),
                Some(long.clone()),
            ],
            vec![
                Some("2".to_string()),
                Some("2.25".to_string()),
                Some("2024-01-03 04:05:06".to_string()),
                Some("2024-01-04".to_string()),
                Some("false".to_string()),
                Some("def".to_string()),
                Some(long),
            ],
        ];

        let postgres = infer_columns(&headers, &rows, DriverDialect::Postgres);
        let pg_types: Vec<&str> = postgres
            .iter()
            .map(|column| column.data_type.as_str())
            .collect();
        assert_eq!(
            pg_types,
            vec![
                "bigint",
                "numeric",
                "timestamp",
                "date",
                "boolean",
                "varchar",
                "text"
            ]
        );
        assert_eq!(postgres[1].length, "20");
        assert_eq!(postgres[1].decimals, "6");
        assert_eq!(postgres[5].length, "255");

        let sqlserver = infer_columns(&headers, &rows, DriverDialect::SqlServer);
        let sqlserver_types: Vec<&str> = sqlserver
            .iter()
            .map(|column| column.data_type.as_str())
            .collect();
        assert_eq!(
            sqlserver_types,
            vec![
                "bigint",
                "decimal",
                "datetime2",
                "date",
                "bit",
                "nvarchar",
                "nvarchar"
            ]
        );
        assert_eq!(sqlserver[6].length, "max");

        let oracle = infer_columns(&headers, &rows, DriverDialect::Oracle);
        let oracle_types: Vec<&str> = oracle
            .iter()
            .map(|column| column.data_type.as_str())
            .collect();
        assert_eq!(
            oracle_types,
            vec![
                "NUMBER",
                "NUMBER",
                "TIMESTAMP",
                "DATE",
                "NUMBER",
                "VARCHAR2",
                "CLOB"
            ]
        );

        let sqlite = infer_columns(&headers, &rows, DriverDialect::Sqlite);
        let sqlite_types: Vec<&str> = sqlite
            .iter()
            .map(|column| column.data_type.as_str())
            .collect();
        assert_eq!(
            sqlite_types,
            vec![
                "INTEGER", "NUMERIC", "TEXT", "TEXT", "INTEGER", "TEXT", "TEXT"
            ]
        );

        let clickhouse = infer_columns(&headers, &rows, DriverDialect::ClickHouse);
        let ch_types: Vec<&str> = clickhouse
            .iter()
            .map(|column| column.data_type.as_str())
            .collect();
        assert_eq!(
            ch_types,
            vec![
                "Int64",
                "Decimal",
                "DateTime64(3)",
                "Date",
                "Bool",
                "String",
                "String"
            ]
        );
    }

    #[test]
    fn mixed_date_and_datetime_values_become_datetime() {
        let headers = vec!["at".to_string()];
        let rows = vec![
            vec![Some("2024-01-02".to_string())],
            vec![Some("2024-01-03 04:05:06".to_string())],
        ];
        let columns = infer_columns(&headers, &rows, DriverDialect::Postgres);
        assert_eq!(columns[0].data_type, "timestamp");
    }

    #[test]
    fn time_only_columns_are_detected() {
        let headers = vec!["at".to_string()];
        let rows = vec![
            vec![Some("09:30:00".to_string())],
            vec![Some("14:05".to_string())],
        ];
        let postgres = infer_columns(&headers, &rows, DriverDialect::Postgres);
        assert_eq!(postgres[0].data_type, "time");
        let mysql = infer_columns(&headers, &rows, DriverDialect::Mysql);
        assert_eq!(mysql[0].data_type, "time");
    }

    #[test]
    fn big_integer_ids_stay_text_instead_of_overflowing_decimal() {
        let headers: Vec<String> = ["settle_id", "person_id", "fits", "boundary", "mixed"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let rows = vec![
            vec![
                Some("30002025010433576707".to_string()),
                Some("30000000000000000000004165".to_string()),
                Some("9223372036854775807".to_string()),
                Some("9223372036854775808".to_string()),
                Some("30002025010433576707".to_string()),
            ],
            vec![
                Some("30002025010633693087".to_string()),
                Some("30000000000000000000004165".to_string()),
                Some("-9223372036854775808".to_string()),
                Some("9999999999999999999".to_string()),
                Some("1.5".to_string()),
            ],
        ];

        let postgres = infer_columns(&headers, &rows, DriverDialect::Postgres);
        for index in [0, 1, 3, 4] {
            assert_eq!(
                (
                    postgres[index].data_type.as_str(),
                    postgres[index].length.as_str()
                ),
                ("varchar", "255"),
                "column {index}"
            );
        }
        assert_eq!(postgres[2].data_type, "bigint");

        let mysql = infer_columns(&headers, &rows, DriverDialect::Mysql);
        for index in [0, 1, 3, 4] {
            assert_eq!(mysql[index].data_type, "varchar", "column {index}");
        }
        assert_eq!(mysql[2].data_type, "bigint");
    }

    #[test]
    fn decimal_columns_widen_precision_and_fall_back_to_text_when_too_wide() {
        let headers: Vec<String> = ["amount", "tiny", "too_precise", "too_wide", "exponent"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let rows = vec![
            vec![
                Some("123456789012345678.5".to_string()),
                Some("0.0000001".to_string()),
                Some("1.234567890123456789012345678901234567890".to_string()),
                Some("1234567890123456789012345678901234567890.5".to_string()),
                Some("1.5e2".to_string()),
            ],
            vec![
                Some("2.25".to_string()),
                Some("0.0000002".to_string()),
                Some("2".to_string()),
                Some("2".to_string()),
                Some("3".to_string()),
            ],
        ];

        let postgres = infer_columns(&headers, &rows, DriverDialect::Postgres);
        // 18 integer digits + 6 scale.
        assert_eq!(postgres[0].data_type, "numeric");
        assert_eq!(postgres[0].length, "24");
        assert_eq!(postgres[0].decimals, "6");
        // The default scale 6 grows to keep 7 fractional digits.
        assert_eq!(postgres[1].data_type, "numeric");
        assert_eq!(postgres[1].length, "20");
        assert_eq!(postgres[1].decimals, "7");
        // Beyond 38 digits the values stay text rather than being rounded or rejected on insert.
        assert_eq!(postgres[2].data_type, "varchar");
        assert_eq!(postgres[3].data_type, "varchar");
        // Exponent literals still parse as decimals.
        assert_eq!(postgres[4].data_type, "numeric");
        assert_eq!(postgres[4].length, "20");
        assert_eq!(postgres[4].decimals, "6");
    }

    #[test]
    fn late_decimal_widens_an_inferred_integer_column() {
        // A decimal after the old 200-row sample window must still make the column numeric, so
        // PostgreSQL never receives "1672.03" for an inferred bigint column (22P02).
        let headers = vec!["amount".to_string()];
        let mut rows: Vec<Vec<Option<String>>> = (0..200)
            .map(|index| vec![Some(index.to_string())])
            .collect();
        rows.push(vec![Some("1672.03".to_string())]);

        let postgres = infer_columns(&headers, &rows, DriverDialect::Postgres);
        assert_eq!(postgres[0].data_type, "numeric");
        assert_eq!(postgres[0].length, "20");
        assert_eq!(postgres[0].decimals, "6");
    }

    #[test]
    fn csv_parses_quotes_escapes_and_empty_cells() {
        let rows = parse_delimited(
            "id,name,note\r\n1,\"a,b\",\r\n2,\"say \"\"hi\"\"\",x\n",
            b',',
        );
        assert_eq!(
            rows,
            vec![
                vec![
                    Some("id".to_string()),
                    Some("name".to_string()),
                    Some("note".to_string())
                ],
                vec![Some("1".to_string()), Some("a,b".to_string()), None],
                vec![
                    Some("2".to_string()),
                    Some("say \"hi\"".to_string()),
                    Some("x".to_string())
                ],
            ]
        );
    }

    #[test]
    fn tab_delimited_keeps_commas_inside_fields() {
        let rows = parse_delimited("id\tname\n1\ta,b\n", b'\t');
        assert_eq!(
            rows,
            vec![
                vec![Some("id".to_string()), Some("name".to_string())],
                vec![Some("1".to_string()), Some("a,b".to_string())],
            ]
        );
    }

    #[test]
    fn delimited_sheet_uses_first_row_as_header() {
        let sheet = build_sheet(parse_delimited("\nid,name\n1,a\n\n2,b\n", b','));
        assert_eq!(sheet.headers, vec!["id", "name"]);
        assert_eq!(sheet.rows.len(), 2);
        assert_eq!(sheet.rows[0][0], Some("1".to_string()));
    }

    #[test]
    fn file_stem_is_the_table_name() {
        assert_eq!(file_stem(Path::new("/tmp/Report.csv")), "Report");
        assert_eq!(file_stem(Path::new("")), "import");
    }

    #[test]
    fn detects_common_field_delimiters() {
        assert_eq!(detect_delimiter("a\tb\tc\n1\t2\t3\n"), b'\t');
        assert_eq!(detect_delimiter("a,b,c\n1,2,3\n"), b',');
        assert_eq!(detect_delimiter("a;b;c\n1;2;3\n"), b';');
        assert_eq!(detect_delimiter("a|b|c\n1|2|3\n"), b'|');
    }

    #[test]
    fn detection_ignores_delimiters_inside_quotes() {
        // Commas inside tab-separated fields must not make comma win.
        assert_eq!(detect_delimiter("\"a,b\"\tc\n\"d,e\"\tf\n"), b'\t');
        // Tabs inside comma-separated fields must not make tab win.
        assert_eq!(detect_delimiter("\"a\tb\",c\n\"d\te\",f\n"), b',');
    }

    #[test]
    fn single_column_text_defaults_to_tab() {
        assert_eq!(detect_delimiter("name\nalice\nbob\n"), b'\t');
    }

    #[test]
    fn every_line_ending_style_is_understood() {
        for text in ["a,b\n1,2\n", "a,b\r\n1,2\r\n", "a,b\r1,2\r"] {
            let sheet = build_sheet(parse_delimited(text, b','));
            assert_eq!(sheet.headers, vec!["a", "b"], "for {text:?}");
            assert_eq!(sheet.rows, vec![vec![Some("1".into()), Some("2".into())]]);
        }
    }
}
