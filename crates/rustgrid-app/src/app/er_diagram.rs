//! ER diagram tab: state, loading, and the actions behind its toolbar, picker and canvas.
//!
//! The tab is a [`QueryTab`] with `er: Some(ErTabState)` (the same pattern as the command-line
//! tab). Everything about *what* is drawn comes from the driver-agnostic
//! [`rustgrid_core::ErGraph`]; everything about *where* from [`rustgrid_er::Scene`]. This file
//! only keeps the view state (subset, zoom, pan, drag, selection) and turns pointer input into
//! scene updates; `er_view.rs` paints it.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use rustgrid_core::{ErGraph, ErModel};
use rustgrid_er::{
    BoxMetrics, LayoutOptions, Point as ErPoint, Rect as ErRect, Scene, SvgPalette, append_below,
    fit_view, to_svg, zoom_about,
};

use super::name_search::NameSearch;
use super::*;

/// The zoom range of the canvas.
pub(super) const ER_MIN_ZOOM: f32 = 0.1;
pub(super) const ER_MAX_ZOOM: f32 = 3.0;
/// One toolbar/keyboard zoom step.
const ER_ZOOM_STEP: f32 = 1.2;
/// Below this zoom the boxes draw only their title: the row text would be unreadable and
/// shaping it for hundreds of tables costs frames.
pub(super) const ER_DETAIL_ZOOM: f32 = 0.45;
/// Pointer tolerance (screen pixels) for hovering a relationship line.
const ER_EDGE_TOLERANCE: f32 = 5.0;

/// Where the tab's model stands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ErLoad {
    Loading,
    Failed(String),
    Ready,
}

/// What the pointer is doing on the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ErDrag {
    /// Moving table `index` (subset index); `grab` is the pointer's offset inside the box in
    /// diagram units, so the box does not jump under the cursor.
    Table {
        index: usize,
        grab: ErPoint,
        moved: bool,
    },
    /// Panning the canvas from the last pointer position (screen, canvas-local).
    Pan { last: ErPoint },
}

/// The state of one ER diagram tab.
pub(crate) struct ErTabState {
    pub(crate) load: ErLoad,
    /// Bumped by every (re)load so a stale result never lands in a newer view.
    pub(crate) generation: u64,
    /// Every table of the database/schema with its declared foreign keys only.
    declared: ErGraph,
    /// Whether inferred (column-name) relationships are drawn. `None` until the user picks:
    /// then they are drawn exactly when the database declares no foreign key at all, the case
    /// where the diagram would otherwise show no line.
    inferred_choice: Option<bool>,
    /// `declared`, plus the inferred relationships while they are shown.
    full: ErGraph,
    /// Which of `full`'s tables the diagram shows.
    keep: Vec<bool>,
    /// The shown subset, re-indexed.
    graph: ErGraph,
    /// `graph` index -> `full` index.
    original: Vec<usize>,
    scene: Scene,
    /// Box positions by qualified table name, so hiding and showing a table (or refreshing)
    /// keeps the arrangement the user made.
    placed: HashMap<String, ErPoint>,
    /// Screen = diagram * zoom + offset (canvas-local pixels).
    pub(crate) zoom: f32,
    pub(crate) offset: ErPoint,
    /// The canvas bounds from the last paint, in window coordinates.
    pub(crate) canvas: Rc<Cell<Option<Bounds<Pixels>>>>,
    drag: Option<ErDrag>,
    /// The selected table, as a `full` index (survives subset changes).
    pub(crate) selected: Option<usize>,
    /// The relationship under the pointer, as a `graph.relations` index.
    pub(crate) hovered_edge: Option<usize>,
    pub(crate) picker_open: bool,
    pub(crate) picker_query: String,
    /// Fit the whole diagram into the canvas at the next paint that knows the canvas size.
    pub(crate) fit_pending: bool,
    /// A one-line notice in the status bar (export result, ...).
    pub(crate) notice: Option<String>,
    pub(crate) picker_scroll: UniformListScrollHandle,
}

impl ErTabState {
    pub(crate) fn new(generation: u64) -> Self {
        let graph = ErGraph::default();
        Self {
            load: ErLoad::Loading,
            generation,
            declared: ErGraph::default(),
            inferred_choice: None,
            full: ErGraph::default(),
            keep: Vec::new(),
            scene: Scene::new(&graph, BoxMetrics::default(), &[]),
            graph,
            original: Vec::new(),
            placed: HashMap::new(),
            zoom: 1.0,
            offset: ErPoint::new(0.0, 0.0),
            canvas: Rc::new(Cell::new(None)),
            drag: None,
            selected: None,
            hovered_edge: None,
            picker_open: false,
            picker_query: String::new(),
            fit_pending: false,
            notice: None,
            picker_scroll: UniformListScrollHandle::new(),
        }
    }

    pub(crate) fn graph(&self) -> &ErGraph {
        &self.graph
    }

    pub(crate) fn full(&self) -> &ErGraph {
        &self.full
    }

    pub(crate) fn scene(&self) -> &Scene {
        &self.scene
    }

    /// `graph` index -> `full` index.
    pub(crate) fn original_index(&self, index: usize) -> Option<usize> {
        self.original.get(index).copied()
    }

