//! Plain 2-D geometry and the metrics of a table box.
//!
//! Everything is in diagram units (logical pixels at 100% zoom). The UI multiplies by its zoom
//! and adds its pan offset; the SVG export writes the units unchanged, so the exported file and
//! the screen show the same picture.

use rustgrid_core::{ErColumn, ErTable};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            origin: Point::new(x, y),
            size: Size::new(width, height),
        }
    }

    pub fn left(&self) -> f32 {
        self.origin.x
    }

    pub fn top(&self) -> f32 {
        self.origin.y
    }

    pub fn right(&self) -> f32 {
        self.origin.x + self.size.width
    }

    pub fn bottom(&self) -> f32 {
        self.origin.y + self.size.height
    }

    pub fn center(&self) -> Point {
        Point::new(
            self.origin.x + self.size.width / 2.0,
            self.origin.y + self.size.height / 2.0,
        )
    }

    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.left()
            && point.x <= self.right()
            && point.y >= self.top()
            && point.y <= self.bottom()
    }

    /// Whether the two rectangles overlap (touching edges do not count).
    pub fn intersects(&self, other: &Rect) -> bool {
        self.left() < other.right()
            && other.left() < self.right()
            && self.top() < other.bottom()
            && other.top() < self.bottom()
    }

    /// The smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Rect {
        let left = self.left().min(other.left());
        let top = self.top().min(other.top());
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Rect::new(left, top, right - left, bottom - top)
    }

    /// The rectangle grown by `by` on every side.
    pub fn inflate(&self, by: f32) -> Rect {
        Rect::new(
            self.left() - by,
            self.top() - by,
            self.size.width + by * 2.0,
            self.size.height + by * 2.0,
        )
    }
}

/// The bounding box of `rects`, or `None` when there are none.
pub fn bounds<'a>(rects: impl IntoIterator<Item = &'a Rect>) -> Option<Rect> {
    rects.into_iter().copied().reduce(|a, b| a.union(&b))
}

/// The width of `text` in character cells: East Asian wide and full-width characters take two,
/// everything else one. Good enough to size boxes without a font system; the UI truncates with
/// an ellipsis if the real glyphs are wider.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_cells).sum()
}

fn char_cells(ch: char) -> usize {
    let code = ch as u32;
    let wide = matches!(code,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x20000..=0x3FFFD);
    if wide { 2 } else { 1 }
}

/// `text` cut to at most `cells` display cells, with a trailing `…` when something was cut.
pub fn truncate(text: &str, cells: usize) -> String {
    if display_width(text) <= cells {
        return text.to_string();
    }
    if cells == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = char_cells(ch);
        if used + width > cells - 1 {
            break;
        }
        used += width;
        out.push(ch);
    }
    out.push('…');
    out
}

/// The sizes a table box is drawn with. One instance is shared by the layout, the screen and the
/// SVG export so all three agree to the pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxMetrics {
    /// Height of the title bar with the table name.
    pub header_height: f32,
    /// Height of one column row.
    pub row_height: f32,
    /// Space below the last row.
    pub footer: f32,
    /// Horizontal text padding inside the box.
    pub padding: f32,
    /// Width reserved for the PK/FK marker before a column name.
    pub marker_width: f32,
    /// Minimum space between a column's name and its type.
    pub type_gap: f32,
    /// Average advance of one character cell at the diagram's font size.
    pub char_width: f32,
    pub min_width: f32,
    pub max_width: f32,
    /// How many columns a box lists before it ends with a "+N more" row.
    pub max_rows: usize,
}

impl Default for BoxMetrics {
    fn default() -> Self {
        Self {
            header_height: 26.0,
            row_height: 20.0,
            footer: 6.0,
            padding: 8.0,
            marker_width: 18.0,
            type_gap: 14.0,
            char_width: 6.8,
            min_width: 150.0,
            max_width: 380.0,
            max_rows: 60,
        }
    }
}

