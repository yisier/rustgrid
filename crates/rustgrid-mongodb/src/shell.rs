//! MongoDB shell syntax for the grid status line and the query tab.
//!
//! SQL engines show the statement the grid ran in its status bar. A document store has no SQL,
//! so this renders the page's filter, sort and slice as the `db.getCollection(...).find(...)`
//! call a MongoDB user would type into the shell — and parses that same syntax (plus common
//! query chains like `aggregate`/`countDocuments`/`distinct`) back into the JSON command the
//! query tab executes.

use base64::Engine as _;
use mongodb::bson::{Binary, Bson, Document, Regex, Timestamp, spec::BinarySubtype};
use rustgrid_core::{ColumnInfo, FilterNode, SortColumn};

use crate::{filter, value};

/// Build the `db.getCollection(...)` shell statement for one page.
pub fn page_query(
    collection: &str,
    filters: &[FilterNode],
    order_by: &[SortColumn],
    columns: &[ColumnInfo],
    offset: u64,
    page_size: u64,
) -> String {
    let mut statement = format!(
        "db.getCollection({}).find({})",
        quote(collection),
        document(&filter::build(filters, columns))
    );
    if !order_by.is_empty() {
        let mut sort = Document::new();
        for column in order_by {
            sort.insert(
                column.column.clone(),
                Bson::Int32(if column.descending { -1 } else { 1 }),
            );
        }
        statement.push_str(".sort(");
        statement.push_str(&document(&sort));
        statement.push(')');
    }
    statement.push_str(&format!(".limit({page_size}).skip({offset})"));
    statement
}

/// A JSON string literal, which is also a valid shell string literal.
fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{}\"", text.replace('"', "\\\"")))
}

fn document(document: &Document) -> String {
    if document.is_empty() {
        return "{}".to_string();
    }
    let entries = document
        .iter()
        .map(|(key, value)| format!("{}: {}", quote(key), bson_value(value)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {entries} }}")
}

fn bson_value(value: &Bson) -> String {
    match value {
        Bson::Double(value) => {
            if value.is_nan() {
                "NaN".to_string()
            } else if value.is_infinite() {
                if value.is_sign_positive() {
                    "Infinity".to_string()
                } else {
                    "-Infinity".to_string()
                }
            } else {
                value.to_string()
            }
        }
        Bson::String(value) => quote(value),
        Bson::Document(value) => document(value),
        Bson::Array(items) => {
            let values = items.iter().map(bson_value).collect::<Vec<_>>().join(", ");
            format!("[{values}]")
        }
        Bson::Boolean(value) => value.to_string(),
        Bson::Null | Bson::Undefined => "null".to_string(),
        Bson::RegularExpression(regex) => format!(
            "/{}/{}",
            regex.pattern.to_string().replace('/', "\\/"),
            regex.options
        ),
        Bson::JavaScriptCode(code) => format!("Code({})", quote(code)),
        Bson::JavaScriptCodeWithScope(code) => {
            format!("Code({}, {})", quote(&code.code), document(&code.scope))
        }
        Bson::Int32(value) => value.to_string(),
        Bson::Int64(value) => format!("NumberLong({})", quote(&value.to_string())),
        Bson::Timestamp(value) => format!("Timestamp({}, {})", value.time, value.increment),
        Bson::Binary(binary) => format!(
            "BinData({}, {})",
            u8::from(binary.subtype),
            quote(&base64::engine::general_purpose::STANDARD.encode(&binary.bytes))
        ),
        Bson::ObjectId(value) => format!("ObjectId({})", quote(&value.to_hex())),
        Bson::DateTime(value) => format!("ISODate({})", quote(&value::date_text(*value))),
        Bson::Symbol(value) => quote(value),
        Bson::Decimal128(value) => format!("NumberDecimal({})", quote(&value.to_string())),
        Bson::MaxKey => "MaxKey()".to_string(),
        Bson::MinKey => "MinKey()".to_string(),
        Bson::DbPointer(_) => value::compact_json(value),
    }
}

// ----- Parsing -----------------------------------------------------------------------------

/// Parse one MongoDB shell query statement (`db.getCollection("orders").find(...)`) into the
/// JSON command document the query tab executes.
pub fn parse_command(text: &str) -> Result<Document, String> {
    let tokens = tokenize(text)?;
    let mut parser = Parser {
        tokens,
        index: 0,
        len: text.len(),
    };
    parser.parse_statement()
}

