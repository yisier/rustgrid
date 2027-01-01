//! Painting of the ER diagram tab: toolbar, table picker and the zoomable canvas.
//!
//! Boxes are ordinary absolutely positioned elements (so GPUI shapes their text), drawn only
//! while they intersect the viewport; relationship lines and their crow's-foot ends are painted
//! in one canvas underneath. All geometry comes from the tab's [`rustgrid_er::Scene`], scaled by
//! the zoom and shifted by the pan offset.

use gpui::{PathBuilder, PinchEvent, point};
use gpui_kit::component::button::{Button, ButtonVariants};
use rustgrid_er::{ColumnMarker, Glyph, Point as ErPoint, geometry::truncate};

use super::er_diagram::{ER_DETAIL_ZOOM, ErLoad};
use super::*;

const ER_TOOLBAR_HEIGHT: f32 = 34.0;
const ER_PICKER_WIDTH: f32 = 248.0;
const ER_PICKER_ROW_HEIGHT: f32 = 24.0;

/// How a line is stroked: declared identifying links solid, declared non-identifying ones
/// dashed, inferred ones dotted (as in Navicat/DBeaver, where virtual keys look distinct).
#[derive(Clone, Copy, PartialEq)]
enum ErDash {
    Solid,
    Dashed,
    Dotted,
}

/// A line or glyph to paint, in canvas-local screen pixels.
enum ErStroke {
    Line {
        points: Vec<ErPoint>,
        dash: ErDash,
        color: u32,
        width: f32,
    },
    Circle {
        center: ErPoint,
        radius: f32,
        color: u32,
        fill: u32,
        width: f32,
    },
}

fn local(bounds: &Bounds<Pixels>, p: ErPoint) -> Point<Pixels> {
    point(bounds.origin.x + px(p.x), bounds.origin.y + px(p.y))
}

