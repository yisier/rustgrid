//! SVG export of a [`Scene`]: the same boxes, rows, lines and glyphs the screen draws.

use std::fmt::Write as _;

use rustgrid_core::ErGraph;

use crate::geometry::{ColumnMarker, Rect, truncate};
use crate::route::Glyph;
use crate::scene::Scene;

/// Colours of the export, as `0xRRGGBB`. The app passes its current theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvgPalette {
    pub background: u32,
    pub box_fill: u32,
    pub header_fill: u32,
    pub header_text: u32,
    pub border: u32,
    pub text: u32,
    pub muted_text: u32,
    pub primary_key: u32,
    pub foreign_key: u32,
    pub line: u32,
    /// Lines of inferred (undeclared) relationships.
    pub inferred_line: u32,
}

impl Default for SvgPalette {
    fn default() -> Self {
        Self {
            background: 0xffffff,
            box_fill: 0xffffff,
            header_fill: 0xf4f4f5,
            header_text: 0x18181b,
            border: 0xd4d4d8,
            text: 0x27272a,
            muted_text: 0x71717a,
            primary_key: 0xd97706,
            foreign_key: 0x2563eb,
            line: 0x52525b,
            inferred_line: 0x0d9488,
        }
    }
}

/// Escape `text` for XML character data and attribute values.
pub fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Control characters are not allowed in XML 1.0.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0xff_ffff)
}