/// Whether `text` is written as a MongoDB shell statement rather than a JSON command.
pub fn is_shell_statement(text: &str) -> bool {
    let text = text.trim_start();
    text.strip_prefix("db").is_some_and(|rest| {
        rest.chars()
            .next()
            .is_some_and(|ch| ch == '.' || ch == '[' || ch.is_whitespace())
    })
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    kind: TokenKind,
    pos: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Ident(String),
    String(String),
    Number(String),
    Regex(String, String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    Colon,
    Dot,
    Semicolon,
    Minus,
    Plus,
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let mut lexer = Lexer { text, index: 0 };
    let mut tokens = Vec::new();
    while let Some(token) = lexer.next_token()? {
        tokens.push(token);
    }
    Ok(tokens)
}

struct Lexer<'a> {
    text: &'a str,
    index: usize,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.index..].chars().next()
    }

    fn peek_next(&self) -> Option<char> {
        let mut chars = self.text[self.index..].chars();
        chars.next()?;
        chars.next()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.index += ch.len_utf8();
        Some(ch)
    }

    fn starts_with(&self, text: &str) -> bool {
        self.text[self.index..].starts_with(text)
    }

    fn next_token(&mut self) -> Result<Option<Token>, String> {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.advance();
            }
            if self.starts_with("//") {
                while let Some(ch) = self.advance() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            if self.starts_with("/*") {
                self.advance();
                self.advance();
                loop {
                    if self.starts_with("*/") {
                        self.advance();
                        self.advance();
                        break;
                    }
                    if self.advance().is_none() {
                        return Err(format!(
                            "MongoDB shell 语法错误（位置 {}）：注释未闭合",
                            self.index + 1
                        ));
                    }
                }
                continue;
            }
            break;
        }
        let Some(ch) = self.peek() else {
            return Ok(None);
        };
        let pos = self.index;
        let kind = match ch {
            '{' => {
                self.advance();
                TokenKind::LBrace
            }
            '}' => {
                self.advance();
                TokenKind::RBrace
            }
            '[' => {
                self.advance();
                TokenKind::LBracket
            }
            ']' => {
                self.advance();
                TokenKind::RBracket
            }
            '(' => {
                self.advance();
                TokenKind::LParen
            }
            ')' => {
                self.advance();
                TokenKind::RParen
            }
            ',' => {
                self.advance();
                TokenKind::Comma
            }
            ':' => {
                self.advance();
                TokenKind::Colon
            }
            '.' if self.peek_next().is_some_and(|next| next.is_ascii_digit()) => {
                TokenKind::Number(self.lex_number())
            }
            '.' => {
                self.advance();
                TokenKind::Dot
            }
            ';' => {
                self.advance();
                TokenKind::Semicolon
            }
            '-' => {
                self.advance();
                TokenKind::Minus
            }
            '+' => {
                self.advance();
                TokenKind::Plus
            }
            '"' | '\'' => TokenKind::String(self.lex_string(ch)?),
            '0'..='9' => TokenKind::Number(self.lex_number()),
            '/' => {
                let (pattern, flags) = self.lex_regex()?;
                TokenKind::Regex(pattern, flags)
            }
            ch if is_ident_start(ch) => TokenKind::Ident(self.lex_ident()),
            other => {
                return Err(format!(
                    "MongoDB shell 语法错误（位置 {}）：无法识别的字符 {other:?}",
                    pos + 1
                ));
            }
        };
        Ok(Some(Token { kind, pos }))
    }

    fn lex_ident(&mut self) -> String {
        let start = self.index;
        while self.peek().is_some_and(is_ident_continue) {
            self.advance();
        }
        self.text[start..self.index].to_string()
    }

    fn lex_number(&mut self) -> String {
        let start = self.index;
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.advance();
        }
        if self.peek() == Some('.') {
            self.advance();
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.advance();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.advance();
            if matches!(self.peek(), Some('+' | '-')) {
                self.advance();
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.advance();
            }
        }
        self.text[start..self.index].to_string()
    }

    fn lex_string(&mut self, quote: char) -> Result<String, String> {
        let start = self.index;
        self.advance();
        let mut out = String::new();
        loop {
            let Some(ch) = self.advance() else {
                return Err(self.error(start, "字符串未闭合"));
            };
            if ch == quote {
                return Ok(out);
            }
            if ch == '\n' || ch == '\r' {
                return Err(self.error(start, "字符串不能跨行"));
            }
            if ch != '\\' {
                out.push(ch);
                continue;
            }
            let Some(escaped) = self.advance() else {
                return Err(self.error(start, "字符串未闭合"));
            };
            match escaped {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'v' => out.push('\u{000B}'),
                '0' => out.push('\0'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '/' => out.push('/'),
                '\n' => {}
                '\r' => {
                    if self.peek() == Some('\n') {
                        self.advance();
                    }
                }
                'u' => {
                    let code = self.lex_unicode_escape(start)?;
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                }
                'x' => {
                    let code = self.lex_hex(2, start)?;
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                }
                other => out.push(other),
            }
        }
    }

    fn lex_unicode_escape(&mut self, start: usize) -> Result<u32, String> {
        if self.peek() == Some('{') {
            self.advance();
            let mut digits = String::new();
            while let Some(ch) = self.peek() {
                if ch == '}' {
                    self.advance();
                    if digits.is_empty() {
                        return Err(self.error(start, "无效的 Unicode 转义"));
                    }
                    return u32::from_str_radix(&digits, 16)
                        .map_err(|_| self.error(start, "无效的 Unicode 转义"));
                }
                self.advance();
                digits.push(ch);
            }
            return Err(self.error(start, "无效的 Unicode 转义"));
        }
        let mut code = self.lex_hex(4, start)?;
        if (0xD800..=0xDBFF).contains(&code) && self.starts_with("\\u") {
            let save = self.index;
            self.advance();
            self.advance();
            match self.lex_hex(4, start) {
                Ok(low) if (0xDC00..=0xDFFF).contains(&low) => {
                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                }
                _ => self.index = save,
            }
        }
        Ok(code)
    }

    fn lex_hex(&mut self, count: usize, start: usize) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..count {
            let Some(ch) = self.advance() else {
                return Err(self.error(start, "无效的十六进制转义"));
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(self.error(start, "无效的十六进制转义"));
            };
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn lex_regex(&mut self) -> Result<(String, String), String> {
        let start = self.index;
        self.advance();
        let mut pattern = String::new();
        loop {
            let Some(ch) = self.advance() else {
                return Err(self.error(start, "正则表达式未闭合"));
            };
            match ch {
                '\\' => {
                    let Some(escaped) = self.advance() else {
                        return Err(self.error(start, "正则表达式未闭合"));
                    };
                    if escaped == '\n' || escaped == '\r' {
                        return Err(self.error(start, "正则表达式不能跨行"));
                    }
                    pattern.push('\\');
                    pattern.push(escaped);
                }
                '/' => break,
                '\n' | '\r' => return Err(self.error(start, "正则表达式不能跨行")),
                other => pattern.push(other),
            }
        }
        let mut flags = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphabetic() {
                flags.push(ch);
                self.advance();
            } else {
                break;
            }
        }
        Ok((pattern, flags))
    }

    fn error(&self, start: usize, message: &str) -> String {
        format!("MongoDB shell 语法错误（位置 {}）：{message}", start + 1)
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    len: usize,
}

impl Parser {
    fn peek(&self) -> Option<&TokenKind> {
        self.tokens.get(self.index).map(|token| &token.kind)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.index).cloned()?;
        self.index += 1;
        Some(token)
    }

    fn consume(&mut self, expected: &TokenKind) -> bool {
        if self.peek() == Some(expected) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> Result<(), String> {
        if self.consume(expected) {
            Ok(())
        } else {
            Err(self.error(format!("需要 {label}")))
        }
    }

    fn next_ident(&mut self, label: &str) -> Result<String, String> {
        match self.next() {
            Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) => Ok(name),
            _ => Err(self.error(format!("需要 {label}"))),
        }
    }

    fn error(&self, message: impl Into<String>) -> String {
        let pos = self
            .tokens
            .get(self.index)
            .map(|token| token.pos)
            .unwrap_or(self.len);
        format!(
            "MongoDB shell 语法错误（位置 {}）：{}",
            pos + 1,
            message.into()
        )
    }

    fn error_at(&self, pos: usize, message: impl Into<String>) -> String {
        format!(
            "MongoDB shell 语法错误（位置 {}）：{}",
            pos + 1,
            message.into()
        )
    }

    fn parse_statement(&mut self) -> Result<Document, String> {
        let root = self.next_ident("查询语句应以 db. 开头")?;
        if root != "db" {
            return Err(self.error_at(0, format!("查询语句应以 db. 开头，而不是 {root}")));
        }
        let collection = if self.consume(&TokenKind::Dot) {
            let name =
                self.next_ident("需要集合名，例如 db.orders 或 db.getCollection(\"orders\")")?;
            if name == "getCollection" && self.peek() == Some(&TokenKind::LParen) {
                let args = self.parse_call_args()?;
                single_string_arg("getCollection", &args)?
            } else {
                name
            }
        } else if self.consume(&TokenKind::LBracket) {
            let token = self
                .next()
                .ok_or_else(|| self.error("db[...] 需要集合名字符串"))?;
            let name = match token.kind {
                TokenKind::String(name) => name,
                _ => return Err(self.error_at(token.pos, "db[...] 需要集合名字符串")),
            };
            self.expect(&TokenKind::RBracket, "]")?;
            name
        } else {
            return Err(self.error("db 后需要 . 或 ["));
        };

        let mut command: Option<Document> = None;
        let mut find_chain = false;
        while self.consume(&TokenKind::Dot) {
            let method = self.next_ident("需要方法名，例如 find(...)")?;
            let args = self.parse_call_args()?;
            if let Some(existing) = command.as_mut() {
                if find_chain {
                    apply_find_method(existing, &method, &args)
                        .map_err(|message| self.error(message))?;
                } else {
                    return Err(self.error(format!("该查询后不能再调用 .{method}()")));
                }
                continue;
            }
            match method.as_str() {
                "find" => {
                    command = Some(find_command(&collection, &args, false)?);
                    find_chain = true;
                }
                "findOne" => {
                    command = Some(find_command(&collection, &args, true)?);
                    find_chain = false;
                }
                "aggregate" => {
                    command = Some(aggregate_command(&collection, &args)?);
                    find_chain = false;
                }
                "countDocuments" | "count" => {
                    command = Some(count_command(&collection, &args)?);
                    find_chain = false;
                }
                "estimatedDocumentCount" => {
                    command = Some(estimated_count_command(&collection, &args)?);
                    find_chain = false;
                }
                "distinct" => {
                    command = Some(distinct_command(&collection, &args)?);
                    find_chain = false;
                }
                _ => {
                    return Err(self.error(format!(
                        "不支持的查询方法 .{method}()；支持 find / findOne / aggregate / countDocuments / distinct"
                    )));
                }
            }
        }
        while self.consume(&TokenKind::Semicolon) {}
        if self.peek().is_some() {
            return Err(self.error("语句末尾有多余内容"));
        }
        command.ok_or_else(|| self.error("缺少查询方法，例如 .find({})"))
    }

    fn parse_call_args(&mut self) -> Result<Vec<Bson>, String> {
        self.expect(&TokenKind::LParen, "(")?;
        let mut args = Vec::new();
        if self.consume(&TokenKind::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_value()?);
            if self.consume(&TokenKind::Comma) {
                if self.consume(&TokenKind::RParen) {
                    break;
                }
                continue;
            }
            if self.consume(&TokenKind::RParen) {
                break;
            }
            return Err(self.error("参数之间需要逗号或右括号 )"));
        }
        Ok(args)
    }

    fn parse_value(&mut self) -> Result<Bson, String> {
        let token = self.next().ok_or_else(|| self.error("缺少值"))?;
        let pos = token.pos;
        match token.kind {
            TokenKind::String(text) => Ok(Bson::String(text)),
            TokenKind::Number(raw) => {
                number_literal(&raw, false).map_err(|message| self.error_at(pos, message))
            }
            TokenKind::Regex(pattern, flags) => {
                regex_value(&pattern, &flags).map_err(|message| self.error_at(pos, message))
            }
            TokenKind::Minus => self.parse_signed(pos, true),
            TokenKind::Plus => self.parse_signed(pos, false),
            TokenKind::LBrace => self.parse_document_body(pos),
            TokenKind::LBracket => self.parse_array_body(pos),
            TokenKind::Ident(name) => self.parse_identifier(name, pos),
            _ => Err(self.error_at(pos, "这里需要一个值")),
        }
    }

    fn parse_signed(&mut self, pos: usize, negative: bool) -> Result<Bson, String> {
        let token = self
            .next()
            .ok_or_else(|| self.error_at(pos, "正负号后需要数字"))?;
        match token.kind {
            TokenKind::Number(raw) => {
                number_literal(&raw, negative).map_err(|message| self.error_at(token.pos, message))
            }
            TokenKind::Ident(name) if name == "Infinity" => Ok(Bson::Double(if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            })),
            _ => Err(self.error_at(token.pos, "正负号后需要数字")),
        }
    }

    fn parse_document_body(&mut self, start: usize) -> Result<Bson, String> {
        let mut document = Document::new();
        if self.consume(&TokenKind::RBrace) {
            return Ok(Bson::Document(document));
        }
        loop {
            let token = self
                .next()
                .ok_or_else(|| self.error_at(start, "对象未闭合，缺少 }"))?;
            let key = match token.kind {
                TokenKind::String(key) | TokenKind::Ident(key) => key,
                _ => return Err(self.error_at(token.pos, "对象的键必须是字符串或标识符")),
            };
            self.expect(&TokenKind::Colon, "冒号 :")?;
            let value = self.parse_value()?;
            document.insert(key, value);
            if self.consume(&TokenKind::Comma) {
                if self.consume(&TokenKind::RBrace) {
                    break;
                }
                continue;
            }
            if self.consume(&TokenKind::RBrace) {
                break;
            }
            return Err(self.error("对象的成员之间需要逗号"));
        }
        Ok(Bson::Document(document))
    }

    fn parse_array_body(&mut self, start: usize) -> Result<Bson, String> {
        let mut items = Vec::new();
        if self.consume(&TokenKind::RBracket) {
            return Ok(Bson::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            if self.consume(&TokenKind::Comma) {
                if self.consume(&TokenKind::RBracket) {
                    break;
                }
                continue;
            }
            if self.consume(&TokenKind::RBracket) {
                break;
            }
            return Err(self.error_at(start, "数组元素之间需要逗号，或用 ] 结束数组"));
        }
        Ok(Bson::Array(items))
    }

    fn parse_identifier(&mut self, name: String, pos: usize) -> Result<Bson, String> {
        match name.as_str() {
            "true" => return Ok(Bson::Boolean(true)),
            "false" => return Ok(Bson::Boolean(false)),
            "null" => return Ok(Bson::Null),
            "undefined" => return Ok(Bson::Undefined),
            "NaN" => return Ok(Bson::Double(f64::NAN)),
            "Infinity" => return Ok(Bson::Double(f64::INFINITY)),
            "new" => {
                let constructor = self.next_ident("new 后需要构造函数，例如 new Date()")?;
                let args = self.parse_call_args()?;
                return constructor_value(&constructor, args)
                    .map_err(|message| self.error_at(pos, message));
            }
            _ => {}
        }
        if self.peek() == Some(&TokenKind::LParen) {
            let args = self.parse_call_args()?;
            return constructor_value(&name, args).map_err(|message| self.error_at(pos, message));
        }
        Err(self.error_at(pos, format!("无法识别的值 {name}（字符串值需要加引号）")))
    }
}

