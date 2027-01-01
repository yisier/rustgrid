//! A drawable diagram: box rectangles plus routed lines, with the queries the UI needs
//! (hit testing, viewport culling, bounds) and cheap updates while a table is dragged.

use rustgrid_core::ErGraph;

use crate::geometry::{BoxLayout, BoxMetrics, Point, Rect, bounds};
use crate::layout::{LayoutOptions, auto_layout};
use crate::route::{EdgePath, distance_to_polyline, edge_bounds, route_edge, route_edges};

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub metrics: BoxMetrics,
    /// What each table's box shows, indexed like `graph.tables`.
    pub layouts: Vec<BoxLayout>,
    /// Each table's box in diagram units.
    pub rects: Vec<Rect>,
    /// One routed line per relation, indexed like `graph.relations`.
    pub edges: Vec<EdgePath>,
    /// Each edge's bounding box (glyphs included), for culling.
    edge_bounds: Vec<Rect>,
}

impl Scene {
    /// Measure every table and route the lines for boxes placed at `positions` (top-left corners,
    /// indexed like the tables).
    pub fn new(graph: &ErGraph, metrics: BoxMetrics, positions: &[Point]) -> Self {
        let layouts: Vec<BoxLayout> = graph
            .tables
            .iter()
            .map(|table| metrics.measure(table))
            .collect();
        let rects = positions
            .iter()
            .zip(&layouts)
            .map(|(point, layout)| {
                Rect::new(point.x, point.y, layout.size.width, layout.size.height)
            })
            .collect();
        let mut scene = Self {
            metrics,
            layouts,
            rects,
            edges: Vec::new(),
            edge_bounds: Vec::new(),
        };
        scene.reroute(graph);
        scene
    }

    /// Measure and automatically lay out `graph`.
    pub fn auto(graph: &ErGraph, metrics: BoxMetrics, options: &LayoutOptions) -> Self {
        let sizes: Vec<_> = graph
            .tables
            .iter()
            .map(|table| metrics.measure(table).size)
            .collect();
        let positions = auto_layout(graph, &sizes, options);
        Self::new(graph, metrics, &positions)
    }

    /// Recompute every line from the current boxes.
    pub fn reroute(&mut self, graph: &ErGraph) {
        self.edges = route_edges(graph, &self.metrics, &self.layouts, &self.rects);
        self.edge_bounds = self
            .edges
            .iter()
            .map(|edge| edge_bounds(edge).unwrap_or_default())
            .collect();
    }

    /// Each box's top-left corner.
    pub fn positions(&self) -> Vec<Point> {
        self.rects.iter().map(|rect| rect.origin).collect()
    }

    /// Move table `index` so its top-left corner is at `to`, and re-route the lines.
    pub fn move_table(&mut self, graph: &ErGraph, index: usize, to: Point) {
        if let Some(rect) = self.rects.get_mut(index) {
            rect.origin = to;
            self.reroute(graph);
        }
    }

    /// Move table `index` while it is being dragged: only its own lines are re-routed, so a
    /// drag stays cheap on a diagram with thousands of relations. Call [`Self::reroute`] (or
    /// [`Self::move_table`]) when the drag ends to restore the shared lanes.
    pub fn drag_table(&mut self, graph: &ErGraph, index: usize, to: Point) {
        let Some(rect) = self.rects.get_mut(index) else {
            return;
        };
        rect.origin = to;
        for (edge, relation) in graph.relations.iter().enumerate() {
            if relation.touches(index) && edge < self.edges.len() {
                let path = route_edge(graph, &self.metrics, &self.layouts, &self.rects, edge);
                self.edge_bounds[edge] = edge_bounds(&path).unwrap_or_default();
                self.edges[edge] = path;
            }
        }
    }

    /// Everything drawn: boxes and lines.
    pub fn bounds(&self) -> Option<Rect> {
        let boxes = bounds(&self.rects)?;
        Some(
            self.edge_bounds
                .iter()
                .fold(boxes, |all, edge| all.union(edge)),
        )
    }

    /// The box under `point`; boxes are drawn in index order, so the last one wins.
    pub fn table_at(&self, point: Point) -> Option<usize> {
        self.rects.iter().rposition(|rect| rect.contains(point))
    }