    /// `full` index -> `graph` index, when shown.
    pub(crate) fn shown_index(&self, full_index: usize) -> Option<usize> {
        self.original.iter().position(|&index| index == full_index)
    }

    pub(crate) fn is_kept(&self, full_index: usize) -> bool {
        self.keep.get(full_index).copied().unwrap_or(false)
    }

    /// Install a freshly read model. A refresh keeps the user's subset and arrangement for the
    /// tables that still exist; a first load shows every table, laid out automatically.
    pub(crate) fn set_model(&mut self, model: ErModel) {
        let first_load = self.full.tables.is_empty() && self.placed.is_empty();
        let previous: HashMap<String, bool> = self
            .full
            .tables
            .iter()
            .zip(&self.keep)
            .map(|(table, &keep)| (table.qualified_name(), keep))
            .collect();
        let selected_name = self
            .selected
            .and_then(|index| self.full.tables.get(index))
            .map(|table| table.qualified_name());
        self.declared = ErGraph::build(model);
        self.full = self.compose();
        self.keep = self
            .full
            .tables
            .iter()
            .map(|table| {
                previous
                    .get(&table.qualified_name())
                    .copied()
                    .unwrap_or(true)
            })
            .collect();
        self.selected = selected_name.and_then(|name| {
            self.full
                .tables
                .iter()
                .position(|table| table.qualified_name() == name)
        });
        self.load = ErLoad::Ready;
        self.rebuild(first_load);
        if first_load {
            self.fit_pending = true;
        }
    }

    /// Whether the inferred relationships are drawn now.
    pub(crate) fn inferred_shown(&self) -> bool {
        self.inferred_choice
            .unwrap_or(self.declared.relations.is_empty())
    }

    /// How many relationships the diagram draws, and how many of those are inferred.
    pub(crate) fn relation_counts(&self) -> (usize, usize) {
        (self.graph.relations.len(), self.graph.inferred_count())
    }

    /// Draw or hide the inferred relationships. Tables, the subset and the arrangement stay; only
    /// the lines change.
    pub(crate) fn set_inferred_shown(&mut self, shown: bool) {
        self.inferred_choice = Some(shown);
        let full = self.compose();
        if full != self.full {
            self.full = full;
            self.rebuild(false);
        }
    }

    fn compose(&self) -> ErGraph {
        if self.inferred_shown() {
            self.declared.clone().with_inferred()
        } else {
            self.declared.clone()
        }
    }

    /// Rebuild the shown subset. With `relayout`, every box is placed by the automatic layout;
    /// otherwise remembered positions are kept and only new tables are placed (below the
    /// arrangement).
    fn rebuild(&mut self, relayout: bool) {
        let (graph, original) = self.full.subset(&self.keep);
        self.graph = graph;
        self.original = original;
        self.hovered_edge = None;
        self.drag = None;
        let metrics = BoxMetrics::default();
        if relayout {
            self.scene = Scene::auto(&self.graph, metrics, &LayoutOptions::default());
        } else {
            let sizes: Vec<_> = self
                .graph
                .tables
                .iter()
                .map(|table| metrics.measure(table).size)
                .collect();
            let mut positions = vec![ErPoint::default(); self.graph.tables.len()];
            let mut placed = Vec::new();
            let mut new = Vec::new();
            for (index, table) in self.graph.tables.iter().enumerate() {
                match self.placed.get(&table.qualified_name()) {
                    Some(&point) => {
                        positions[index] = point;
                        placed.push((point, sizes[index]));
                    }
                    None => new.push(index),
                }
            }
            if placed.is_empty() {
                self.scene = Scene::auto(&self.graph, metrics, &LayoutOptions::default());
            } else {
                for (index, point) in append_below(&placed, &new, &sizes, &LayoutOptions::default())
                {
                    positions[index] = point;
                }
                self.scene = Scene::new(&self.graph, metrics, &positions);
            }
        }
        self.remember_positions();
    }

    fn remember_positions(&mut self) {
        for (table, rect) in self.graph.tables.iter().zip(&self.scene.rects) {
            self.placed.insert(table.qualified_name(), rect.origin);
        }
    }

    /// Lay every shown table out again and fit the result.
    pub(crate) fn auto_layout(&mut self) {
        self.rebuild(true);
        self.fit_pending = true;
    }

    /// Show or hide one table (`full` index).
    pub(crate) fn set_kept(&mut self, full_index: usize, keep: bool) {
        if self.keep.get(full_index).copied() == Some(keep) || full_index >= self.keep.len() {
            return;
        }
        self.keep[full_index] = keep;
        self.rebuild(false);
    }

    /// The `full` indexes whose names match the picker's search.
    pub(crate) fn picker_matches(&self) -> Vec<usize> {
        let search = NameSearch::new(&self.picker_query);
        self.full
            .tables
            .iter()
            .enumerate()
            .filter(|(_, table)| search.matches(&table.qualified_name()))
            .map(|(index, _)| index)
            .collect()
    }

    /// Show or hide every table the picker's search matches (all of them without a search).
    pub(crate) fn set_kept_matching(&mut self, keep: bool) {
        let matches = self.picker_matches();
        let mut changed = false;
        for index in matches {
            if self.keep[index] != keep {
                self.keep[index] = keep;
                changed = true;
            }
        }
        if changed {
            self.rebuild(false);
        }
    }