/// What a table box shows: how many column rows, and how wide the name and type texts may be.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxLayout {
    pub size: Size,
    /// Column rows drawn (the first `visible_rows` columns).
    pub visible_rows: usize,
    /// Columns left out; a final "+N" row is drawn when this is not zero.
    pub hidden_rows: usize,
    /// Display cells available for the title.
    pub title_cells: usize,
    /// Display cells available for a column name.
    pub name_cells: usize,
    /// Display cells available for a column type.
    pub type_cells: usize,
}

impl BoxMetrics {
    fn cells_to_px(&self, cells: usize) -> f32 {
        cells as f32 * self.char_width
    }

    fn px_to_cells(&self, px: f32) -> usize {
        (px / self.char_width).floor().max(0.0) as usize
    }

    /// Lay out the box of `table`: wide enough for its longest name and type (within the
    /// min/max width), tall enough for its column rows.
    pub fn measure(&self, table: &ErTable) -> BoxLayout {
        let visible_rows = table.columns.len().min(self.max_rows);
        let hidden_rows = table.columns.len() - visible_rows;
        let shown = &table.columns[..visible_rows];
        let name_cells = shown
            .iter()
            .map(|column| display_width(&column.name))
            .max()
            .unwrap_or(0);
        let type_cells = shown
            .iter()
            .map(|column| display_width(&column.data_type))
            .max()
            .unwrap_or(0);
        let title_cells = display_width(&table.name);

        let rows_width = self.padding * 2.0
            + self.marker_width
            + self.cells_to_px(name_cells)
            + self.type_gap
            + self.cells_to_px(type_cells);
        let title_width = self.padding * 2.0 + self.cells_to_px(title_cells + 1);
        let width = rows_width
            .max(title_width)
            .clamp(self.min_width, self.max_width)
            .ceil();

        // Share what is left between name and type, the name first (it identifies the column).
        let inner = width - self.padding * 2.0 - self.marker_width - self.type_gap;
        let inner_cells = self.px_to_cells(inner);
        let (name_fit, type_fit) = if name_cells + type_cells <= inner_cells {
            (name_cells, inner_cells - name_cells)
        } else {
            let type_fit = type_cells.min(inner_cells / 3);
            (inner_cells - type_fit, type_fit)
        };

        let rows = visible_rows + usize::from(hidden_rows > 0);
        let height = self.header_height + rows as f32 * self.row_height + self.footer;
        BoxLayout {
            size: Size::new(width, height),
            visible_rows,
            hidden_rows,
            title_cells: self.px_to_cells(width - self.padding * 2.0),
            name_cells: name_fit,
            type_cells: type_fit,
        }
    }

    /// The vertical centre of column row `row` in a box whose top is at `top`, clamped to the
    /// last drawn row (a hidden column anchors on the "+N" row).
    pub fn row_center(&self, top: f32, row: usize, layout: &BoxLayout) -> f32 {
        let last = (layout.visible_rows + usize::from(layout.hidden_rows > 0)).max(1) - 1;
        top + self.header_height + (row.min(last) as f32 + 0.5) * self.row_height
    }

    /// The column row under `y` in a box whose top is at `top`, if any.
    pub fn row_at(&self, top: f32, y: f32, layout: &BoxLayout) -> Option<usize> {
        let offset = y - top - self.header_height;
        if offset < 0.0 {
            return None;
        }
        let row = (offset / self.row_height) as usize;
        (row < layout.visible_rows).then_some(row)
    }
}

/// The marker drawn before a column name: key for the primary key, link for a foreign key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnMarker {
    None,
    PrimaryKey,
    ForeignKey,
    /// A primary-key column that is also a foreign key.
    PrimaryForeignKey,
}