fn number_literal(raw: &str, negative: bool) -> Result<Bson, String> {
    if !raw.contains('.') && !raw.contains('e') && !raw.contains('E') {
        let text = if negative {
            format!("-{raw}")
        } else {
            raw.to_string()
        };
        if let Ok(value) = text.parse::<i64>() {
            return Ok(if let Ok(value) = i32::try_from(value) {
                Bson::Int32(value)
            } else {
                Bson::Int64(value)
            });
        }
    }
    let value: f64 = raw.parse().map_err(|_| format!("无效的数字 {raw}"))?;
    Ok(Bson::Double(if negative { -value } else { value }))
}

fn regex_value(pattern: &str, options: &str) -> Result<Bson, String> {
    use mongodb::bson::raw::CString as BsonCString;

    let pattern =
        BsonCString::try_from(pattern).map_err(|_| "正则表达式不能包含 NUL 字符".to_string())?;
    let options =
        BsonCString::try_from(options).map_err(|_| "正则选项不能包含 NUL 字符".to_string())?;
    Ok(Bson::RegularExpression(Regex { pattern, options }))
}

fn document_arg<'a>(method: &str, value: &'a Bson) -> Result<&'a Document, String> {
    match value {
        Bson::Document(document) => Ok(document),
        _ => Err(format!(
            "{method}() 需要一个对象参数，例如 {{ \"field\": 1 }}"
        )),
    }
}

