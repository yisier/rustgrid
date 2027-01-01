//! Relationship lines: where each foreign-key line runs and the crow's-foot glyphs at its ends.
//!
//! A line leaves the referenced (parent) table at the row of the referenced column and enters
//! the referencing (child) table at the row of its first foreign-key column, the way DBeaver
//! connects column to column. It runs orthogonally: out of the facing sides when the two boxes
//! sit side by side, around the right-hand side when they share a column, and as a loop on the
//! right for a self-reference.

use rustgrid_core::{ErGraph, ErRelation, ErTable, Multiplicity};

use crate::geometry::{BoxLayout, BoxMetrics, Point, Rect};

/// How far a line runs straight out of a box before it turns; the end glyphs live in this stub.
pub const STUB: f32 = 24.0;

/// Half the height of a crow's-foot glyph.
const GLYPH_HALF: f32 = 6.0;
const GLYPH_RADIUS: f32 = 3.5;

/// One primitive of an end glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Glyph {
    Line(Point, Point),
    Circle { center: Point, radius: f32 },
}

/// The drawing of one relation.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePath {
    /// Index of the relation in `graph.relations`.
    pub relation: usize,
    /// The orthogonal polyline from the parent's anchor to the child's anchor.
    pub points: Vec<Point>,
    /// Glyphs of the parent end (one / zero-or-one).
    pub parent_glyphs: Vec<Glyph>,
    /// Glyphs of the child end (many / zero-or-one).
    pub child_glyphs: Vec<Glyph>,
    /// Non-identifying relations are drawn dashed.
    pub dashed: bool,
    /// Inferred from column names, not declared: drawn dotted in its own colour.
    pub inferred: bool,
}

/// Which way a line leaves a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Side {
    fn sign(self) -> f32 {
        match self {
            Side::Left => -1.0,
            Side::Right => 1.0,
        }
    }

    fn x(self, rect: &Rect) -> f32 {
        match self {
            Side::Left => rect.left(),
            Side::Right => rect.right(),
        }
    }
}

fn column_row(table: &ErTable, name: &str) -> Option<usize> {
    table
        .columns
        .iter()
        .position(|column| column.name == name)
        .or_else(|| {
            table
                .columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(name))
        })
}

/// The y where `relation` attaches to `table`'s box.
fn anchor_y(
    metrics: &BoxMetrics,
    table: &ErTable,
    rect: &Rect,
    layout: &BoxLayout,
    columns: &[String],
) -> f32 {
    let row = columns
        .first()
        .and_then(|name| column_row(table, name))
        .or_else(|| table.columns.iter().position(|column| column.primary_key));
    match row {
        Some(row) => metrics.row_center(rect.top(), row, layout),
        None => rect.top() + metrics.header_height / 2.0,
    }
}

/// The glyph primitives for `multiplicity` at `edge` (a point on a box side), drawn outward in
/// the direction `sign` (`+1` to the right, `-1` to the left).
pub fn end_glyphs(edge: Point, sign: f32, multiplicity: Multiplicity) -> Vec<Glyph> {
    let at = |along: f32, across: f32| Point::new(edge.x + sign * along, edge.y + across);
    let bar = |along: f32| Glyph::Line(at(along, -GLYPH_HALF), at(along, GLYPH_HALF));
    let ring = |along: f32| Glyph::Circle {
        center: at(along, 0.0),
        radius: GLYPH_RADIUS,
    };
    match multiplicity {
        Multiplicity::ExactlyOne => vec![bar(8.0), bar(12.0)],
        Multiplicity::ZeroOrOne => vec![bar(8.0), ring(15.5)],
        Multiplicity::ZeroOrMany => vec![
            Glyph::Line(at(12.0, 0.0), at(0.0, -GLYPH_HALF)),
            Glyph::Line(at(12.0, 0.0), at(0.0, 0.0)),
            Glyph::Line(at(12.0, 0.0), at(0.0, GLYPH_HALF)),
            ring(16.0),
        ],
    }
}