    /// Add every table directly related to a shown one.
    pub(crate) fn add_related(&mut self) {
        let seeds: Vec<usize> = (0..self.keep.len()).filter(|&i| self.keep[i]).collect();
        let grown = self.full.neighbourhood(&seeds, 1);
        if grown != self.keep {
            self.keep = grown;
            self.rebuild(false);
        }
    }

    pub(crate) fn shown_count(&self) -> usize {
        self.graph.tables.len()
    }

    // ----- coordinates -------------------------------------------------------------------------

    pub(crate) fn to_diagram(&self, screen: ErPoint) -> ErPoint {
        ErPoint::new(
            (screen.x - self.offset.x) / self.zoom,
            (screen.y - self.offset.y) / self.zoom,
        )
    }

    pub(crate) fn to_screen(&self, diagram: ErPoint) -> ErPoint {
        ErPoint::new(
            diagram.x * self.zoom + self.offset.x,
            diagram.y * self.zoom + self.offset.y,
        )
    }

    /// The part of the diagram a `width` × `height` canvas shows, in diagram units.
    pub(crate) fn viewport(&self, width: f32, height: f32) -> ErRect {
        let origin = self.to_diagram(ErPoint::new(0.0, 0.0));
        ErRect::new(origin.x, origin.y, width / self.zoom, height / self.zoom)
    }

    // ----- zoom and pan ------------------------------------------------------------------------

    /// Zoom to `zoom` (clamped), keeping the canvas-local point `anchor` fixed.
    pub(crate) fn zoom_to(&mut self, zoom: f32, anchor: ErPoint) {
        let zoom = zoom.clamp(ER_MIN_ZOOM, ER_MAX_ZOOM);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        self.offset = zoom_about(anchor, self.offset, self.zoom, zoom);
        self.zoom = zoom;
    }

    /// One zoom step in (`steps > 0`) or out about `anchor`.
    pub(crate) fn zoom_steps(&mut self, steps: f32, anchor: ErPoint) {
        self.zoom_to(self.zoom * ER_ZOOM_STEP.powf(steps), anchor);
    }

    pub(crate) fn pan_by(&mut self, dx: f32, dy: f32) {
        self.offset = ErPoint::new(self.offset.x + dx, self.offset.y + dy);
    }

    /// Fit everything into a `width` × `height` canvas (never past 100%).
    pub(crate) fn fit(&mut self, width: f32, height: f32) {
        self.fit_pending = false;
        let Some(content) = self.scene.bounds() else {
            self.zoom = 1.0;
            self.offset = ErPoint::new(0.0, 0.0);
            return;
        };
        let (zoom, offset) = fit_view(&content, width, height, 24.0, ER_MIN_ZOOM);
        self.zoom = zoom;
        self.offset = offset;
    }

    /// Scroll so table `full_index` (if shown) is centred and selected.
    pub(crate) fn reveal(&mut self, full_index: usize, width: f32, height: f32) {
        self.selected = Some(full_index);
        let Some(index) = self.shown_index(full_index) else {
            return;
        };
        let center = self.scene.rects[index].center();
        self.offset = ErPoint::new(
            width / 2.0 - center.x * self.zoom,
            height / 2.0 - center.y * self.zoom,
        );
    }

    // ----- pointer -----------------------------------------------------------------------------

    /// The shown table under the canvas-local point, if any.
    pub(crate) fn table_at(&self, screen: ErPoint) -> Option<usize> {
        self.scene.table_at(self.to_diagram(screen))
    }

    /// A press on the canvas: grab the table under the pointer (and select it), or start
    /// panning the background (and clear the selection).
    pub(crate) fn pointer_down(&mut self, screen: ErPoint) {
        let diagram = self.to_diagram(screen);
        match self.scene.table_at(diagram) {
            Some(index) => {
                let origin = self.scene.rects[index].origin;
                self.selected = self.original_index(index);
                self.drag = Some(ErDrag::Table {
                    index,
                    grab: ErPoint::new(diagram.x - origin.x, diagram.y - origin.y),
                    moved: false,
                });
            }
            None => {
                self.selected = None;
                self.drag = Some(ErDrag::Pan { last: screen });
            }
        }
    }

    /// A pointer move while a button is held. Returns whether anything changed.
    pub(crate) fn pointer_drag(&mut self, screen: ErPoint) -> bool {
        match self.drag {
            Some(ErDrag::Table { index, grab, .. }) => {
                let diagram = self.to_diagram(screen);
                let to = ErPoint::new(diagram.x - grab.x, diagram.y - grab.y);
                if self.scene.rects.get(index).map(|rect| rect.origin) == Some(to) {
                    return false;
                }
                self.scene.drag_table(&self.graph, index, to);
                self.drag = Some(ErDrag::Table {
                    index,
                    grab,
                    moved: true,
                });
                true
            }
            Some(ErDrag::Pan { last }) => {
                if last == screen {
                    return false;
                }
                self.pan_by(screen.x - last.x, screen.y - last.y);
                self.drag = Some(ErDrag::Pan { last: screen });
                true
            }
            None => false,
        }
    }

