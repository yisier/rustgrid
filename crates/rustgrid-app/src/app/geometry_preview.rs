//! Spatial plotting for the cell editor's 图形 tab: decodes a geometry cell (or a page's geometry
//! cells for the layer view) into a native GPUI path drawing plus its SRID details.
//!
//! Drivers hand spatial columns over as [`CellValue::Geometry`]; engines that expose WKT text for
//! a spatial-typed column (or any text cell that parses as WKT) work too. The plot draws through
//! GPUI's path API, so no WebView or map-tile dependency is needed. The "swap X/Y" switch matches
//! MySQL's latitude/longitude axis order for geographic SRIDs to the usual longitude/latitude
//! plotting order; it is turned on automatically when the coordinates clearly use that order.

use super::*;
use gpui::{PathBuilder, point};
use rustgrid_core::spatial::{
    Coord, Geometry, GeometryKind, decode_geometry_text, is_spatial_type, looks_like_wkt, parse_wkt,
};

/// The colours layer previews cycle through for their columns.
const PREVIEW_COLORS: [u32; 8] = [
    0x2563EB, 0x16A34A, 0xD97706, 0x9333EA, 0xDB2777, 0x0891B2, 0xDC2626, 0x65A30D,
];

/// Geographic coordinate systems whose MySQL storage order is latitude/longitude.
const GEOGRAPHIC_SRIDS: [u32; 8] = [4326, 4258, 4269, 4277, 4322, 4490, 4610, 4612];

#[derive(Clone)]
pub(super) struct PreviewFeature {
    pub geometry: Geometry,
    pub color: usize,
}

/// The colour of a layer feature's column (the 图形 tab's legend uses the same one).
pub(super) fn preview_color(index: usize) -> u32 {
    PREVIEW_COLORS[index % PREVIEW_COLORS.len()]
}

/// A whole-page (or multi-row selection) geometry layer for the 图形 tab's 图层 view.
#[derive(Clone)]
pub(super) struct LayerPlot {
    pub features: Vec<PreviewFeature>,
    /// Legend: `(column name, colour index, feature count)`.
    pub layers: Vec<(String, usize, usize)>,
    pub srids: Vec<u32>,
    /// Geometry values that could not be decoded for drawing.
    pub skipped: usize,
    pub swap_xy: bool,
    pub auto_swapped: bool,
}

/// One decoded WKT value ready for drawing (the geometry tab and the cell preview share it).
#[derive(Clone)]
pub(super) struct WktPreview {
    pub features: Vec<PreviewFeature>,
    pub srid: Option<u32>,
    pub swap_xy: bool,
    pub kind: &'static str,
}

/// Parse WKT/EWKT (or hex EWKB) text into a drawable preview. The `stored_srid` is the SRID
/// carried by the cell itself, used when the text has none of its own.
pub(super) fn preview_from_wkt(wkt: &str, stored_srid: Option<u32>) -> Option<WktPreview> {
    let geometry = parse_wkt(wkt).or_else(|| decode_geometry_text(wkt))?;
    let kind = geometry.type_name();
    let srid = stored_srid.or(geometry.srid);
    let feature = PreviewFeature { geometry, color: 0 };
    let srids: Vec<u32> = srid.into_iter().collect();
    let auto_swapped = features_should_swap(std::slice::from_ref(&feature), &srids);
    Some(WktPreview {
        features: vec![feature],
        srid,
        swap_xy: auto_swapped,
        kind,
    })
}

fn geometry_canvas_div(theme: Theme, features: Vec<PreviewFeature>, swap: bool) -> Div {
    div()
        .w_full()
        .rounded_md()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.row_alt_bg))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _cx| {
                    paint_preview(window, bounds, &features, swap, &theme);
                },
            )
            .size_full(),
        )
}

/// A natively painted plot of the given geometry features, auto-fitted to its bounds, filling
/// its flex parent (the cell editor's 图形 tab).
pub(super) fn geometry_canvas_flex(
    theme: Theme,
    features: Vec<PreviewFeature>,
    swap: bool,
) -> AnyElement {
    geometry_canvas_div(theme, features, swap)
        .flex_1()
        .min_h(px(0.0))
        .into_any_element()
}