/// Route every relation of `graph` between the boxes `rects` (indexed like the tables).
pub fn route_edges(
    graph: &ErGraph,
    metrics: &BoxMetrics,
    layouts: &[BoxLayout],
    rects: &[Rect],
) -> Vec<EdgePath> {
    // Lines that go around the right of a shared column fan out in lanes so they stay apart.
    let mut lanes = vec![0usize; rects.len()];
    graph
        .relations
        .iter()
        .enumerate()
        .map(|(index, relation)| {
            route_one(graph, metrics, layouts, rects, index, relation, &mut lanes)
        })
        .collect()
}

/// Route one relation on its own (no lane sharing with the others). Cheap enough to call for
/// the few lines of a table that is being dragged; a full [`route_edges`] afterwards restores
/// the fanned-out lanes.
pub fn route_edge(
    graph: &ErGraph,
    metrics: &BoxMetrics,
    layouts: &[BoxLayout],
    rects: &[Rect],
    index: usize,
) -> EdgePath {
    let mut lanes = vec![0usize; rects.len()];
    route_one(
        graph,
        metrics,
        layouts,
        rects,
        index,
        &graph.relations[index],
        &mut lanes,
    )
}

fn route_one(
    graph: &ErGraph,
    metrics: &BoxMetrics,
    layouts: &[BoxLayout],
    rects: &[Rect],
    index: usize,
    relation: &ErRelation,
    lanes: &mut [usize],
) -> EdgePath {
    let parent = &rects[relation.parent];
    let child = &rects[relation.child];
    let parent_y = anchor_y(
        metrics,
        &graph.tables[relation.parent],
        parent,
        &layouts[relation.parent],
        &relation.parent_columns,
    );
    let mut child_y = anchor_y(
        metrics,
        &graph.tables[relation.child],
        child,
        &layouts[relation.child],
        &relation.child_columns,
    );

    let (parent_side, child_side, points) = if relation.is_self_reference() {
        if (child_y - parent_y).abs() < 1.0 {
            // A key column referencing itself: keep the loop visible.
            child_y = (parent_y + metrics.row_height).min(child.bottom() - metrics.footer);
        }
        let x = parent.right() + STUB * 1.5;
        let points = vec![
            Point::new(parent.right(), parent_y),
            Point::new(x, parent_y),
            Point::new(x, child_y),
            Point::new(child.right(), child_y),
        ];
        (Side::Right, Side::Right, points)
    } else if parent.right() + 2.0 * STUB <= child.left() {
        let points = facing(
            Point::new(parent.right(), parent_y),
            Point::new(child.left(), child_y),
            index,
            rects,
        );
        (Side::Right, Side::Left, points)
    } else if child.right() + 2.0 * STUB <= parent.left() {
        let points = facing(
            Point::new(parent.left(), parent_y),
            Point::new(child.right(), child_y),
            index,
            rects,
        );
        (Side::Left, Side::Right, points)
    } else {
        // Stacked in one column (or overlapping): go round the right-hand side.
        let lane = lanes[relation.parent].max(lanes[relation.child]);
        lanes[relation.parent] = lane + 1;
        lanes[relation.child] = lane + 1;
        let x = parent.right().max(child.right()) + STUB + (lane % 6) as f32 * 6.0;
        let points = vec![
            Point::new(parent.right(), parent_y),
            Point::new(x, parent_y),
            Point::new(x, child_y),
            Point::new(child.right(), child_y),
        ];
        (Side::Right, Side::Right, points)
    };

    let parent_edge = Point::new(parent_side.x(parent), parent_y);
    let child_edge = Point::new(child_side.x(child), child_y);
    EdgePath {
        relation: index,
        points,
        parent_glyphs: end_glyphs(parent_edge, parent_side.sign(), relation.parent_end),
        child_glyphs: end_glyphs(child_edge, child_side.sign(), relation.child_end),
        dashed: !relation.identifying,
        inferred: relation.inferred,
    }
}