    /// The button was released: settle a moved table (re-route every line so shared lanes
    /// are right again) and remember its place.
    pub(crate) fn pointer_up(&mut self) -> bool {
        match self.drag.take() {
            Some(ErDrag::Table {
                index, moved: true, ..
            }) => {
                self.scene.reroute(&self.graph);
                if let (Some(table), Some(rect)) =
                    (self.graph.tables.get(index), self.scene.rects.get(index))
                {
                    self.placed.insert(table.qualified_name(), rect.origin);
                }
                true
            }
            Some(_) => true,
            None => false,
        }
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(crate) fn is_panning(&self) -> bool {
        matches!(self.drag, Some(ErDrag::Pan { .. }))
    }

    /// Track the relationship under a free-moving pointer. Returns whether it changed.
    pub(crate) fn hover(&mut self, screen: ErPoint) -> bool {
        let diagram = self.to_diagram(screen);
        let hovered = if self.scene.table_at(diagram).is_some() {
            None
        } else {
            self.scene.edge_at(diagram, ER_EDGE_TOLERANCE / self.zoom)
        };
        let changed = hovered != self.hovered_edge;
        self.hovered_edge = hovered;
        changed
    }

    /// `orders (customer_id) → customers (id) · 1:N`, for the hovered line's label.
    pub(crate) fn relation_label(&self, relation: usize) -> Option<String> {
        let relation = self.graph.relations.get(relation)?;
        let mut label = format!(
            "{} ({}) → {} ({}) · {}",
            self.graph.tables[relation.child].name,
            relation.child_columns.join(", "),
            self.graph.tables[relation.parent].name,
            relation.parent_columns.join(", "),
            relation.cardinality().label()
        );
        if relation.inferred {
            label.push_str(&format!(" · {}", t!("er.inferred_label")));
        }
        if !relation.on_delete.is_empty() {
            label.push_str(&format!(" · ON DELETE {}", relation.on_delete));
        }
        if !relation.on_update.is_empty() {
            label.push_str(&format!(" · ON UPDATE {}", relation.on_update));
        }
        Some(label)
    }

    /// Whether relation `index` (shown graph) touches the selected table.
    pub(crate) fn relation_highlighted(&self, index: usize) -> bool {
        let Some(selected) = self.selected.and_then(|full| self.shown_index(full)) else {
            return false;
        };
        self.graph
            .relations
            .get(index)
            .is_some_and(|relation| relation.touches(selected))
    }

    /// Whether table `index` (shown graph) is the selected table or joined to it.
    pub(crate) fn table_related_to_selection(&self, index: usize) -> bool {
        let Some(selected) = self.selected.and_then(|full| self.shown_index(full)) else {
            return false;
        };
        index == selected
            || self.graph.relations.iter().any(|relation| {
                (relation.child == selected && relation.parent == index)
                    || (relation.parent == selected && relation.child == index)
            })
    }

    /// The shown diagram as an SVG document.
    pub(crate) fn svg(&self, palette: &SvgPalette, title: &str) -> String {
        to_svg(&self.graph, &self.scene, palette, title)
    }
}

/// The export colours from the app theme.
pub(super) fn svg_palette(theme: Theme) -> SvgPalette {
    SvgPalette {
        background: theme.editor_bg,
        box_fill: theme.editor_bg,
        header_fill: theme.header_bg,
        header_text: theme.text,
        border: theme.border,
        text: theme.text,
        muted_text: theme.text_muted,
        primary_key: theme.warning,
        foreign_key: theme.primary,
        line: theme.text_muted,
        inferred_line: theme.sql_string,
    }
}

impl AppView {
    /// Open an ER diagram of `database` (and `schema` on schema-qualified engines) in a new tab
    /// and start reading its model.
    pub(super) fn open_er_diagram(
        &mut self,
        connection_index: usize,
        database_index: usize,
        schema: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.connection_arc(connection_index).is_none() {
            self.error_dialog = Some(t!("sqlfile.not_connected").to_string());
            cx.notify();
            return;
        }
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        // One diagram per database/schema: focus an open one instead of duplicating it.
        if let Some(index) = self.queries.iter().position(|tab| {
            tab.er.is_some()
                && tab.connection_index == Some(connection_index)
                && tab.database.as_deref() == Some(database.as_str())
                && tab.schema == schema
        }) {
            self.active_query = Some(index);
            self.active_grid = None;
            self.active_design = None;
            cx.notify();
            return;
        }
        let query_id = self.next_query_id;
        self.next_query_id += 1;
        let mut tab = QueryTab::new(query_id);
        tab.connection_index = Some(connection_index);
        tab.database = Some(database);
        tab.schema = schema;
        tab.er = Some(ErTabState::new(0));
        self.queries.push(tab);
        self.active_query = Some(self.queries.len() - 1);
        self.active_grid = None;
        self.active_design = None;
        self.clear_object_search_unless_kept(cx);
        self.load_er_diagram(query_id, cx);
    }