    /// The line within `tolerance` of `point`, closest first.
    pub fn edge_at(&self, point: Point, tolerance: f32) -> Option<usize> {
        self.edges
            .iter()
            .enumerate()
            .filter(|(index, _)| self.edge_bounds[*index].inflate(tolerance).contains(point))
            .map(|(index, edge)| (index, distance_to_polyline(point, &edge.points)))
            .filter(|(_, distance)| *distance <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// Tables whose box intersects `viewport` (diagram units), in draw order.
    pub fn visible_tables(&self, viewport: &Rect) -> Vec<usize> {
        self.rects
            .iter()
            .enumerate()
            .filter(|(_, rect)| rect.intersects(viewport))
            .map(|(index, _)| index)
            .collect()
    }

    /// Lines whose bounds intersect `viewport`.
    pub fn visible_edges(&self, viewport: &Rect) -> Vec<usize> {
        self.edge_bounds
            .iter()
            .enumerate()
            .filter(|(_, rect)| rect.inflate(1.0).intersects(viewport))
            .map(|(index, _)| index)
            .collect()
    }
}

/// The zoom and pan offset that fit `content` into a `viewport_width` × `viewport_height` view
/// with `padding` around it, never zooming in past 100% and clamped to `[min_zoom, 1]`.
/// Screen = diagram * zoom + offset.
pub fn fit_view(
    content: &Rect,
    viewport_width: f32,
    viewport_height: f32,
    padding: f32,
    min_zoom: f32,
) -> (f32, Point) {
    let usable_width = (viewport_width - padding * 2.0).max(1.0);
    let usable_height = (viewport_height - padding * 2.0).max(1.0);
    let zoom = if content.size.width <= 0.0 || content.size.height <= 0.0 {
        1.0
    } else {
        (usable_width / content.size.width)
            .min(usable_height / content.size.height)
            .clamp(min_zoom, 1.0)
    };
    let offset = Point::new(
        (viewport_width - content.size.width * zoom) / 2.0 - content.left() * zoom,
        (viewport_height - content.size.height * zoom) / 2.0 - content.top() * zoom,
    );
    (zoom, offset)
}

/// The pan offset that keeps the diagram point under `anchor` (screen) fixed while the zoom
/// changes from `old_zoom` to `new_zoom`.
pub fn zoom_about(anchor: Point, offset: Point, old_zoom: f32, new_zoom: f32) -> Point {
    let diagram = Point::new(
        (anchor.x - offset.x) / old_zoom,
        (anchor.y - offset.y) / old_zoom,
    );
    Point::new(
        anchor.x - diagram.x * new_zoom,
        anchor.y - diagram.y * new_zoom,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::{ErColumn, ErForeignKey, ErModel, ErTable};

    fn graph() -> ErGraph {
        let mut users = ErTable::new("", "users");
        users.columns = vec![ErColumn::new("id", "int")];
        users.columns[0].primary_key = true;
        let mut orders = ErTable::new("", "orders");
        orders.columns = vec![ErColumn::new("id", "int"), ErColumn::new("user_id", "int")];
        ErGraph::build(ErModel {
            tables: vec![users, orders],
            foreign_keys: vec![ErForeignKey {
                table: "orders".into(),
                columns: vec!["user_id".into()],
                referenced_table: "users".into(),
                referenced_columns: vec!["id".into()],
                ..ErForeignKey::default()
            }],
        })
    }

    #[test]
    fn auto_scene_routes_every_relation() {
        let graph = graph();
        let scene = Scene::auto(&graph, BoxMetrics::default(), &LayoutOptions::default());
        assert_eq!(scene.rects.len(), 2);
        assert_eq!(scene.edges.len(), 1);
        let bounds = scene.bounds().unwrap();
        assert!(bounds.contains(scene.rects[0].center()));
        assert!(bounds.contains(scene.rects[1].center()));
    }

    #[test]
    fn hit_tests_boxes_and_lines() {
        let graph = graph();
        let scene = Scene::new(
            &graph,
            BoxMetrics::default(),
            &[Point::new(0.0, 0.0), Point::new(400.0, 0.0)],
        );
        assert_eq!(scene.table_at(Point::new(10.0, 10.0)), Some(0));
        assert_eq!(scene.table_at(Point::new(410.0, 10.0)), Some(1));
        assert_eq!(scene.table_at(Point::new(300.0, 500.0)), None);
        let on_line = scene.edges[0].points[1];
        assert_eq!(scene.edge_at(on_line, 4.0), Some(0));
        assert_eq!(scene.edge_at(Point::new(300.0, 900.0), 4.0), None);
    }

    #[test]
    fn moving_a_table_reroutes_its_lines() {
        let graph = graph();
        let mut scene = Scene::new(
            &graph,
            BoxMetrics::default(),
            &[Point::new(0.0, 0.0), Point::new(400.0, 0.0)],
        );
        let before = scene.edges[0].clone();
        scene.move_table(&graph, 1, Point::new(400.0, 300.0));
        assert_eq!(scene.rects[1].origin, Point::new(400.0, 300.0));
        assert_ne!(scene.edges[0].points, before.points);
        assert_eq!(scene.positions()[1], Point::new(400.0, 300.0));
        // Out-of-range indexes are ignored.
        scene.move_table(&graph, 9, Point::default());
    }

    #[test]
    fn dragging_reroutes_only_the_touched_lines() {
        let mut model_tables = Vec::new();
        for name in ["a", "b", "c", "d"] {
            let mut table = ErTable::new("", name);
            table.columns = vec![ErColumn::new("id", "int"), ErColumn::new("ref", "int")];
            model_tables.push(table);
        }
        let key = |child: &str, parent: &str| ErForeignKey {
            table: child.into(),
            columns: vec!["ref".into()],
            referenced_table: parent.into(),
            referenced_columns: vec!["id".into()],
            ..ErForeignKey::default()
        };
        let graph = ErGraph::build(ErModel {
            tables: model_tables,
            foreign_keys: vec![key("b", "a"), key("d", "c")],
        });
        let positions = [
            Point::new(0.0, 0.0),
            Point::new(400.0, 0.0),
            Point::new(0.0, 400.0),
            Point::new(400.0, 400.0),
        ];
        let mut scene = Scene::new(&graph, BoxMetrics::default(), &positions);
        let untouched = scene.edges[1].clone();
        scene.drag_table(&graph, 1, Point::new(400.0, 150.0));
        assert_eq!(scene.edges[1], untouched);
        assert_eq!(
            scene.edges[0].points.last().unwrap().y,
            scene.metrics.row_center(150.0, 1, &scene.layouts[1])
        );
        // A full reroute afterwards gives the same picture for this simple case.
        let dragged = scene.edges.clone();
        scene.reroute(&graph);
        assert_eq!(scene.edges, dragged);
    }

    #[test]
    fn culls_to_the_viewport() {
        let graph = graph();
        let scene = Scene::new(
            &graph,
            BoxMetrics::default(),
            &[Point::new(0.0, 0.0), Point::new(2_000.0, 0.0)],
        );
        let view = Rect::new(-10.0, -10.0, 300.0, 300.0);
        assert_eq!(scene.visible_tables(&view), vec![0]);
        assert_eq!(
            scene.visible_edges(&view),
            vec![0],
            "the line starts in view"
        );
        assert!(
            scene
                .visible_edges(&Rect::new(0.0, 5_000.0, 10.0, 10.0))
                .is_empty()
        );
    }

    #[test]
    fn fit_centres_and_never_zooms_past_100_percent() {
        let content = Rect::new(100.0, 100.0, 200.0, 100.0);
        let (zoom, offset) = fit_view(&content, 1_000.0, 800.0, 20.0, 0.1);
        assert_eq!(zoom, 1.0);
        // Centred: content centre maps to the viewport centre.
        let centre = content.center();
        assert_eq!(centre.x * zoom + offset.x, 500.0);
        assert_eq!(centre.y * zoom + offset.y, 400.0);

        let big = Rect::new(0.0, 0.0, 4_000.0, 1_000.0);
        let (zoom, _) = fit_view(&big, 1_000.0, 800.0, 0.0, 0.1);
        assert_eq!(zoom, 0.25);
        let (zoom, _) = fit_view(&big, 100.0, 100.0, 0.0, 0.1);
        assert_eq!(zoom, 0.1, "clamped to the minimum");
    }

    #[test]
    fn zooming_keeps_the_anchor_fixed() {
        let anchor = Point::new(300.0, 200.0);
        let offset = Point::new(40.0, -10.0);
        let new_offset = zoom_about(anchor, offset, 1.0, 2.0);
        let before = Point::new((anchor.x - offset.x) / 1.0, (anchor.y - offset.y) / 1.0);
        let after = Point::new(
            (anchor.x - new_offset.x) / 2.0,
            (anchor.y - new_offset.y) / 2.0,
        );
        assert_eq!(before, after);
    }
}