/// A Z-shaped line between two facing sides. Its vertical leg goes through free space between
/// the boxes when there is any (closest to the middle), so it does not run hidden under another
/// table; it also moves a little per relation so parallel lines of a busy table stay apart.
fn facing(start: Point, end: Point, index: usize, rects: &[Rect]) -> Vec<Point> {
    if (start.y - end.y).abs() < 0.5 {
        return vec![start, end];
    }
    let low = start.x.min(end.x) + STUB;
    let high = start.x.max(end.x) - STUB;
    let (low, high) = (low.min(high), high.max(low));
    let jitter = ((index % 5) as f32 - 2.0) * 5.0;
    let mid = ((start.x + end.x) / 2.0 + jitter).clamp(low, high);
    let (top, bottom) = (start.y.min(end.y), start.y.max(end.y));
    let x = free_column(low, high, top, bottom, mid, rects).unwrap_or(mid);
    vec![start, Point::new(x, start.y), Point::new(x, end.y), end]
}

/// Clearance kept between a vertical line leg and a box.
const CLEARANCE: f32 = 8.0;

/// The x in `[low, high]` closest to `prefer` where a vertical segment from `top` to `bottom`
/// crosses no box, or `None` when every x is blocked. `O(boxes log boxes)`.
pub(crate) fn free_column(
    low: f32,
    high: f32,
    top: f32,
    bottom: f32,
    prefer: f32,
    rects: &[Rect],
) -> Option<f32> {
    let mut blocked: Vec<(f32, f32)> = rects
        .iter()
        .filter(|rect| rect.top() < bottom && rect.bottom() > top)
        .map(|rect| (rect.left() - CLEARANCE, rect.right() + CLEARANCE))
        .filter(|&(left, right)| left < high && right > low)
        .collect();
    if blocked.is_empty() {
        return Some(prefer);
    }
    blocked.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Merge, then walk the free gaps between the blocked intervals.
    let mut merged: Vec<(f32, f32)> = Vec::with_capacity(blocked.len());
    for (left, right) in blocked {
        match merged.last_mut() {
            Some(last) if left <= last.1 => last.1 = last.1.max(right),
            _ => merged.push((left, right)),
        }
    }
    let mut best: Option<f32> = None;
    let mut consider = |from: f32, to: f32| {
        let (from, to) = (from.max(low), to.min(high));
        if from > to {
            return;
        }
        let candidate = prefer.clamp(from, to);
        if best.is_none_or(|b| (candidate - prefer).abs() < (b - prefer).abs()) {
            best = Some(candidate);
        }
    };
    let mut cursor = low;
    for &(left, right) in &merged {
        consider(cursor, left);
        cursor = cursor.max(right);
    }
    consider(cursor, high);
    best
}

/// The shortest distance from `point` to the polyline `points`.
pub fn distance_to_polyline(point: Point, points: &[Point]) -> f32 {
    match points {
        [] => f32::INFINITY,
        [only] => ((point.x - only.x).powi(2) + (point.y - only.y).powi(2)).sqrt(),
        _ => points
            .windows(2)
            .map(|pair| distance_to_segment(point, pair[0], pair[1]))
            .fold(f32::INFINITY, f32::min),
    }
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length).clamp(0.0, 1.0)
    };
    let (x, y) = (a.x + t * dx, a.y + t * dy);
    ((p.x - x).powi(2) + (p.y - y).powi(2)).sqrt()
}