/// Render `scene` (drawn for `graph`) as a standalone SVG document. `title` becomes the
/// document's `<title>`.
pub fn to_svg(graph: &ErGraph, scene: &Scene, palette: &SvgPalette, title: &str) -> String {
    const PAD: f32 = 24.0;
    let content = scene.bounds().unwrap_or_default().inflate(PAD);
    let Rect { origin, size } = content;
    let metrics = &scene.metrics;
    let mut svg = String::with_capacity(256 + graph.tables.len() * 1_024);
    let _ = write!(
        svg,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" \
         viewBox=\"{x:.1} {y:.1} {w:.1} {h:.1}\" font-family=\"system-ui, -apple-system, 'Segoe UI', \
         Roboto, 'Noto Sans', 'PingFang SC', 'Microsoft YaHei', sans-serif\" font-size=\"12\">\n\
         <title>{title}</title>\n\
         <rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{bg}\"/>\n",
        x = origin.x,
        y = origin.y,
        w = size.width,
        h = size.height,
        title = escape_xml(title),
        bg = hex(palette.background),
    );

    // Lines first so the boxes cover their ends.
    let _ = writeln!(
        svg,
        "<g fill=\"none\" stroke=\"{}\" stroke-width=\"1.3\">",
        hex(palette.line)
    );
    for edge in &scene.edges {
        let points: Vec<String> = edge
            .points
            .iter()
            .map(|p| format!("{:.1},{:.1}", p.x, p.y))
            .collect();
        let dash = if edge.inferred {
            " stroke-dasharray=\"1.5 3\""
        } else if edge.dashed {
            " stroke-dasharray=\"5 3\""
        } else {
            ""
        };
        let relation = &graph.relations[edge.relation];
        if edge.inferred {
            // An inferred link gets its own colour (glyphs included) and a dotted line.
            let _ = writeln!(
                svg,
                "<g class=\"inferred\" stroke=\"{}\">",
                hex(palette.inferred_line)
            );
        }
        let _ = writeln!(
            svg,
            "<polyline points=\"{}\"{dash}><title>{}{}</title></polyline>",
            points.join(" "),
            escape_xml(&format!(
                "{} ({}) → {} ({})",
                graph.tables[relation.child].qualified_name(),
                relation.child_columns.join(", "),
                graph.tables[relation.parent].qualified_name(),
                relation.parent_columns.join(", ")
            )),
            if edge.inferred { " · inferred" } else { "" }
        );
        for glyph in edge.parent_glyphs.iter().chain(&edge.child_glyphs) {
            match *glyph {
                Glyph::Line(a, b) => {
                    let _ = writeln!(
                        svg,
                        "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/>",
                        a.x, a.y, b.x, b.y
                    );
                }
                Glyph::Circle { center, radius } => {
                    let _ = writeln!(
                        svg,
                        "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{radius:.1}\" fill=\"{}\"/>",
                        center.x,
                        center.y,
                        hex(palette.background)
                    );
                }
            }
        }
        if edge.inferred {
            svg.push_str("</g>\n");
        }
    }
    svg.push_str("</g>\n");

    for (index, table) in graph.tables.iter().enumerate() {
        let rect = scene.rects[index];
        let layout = &scene.layouts[index];
        let _ = writeln!(svg, "<g>");
        let _ = writeln!(
            svg,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"6\" fill=\"{}\" \
             stroke=\"{}\"/>",
            rect.left(),
            rect.top(),
            rect.size.width,
            rect.size.height,
            hex(palette.box_fill),
            hex(palette.border)
        );
        // Header: rounded top, square bottom edge.
        let _ = writeln!(
            svg,
            "<path d=\"M{l:.1},{hb:.1} V{t6:.1} Q{l:.1},{t:.1} {l6:.1},{t:.1} H{r6:.1} \
             Q{r:.1},{t:.1} {r:.1},{t6:.1} V{hb:.1} Z\" fill=\"{fill}\" stroke=\"{stroke}\"/>",
            l = rect.left(),
            r = rect.right(),
            t = rect.top(),
            t6 = rect.top() + 6.0,
            l6 = rect.left() + 6.0,
            r6 = rect.right() - 6.0,
            hb = rect.top() + metrics.header_height,
            fill = hex(palette.header_fill),
            stroke = hex(palette.border),
        );
        let mut title = escape_xml(&truncate(&table.name, layout.title_cells));
        if !table.comment.is_empty() {
            title = format!("{title}<title>{}</title>", escape_xml(&table.comment));
        }
        let _ = writeln!(
            svg,
            "<text x=\"{:.1}\" y=\"{:.1}\" font-weight=\"600\" fill=\"{}\" \
             dominant-baseline=\"central\">{}</text>",
            rect.left() + metrics.padding,
            rect.top() + metrics.header_height / 2.0,
            hex(palette.header_text),
            title
        );
        for (row, column) in table.columns.iter().take(layout.visible_rows).enumerate() {
            let y = metrics.row_center(rect.top(), row, layout);
            let marker = match ColumnMarker::of(column) {
                ColumnMarker::None => None,
                ColumnMarker::PrimaryKey => Some(("PK", palette.primary_key)),
                ColumnMarker::ForeignKey => Some(("FK", palette.foreign_key)),
                ColumnMarker::PrimaryForeignKey => Some(("PF", palette.primary_key)),
            };
            if let Some((label, color)) = marker {
                let _ = writeln!(
                    svg,
                    "<text x=\"{:.1}\" y=\"{y:.1}\" font-size=\"8.5\" font-weight=\"700\" \
                     fill=\"{}\" dominant-baseline=\"central\">{label}</text>",
                    rect.left() + metrics.padding,
                    hex(color)
                );
            }
            let weight = if column.primary_key {
                " font-weight=\"600\""
            } else {
                ""
            };
            let _ = writeln!(
                svg,
                "<text x=\"{:.1}\" y=\"{y:.1}\"{weight} fill=\"{}\" \
                 dominant-baseline=\"central\">{}</text>",
                rect.left() + metrics.padding + metrics.marker_width,
                hex(palette.text),
                escape_xml(&truncate(&column.name, layout.name_cells))
            );
            let _ = writeln!(
                svg,
                "<text x=\"{:.1}\" y=\"{y:.1}\" text-anchor=\"end\" fill=\"{}\" \
                 dominant-baseline=\"central\">{}</text>",
                rect.right() - metrics.padding,
                hex(palette.muted_text),
                escape_xml(&truncate(&column.data_type, layout.type_cells))
            );
        }
        if layout.hidden_rows > 0 {
            let y = metrics.row_center(rect.top(), layout.visible_rows, layout);
            let _ = writeln!(
                svg,
                "<text x=\"{:.1}\" y=\"{y:.1}\" fill=\"{}\" \
                 dominant-baseline=\"central\">… +{}</text>",
                rect.left() + metrics.padding + metrics.marker_width,
                hex(palette.muted_text),
                layout.hidden_rows
            );
        }
        svg.push_str("</g>\n");
    }
    svg.push_str("</svg>\n");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::BoxMetrics;
    use crate::layout::LayoutOptions;
    use rustgrid_core::{ErColumn, ErForeignKey, ErModel, ErTable};

    fn sample() -> (ErGraph, Scene) {
        let mut users = ErTable::new("", "users <&>");
        users.columns = vec![ErColumn::new("id", "int")];
        users.columns[0].primary_key = true;
        users.comment = "Accounts & \"people\"".into();
        let mut orders = ErTable::new("", "orders");
        orders.columns = vec![
            ErColumn::new("id", "int"),
            ErColumn::new("user_id", "int"),
            ErColumn::new("note", "varchar(20)"),
        ];
        let graph = ErGraph::build(ErModel {
            tables: vec![users, orders],
            foreign_keys: vec![ErForeignKey {
                table: "orders".into(),
                columns: vec!["user_id".into()],
                referenced_table: "users <&>".into(),
                referenced_columns: vec!["id".into()],
                ..ErForeignKey::default()
            }],
        });
        let metrics = BoxMetrics {
            max_rows: 2,
            ..BoxMetrics::default()
        };
        let scene = Scene::auto(&graph, metrics, &LayoutOptions::default());
        (graph, scene)
    }

    #[test]
    fn escapes_markup() {
        assert_eq!(escape_xml("a<b>&\"c'"), "a&lt;b&gt;&amp;&quot;c&apos;");
        assert_eq!(escape_xml("x\u{1}y"), "x y");
        assert_eq!(escape_xml("таблица 表"), "таблица 表");
    }

    #[test]
    fn exports_boxes_rows_and_lines() {
        let (graph, scene) = sample();
        let svg = to_svg(&graph, &scene, &SvgPalette::default(), "shop & co");
        assert!(svg.starts_with("<?xml"));
        assert!(svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("<title>shop &amp; co</title>"));
        assert!(svg.contains("users &lt;&amp;&gt;"));
        assert!(svg.contains("Accounts &amp; &quot;people&quot;"));
        assert!(svg.contains(">user_id<"));
        assert!(svg.contains(">PK<"));
        assert!(svg.contains(">FK<"));
        assert!(svg.contains("… +1"), "the third column is summarised");
        assert!(!svg.contains(">note<"));
        assert_eq!(svg.matches("<polyline").count(), 1);
        assert!(
            svg.contains("stroke-dasharray"),
            "non-identifying line is dashed"
        );
        // Balanced groups.
        assert_eq!(svg.matches("<g").count(), svg.matches("</g>").count());
    }

    #[test]
    fn inferred_lines_are_dotted_and_coloured() {
        let mut clans = ErTable::new("", "clans");
        clans.columns = vec![ErColumn::new("id", "bigint")];
        clans.columns[0].primary_key = true;
        let mut players = ErTable::new("", "players");
        players.columns = vec![ErColumn::new("clan_id", "bigint")];
        let graph = ErGraph::build(ErModel {
            tables: vec![clans, players],
            foreign_keys: vec![],
        })
        .with_inferred();
        let scene = Scene::auto(&graph, BoxMetrics::default(), &LayoutOptions::default());
        assert!(scene.edges[0].inferred);
        let palette = SvgPalette::default();
        let svg = to_svg(&graph, &scene, &palette, "game");
        assert!(svg.contains(&format!(
            "<g class=\"inferred\" stroke=\"#{:06x}\">",
            palette.inferred_line
        )));
        assert!(svg.contains("stroke-dasharray=\"1.5 3\""));
        assert!(svg.contains("(clan_id) → clans (id) · inferred</title>"));
        assert!(
            !svg.contains(">FK<"),
            "an inferred link is not marked as a foreign key"
        );
        assert_eq!(svg.matches("<g").count(), svg.matches("</g>").count());
    }

    #[test]
    fn empty_scene_is_still_a_valid_document() {
        let graph = ErGraph::default();
        let scene = Scene::new(&graph, BoxMetrics::default(), &[]);
        let svg = to_svg(&graph, &scene, &SvgPalette::default(), "empty");
        assert!(svg.contains("<svg"));
        assert!(svg.trim_end().ends_with("</svg>"));
    }
}