/// Decode a grid cell as a spatial value when it carries geometry data: a driver-decoded
/// [`CellValue::Geometry`], or WKT/EWKT/hex EWKB text (in a spatial-typed column, or any text that
/// parses as WKT). Returns canonical WKT and the SRID.
pub(super) fn cell_geometry_value(
    cell: &CellValue,
    column: &ColumnInfo,
) -> Option<(String, Option<u32>)> {
    match cell {
        CellValue::Geometry { wkt, srid } => Some((wkt.clone(), *srid)),
        CellValue::Text(text) => {
            let spatial_column = is_spatial_type(&column.data_type);
            if !spatial_column && !looks_like_wkt(text) {
                return None;
            }
            let geometry = decode_geometry_text(text)?;
            Some((geometry.to_wkt(), geometry.srid))
        }
        _ => None,
    }
}

impl GridView {
    fn cell_geometry(&self, row: usize, col: usize) -> Option<(String, Option<u32>)> {
        if col >= self.state.visible_columns {
            return None;
        }
        let GridRow::Data(data) = self.row_at(row)? else {
            return None;
        };
        let source = self.state.source_col(col);
        let cell = self.state.rows.get(data)?.get(source)?;
        let column = self.state.columns.get(col)?;
        cell_geometry_value(cell, column)
    }

    /// Every displayable geometry of the selected records (when more than one row is selected)
    /// else of the current page, one colour per column — the 图形 tab's 图层 view.
    pub(super) fn layer_geometry_plot(&self) -> LayerPlot {
        let data_rows: Vec<usize> = (0..self.display_row_count())
            .filter(|row| matches!(self.row_at(*row), Some(GridRow::Data(_))))
            .collect();
        // A multi-row selection previews just those records; otherwise the whole current page.
        let selected: Vec<usize> = self
            .state
            .selection
            .as_ref()
            .map(|selection| {
                let mut rows: Vec<usize> = selection
                    .row_indices()
                    .into_iter()
                    .filter(|row| data_rows.contains(row))
                    .collect();
                rows.sort_unstable();
                rows.dedup();
                rows
            })
            .unwrap_or_default();
        let rows = if selected.len() > 1 {
            selected
        } else {
            data_rows
        };

        const MAX_FEATURES: usize = 2000;
        let mut features = Vec::new();
        let mut layers: Vec<(String, usize, usize)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut srids: Vec<u32> = Vec::new();
        let mut skipped = 0;
        'outer: for row in rows {
            for col in 0..self.state.visible_columns {
                let Some((wkt, cell_srid)) = self.cell_geometry(row, col) else {
                    continue;
                };
                let Some(column) = self.state.columns.get(col) else {
                    continue;
                };
                if features.len() >= MAX_FEATURES {
                    skipped += 1;
                    break 'outer;
                }
                let parsed = parse_wkt(&wkt);
                let Some(geometry) = parsed else {
                    skipped += 1;
                    continue;
                };
                let srid = cell_srid.or(geometry.srid);
                let key = (srid, wkt.clone());
                if !seen.insert(key) {
                    continue;
                }
                if let Some(srid) = srid
                    && !srids.contains(&srid)
                {
                    srids.push(srid);
                }
                let color = col % PREVIEW_COLORS.len();
                if let Some(entry) = layers.iter_mut().find(|(_, index, _)| *index == color) {
                    entry.2 += 1;
                } else {
                    layers.push((column.name.clone(), color, 1));
                }
                features.push(PreviewFeature { geometry, color });
            }
        }
        let auto_swapped = features_should_swap(&features, &srids);
        LayerPlot {
            features,
            layers,
            srids,
            skipped,
            swap_xy: auto_swapped,
            auto_swapped,
        }
    }
}

/// Turn on the X/Y swap initially when every SRID is geographic and the coordinates look like
/// latitude/longitude (all first ordinates within ±90 while some second ordinate exceeds ±90).
fn features_should_swap(features: &[PreviewFeature], srids: &[u32]) -> bool {
    if features.is_empty() || srids.is_empty() {
        return false;
    }
    if !srids.iter().all(|srid| GEOGRAPHIC_SRIDS.contains(srid)) {
        return false;
    }
    coordinates_look_lat_lon(features)
}