impl ColumnMarker {
    pub fn of(column: &ErColumn) -> Self {
        match (column.primary_key, column.foreign_key) {
            (true, true) => ColumnMarker::PrimaryForeignKey,
            (true, false) => ColumnMarker::PrimaryKey,
            (false, true) => ColumnMarker::ForeignKey,
            (false, false) => ColumnMarker::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, columns: &[(&str, &str)]) -> ErTable {
        ErTable {
            name: name.into(),
            columns: columns
                .iter()
                .map(|(name, data_type)| ErColumn::new(*name, *data_type))
                .collect(),
            ..ErTable::default()
        }
    }

    #[test]
    fn rect_operations() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(10.0, 0.0, 5.0, 5.0);
        assert!(!a.intersects(&b), "touching edges do not overlap");
        assert!(a.intersects(&Rect::new(9.0, 9.0, 5.0, 5.0)));
        assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 10.0));
        assert_eq!(a.inflate(2.0), Rect::new(-2.0, -2.0, 14.0, 14.0));
        assert!(a.contains(Point::new(5.0, 10.0)));
        assert_eq!(bounds(&[a, b]), Some(a.union(&b)));
        assert_eq!(bounds(&[]), None);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        assert_eq!(display_width("users"), 5);
        assert_eq!(display_width("用户"), 4);
        assert_eq!(display_width("ユーザー"), 8);
        assert_eq!(truncate("customer_orders", 8), "custome…");
        assert_eq!(truncate("short", 8), "short");
        assert_eq!(truncate("用户订单表", 5), "用户…");
        assert_eq!(truncate("abc", 0), "");
    }

    #[test]
    fn box_grows_with_content_within_limits() {
        let metrics = BoxMetrics::default();
        let small = metrics.measure(&table("t", &[("id", "int")]));
        assert_eq!(small.size.width, metrics.min_width);
        assert_eq!(
            small.size.height,
            metrics.header_height + metrics.row_height + metrics.footer
        );

        let wide = metrics.measure(&table(
            "t",
            &[("a_really_long_column_name_that_keeps_going", "varchar(255)")],
        ));
        assert!(wide.size.width > small.size.width);
        assert!(wide.size.width <= metrics.max_width);

        let huge = metrics.measure(&table(
            "t",
            &[(&"x".repeat(200), &"character varying(1000)".to_string())],
        ));
        assert_eq!(huge.size.width, metrics.max_width);
        assert!(huge.type_cells > 0, "the type always keeps some room");
        let inner = metrics.max_width - metrics.padding * 2.0 - metrics.marker_width;
        assert!(
            (huge.name_cells + huge.type_cells) as f32 * metrics.char_width + metrics.type_gap
                <= inner + 0.01
        );
    }

    #[test]
    fn long_tables_are_capped_with_a_more_row() {
        let metrics = BoxMetrics {
            max_rows: 3,
            ..BoxMetrics::default()
        };
        let columns: Vec<(String, String)> =
            (0..10).map(|i| (format!("c{i}"), "int".into())).collect();
        let refs: Vec<(&str, &str)> = columns
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let layout = metrics.measure(&table("t", &refs));
        assert_eq!(layout.visible_rows, 3);
        assert_eq!(layout.hidden_rows, 7);
        assert_eq!(
            layout.size.height,
            metrics.header_height + 4.0 * metrics.row_height + metrics.footer
        );
        // A hidden column anchors on the "+N" row.
        assert_eq!(
            metrics.row_center(0.0, 8, &layout),
            metrics.header_height + 3.5 * metrics.row_height
        );
        assert_eq!(
            metrics.row_at(0.0, metrics.header_height + 1.0, &layout),
            Some(0)
        );
        assert_eq!(metrics.row_at(0.0, 2.0, &layout), None);
        assert_eq!(
            metrics.row_at(
                0.0,
                metrics.header_height + 3.5 * metrics.row_height,
                &layout
            ),
            None
        );
    }

    #[test]
    fn empty_table_still_has_a_body() {
        let layout = BoxMetrics::default().measure(&table("empty", &[]));
        assert_eq!(layout.visible_rows, 0);
        assert!(layout.size.height > BoxMetrics::default().header_height);
        assert_eq!(BoxMetrics::default().row_center(0.0, 0, &layout), 36.0);
    }

    #[test]
    fn markers_follow_key_flags() {
        let mut column = ErColumn::new("id", "int");
        assert_eq!(ColumnMarker::of(&column), ColumnMarker::None);
        column.primary_key = true;
        assert_eq!(ColumnMarker::of(&column), ColumnMarker::PrimaryKey);
        column.foreign_key = true;
        assert_eq!(ColumnMarker::of(&column), ColumnMarker::PrimaryForeignKey);
        column.primary_key = false;
        assert_eq!(ColumnMarker::of(&column), ColumnMarker::ForeignKey);
    }
}