fn single_string_arg(function: &str, args: &[Bson]) -> Result<String, String> {
    match args {
        [Bson::String(text)] => Ok(text.clone()),
        _ => Err(format!("{function}() 需要一个字符串参数")),
    }
}

fn find_command(collection: &str, args: &[Bson], one: bool) -> Result<Document, String> {
    let method = if one { "findOne" } else { "find" };
    let mut command = Document::new();
    command.insert("find", collection.to_string());
    match args {
        [] => {}
        [filter] => {
            command.insert("filter", document_arg(method, filter)?.clone());
        }
        [filter, projection] => {
            command.insert("filter", document_arg(method, filter)?.clone());
            command.insert("projection", document_arg(method, projection)?.clone());
        }
        _ => {
            return Err(format!("{method}() 最多接受两个对象参数：筛选条件和投影"));
        }
    }
    if one {
        command.insert("limit", Bson::Int64(1));
    }
    Ok(command)
}

fn apply_find_method(command: &mut Document, method: &str, args: &[Bson]) -> Result<(), String> {
    match method {
        "sort" => {
            let sort = match args {
                [Bson::Document(sort)] => sort.clone(),
                _ => return Err("sort() 需要且只接受一个排序对象参数".to_string()),
            };
            command.insert("sort", sort);
        }
        "skip" | "limit" => {
            let value = match args {
                [value] => {
                    integer_value(value).ok_or_else(|| format!("{method}() 需要一个整数参数"))?
                }
                _ => return Err(format!("{method}() 需要且只接受一个整数参数")),
            };
            command.insert(method, Bson::Int64(value));
        }
        "project" | "projection" => {
            let projection = match args {
                [Bson::Document(projection)] => projection.clone(),
                _ => return Err(format!("{method}() 需要且只接受一个投影对象参数")),
            };
            command.insert("projection", projection);
        }
        _ => {
            return Err(format!(
                "find 查询不支持 .{method}()；支持 sort / skip / limit / project"
            ));
        }
    }
    Ok(())
}