    /// (Re)read the model of ER tab `query_id`.
    pub(super) fn load_er_diagram(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.queries.iter_mut().find(|tab| tab.id == query_id) else {
            return;
        };
        let (Some(connection_index), Some(database)) = (tab.connection_index, tab.database.clone())
        else {
            return;
        };
        let schema = tab.schema.clone();
        let Some(er) = tab.er.as_mut() else {
            return;
        };
        er.generation += 1;
        er.load = ErLoad::Loading;
        er.notice = None;
        let generation = er.generation;
        cx.notify();
        let Some(connection) = self.connection_arc(connection_index) else {
            if let Some(er) = self.er_tab_mut(query_id) {
                er.load = ErLoad::Failed(t!("sqlfile.not_connected").to_string());
            }
            return;
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { connection.er_model(&database, schema.as_deref()).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(er) = app.er_tab_mut(query_id) else {
                    return;
                };
                if er.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(model)) => er.set_model(model),
                    Ok(Err(error)) => {
                        er.load = ErLoad::Failed(super::widgets::error_text(&error).to_string())
                    }
                    Err(error) => {
                        er.load = ErLoad::Failed(
                            super::widgets::error_text(&Error::other(error)).to_string(),
                        )
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn er_tab_mut(&mut self, query_id: u64) -> Option<&mut ErTabState> {
        self.queries
            .iter_mut()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.er.as_mut())
    }

    pub(super) fn er_tab(&self, query_id: u64) -> Option<&ErTabState> {
        self.queries
            .iter()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.er.as_ref())
    }

    /// The diagram's title: `database` or `database.schema`.
    pub(super) fn er_scope_label(&self, query_id: u64) -> String {
        let Some(tab) = self.queries.iter().find(|tab| tab.id == query_id) else {
            return String::new();
        };
        match (tab.database.as_deref(), tab.schema.as_deref()) {
            (Some(database), Some(schema)) if !schema.is_empty() => format!("{database}.{schema}"),
            (Some(database), _) => database.to_string(),
            _ => String::new(),
        }
    }

    /// Open the data of table `full_index` of ER tab `query_id`, as a double-click does.
    pub(super) fn open_er_table(
        &mut self,
        query_id: u64,
        full_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(tab) = self.queries.iter().find(|tab| tab.id == query_id) else {
            return;
        };
        let (Some(connection_index), Some(database)) = (tab.connection_index, tab.database.clone())
        else {
            return;
        };
        let Some(name) = tab
            .er
            .as_ref()
            .and_then(|er| er.full().tables.get(full_index))
            .map(|table| table.qualified_name())
        else {
            return;
        };
        // `list_tables` names are schema-qualified exactly when the table has a schema.
        self.select_table(connection_index, database, name, false, cx);
    }

    /// Ask for a file and write the shown diagram there as SVG.
    pub(super) fn export_er_svg(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let scope = self.er_scope_label(query_id);
        let Some(er) = self.er_tab(query_id) else {
            return;
        };
        let document = er.svg(&svg_palette(self.theme), &scope);
        let file_name = format!(
            "{}.svg",
            if scope.is_empty() {
                "er-diagram"
            } else {
                &scope
            }
        );
        let title = t!("er.export_title").to_string();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let picker = rfd::AsyncFileDialog::new()
                .set_title(title)
                .set_file_name(file_name)
                .add_filter("SVG", &["svg"]);
            let Some(handle) = picker.save_file().await else {
                return;
            };
            let mut path = handle.path().to_path_buf();
            if path.extension().is_none() {
                path.set_extension("svg");
            }
            let target = path.clone();
            let written = runtime
                .spawn_blocking(move || std::fs::write(&target, document))
                .await;
            let _ = this.update(cx, |app, cx| {
                let notice = match written {
                    Ok(Ok(())) => t!("er.exported", path = path.display().to_string()).to_string(),
                    Ok(Err(error)) => t!("er.export_failed", error = error.to_string()).to_string(),
                    Err(error) => t!("er.export_failed", error = error.to_string()).to_string(),
                };
                if let Some(er) = app.er_tab_mut(query_id) {
                    er.notice = Some(notice);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::{ErColumn, ErForeignKey, ErTable};

    fn model(names: &[&str], keys: &[(&str, &str)]) -> ErModel {
        ErModel {
            tables: names
                .iter()
                .map(|name| {
                    let mut table = ErTable::new("", *name);
                    table.columns = vec![ErColumn::new("id", "int"), ErColumn::new("ref", "int")];
                    table.columns[0].primary_key = true;
                    table
                })
                .collect(),
            foreign_keys: keys
                .iter()
                .map(|(child, parent)| ErForeignKey {
                    table: child.to_string(),
                    columns: vec!["ref".into()],
                    referenced_table: parent.to_string(),
                    referenced_columns: vec!["id".into()],
                    ..ErForeignKey::default()
                })
                .collect(),
        }
    }

    fn loaded() -> ErTabState {
        let mut state = ErTabState::new(1);
        state.set_model(model(
            &["customers", "orders", "lines", "audit"],
            &[("orders", "customers"), ("lines", "orders")],
        ));
        state
    }

    /// `players.clan_id` names `clans` but no foreign key declares it.
    fn undeclared() -> ErModel {
        let mut clans = ErTable::new("public", "clans");
        clans.columns = vec![ErColumn::new("id", "bigint")];
        clans.columns[0].primary_key = true;
        let mut players = ErTable::new("public", "players");
        players.columns = vec![
            ErColumn::new("id", "text"),
            ErColumn::new("clan_id", "bigint"),
        ];
        players.columns[0].primary_key = true;
        ErModel {
            tables: vec![clans, players],
            foreign_keys: vec![],
        }
    }

    #[test]
    fn a_database_without_foreign_keys_draws_inferred_links() {
        let mut state = ErTabState::new(1);
        state.set_model(undeclared());
        assert!(state.inferred_shown());
        assert_eq!(state.relation_counts(), (1, 1));
        assert!(state.scene().edges[0].inferred);
        assert!(
            state
                .relation_label(0)
                .is_some_and(|label| label.starts_with("players (clan_id) → clans (id)"))
        );
    }

    #[test]
    fn declared_keys_keep_inferred_links_off_until_asked() {
        let mut state = loaded();
        assert!(!state.inferred_shown());
        assert_eq!(state.relation_counts(), (2, 0));
        // `ref` columns name no table, so turning inference on adds nothing here.
        state.set_inferred_shown(true);
        assert!(state.inferred_shown());
        assert_eq!(state.relation_counts(), (2, 0));
    }

    #[test]
    fn toggling_inferred_links_keeps_the_arrangement_and_the_choice() {
        let mut state = ErTabState::new(1);
        state.set_model(undeclared());
        // Drag `players` somewhere of the user's choosing (zoom 1, no pan: screen = diagram).
        let origin = state.scene().rects[1].origin;
        state.pointer_down(ErPoint::new(origin.x + 5.0, origin.y + 5.0));
        state.pointer_drag(ErPoint::new(905.0, 45.0));
        state.pointer_up();
        let moved = state.scene().rects[1].origin;
        assert_eq!(moved, ErPoint::new(900.0, 40.0));
        state.set_inferred_shown(false);
        assert_eq!(state.relation_counts(), (0, 0));
        assert_eq!(state.scene().rects[1].origin, moved);
        // A refresh keeps the user's choice instead of the automatic default.
        state.set_model(undeclared());
        assert!(!state.inferred_shown());
        state.set_inferred_shown(true);
        assert_eq!(state.relation_counts(), (1, 1));
        assert_eq!(state.scene().rects[1].origin, moved);
    }

    #[test]
    fn first_load_shows_everything_and_asks_for_a_fit() {
        let state = loaded();
        assert_eq!(state.load, ErLoad::Ready);
        assert_eq!(state.shown_count(), 4);
        assert_eq!(state.graph().relations.len(), 2);
        assert!(state.fit_pending);
    }

    #[test]
    fn coordinates_round_trip_through_zoom_and_pan() {
        let mut state = loaded();
        state.zoom = 0.5;
        state.offset = ErPoint::new(30.0, -20.0);
        let diagram = ErPoint::new(100.0, 200.0);
        let screen = state.to_screen(diagram);
        assert_eq!(screen, ErPoint::new(80.0, 80.0));
        assert_eq!(state.to_diagram(screen), diagram);
        let view = state.viewport(400.0, 300.0);
        assert_eq!(view.size.width, 800.0);
        assert_eq!(view.origin, ErPoint::new(-60.0, 40.0));
    }

    #[test]
    fn zoom_is_clamped_and_keeps_the_anchor() {
        let mut state = loaded();
        let anchor = ErPoint::new(120.0, 80.0);
        let before = state.to_diagram(anchor);
        state.zoom_steps(1.0, anchor);
        assert!(state.zoom > 1.0);
        let after = state.to_diagram(anchor);
        assert!((before.x - after.x).abs() < 1e-3 && (before.y - after.y).abs() < 1e-3);
        state.zoom_to(100.0, anchor);
        assert_eq!(state.zoom, ER_MAX_ZOOM);
        state.zoom_to(0.0, anchor);
        assert_eq!(state.zoom, ER_MIN_ZOOM);
    }

    #[test]
    fn dragging_a_table_moves_it_and_is_remembered() {
        let mut state = loaded();
        state.zoom = 1.0;
        state.offset = ErPoint::new(0.0, 0.0);
        let rect = state.scene().rects[1];
        let grab = ErPoint::new(rect.left() + 10.0, rect.top() + 5.0);
        state.pointer_down(grab);
        assert_eq!(state.selected, Some(1));
        assert!(state.is_dragging() && !state.is_panning());
        assert!(state.pointer_drag(ErPoint::new(grab.x + 50.0, grab.y + 70.0)));
        assert!(state.pointer_up());
        let moved = state.scene().rects[1].origin;
        assert_eq!(moved, ErPoint::new(rect.left() + 50.0, rect.top() + 70.0));

        // Hiding and showing another table keeps the moved box where it was put.
        state.set_kept(3, false);
        assert_eq!(state.shown_count(), 3);
        state.set_kept(3, true);
        assert_eq!(state.scene().rects[1].origin, moved);
    }

    #[test]
    fn background_drag_pans_and_clears_the_selection() {
        let mut state = loaded();
        state.selected = Some(0);
        let far = ErPoint::new(-5_000.0, -5_000.0);
        state.pointer_down(far);
        assert_eq!(state.selected, None);
        assert!(state.is_panning());
        let offset = state.offset;
        state.pointer_drag(ErPoint::new(far.x + 15.0, far.y - 10.0));
        assert_eq!(state.offset, ErPoint::new(offset.x + 15.0, offset.y - 10.0));
        assert!(state.pointer_up());
        assert!(!state.pointer_up(), "nothing to release twice");
    }

    #[test]
    fn picker_filters_and_toggles_matches() {
        let mut state = loaded();
        state.picker_query = "ord".into();
        assert_eq!(state.picker_matches(), vec![1]);
        state.set_kept_matching(false);
        assert!(!state.is_kept(1));
        assert_eq!(state.shown_count(), 3);
        assert_eq!(
            state.graph().relations.len(),
            0,
            "both relations need orders"
        );
        state.picker_query.clear();
        state.set_kept_matching(false);
        assert_eq!(state.shown_count(), 0);
        // Show customers, then add what is related to it.
        state.set_kept(0, true);
        state.add_related();
        assert!(state.is_kept(1));
        assert!(!state.is_kept(2), "one hop only");
    }

    #[test]
    fn refresh_keeps_subset_selection_and_arrangement() {
        let mut state = loaded();
        state.set_kept(3, false);
        state.selected = Some(2);
        let kept_position = state.scene().rects[0].origin;
        state.fit_pending = false;
        // The refreshed model adds a table and drops `audit`.
        state.set_model(model(
            &["customers", "orders", "lines", "invoices"],
            &[
                ("orders", "customers"),
                ("lines", "orders"),
                ("invoices", "orders"),
            ],
        ));
        assert!(!state.fit_pending, "a refresh keeps the view");
        assert_eq!(state.shown_count(), 4, "new tables are shown");
        assert_eq!(state.selected, Some(2));
        assert_eq!(state.scene().rects[0].origin, kept_position);
    }

    #[test]
    fn selection_highlights_its_relations_and_neighbours() {
        let mut state = loaded();
        state.selected = Some(1); // orders
        assert!(state.relation_highlighted(0));
        assert!(state.relation_highlighted(1));
        assert!(state.table_related_to_selection(0));
        assert!(state.table_related_to_selection(2));
        assert!(!state.table_related_to_selection(3));
        state.selected = Some(3);
        assert!(!state.relation_highlighted(0));
    }

    #[test]
    fn labels_describe_the_relation() {
        let mut state = ErTabState::new(1);
        let mut m = model(&["customers", "orders"], &[("orders", "customers")]);
        m.foreign_keys[0].on_delete = "CASCADE".into();
        state.set_model(m);
        assert_eq!(
            state.relation_label(0).unwrap(),
            "orders (ref) → customers (id) · 1:N · ON DELETE CASCADE"
        );
        assert!(state.relation_label(9).is_none());
    }

    #[test]
    fn fit_and_reveal_place_the_view() {
        let mut state = loaded();
        state.fit(800.0, 600.0);
        assert!(!state.fit_pending);
        assert!(state.zoom <= 1.0);
        let bounds = state.scene().bounds().unwrap();
        let top_left = state.to_screen(bounds.origin);
        assert!(top_left.x >= 0.0 && top_left.y >= 0.0);
        state.reveal(2, 800.0, 600.0);
        assert_eq!(state.selected, Some(2));
        let center = state.to_screen(state.scene().rects[2].center());
        assert!((center.x - 400.0).abs() < 0.5 && (center.y - 300.0).abs() < 0.5);
    }

    #[test]
    fn exports_the_shown_subset() {
        let mut state = loaded();
        state.set_kept(3, false);
        let svg = state.svg(&SvgPalette::default(), "shop");
        assert!(svg.contains(">customers<"));
        assert!(!svg.contains(">audit<"));
    }
}

#[cfg(test)]
mod ui_tests {
    use super::*;
    use crate::session::{CategoryExpansion, ConnectionNode, ConnectionStatus, DatabaseNode};
    use gpui::{AppContext, VisualTestContext, size};
    use rustgrid_core::{ConnectionConfig, ConnectionProfile, Driver, DriverId, DriverRegistry};
    use rustgrid_sqlite::SqliteDriver;
    use std::time::{Duration, Instant};

    fn sqlite_fixture(dir: &std::path::Path) -> (ConnectionConfig, String) {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("shop.db");
        std::fs::File::create(&path).unwrap();
        let path = path.to_string_lossy().into_owned();
        (
            ConnectionConfig {
                driver: DriverId::new("sqlite"),
                host: String::new(),
                port: 0,
                username: String::new(),
                password: None,
                database: Some(path.clone()),
                options: Default::default(),
                settings: Default::default(),
            },
            path,
        )
    }

    #[gpui_kit::test]
    fn opens_loads_drags_and_zooms_a_sqlite_diagram(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-er-ui-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let (config, path) = sqlite_fixture(&dir);
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let connection: Arc<dyn Connection> = Arc::from(tokio.block_on(async {
            let connection = SqliteDriver::new().connect(&config).await.unwrap();
            for sql in [
                "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
                "CREATE TABLE orders (id INTEGER PRIMARY KEY, \
                 customer_id INTEGER NOT NULL REFERENCES customers(id))",
                "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT)",
            ] {
                connection.execute_query(None, sql).await.unwrap();
            }
            connection
        }));

        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(SqliteDriver::new()));
        let store = Arc::new(ConfigStore::with_root(dir.join("config")));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), store, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "er-test".into(),
                    name: "er-test".into(),
                    driver: DriverId::new("sqlite"),
                    host: String::new(),
                    port: 0,
                    username: String::new(),
                    database: Some(path.clone()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Connected(connection),
                databases: Loadable::Loaded(vec![DatabaseNode {
                    name: path.clone(),
                    tables: Loadable::Idle,
                    table_statuses: Loadable::Idle,
                    routines: Loadable::Idle,
                    sequences: Loadable::Idle,
                    opened: true,
                    expanded: false,
                    categories: CategoryExpansion::default(),
                    schema_categories: BTreeMap::new(),
                    expanded_schemas: BTreeSet::new(),
                    opened_schemas: BTreeSet::new(),
                    schemas: None,
                    object_cursor: None,
                    object_pattern: None,
                    namespaces: Loadable::Idle,
                }]),
                expanded: true,
            });
            assert!(app.driver_supports(0, DriverCapability::EntityRelationships));
            app.open_er_diagram(0, 0, None, cx);
            // Opening the same diagram again focuses the existing tab.
            app.open_er_diagram(0, 0, None, cx);
            assert_eq!(app.queries.iter().filter(|tab| tab.er.is_some()).count(), 1);
        });

        let (handle, _) = crate::app::open_test_window(cx, size(px(1000.), px(700.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            draw(&mut cx);
            let ready = cx.update(|_window, cx| {
                let app = app.read(cx);
                app.queries[0].er.as_ref().unwrap().load == ErLoad::Ready
            });
            if ready {
                break;
            }
            assert!(Instant::now() < deadline, "timed out loading the ER model");
            std::thread::sleep(Duration::from_millis(10));
        }
        draw(&mut cx);
        draw(&mut cx);

        let (query_id, canvas, box_center, zoom) = cx.update(|_window, cx| {
            let app = app.read(cx);
            let tab = &app.queries[0];
            let er = tab.er.as_ref().unwrap();
            assert_eq!(er.shown_count(), 3);
            assert_eq!(er.graph().relations.len(), 1);
            assert!(!er.fit_pending, "the first paint fitted the diagram");
            let canvas = er.canvas.get().expect("the canvas painted");
            let orders = er.graph().table_index("", "orders").unwrap();
            let rect = er.scene().rects[orders];
            let center = er.to_screen(ErPoint::new(rect.left() + 20.0, rect.top() + 10.0));
            (tab.id, canvas, (orders, center), er.zoom)
        });
        let (orders, local) = box_center;
        let start = gpui::point(canvas.origin.x + px(local.x), canvas.origin.y + px(local.y));
        let before = cx.update(|_window, cx| {
            app.read(cx).er_tab(query_id).unwrap().scene().rects[orders].origin
        });

        // Drag the orders box 60px right and 40px down.
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        let end = gpui::point(start.x + px(60.0), start.y + px(40.0));
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        draw(&mut cx);
        cx.update(|_window, cx| {
            let er = app.read(cx).er_tab(query_id).unwrap();
            let after = er.scene().rects[orders].origin;
            assert!(
                (after.x - before.x - 60.0 / zoom).abs() < 0.5,
                "{before:?} -> {after:?}"
            );
            assert!(
                (after.y - before.y - 40.0 / zoom).abs() < 0.5,
                "{before:?} -> {after:?}"
            );
            assert_eq!(
                er.selected,
                er.original_index(orders),
                "pressing a box selects it"
            );
            assert!(!er.is_dragging());
        });

        // Ctrl/Cmd + wheel zooms in about the pointer.
        let mut modifiers = Modifiers::default();
        if cfg!(target_os = "macos") {
            modifiers.platform = true;
        } else {
            modifiers.control = true;
        }
        cx.simulate_event(gpui::ScrollEvent {
            position: end,
            delta: ScrollDelta::Lines(gpui::point(0.0, 1.0)),
            modifiers,
            ..Default::default()
        });
        draw(&mut cx);
        let zoomed = cx.update(|_window, cx| app.read(cx).er_tab(query_id).unwrap().zoom);
        assert!(zoomed > zoom, "{zoom} -> {zoomed}");

        // A plain wheel pans.
        let offset = cx.update(|_window, cx| app.read(cx).er_tab(query_id).unwrap().offset);
        cx.simulate_event(gpui::ScrollEvent {
            position: end,
            delta: ScrollDelta::Pixels(gpui::point(px(0.0), px(-30.0))),
            ..Default::default()
        });
        draw(&mut cx);
        let panned = cx.update(|_window, cx| app.read(cx).er_tab(query_id).unwrap().offset);
        assert_eq!(panned.y, offset.y - 30.0);
        assert_eq!(panned.x, offset.x);

        // Closing the tab drops its picker input.
        app.update(&mut cx, |app, cx| {
            if let Some(er) = app.er_tab_mut(query_id) {
                er.picker_open = true;
            }
            cx.notify();
        });
        draw(&mut cx);
        app.update(&mut cx, |app, cx| {
            assert!(app.er_inputs.contains_key(&query_id));
            app.close_query(0, cx);
            assert!(!app.er_inputs.contains_key(&query_id));
        });
        let _ = std::fs::remove_dir_all(dir);
    }
}