fn paint_strokes(window: &mut Window, bounds: Bounds<Pixels>, strokes: &[ErStroke]) {
    for stroke in strokes {
        match stroke {
            ErStroke::Line {
                points,
                dash,
                color,
                width,
            } => {
                if points.len() < 2 {
                    continue;
                }
                let mut builder = PathBuilder::stroke(px(*width));
                match dash {
                    ErDash::Solid => {}
                    ErDash::Dashed => builder = builder.dash_array(&[px(5.0), px(3.0)]),
                    ErDash::Dotted => builder = builder.dash_array(&[px(2.0), px(3.0)]),
                }
                builder.move_to(local(&bounds, points[0]));
                for p in &points[1..] {
                    builder.line_to(local(&bounds, *p));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
            ErStroke::Circle {
                center,
                radius,
                color,
                fill,
                width,
            } => {
                let c = local(&bounds, *center);
                let r = px(*radius);
                let circle = |builder: &mut PathBuilder| {
                    builder.move_to(point(c.x + r, c.y));
                    builder.arc_to(point(r, r), px(0.0), false, true, point(c.x - r, c.y));
                    builder.arc_to(point(r, r), px(0.0), false, true, point(c.x + r, c.y));
                    builder.close();
                };
                let mut fill_builder = PathBuilder::fill();
                circle(&mut fill_builder);
                if let Ok(path) = fill_builder.build() {
                    window.paint_path(path, rgb(*fill));
                }
                let mut outline = PathBuilder::stroke(px(*width));
                circle(&mut outline);
                if let Ok(path) = outline.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
        }
    }
}

impl AppView {
    pub(super) fn render_er_view(
        &mut self,
        query_index: usize,
        _window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Some(query_id) = self.queries.get(query_index).map(|tab| tab.id) else {
            return div().into_any_element();
        };
        let theme = self.theme;
        // A pending fit runs as soon as the canvas size is known.
        if let Some(er) = self.er_tab_mut(query_id)
            && er.fit_pending
            && er.load == ErLoad::Ready
            && let Some(bounds) = er.canvas.get()
        {
            er.fit(bounds.size.width.as_f32(), bounds.size.height.as_f32());
        }
        enum Body {
            Message(String),
            Diagram { picker: bool },
        }
        let Some(er) = self.er_tab(query_id) else {
            return div().into_any_element();
        };
        let state = match &er.load {
            ErLoad::Loading => Body::Message(t!("er.loading").to_string()),
            ErLoad::Failed(error) => {
                Body::Message(t!("er.failed", error = error.clone()).to_string())
            }
            ErLoad::Ready if er.full().tables.is_empty() => {
                Body::Message(t!("er.empty").to_string())
            }
            ErLoad::Ready => Body::Diagram {
                picker: er.picker_open,
            },
        };

        let toolbar = self.render_er_toolbar(query_id, cx);
        let body: AnyElement = match state {
            Body::Message(text) => self.er_message(text, theme),
            Body::Diagram { picker } => {
                let canvas = self.render_er_canvas(query_id, cx);
                let mut row = div().flex().flex_row().flex_1().min_h_0().w_full();
                if picker {
                    row = row.child(self.render_er_picker(query_id, cx));
                }
                row.child(canvas).into_any_element()
            }
        };
        let status = self.render_er_status(query_id);

        div()
            .id(SharedString::from(format!("er-view-{query_id}")))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.editor_bg))
            .child(toolbar)
            .child(body)
            .child(status)
            .into_any_element()
    }

    fn er_message(&self, text: String, theme: Theme) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .text_color(rgb(theme.text_muted))
            .child(text)
            .into_any_element()
    }

    fn render_er_toolbar(&self, query_id: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let ready = self
            .er_tab(query_id)
            .is_some_and(|er| er.load == ErLoad::Ready && !er.full().tables.is_empty());
        let zoom = self.er_tab(query_id).map(|er| er.zoom).unwrap_or(1.0);
        let picker_open = self.er_tab(query_id).is_some_and(|er| er.picker_open);
        let inferred_shown = self.er_tab(query_id).is_some_and(|er| er.inferred_shown());
        let center = move |app: &AppView| -> (ErPoint, f32, f32) {
            let bounds = app.er_tab(query_id).and_then(|er| er.canvas.get());
            let (w, h) = bounds
                .map(|b| (b.size.width.as_f32(), b.size.height.as_f32()))
                .unwrap_or((800.0, 600.0));
            (ErPoint::new(w / 2.0, h / 2.0), w, h)
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .h(px(ER_TOOLBAR_HEIGHT))
            .px_2()
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.toolbar_bg))
            .child(ui::toolbar_item(
                "er-refresh",
                "icons/refresh.svg",
                t!("er.refresh").to_string(),
                true,
                theme,
                cx.listener(move |this, _event, _window, cx| this.load_er_diagram(query_id, cx)),
            ))
            .child(toolbar_separator(theme))
            .child(ui::toolbar_item(
                "er-tables",
                "icons/tables.svg",
                t!("er.tables").to_string(),
                ready,
                if picker_open {
                    Theme {
                        text: theme.brand,
                        ..theme
                    }
                } else {
                    theme
                },
                cx.listener(move |this, _event, _window, cx| {
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.picker_open = !er.picker_open;
                    }
                    cx.notify();
                }),
            ))
            .child(ui::toolbar_item(
                "er-auto-layout",
                "icons/auto_layout.svg",
                t!("er.auto_layout").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.auto_layout();
                    }
                    cx.notify();
                }),
            ))
            .child(ui::toolbar_item(
                "er-inferred",
                "icons/er_inferred.svg",
                t!("er.inferred").to_string(),
                ready,
                if inferred_shown {
                    Theme {
                        text: theme.brand,
                        ..theme
                    }
                } else {
                    theme
                },
                cx.listener(move |this, _event, _window, cx| {
                    if let Some(er) = this.er_tab_mut(query_id) {
                        let shown = er.inferred_shown();
                        er.set_inferred_shown(!shown);
                    }
                    cx.notify();
                }),
            ))
            .child(toolbar_separator(theme))
            .child(ui::toolbar_item(
                "er-zoom-out",
                "icons/zoom_out.svg",
                t!("er.zoom_out").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    let (anchor, _, _) = center(this);
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.zoom_steps(-1.0, anchor);
                    }
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .w(px(44.0))
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{:.0}%", zoom * 100.0)),
            )
            .child(ui::toolbar_item(
                "er-zoom-in",
                "icons/zoom_in.svg",
                t!("er.zoom_in").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    let (anchor, _, _) = center(this);
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.zoom_steps(1.0, anchor);
                    }
                    cx.notify();
                }),
            ))
            .child(ui::toolbar_item(
                "er-zoom-reset",
                "icons/search.svg",
                t!("er.zoom_reset").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    let (anchor, _, _) = center(this);
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.zoom_to(1.0, anchor);
                    }
                    cx.notify();
                }),
            ))
            .child(ui::toolbar_item(
                "er-fit",
                "icons/fit_view.svg",
                t!("er.fit").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    let (_, w, h) = center(this);
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.fit(w, h);
                    }
                    cx.notify();
                }),
            ))
            .child(toolbar_separator(theme))
            .child(ui::toolbar_item(
                "er-export-svg",
                "icons/export.svg",
                t!("er.export_svg").to_string(),
                ready,
                theme,
                cx.listener(move |this, _event, _window, cx| this.export_er_svg(query_id, cx)),
            ))
            .into_any_element()
    }

    fn render_er_status(&self, query_id: u64) -> impl IntoElement {
        let theme = self.theme;
        let (summary, notice) = match self.er_tab(query_id) {
            Some(er) if er.load == ErLoad::Ready => {
                let mut summary = t!(
                    "er.summary",
                    shown = er.shown_count(),
                    total = er.full().tables.len(),
                    relations = er.graph().relations.len()
                )
                .to_string();
                let (_, inferred) = er.relation_counts();
                if inferred > 0 {
                    summary.push_str(" (");
                    summary.push_str(&t!("er.inferred_summary", count = inferred));
                    summary.push(')');
                }
                if !er.full().unresolved.is_empty() {
                    summary.push_str("  ·  ");
                    summary.push_str(&t!("er.unresolved", count = er.full().unresolved.len()));
                }
                (summary, er.notice.clone())
            }
            _ => (String::new(), None),
        };
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .h(px(24.0))
            .px_3()
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.toolbar_bg))
            .text_size(px(11.5))
            .text_color(rgb(theme.text_muted))
            .child(div().flex_none().child(summary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(
                        notice.unwrap_or_else(|| t!("er.hint", modifier = modifier).to_string()),
                    ),
            )
    }

    /// The table picker: search, All/None/Add Related, and one check row per table.
    fn render_er_picker(&mut self, query_id: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let input = self.er_search_input(query_id, cx);
        let Some(er) = self.er_tab(query_id) else {
            return div().into_any_element();
        };
        let matches = er.picker_matches();
        let rows: Vec<(usize, String, bool, bool)> = matches
            .iter()
            .map(|&index| {
                (
                    index,
                    er.full().tables[index].qualified_name(),
                    er.is_kept(index),
                    er.selected == Some(index),
                )
            })
            .collect();
        let scroll = er.picker_scroll.clone();
        let weak = cx.weak_entity();
        let count = rows.len();
        let list = uniform_list(
            SharedString::from(format!("er-picker-{query_id}")),
            count,
            move |range, _window, _cx| {
                range
                    .filter_map(|row| rows.get(row).cloned())
                    .map(|(index, name, kept, selected)| {
                        let toggle_weak = weak.clone();
                        let reveal_weak = weak.clone();
                        div()
                            .id(SharedString::from(format!("er-pick-{query_id}-{index}")))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .h(px(ER_PICKER_ROW_HEIGHT))
                            .px_2()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(rgb(theme.tree_selected_bg)))
                            .hover(|row| row.bg(rgb(theme.tree_hover_bg)))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "er-pick-box-{query_id}-{index}"
                                    )))
                                    .child(checkbox_box(kept, theme))
                                    .on_click(move |_event, _window, cx| {
                                        let _ = toggle_weak.update(cx, |app, cx| {
                                            if let Some(er) = app.er_tab_mut(query_id) {
                                                er.set_kept(index, !kept);
                                            }
                                            cx.notify();
                                        });
                                        cx.stop_propagation();
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .text_color(rgb(if kept {
                                        theme.text
                                    } else {
                                        theme.text_muted
                                    }))
                                    .child(name),
                            )
                            .on_click(move |_event, _window, cx| {
                                // Clicking a name shows the table (if hidden) and centres it.
                                let _ = reveal_weak.update(cx, |app, cx| {
                                    if let Some(er) = app.er_tab_mut(query_id) {
                                        er.set_kept(index, true);
                                        let (w, h) = er
                                            .canvas
                                            .get()
                                            .map(|b| {
                                                (b.size.width.as_f32(), b.size.height.as_f32())
                                            })
                                            .unwrap_or((800.0, 600.0));
                                        er.reveal(index, w, h);
                                    }
                                    cx.notify();
                                });
                            })
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0();

        let small_button = |id: &'static str, label: String| {
            Button::new(id).label(label).ghost().compact().xsmall()
        };
        div()
            .flex()
            .flex_col()
            .w(px(ER_PICKER_WIDTH))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.sidebar_bg))
            .child(div().p_2().flex_none().child(input))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .flex_none()
                    .child(
                        small_button("er-pick-all", t!("er.picker.all").to_string()).on_click(
                            cx.listener(move |this, _event, _window, cx| {
                                if let Some(er) = this.er_tab_mut(query_id) {
                                    er.set_kept_matching(true);
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        small_button("er-pick-none", t!("er.picker.none").to_string()).on_click(
                            cx.listener(move |this, _event, _window, cx| {
                                if let Some(er) = this.er_tab_mut(query_id) {
                                    er.set_kept_matching(false);
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        small_button("er-pick-related", t!("er.picker.related").to_string())
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                if let Some(er) = this.er_tab_mut(query_id) {
                                    er.add_related();
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px_1()
                    .child(list),
            )
            .into_any_element()
    }

    fn er_search_input(&mut self, query_id: u64, cx: &mut Context<'_, Self>) -> Entity<TextInput> {
        if let Some(input) = self.er_inputs.get(&query_id) {
            return input.clone();
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let input = cx.new(|cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    placeholder: t!("er.picker.search").to_string().into(),
                    icon: Some("icons/search.svg"),
                    clearable: true,
                    ..TextInputOptions::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let text = text.to_string();
                let _ = weak.update(cx, |app, cx| {
                    if let Some(er) = app.er_tab_mut(query_id) {
                        er.picker_query = text;
                    }
                    cx.notify();
                });
            }))
        });
        self.er_inputs.insert(query_id, input.clone());
        input
    }

    /// The zoomable canvas: painted lines under positioned table boxes, plus pointer handling.
    fn render_er_canvas(&self, query_id: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(er) = self.er_tab(query_id) else {
            return div().into_any_element();
        };
        let bounds = er.canvas.get();
        let (width, height) = bounds
            .map(|b| (b.size.width.as_f32(), b.size.height.as_f32()))
            .unwrap_or((1_600.0, 1_000.0));
        let viewport = er.viewport(width, height).inflate(40.0);
        let scene = er.scene();
        let graph = er.graph();
        let zoom = er.zoom;
        let metrics = scene.metrics;

        // Lines and glyphs, culled to the viewport; highlighted ones are painted last (on top).
        let mut strokes: Vec<ErStroke> = Vec::new();
        let mut highlighted: Vec<ErStroke> = Vec::new();
        let line_width = (1.3 * zoom).clamp(0.8, 2.2);
        for edge_index in scene.visible_edges(&viewport) {
            let edge = &scene.edges[edge_index];
            let hot = er.relation_highlighted(edge_index) || er.hovered_edge == Some(edge_index);
            let color = if hot {
                theme.brand
            } else if edge.inferred {
                theme.sql_string
            } else {
                theme.text_muted
            };
            let width = if hot { line_width * 1.6 } else { line_width };
            let target = if hot { &mut highlighted } else { &mut strokes };
            target.push(ErStroke::Line {
                points: edge.points.iter().map(|&p| er.to_screen(p)).collect(),
                dash: if edge.inferred {
                    ErDash::Dotted
                } else if edge.dashed {
                    ErDash::Dashed
                } else {
                    ErDash::Solid
                },
                color,
                width,
            });
            for glyph in edge.parent_glyphs.iter().chain(&edge.child_glyphs) {
                match *glyph {
                    Glyph::Line(a, b) => target.push(ErStroke::Line {
                        points: vec![er.to_screen(a), er.to_screen(b)],
                        dash: ErDash::Solid,
                        color,
                        width,
                    }),
                    Glyph::Circle { center, radius } => target.push(ErStroke::Circle {
                        center: er.to_screen(center),
                        radius: radius * zoom,
                        color,
                        fill: theme.editor_bg,
                        width,
                    }),
                }
            }
        }
        strokes.extend(highlighted);

        let bounds_cell = er.canvas.clone();
        let lines = canvas(
            move |bounds, _window, _cx| bounds_cell.set(Some(bounds)),
            move |bounds, (), window, _cx| paint_strokes(window, bounds, &strokes),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let detailed = zoom >= ER_DETAIL_ZOOM;
        let mut boxes: Vec<AnyElement> = Vec::new();
        for index in scene.visible_tables(&viewport) {
            let table = &graph.tables[index];
            let layout = &scene.layouts[index];
            let rect = scene.rects[index];
            let origin = er.to_screen(rect.origin);
            let selected = er.selected.is_some() && er.original_index(index) == er.selected;
            let related = !selected && er.table_related_to_selection(index);
            let border = if selected {
                theme.brand
            } else if related {
                theme.primary
            } else {
                theme.border
            };
            let header_height = metrics.header_height * zoom;
            let row_height = metrics.row_height * zoom;
            let padding = metrics.padding * zoom;
            let font = (12.0 * zoom).max(1.0);
            let mut node = div()
                .absolute()
                .left(px(origin.x))
                .top(px(origin.y))
                .w(px(rect.size.width * zoom))
                .h(px(rect.size.height * zoom))
                .rounded(px(6.0 * zoom))
                .border(px(if selected { 2.0 } else { 1.0 }))
                .border_color(rgb(border))
                .bg(rgb(theme.editor_bg))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(header_height))
                        .flex_none()
                        .px(px(padding))
                        .bg(rgb(theme.header_bg))
                        .border_b_1()
                        .border_color(rgb(theme.border))
                        .text_size(px(font * 1.04))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.text))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(truncate(&table.name, layout.title_cells)),
                );
            if detailed {
                for column in table.columns.iter().take(layout.visible_rows) {
                    let (marker, marker_color) = match ColumnMarker::of(column) {
                        ColumnMarker::None => ("", theme.text_muted),
                        ColumnMarker::PrimaryKey => ("PK", theme.warning),
                        ColumnMarker::ForeignKey => ("FK", theme.primary),
                        ColumnMarker::PrimaryForeignKey => ("PF", theme.warning),
                    };
                    node = node.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .h(px(row_height))
                            .flex_none()
                            .px(px(padding))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_size(px(font))
                            .child(
                                div()
                                    .w(px(metrics.marker_width * zoom))
                                    .flex_none()
                                    .text_size(px(font * 0.72))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(marker_color))
                                    .child(marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_color(rgb(theme.text))
                                    .when(column.primary_key, |name| {
                                        name.font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .child(truncate(&column.name, layout.name_cells)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .pl(px(metrics.type_gap * zoom / 2.0))
                                    .text_color(rgb(theme.text_muted))
                                    .child(truncate(&column.data_type, layout.type_cells)),
                            ),
                    );
                }
                if layout.hidden_rows > 0 {
                    node = node.child(
                        div()
                            .h(px(row_height))
                            .flex_none()
                            .flex()
                            .items_center()
                            .pl(px(padding + metrics.marker_width * zoom))
                            .text_size(px(font))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("er.more_columns", count = layout.hidden_rows).to_string()),
                    );
                }
            }
            boxes.push(node.into_any_element());
        }

        let tooltip = er
            .hovered_edge
            .and_then(|edge| er.relation_label(edge))
            .map(|label| {
                div()
                    .absolute()
                    .left(px(8.0))
                    .bottom(px(8.0))
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .bg(rgb(theme.dialog_bg))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text))
                    .child(label)
            });

        let cursor = if er.is_panning() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::Arrow
        };
        let canvas_cell = er.canvas.clone();
        let to_local = move |position: Point<Pixels>| -> ErPoint {
            let origin = canvas_cell
                .get()
                .map(|bounds| bounds.origin)
                .unwrap_or_default();
            ErPoint::new(
                (position.x - origin.x).as_f32(),
                (position.y - origin.y).as_f32(),
            )
        };
        let down_local = to_local.clone();
        let move_local = to_local.clone();
        let wheel_local = to_local.clone();
        let pinch_local = to_local;

        div()
            .id(SharedString::from(format!("er-canvas-{query_id}")))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(rgb(theme.editor_bg))
            .cursor(cursor)
            .child(lines)
            .children(boxes)
            .children(tooltip)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let local = down_local(event.position);
                    if event.click_count >= 2
                        && let Some(er) = this.er_tab(query_id)
                        && let Some(index) = er.table_at(local)
                        && let Some(full) = er.original_index(index)
                    {
                        this.open_er_table(query_id, full, cx);
                        return;
                    }
                    if let Some(er) = this.er_tab_mut(query_id) {
                        er.pointer_down(local);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
                    let local = move_local(event.position);
                    let Some(er) = this.er_tab_mut(query_id) else {
                        return;
                    };
                    let changed =
                        if er.is_dragging() && event.pressed_button == Some(MouseButton::Left) {
                            er.pointer_drag(local)
                        } else if er.is_dragging() {
                            // The button came up outside the window.
                            er.pointer_up()
                        } else {
                            er.hover(local)
                        };
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _event: &MouseUpEvent, _window, cx| {
                    if let Some(er) = this.er_tab_mut(query_id)
                        && er.pointer_up()
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _event: &MouseUpEvent, _window, cx| {
                    if let Some(er) = this.er_tab_mut(query_id)
                        && er.pointer_up()
                    {
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _window, cx| {
                let zoom_gesture = event.modifiers.secondary(cx);
                let anchor = wheel_local(event.position);
                let Some(er) = this.er_tab_mut(query_id) else {
                    return;
                };
                if zoom_gesture {
                    let steps = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y,
                        ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / 60.0,
                    };
                    er.zoom_steps(steps, anchor);
                } else {
                    let delta = event.delta.pixel_delta(px(20.0));
                    er.pan_by(delta.x.as_f32(), delta.y.as_f32());
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_pinch(cx.listener(move |this, event: &PinchEvent, _window, cx| {
                let anchor = pinch_local(event.position);
                if let Some(er) = this.er_tab_mut(query_id) {
                    let zoom = er.zoom * (1.0 + event.delta);
                    er.zoom_to(zoom, anchor);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}