fn aggregate_command(collection: &str, args: &[Bson]) -> Result<Document, String> {
    let stages = match args {
        [Bson::Array(stages)] => stages,
        _ => {
            return Err(
                "aggregate() 需要一个阶段数组参数，例如 aggregate([ { \"$match\": {} } ])"
                    .to_string(),
            );
        }
    };
    if stages
        .iter()
        .any(|stage| !matches!(stage, Bson::Document(_)))
    {
        return Err("aggregate() 的 pipeline 每个阶段都必须是对象".to_string());
    }
    let mut command = Document::new();
    command.insert("aggregate", collection.to_string());
    command.insert("pipeline", Bson::Array(stages.clone()));
    Ok(command)
}

fn count_command(collection: &str, args: &[Bson]) -> Result<Document, String> {
    let mut command = Document::new();
    command.insert("count", collection.to_string());
    match args {
        [] => {}
        [filter] => {
            command.insert("query", document_arg("countDocuments", filter)?.clone());
        }
        _ => return Err("countDocuments() 最多接受一个筛选对象参数".to_string()),
    }
    Ok(command)
}

fn estimated_count_command(collection: &str, args: &[Bson]) -> Result<Document, String> {
    if !args.is_empty() {
        return Err("estimatedDocumentCount() 不接受参数".to_string());
    }
    let mut command = Document::new();
    command.insert("count", collection.to_string());
    Ok(command)
}

fn distinct_command(collection: &str, args: &[Bson]) -> Result<Document, String> {
    let mut command = Document::new();
    command.insert("distinct", collection.to_string());
    match args {
        [Bson::String(field)] => {
            command.insert("key", field.clone());
        }
        [Bson::String(field), filter] => {
            command.insert("key", field.clone());
            command.insert("query", document_arg("distinct", filter)?.clone());
        }
        _ => {
            return Err("distinct() 需要字段名（字符串）和可选的筛选对象".to_string());
        }
    }
    Ok(command)
}