fn coordinates_look_lat_lon(features: &[PreviewFeature]) -> bool {
    let mut any = false;
    let mut first_within_latitude = true;
    let mut second_exceeds_latitude = false;
    for feature in features {
        visit_coords(&feature.geometry, &mut |coord| {
            any = true;
            if coord.x.abs() > 90.0 {
                first_within_latitude = false;
            }
            if coord.y.abs() > 90.0 {
                second_exceeds_latitude = true;
            }
        });
    }
    any && first_within_latitude && second_exceeds_latitude
}

fn visit_coords(geometry: &Geometry, f: &mut dyn FnMut(&Coord)) {
    match &geometry.kind {
        GeometryKind::Point(point) => {
            if let Some(coord) = point {
                f(coord);
            }
        }
        GeometryKind::LineString(points) => {
            for coord in points {
                f(coord);
            }
        }
        GeometryKind::Polygon(rings) => {
            for ring in rings {
                for coord in ring {
                    f(coord);
                }
            }
        }
        GeometryKind::MultiPoint(points) => {
            for coord in points.iter().flatten() {
                f(coord);
            }
        }
        GeometryKind::MultiLineString(lines) => {
            for line in lines {
                for coord in line {
                    f(coord);
                }
            }
        }
        GeometryKind::MultiPolygon(polygons) => {
            for rings in polygons {
                for ring in rings {
                    for coord in ring {
                        f(coord);
                    }
                }
            }
        }
        GeometryKind::GeometryCollection(children) => {
            for child in children {
                visit_coords(child, f);
            }
        }
    }
}

// ── drawing ───────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct Plot {
    bounds: Bounds<Pixels>,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    swap: bool,
}

impl Plot {
    fn map(&self, coord: &Coord) -> Point<Pixels> {
        let (x, y) = if self.swap {
            (coord.y as f32, coord.x as f32)
        } else {
            (coord.x as f32, coord.y as f32)
        };
        let width = f32::from(self.bounds.size.width);
        let height = f32::from(self.bounds.size.height);
        let pad = 18.0f32;
        let available_w = (width - pad * 2.0).max(1.0);
        let available_h = (height - pad * 2.0).max(1.0);
        let dx = (self.max_x - self.min_x) as f64;
        let dy = (self.max_y - self.min_y) as f64;
        let scale_x = if dx > 0.0 {
            f64::from(available_w) / dx
        } else {
            f64::INFINITY
        };
        let scale_y = if dy > 0.0 {
            f64::from(available_h) / dy
        } else {
            f64::INFINITY
        };
        let scale = scale_x.min(scale_y);
        let scale = if scale.is_finite() { scale } else { 1.0 };
        let used_w = dx * scale;
        let used_h = dy * scale;
        let offset_x = f64::from(pad) + (f64::from(available_w) - used_w) / 2.0;
        let offset_y = f64::from(pad) + (f64::from(available_h) - used_h) / 2.0;
        let px_x = offset_x + (f64::from(x) - f64::from(self.min_x)) * scale;
        let px_y = offset_y + (f64::from(self.max_y) - f64::from(y)) * scale;
        Point {
            x: self.bounds.origin.x + px(px_x as f32),
            y: self.bounds.origin.y + px(px_y as f32),
        }
    }
}

fn geometry_plot_bounds(features: &[PreviewFeature], swap: bool) -> Option<(f32, f32, f32, f32)> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;
    for feature in features {
        visit_coords(&feature.geometry, &mut |coord| {
            let (x, y) = if swap {
                (coord.y, coord.x)
            } else {
                (coord.x, coord.y)
            };
            if !x.is_finite() || !y.is_finite() {
                return;
            }
            any = true;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        });
    }
    any.then_some((min_x as f32, min_y as f32, max_x as f32, max_y as f32))
}