/// The bounding box of an edge, glyphs included.
pub fn edge_bounds(edge: &EdgePath) -> Option<Rect> {
    let mut points: Vec<Point> = edge.points.clone();
    for glyph in edge.parent_glyphs.iter().chain(&edge.child_glyphs) {
        match *glyph {
            Glyph::Line(a, b) => {
                points.push(a);
                points.push(b);
            }
            Glyph::Circle { center, radius } => {
                points.push(Point::new(center.x - radius, center.y - radius));
                points.push(Point::new(center.x + radius, center.y + radius));
            }
        }
    }
    let first = *points.first()?;
    let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
    for point in &points {
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    Some(Rect::new(left, top, right - left, bottom - top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::{ErColumn, ErForeignKey, ErModel};

    fn graph(keys: &[(&str, &str, &str, &str, bool)]) -> ErGraph {
        let mut users = ErTable::new("", "users");
        users.columns = vec![ErColumn::new("id", "int"), ErColumn::new("boss_id", "int")];
        users.columns[0].primary_key = true;
        users.columns[0].nullable = false;
        let mut orders = ErTable::new("", "orders");
        orders.columns = vec![
            ErColumn::new("id", "int"),
            ErColumn::new("note", "text"),
            ErColumn::new("user_id", "int"),
        ];
        orders.columns[0].primary_key = true;
        let model = ErModel {
            tables: vec![users, orders],
            foreign_keys: keys
                .iter()
                .map(|(table, column, parent, parent_column, _)| ErForeignKey {
                    table: table.to_string(),
                    columns: vec![column.to_string()],
                    referenced_table: parent.to_string(),
                    referenced_columns: vec![parent_column.to_string()],
                    ..ErForeignKey::default()
                })
                .collect(),
        };
        let mut graph = ErGraph::build(model);
        for (relation, key) in graph.relations.iter_mut().zip(keys) {
            if !key.4 {
                relation.child_end = Multiplicity::ZeroOrMany;
            }
        }
        graph
    }

    fn layouts(graph: &ErGraph, metrics: &BoxMetrics) -> Vec<BoxLayout> {
        graph.tables.iter().map(|t| metrics.measure(t)).collect()
    }

    fn rect_at(layout: &BoxLayout, x: f32, y: f32) -> Rect {
        Rect::new(x, y, layout.size.width, layout.size.height)
    }

    #[test]
    fn side_by_side_boxes_connect_facing_sides_at_the_column_rows() {
        let graph = graph(&[("orders", "user_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        let rects = vec![
            rect_at(&layouts[0], 0.0, 0.0),
            rect_at(&layouts[1], 400.0, 100.0),
        ];
        let edges = route_edges(&graph, &metrics, &layouts, &rects);
        let edge = &edges[0];
        let first = edge.points.first().unwrap();
        let last = edge.points.last().unwrap();
        assert_eq!(first.x, rects[0].right());
        assert_eq!(first.y, metrics.row_center(0.0, 0, &layouts[0]));
        assert_eq!(last.x, rects[1].left());
        assert_eq!(last.y, metrics.row_center(100.0, 2, &layouts[1]));
        // Orthogonal: every segment is horizontal or vertical.
        for pair in edge.points.windows(2) {
            assert!(pair[0].x == pair[1].x || pair[0].y == pair[1].y, "{pair:?}");
        }
        assert!(edge.dashed, "user_id is not part of the primary key");
    }

    #[test]
    fn child_on_the_left_mirrors_the_route() {
        let graph = graph(&[("orders", "user_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        let rects = vec![
            rect_at(&layouts[0], 500.0, 0.0),
            rect_at(&layouts[1], 0.0, 0.0),
        ];
        let edge = &route_edges(&graph, &metrics, &layouts, &rects)[0];
        assert_eq!(edge.points.first().unwrap().x, rects[0].left());
        assert_eq!(edge.points.last().unwrap().x, rects[1].right());
    }

    #[test]
    fn stacked_boxes_route_around_the_right() {
        let graph = graph(&[("orders", "user_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        let rects = vec![
            rect_at(&layouts[0], 0.0, 0.0),
            rect_at(&layouts[1], 0.0, 200.0),
        ];
        let edge = &route_edges(&graph, &metrics, &layouts, &rects)[0];
        let max_right = rects[0].right().max(rects[1].right());
        assert!(edge.points.iter().any(|p| p.x > max_right));
        assert!(
            edge.points
                .iter()
                .all(|p| p.x >= rects[0].right().min(rects[1].right()))
        );
    }

    #[test]
    fn self_reference_loops_on_the_right() {
        let graph = graph(&[("users", "boss_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        let rects = vec![
            rect_at(&layouts[0], 0.0, 0.0),
            rect_at(&layouts[1], 500.0, 0.0),
        ];
        let edge = &route_edges(&graph, &metrics, &layouts, &rects)[0];
        assert_eq!(edge.points.len(), 4);
        assert_eq!(edge.points[0].x, rects[0].right());
        assert_eq!(edge.points[3].x, rects[0].right());
        assert_ne!(edge.points[0].y, edge.points[3].y);
    }

    #[test]
    fn glyphs_match_multiplicity() {
        let edge = Point::new(100.0, 50.0);
        let many = end_glyphs(edge, -1.0, Multiplicity::ZeroOrMany);
        assert_eq!(many.len(), 4);
        // The crow's foot spreads at the box edge and meets outside it.
        assert!(many.iter().any(|g| matches!(g, Glyph::Line(a, b)
            if a.x == 88.0 && b.x == 100.0 && b.y == 44.0)));
        let one = end_glyphs(edge, 1.0, Multiplicity::ExactlyOne);
        assert_eq!(one.len(), 2);
        assert!(
            one.iter()
                .all(|g| matches!(g, Glyph::Line(a, _) if a.x > 100.0))
        );
        let optional = end_glyphs(edge, 1.0, Multiplicity::ZeroOrOne);
        assert!(optional.iter().any(|g| matches!(g, Glyph::Circle { .. })));
        // Every glyph stays inside the straight stub.
        for glyph in many.iter().chain(&one).chain(&optional) {
            let xs = match *glyph {
                Glyph::Line(a, b) => [a.x, b.x],
                Glyph::Circle { center, radius } => [center.x - radius, center.x + radius],
            };
            for x in xs {
                assert!((x - edge.x).abs() <= STUB, "{glyph:?}");
            }
        }
    }

    #[test]
    fn vertical_leg_avoids_boxes_in_between() {
        let graph = graph(&[("orders", "user_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        // A third box sits right in the middle of the gap between the two.
        let mut rects = vec![
            rect_at(&layouts[0], 0.0, 0.0),
            rect_at(&layouts[1], 700.0, 300.0),
        ];
        let blocker = Rect::new(300.0, -50.0, 160.0, 500.0);
        rects.push(blocker);
        let edge = &route_edges(&graph, &metrics, &layouts, &rects[..2])[0];
        let mid_x = edge.points[1].x;
        assert!(
            (blocker.left()..=blocker.right()).contains(&mid_x),
            "without the blocker the leg runs through the middle ({mid_x})"
        );
        let blocked = super::facing(edge.points[0], *edge.points.last().unwrap(), 0, &rects);
        let x = blocked[1].x;
        assert!(
            x < blocker.left() - CLEARANCE + 0.01 || x > blocker.right() + CLEARANCE - 0.01,
            "the leg at {x} must avoid {blocker:?}"
        );
    }

    #[test]
    fn free_column_picks_the_nearest_gap() {
        let rects = [
            Rect::new(100.0, 0.0, 100.0, 100.0),
            Rect::new(260.0, 0.0, 100.0, 100.0),
        ];
        // Gap between the boxes is 208..252; preferring 230 stays there.
        assert_eq!(
            free_column(0.0, 500.0, 10.0, 50.0, 230.0, &rects),
            Some(230.0)
        );
        // Preferring a blocked x moves to the nearest free edge.
        assert_eq!(
            free_column(0.0, 500.0, 10.0, 50.0, 150.0, &rects),
            Some(92.0)
        );
        // Boxes outside the vertical span do not block.
        assert_eq!(
            free_column(0.0, 500.0, 200.0, 300.0, 150.0, &rects),
            Some(150.0)
        );
        // Fully blocked.
        assert_eq!(free_column(110.0, 190.0, 10.0, 50.0, 150.0, &rects), None);
    }

    #[test]
    fn polyline_distance() {
        let line = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 10.0),
        ];
        assert_eq!(distance_to_polyline(Point::new(5.0, 3.0), &line), 3.0);
        assert_eq!(distance_to_polyline(Point::new(12.0, 5.0), &line), 2.0);
        assert_eq!(
            distance_to_polyline(Point::new(0.0, 0.0), &[]),
            f32::INFINITY
        );
    }

    #[test]
    fn edge_bounds_cover_glyphs() {
        let graph = graph(&[("orders", "user_id", "users", "id", false)]);
        let metrics = BoxMetrics::default();
        let layouts = layouts(&graph, &metrics);
        let rects = vec![
            rect_at(&layouts[0], 0.0, 0.0),
            rect_at(&layouts[1], 400.0, 0.0),
        ];
        let edge = &route_edges(&graph, &metrics, &layouts, &rects)[0];
        let bounds = edge_bounds(edge).unwrap();
        assert!(bounds.top() < edge.points[0].y - 5.0);
    }
}