fn integer_value(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(value) => Some(i64::from(*value)),
        Bson::Int64(value) => Some(*value),
        Bson::Double(value) if value.is_finite() && value.fract() == 0.0 => Some(*value as i64),
        Bson::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn single_arg<'a>(name: &str, args: &'a [Bson]) -> Result<&'a Bson, String> {
    match args {
        [value] => Ok(value),
        _ => Err(format!("{name}() 需要 1 个参数")),
    }
}

fn constructor_value(name: &str, args: Vec<Bson>) -> Result<Bson, String> {
    let number_text = |args: &[Bson]| -> Result<String, String> {
        match single_arg(name, args)? {
            Bson::String(text) => Ok(text.clone()),
            Bson::Int32(value) => Ok(value.to_string()),
            Bson::Int64(value) => Ok(value.to_string()),
            Bson::Double(value) => Ok(value.to_string()),
            _ => Err(format!("{name}() 需要字符串或数字参数")),
        }
    };
    match name {
        "ObjectId" => {
            let text = single_string_arg(name, &args)?;
            value::from_text("objectId", &text).map_err(|error| format!("{name}(): {error}"))
        }
        "ISODate" | "Date" => {
            if args.is_empty() && name == "Date" {
                return Ok(Bson::DateTime(mongodb::bson::DateTime::from_millis(
                    chrono::Utc::now().timestamp_millis(),
                )));
            }
            let text = number_text(&args)?;
            value::from_text("date", &text).map_err(|error| format!("{name}(): {error}"))
        }
        "NumberLong" => {
            let value = match single_arg(name, &args)? {
                Bson::String(text) => text
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("{name}() 需要 64 位整数"))?,
                value => integer_value(value).ok_or_else(|| format!("{name}() 需要整数参数"))?,
            };
            Ok(Bson::Int64(value))
        }
        "NumberInt" => {
            let value = match single_arg(name, &args)? {
                Bson::String(text) => text
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("{name}() 需要 32 位整数"))?,
                value => integer_value(value).ok_or_else(|| format!("{name}() 需要整数参数"))?,
            };
            Ok(Bson::Int32(
                i32::try_from(value).map_err(|_| format!("{name}() 数值超出 32 位整数范围"))?,
            ))
        }
        "NumberDecimal" => {
            let text = number_text(&args)?;
            value::from_text("decimal", &text).map_err(|error| format!("{name}(): {error}"))
        }
        "UUID" => {
            let text = single_string_arg(name, &args)?;
            value::from_text("uuid", &text).map_err(|error| format!("{name}(): {error}"))
        }
        "Timestamp" => {
            let [seconds, increment] = args.as_slice() else {
                return Err("Timestamp() 需要 2 个整数参数：秒和序号".to_string());
            };
            let seconds = integer_value(seconds)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| "Timestamp() 的秒参数无效".to_string())?;
            let increment = integer_value(increment)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| "Timestamp() 的序号参数无效".to_string())?;
            Ok(Bson::Timestamp(Timestamp {
                time: seconds,
                increment,
            }))
        }
        "BinData" => {
            let [subtype, data] = args.as_slice() else {
                return Err("BinData() 需要 2 个参数：子类型和 base64 数据".to_string());
            };
            let subtype = integer_value(subtype)
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(|| "BinData() 的子类型必须是 0–255 的整数".to_string())?;
            let Bson::String(data) = data else {
                return Err("BinData() 的数据必须是 base64 字符串".to_string());
            };
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|_| "BinData() 的数据不是有效的 base64".to_string())?;
            Ok(Bson::Binary(Binary {
                subtype: BinarySubtype::from(subtype),
                bytes,
            }))
        }
        "RegExp" => {
            let (pattern, options) = match args.as_slice() {
                [Bson::String(pattern)] => (pattern.clone(), String::new()),
                [Bson::String(pattern), Bson::String(options)] => {
                    (pattern.clone(), options.clone())
                }
                _ => return Err("RegExp() 需要正则字符串和可选的正则选项".to_string()),
            };
            regex_value(&pattern, &options)
        }
        "MinKey" => {
            if args.is_empty() {
                Ok(Bson::MinKey)
            } else {
                Err("MinKey() 不接受参数".to_string())
            }
        }
        "MaxKey" => {
            if args.is_empty() {
                Ok(Bson::MaxKey)
            } else {
                Err("MaxKey() 不接受参数".to_string())
            }
        }
        "Code" => match args.as_slice() {
            [Bson::String(code)] => Ok(Bson::JavaScriptCode(code.clone())),
            [Bson::String(code), Bson::Document(scope)] => Ok(Bson::JavaScriptCodeWithScope(
                mongodb::bson::JavaScriptCodeWithScope {
                    code: code.clone(),
                    scope: scope.clone(),
                },
            )),
            _ => Err("Code() 需要代码字符串和可选的变量对象".to_string()),
        },
        "Symbol" => {
            let text = single_string_arg(name, &args)?;
            Ok(Bson::Symbol(text))
        }
        _ => Err(format!("不支持的 MongoDB shell 函数 {name}()")),
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc, oid::ObjectId};
    use rustgrid_core::{
        ColumnInfo, FilterCondition, FilterConjunction, FilterNode, FilterOperator, SortColumn,
    };

    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }
    }

    fn equality(column: &str, value: &str) -> FilterNode {
        FilterNode::Condition(FilterCondition {
            column: column.into(),
            operator: FilterOperator::Equal,
            value: value.into(),
            value2: String::new(),
            conjunction: FilterConjunction::And,
            enabled: true,
        })
    }

    fn str_field<'a>(document: &'a Document, key: &str) -> &'a str {
        document.get_str(key).unwrap()
    }

    fn i64_field(document: &Document, key: &str) -> i64 {
        document.get_i64(key).unwrap()
    }

    fn doc_field<'a>(document: &'a Document, key: &str) -> &'a Document {
        document.get_document(key).unwrap()
    }

    #[test]
    fn page_query_matches_the_shell_form() {
        let columns = vec![column("delivery_id", "int")];
        let statement = page_query(
            "tsa_delivery_material_data",
            &[equality("delivery_id", "4769")],
            &[],
            &columns,
            0,
            1000,
        );
        assert_eq!(
            statement,
            "db.getCollection(\"tsa_delivery_material_data\").find({ \"delivery_id\": 4769 }).limit(1000).skip(0)"
        );
    }

    #[test]
    fn no_filter_is_an_empty_query_document() {
        assert_eq!(
            page_query("users", &[], &[], &[], 20, 10),
            "db.getCollection(\"users\").find({}).limit(10).skip(20)"
        );
    }

    #[test]
    fn sort_rules_and_typed_values_render_as_shell_literals() {
        let columns = vec![
            column("age", "int"),
            column("name", "string"),
            column("price", "decimal"),
            column("at", "date"),
        ];
        let filter = vec![
            FilterNode::Condition(FilterCondition {
                column: "name".into(),
                operator: FilterOperator::Contains,
                value: "a\"b".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
            equality("price", "12.50"),
            FilterNode::Condition(FilterCondition {
                column: "at".into(),
                operator: FilterOperator::GreaterOrEqual,
                value: "2024-01-02T03:04:05Z".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
        ];
        let sorts = vec![
            SortColumn {
                column: "age".into(),
                descending: true,
            },
            SortColumn {
                column: "name".into(),
                descending: false,
            },
        ];
        let statement = page_query("people", &filter, &sorts, &columns, 50, 25);
        assert_eq!(
            statement,
            "db.getCollection(\"people\").find({ \"$and\": [{ \"$and\": [{ \"name\": { \"$regex\": \"a\\\"b\", \"$options\": \"i\" } }, { \"price\": NumberDecimal(\"12.50\") }] }, { \"at\": { \"$gte\": ISODate(\"2024-01-02T03:04:05.000Z\") } }] }).sort({ \"age\": -1, \"name\": 1 }).limit(25).skip(50)"
        );
    }

    #[test]
    fn special_bson_values_use_shell_constructors() {
        let id = ObjectId::parse_str("65f0c0ffee00000000000001").unwrap();
        let document = doc! {
            "id": Bson::ObjectId(id),
            "bin": Bson::Binary(mongodb::bson::Binary {
                subtype: mongodb::bson::spec::BinarySubtype::Generic,
                bytes: vec![1, 2],
            }),
        };
        assert_eq!(
            super::document(&document),
            "{ \"id\": ObjectId(\"65f0c0ffee00000000000001\"), \"bin\": BinData(0, \"AQI=\") }"
        );
    }

    #[test]
    fn parses_find_chain_with_limit_and_skip() {
        let command =
            parse_command("db.getCollection(\"orders\").find().limit(1000).skip(0)").unwrap();
        assert_eq!(str_field(&command, "find"), "orders");
        assert!(!command.contains_key("filter"));
        assert_eq!(i64_field(&command, "limit"), 1000);
        assert_eq!(i64_field(&command, "skip"), 0);

        let command =
            parse_command("db.getCollection(\"orders_1m\").find({}).limit(1000).skip(0)").unwrap();
        assert_eq!(str_field(&command, "find"), "orders_1m");
        assert_eq!(doc_field(&command, "filter"), &Document::new());
        assert_eq!(i64_field(&command, "limit"), 1000);
        assert_eq!(i64_field(&command, "skip"), 0);
    }

    #[test]
    fn parses_filters_sort_projection_and_any_modifier_order() {
        let command = parse_command(
            "db.orders.find({ delivery_id: 4769, name: 'Ada', active: true, tags: { $in: [\"a\", \"b\"] } }) \
             .project({ _id: 0, name: 1 }).skip(10).sort({ age: -1, name: 1 }).limit(20);",
        )
        .unwrap();
        assert_eq!(
            doc_field(&command, "filter"),
            &doc! {
                "delivery_id": 4769i32,
                "name": "Ada",
                "active": true,
                "tags": { "$in": ["a", "b"] },
            }
        );
        assert_eq!(
            doc_field(&command, "sort"),
            &doc! { "age": -1i32, "name": 1i32 }
        );
        assert_eq!(
            doc_field(&command, "projection"),
            &doc! { "_id": 0i32, "name": 1i32 }
        );
        assert_eq!(i64_field(&command, "skip"), 10);
        assert_eq!(i64_field(&command, "limit"), 20);
    }

    #[test]
    fn parses_the_status_bar_statement_back_to_the_same_filter() {
        let columns = vec![
            column("age", "int"),
            column("name", "string"),
            column("price", "decimal"),
            column("at", "date"),
        ];
        let filter = vec![
            FilterNode::Condition(FilterCondition {
                column: "name".into(),
                operator: FilterOperator::Contains,
                value: "a\"b".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
            equality("price", "12.50"),
            FilterNode::Condition(FilterCondition {
                column: "at".into(),
                operator: FilterOperator::GreaterOrEqual,
                value: "2024-01-02T03:04:05Z".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
        ];
        let sorts = vec![
            SortColumn {
                column: "age".into(),
                descending: true,
            },
            SortColumn {
                column: "name".into(),
                descending: false,
            },
        ];
        let statement = page_query("people", &filter, &sorts, &columns, 50, 25);
        let command = parse_command(&statement).unwrap();
        assert_eq!(
            doc_field(&command, "filter"),
            &filter::build(&filter, &columns)
        );
        assert_eq!(
            doc_field(&command, "sort"),
            &doc! { "age": -1i32, "name": 1i32 }
        );
        assert_eq!(i64_field(&command, "skip"), 50);
        assert_eq!(i64_field(&command, "limit"), 25);
    }

    #[test]
    fn parses_shell_constructors_and_regex_literals() {
        let command = parse_command(
            r#"db.getCollection("things").find({
                _id: ObjectId("65f0c0ffee00000000000001"),
                long: NumberLong("9007199254740993"),
                int: NumberInt("7"),
                dec: NumberDecimal("1.50"),
                at: ISODate("2024-01-02T03:04:05Z"),
                ts: Timestamp(1700000000, 2),
                bin: BinData(0, "AQI="),
                rgx: /^a\/b/i,
                min: MinKey(),
                max: MaxKey(),
                code: Code("return 1"),
                sym: Symbol("x")
            })"#,
        )
        .unwrap();
        let filter = doc_field(&command, "filter");
        assert!(matches!(filter.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(
            filter.get("long"),
            Some(&Bson::Int64(9_007_199_254_740_993))
        );
        assert_eq!(filter.get("int"), Some(&Bson::Int32(7)));
        assert_eq!(
            filter.get("dec"),
            Some(&value::from_text("decimal", "1.50").unwrap())
        );
        assert_eq!(
            filter.get("at"),
            Some(&value::from_text("date", "2024-01-02T03:04:05Z").unwrap())
        );
        assert_eq!(
            filter.get("ts"),
            Some(&Bson::Timestamp(Timestamp {
                time: 1_700_000_000,
                increment: 2,
            }))
        );
        assert_eq!(
            filter.get("bin"),
            Some(&Bson::Binary(Binary {
                subtype: BinarySubtype::Generic,
                bytes: vec![1, 2],
            }))
        );
        let Some(Bson::RegularExpression(regex)) = filter.get("rgx") else {
            panic!("regex literal should parse to a BSON regex");
        };
        assert_eq!(regex.pattern.to_string(), "^a\\/b");
        assert_eq!(regex.options.to_string(), "i");
        assert_eq!(filter.get("min"), Some(&Bson::MinKey));
        assert_eq!(filter.get("max"), Some(&Bson::MaxKey));
        assert_eq!(
            filter.get("code"),
            Some(&Bson::JavaScriptCode("return 1".into()))
        );
        assert_eq!(filter.get("sym"), Some(&Bson::Symbol("x".into())));
    }

    #[test]
    fn parses_shorthand_aggregate_count_and_distinct() {
        let command = parse_command(
            r#"db.orders.aggregate([{ $match: { status: "open" } }, { $limit: 5 }])"#,
        )
        .unwrap();
        assert_eq!(str_field(&command, "aggregate"), "orders");
        assert_eq!(command.get_array("pipeline").unwrap().len(), 2);

        let command = parse_command("db.orders.countDocuments({ age: { $gt: 20 } })").unwrap();
        assert_eq!(str_field(&command, "count"), "orders");
        assert_eq!(
            doc_field(&command, "query"),
            &doc! { "age": { "$gt": 20i32 } }
        );

        let command =
            parse_command(r#"db["orders"].distinct("status", { active: true })"#).unwrap();
        assert_eq!(str_field(&command, "distinct"), "orders");
        assert_eq!(str_field(&command, "key"), "status");
        assert_eq!(doc_field(&command, "query"), &doc! { "active": true });

        let command = parse_command("db.orders.findOne({ _id: 1 })").unwrap();
        assert_eq!(str_field(&command, "find"), "orders");
        assert_eq!(i64_field(&command, "limit"), 1);
    }

    #[test]
    fn rejects_unsupported_or_malformed_shell_queries() {
        assert!(parse_command("db.orders.find({).limit(1)").is_err());
        assert!(parse_command("db.orders.find().unknownMethod()").is_err());
        assert!(parse_command("db.orders.find().limit()").is_err());
        assert!(parse_command("db.orders.find().limit(1) trailing").is_err());
        assert!(is_shell_statement("db.getCollection(\"orders\").find()"));
        assert!(is_shell_statement("db.orders.find()"));
        assert!(is_shell_statement("db['orders'].find()"));
        assert!(!is_shell_statement(r#"{ "find": "orders" }"#));
    }
}