fn paint_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    features: &[PreviewFeature],
    swap: bool,
    theme: &Theme,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    // A faint 5x4 graticule gives the plot a map-like frame.
    for step in 1..5 {
        let x = bounds.origin.x + px(width * step as f32 / 5.0);
        let mut grid = PathBuilder::stroke(px(1.0));
        grid.move_to(point(x, bounds.origin.y));
        grid.line_to(point(x, bounds.origin.y + px(height)));
        if let Ok(path) = grid.build() {
            window.paint_path(path, rgba((theme.grid_line << 8) | 0x66));
        }
    }
    for step in 1..4 {
        let y = bounds.origin.y + px(height * step as f32 / 4.0);
        let mut grid = PathBuilder::stroke(px(1.0));
        grid.move_to(point(bounds.origin.x, y));
        grid.line_to(point(bounds.origin.x + px(width), y));
        if let Ok(path) = grid.build() {
            window.paint_path(path, rgba((theme.grid_line << 8) | 0x66));
        }
    }
    let Some((min_x, min_y, max_x, max_y)) = geometry_plot_bounds(features, swap) else {
        return;
    };
    let plot = Plot {
        bounds,
        min_x,
        min_y,
        max_x,
        max_y,
        swap,
    };
    for feature in features {
        let color = PREVIEW_COLORS[feature.color % PREVIEW_COLORS.len()];
        paint_geometry(window, &plot, &feature.geometry, color);
    }
}

fn paint_geometry(window: &mut Window, plot: &Plot, geometry: &Geometry, color: u32) {
    match &geometry.kind {
        GeometryKind::Point(point) => {
            if let Some(coord) = point {
                paint_dot(window, plot.map(coord), color);
            }
        }
        GeometryKind::LineString(points) => paint_line(window, plot, points, color),
        GeometryKind::Polygon(rings) => paint_polygon(window, plot, rings, color),
        GeometryKind::MultiPoint(points) => {
            for coord in points.iter().flatten() {
                paint_dot(window, plot.map(coord), color);
            }
        }
        GeometryKind::MultiLineString(lines) => {
            for line in lines {
                paint_line(window, plot, line, color);
            }
        }
        GeometryKind::MultiPolygon(polygons) => {
            for rings in polygons {
                paint_polygon(window, plot, rings, color);
            }
        }
        GeometryKind::GeometryCollection(children) => {
            for child in children {
                paint_geometry(window, plot, child, color);
            }
        }
    }
}

fn paint_dot(window: &mut Window, center: Point<Pixels>, color: u32) {
    let radius = 4.5f32;
    let mut builder = PathBuilder::fill();
    let mut points = Vec::with_capacity(16);
    for step in 0..16 {
        let angle = std::f32::consts::TAU * step as f32 / 16.0;
        points.push(Point {
            x: center.x + px(radius * angle.cos()),
            y: center.y + px(radius * angle.sin()),
        });
    }
    builder.add_polygon(&points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, rgb(color));
    }
}

fn paint_line(window: &mut Window, plot: &Plot, points: &[Coord], color: u32) {
    if points.is_empty() {
        return;
    }
    if points.len() == 1 {
        paint_dot(window, plot.map(&points[0]), color);
        return;
    }
    let mut builder = PathBuilder::stroke(px(1.8));
    let first = plot.map(&points[0]);
    builder.move_to(first);
    for coord in &points[1..] {
        builder.line_to(plot.map(coord));
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, rgb(color));
    }
}

fn ring_points(plot: &Plot, ring: &[Coord]) -> Vec<Point<Pixels>> {
    ring.iter().map(|coord| plot.map(coord)).collect()
}

fn signed_area(points: &[Point<Pixels>]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut area = 0.0;
    for index in 0..points.len() {
        let current = points[index];
        let next = points[(index + 1) % points.len()];
        let x1 = f64::from(f32::from(current.x - points[0].x));
        let y1 = f64::from(f32::from(current.y - points[0].y));
        let x2 = f64::from(f32::from(next.x - points[0].x));
        let y2 = f64::from(f32::from(next.y - points[0].y));
        area += x1 * y2 - x2 * y1;
    }
    area / 2.0
}

fn paint_polygon(window: &mut Window, plot: &Plot, rings: &[Vec<Coord>], color: u32) {
    if rings.is_empty() {
        return;
    }
    let displayed: Vec<Vec<Point<Pixels>>> = rings
        .iter()
        .map(|ring| ring_points(plot, ring))
        .filter(|points| points.len() >= 3)
        .collect();
    if displayed.is_empty() {
        return;
    }
    // A polygon's fill cuts its holes with the non-zero winding rule: rings after the first get
    // the opposite orientation of the exterior ring.
    let outer_area = signed_area(&displayed[0]);
    let mut fill = PathBuilder::fill();
    for (index, points) in displayed.iter().enumerate() {
        let mut oriented = points.clone();
        if index > 0 {
            let area = signed_area(&oriented);
            if (area > 0.0) == (outer_area > 0.0) {
                oriented.reverse();
            }
        }
        fill.add_polygon(&oriented, true);
    }
    if let Ok(path) = fill.build() {
        window.paint_path(path, rgba((color << 8) | 0x44));
    }
    for points in &displayed {
        let mut stroke = PathBuilder::stroke(px(1.5));
        stroke.add_polygon(points, true);
        if let Ok(path) = stroke.build() {
            window.paint_path(path, rgb(color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: data_type.to_string(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }
    }

    fn feature(wkt: &str) -> PreviewFeature {
        PreviewFeature {
            geometry: parse_wkt(wkt).unwrap(),
            color: 0,
        }
    }

    #[test]
    fn reads_driver_geometry_and_wkt_cells() {
        let geometry = CellValue::geometry("POINT(116.3974 39.9087)", Some(4326));
        assert_eq!(
            cell_geometry_value(&geometry, &column("g", "point")),
            Some(("POINT(116.3974 39.9087)".to_string(), Some(4326)))
        );

        let text = CellValue::Text("POINT(1 2)".to_string());
        assert_eq!(
            cell_geometry_value(&text, &column("g", "geometry")),
            Some(("POINT(1 2)".to_string(), None))
        );

        // A text column that happens to hold WKT is still previewable from the cell's own text.
        assert!(cell_geometry_value(&text, &column("note", "varchar(20)")).is_some());

        let hex = CellValue::Text("0101000020E61000008CDB68006F195D4007F0164850F44340".into());
        assert!(matches!(
            cell_geometry_value(&hex, &column("g", "geometry")),
            Some((wkt, Some(4326))) if wkt == "POINT(116.3974 39.9087)"
        ));

        assert!(
            cell_geometry_value(&CellValue::Text("hello".into()), &column("note", "text"))
                .is_none()
        );
    }

    #[test]
    fn preview_from_wkt_carries_srid_and_kind() {
        let preview = preview_from_wkt("LINESTRING(0 0,1 1)", Some(4326)).unwrap();
        assert_eq!(preview.kind, "LINESTRING");
        assert_eq!(preview.srid, Some(4326));
        assert!(!preview.swap_xy);
        let preview = preview_from_wkt("POINT(39.9 116.4)", None).unwrap();
        assert_eq!(preview.kind, "POINT");
        assert_eq!(preview.srid, None);
        assert!(!preview.swap_xy);

        let preview = preview_from_wkt("SRID=4326;POINT(39.9 116.4)", None).unwrap();
        assert_eq!(preview.srid, Some(4326));
        assert!(preview.swap_xy);
        assert!(preview_from_wkt("not geometry", None).is_none());
    }

    #[test]
    fn auto_swaps_latitude_longitude_order() {
        // MySQL/MariaDB 4326 stores latitude first.
        let lat_lon = feature("POINT(39.9042 116.4074)");
        assert!(features_should_swap(&[lat_lon], &[4326]));

        // Longitude/latitude order (PostGIS, SQL Server geography) is already plot-ready.
        let lon_lat = feature("POINT(116.4074 39.9042)");
        assert!(!features_should_swap(&[lon_lat], &[4326]));

        // A projected coordinate system is never axis-swapped.
        let projected = feature("POINT(12958412 4852030)");
        assert!(!features_should_swap(
            std::slice::from_ref(&projected),
            &[3857]
        ));
        assert!(!features_should_swap(&[projected], &[]));
    }

    #[test]
    fn reads_polygon_holes_and_collections() {
        let value = CellValue::geometry(
            "POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,4 2,4 4,2 4,2 2))",
            Some(4326),
        );
        let (wkt, srid) = cell_geometry_value(&value, &column("g", "geometry")).unwrap();
        assert_eq!(srid, Some(4326));
        let parsed = parse_wkt(&wkt).unwrap();
        if let GeometryKind::Polygon(rings) = parsed.kind {
            assert_eq!(rings.len(), 2);
        } else {
            panic!("expected a polygon");
        }
    }
}
