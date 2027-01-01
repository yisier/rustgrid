//! Automatic layout of an ER diagram.
//!
//! The layout is a compact layered (Sugiyama-style) drawing per connected component, the way
//! DBeaver and Navicat arrange a schema:
//!
//! 1. Tables joined by foreign keys form connected components; tables without any relationship
//!    are collected into one tidy grid.
//! 2. In a component, every foreign key points from the referenced (parent) table to the
//!    referencing (child) one. Cycles are broken with a depth-first search, then each table gets
//!    a layer by longest path, so parents sit left of their children. Source tables are pulled
//!    right next to their nearest child to keep lines short.
//! 3. The tables of each layer are ordered by a few barycenter sweeps (fewer line crossings),
//!    very tall layers wrap into several columns, and each column is shifted vertically towards
//!    its neighbours.
//! 4. The component blocks are shelf-packed into a roughly square canvas.
//!
//! Every step is linear or `n log n` in tables plus relations, so a schema with thousands of
//! tables lays out in milliseconds. The result is deterministic for the same input.

use rustgrid_core::ErGraph;

use crate::geometry::{Point, Size};

/// Spacing used by [`auto_layout`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    /// Horizontal space between two layers.
    pub column_gap: f32,
    /// Vertical space between two tables of a layer.
    pub row_gap: f32,
    /// Space between two component blocks.
    pub block_gap: f32,
    /// Space around the whole drawing.
    pub margin: f32,
    /// Barycenter sweeps (down + up) used to reduce crossings.
    pub sweeps: usize,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            column_gap: 90.0,
            row_gap: 36.0,
            block_gap: 90.0,
            margin: 40.0,
            sweeps: 4,
        }
    }
}

/// The top-left corner of every table's box, indexed like `graph.tables`. `sizes` must hold
/// one size per table.
pub fn auto_layout(graph: &ErGraph, sizes: &[Size], options: &LayoutOptions) -> Vec<Point> {
    let count = graph.tables.len();
    assert_eq!(sizes.len(), count, "one size per table");
    let mut positions = vec![Point::default(); count];
    if count == 0 {
        return positions;
    }

    // Directed, de-duplicated edges parent -> child (self-references carry no layout meaning).
    let mut edges: Vec<(usize, usize)> = graph
        .relations
        .iter()
        .filter(|relation| !relation.is_self_reference())
        .map(|relation| (relation.parent, relation.child))
        .collect();
    edges.sort_unstable();
    edges.dedup();

    let mut union = UnionFind::new(count);
    for &(a, b) in &edges {
        union.join(a, b);
    }
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
    for node in 0..count {
        members[union.root(node)].push(node);
    }
    let mut component_edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); count];
    for &(a, b) in &edges {
        component_edges[union.root(a)].push((a, b));
    }

    let mut blocks: Vec<Block> = Vec::new();
    let mut singles: Vec<usize> = Vec::new();
    for root in 0..count {
        match members[root].len() {
            0 => {}
            1 => singles.push(members[root][0]),
            _ => blocks.push(layout_component(
                &members[root],
                &component_edges[root],
                sizes,
                options,
            )),
        }
    }
    // Biggest components first; ties keep schema order.
    blocks.sort_by(|a, b| {
        b.nodes
            .len()
            .cmp(&a.nodes.len())
            .then(a.nodes[0].0.cmp(&b.nodes[0].0))
    });
    if !singles.is_empty() {
        singles.sort_by(|&a, &b| {
            graph.tables[a]
                .name
                .to_lowercase()
                .cmp(&graph.tables[b].name.to_lowercase())
                .then(a.cmp(&b))
        });
        blocks.push(grid_block(&singles, sizes, options));
    }

    pack_blocks(&mut blocks, options);
    for block in &blocks {
        for &(node, point) in &block.nodes {
            positions[node] = Point::new(
                block.origin.x + point.x + options.margin,
                block.origin.y + point.y + options.margin,
            );
        }
    }
    positions
}

/// Place `new` tables (indexes into `sizes`) below everything in `placed`, in a grid, leaving
/// the placed tables where they are. Used when tables are added to a diagram the user already
/// arranged.
pub fn append_below(
    placed: &[(Point, Size)],
    new: &[usize],
    sizes: &[Size],
    options: &LayoutOptions,
) -> Vec<(usize, Point)> {
    if new.is_empty() {
        return Vec::new();
    }
    let left = placed
        .iter()
        .map(|(point, _)| point.x)
        .fold(f32::INFINITY, f32::min);
    let left = if left.is_finite() {
        left
    } else {
        options.margin
    };
    let bottom = placed
        .iter()
        .map(|(point, size)| point.y + size.height)
        .fold(f32::NEG_INFINITY, f32::max);
    let top = if bottom.is_finite() {
        bottom + options.block_gap
    } else {
        options.margin
    };
    let block = grid_block(new, sizes, options);
    block
        .nodes
        .into_iter()
        .map(|(node, point)| (node, Point::new(left + point.x, top + point.y)))
        .collect()
}

/// A laid-out group of tables with positions relative to its own top-left corner.
struct Block {
    nodes: Vec<(usize, Point)>,
    size: Size,
    origin: Point,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }

    fn root(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            self.parent[node] = self.parent[self.parent[node]];
            node = self.parent[node];
        }
        node
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if a != b {
            // Keep the smaller index as the root so components are keyed by their first table.
            let (low, high) = if a < b { (a, b) } else { (b, a) };
            self.parent[high] = low;
        }
    }
}

fn layout_component(
    nodes: &[usize],
    edges: &[(usize, usize)],
    sizes: &[Size],
    options: &LayoutOptions,
) -> Block {
    let count = nodes.len();
    let local = |node: usize| nodes.binary_search(&node).expect("node of the component");
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut in_degree = vec![0usize; count];
    for &(a, b) in edges {
        let (a, b) = (local(a), local(b));
        out[a].push(b);
        in_degree[b] += 1;
        neighbours[a].push(b);
        neighbours[b].push(a);
    }
    let size = |index: usize| sizes[nodes[index]];

    // Break cycles: drop the edges a depth-first search finds pointing back onto its stack.
    let dag = acyclic(&out, &in_degree);
    let order = topological(&dag);
    let mut rank = vec![0usize; count];
    for &node in &order {
        for &child in &dag[node] {
            rank[child] = rank[child].max(rank[node] + 1);
        }
    }
    // Pull a parent with no parent of its own right next to its nearest child.
    let mut has_parent = vec![false; count];
    for children in &dag {
        for &child in children {
            has_parent[child] = true;
        }
    }
    for &node in order.iter().rev() {
        if !has_parent[node]
            && let Some(nearest) = dag[node].iter().map(|&child| rank[child]).min()
        {
            rank[node] = nearest.saturating_sub(1);
        }
    }

    let layer_count = rank.iter().copied().max().unwrap_or(0) + 1;
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); layer_count];
    for &node in &order {
        layers[rank[node]].push(node);
    }
    order_layers(&mut layers, &rank, &neighbours, options.sweeps);

    // Wrap tall layers into several columns of at most `target` height.
    let area: f32 = (0..count)
        .map(|index| {
            let size = size(index);
            (size.width + options.column_gap) * (size.height + options.row_gap)
        })
        .sum();
    let tallest = (0..count)
        .map(|index| size(index).height)
        .fold(0.0f32, f32::max);
    let target = area.sqrt().max(tallest);
    let mut columns: Vec<Vec<usize>> = Vec::new();
    for layer in &layers {
        let mut column: Vec<usize> = Vec::new();
        let mut height = 0.0;
        for &node in layer {
            let extra = size(node).height
                + if column.is_empty() {
                    0.0
                } else {
                    options.row_gap
                };
            if !column.is_empty() && height + extra > target * 1.25 {
                columns.push(std::mem::take(&mut column));
                height = 0.0;
            }
            height += if column.is_empty() {
                size(node).height
            } else {
                extra
            };
            column.push(node);
        }
        if !column.is_empty() {
            columns.push(column);
        }
    }

    let mut x = vec![0.0f32; count];
    let mut y = vec![0.0f32; count];
    let mut column_of = vec![0usize; count];
    let mut cursor = 0.0;
    for (index, column) in columns.iter().enumerate() {
        let width = column
            .iter()
            .map(|&node| size(node).width)
            .fold(0.0f32, f32::max);
        let mut top = 0.0;
        for &node in column {
            x[node] = cursor;
            y[node] = top;
            top += size(node).height + options.row_gap;
            column_of[node] = index;
        }
        cursor += width + options.column_gap;
    }

    // Shift each column towards its already placed neighbours: left to right, then back.
    let column_indexes: Vec<usize> = (0..columns.len()).collect();
    for pass in 0..2 {
        let sequence: Box<dyn Iterator<Item = &usize>> = if pass == 0 {
            Box::new(column_indexes.iter().skip(1))
        } else {
            Box::new(column_indexes.iter().rev().skip(1))
        };
        for &index in sequence {
            let column = &columns[index];
            let desired: Vec<Option<f32>> = column
                .iter()
                .map(|&node| {
                    let (sum, n) = neighbours[node]
                        .iter()
                        .filter(|&&other| {
                            if pass == 0 {
                                column_of[other] < index
                            } else {
                                column_of[other] > index
                            }
                        })
                        .fold((0.0f32, 0usize), |(sum, n), &other| {
                            (sum + y[other] + size(other).height / 2.0, n + 1)
                        });
                    (n > 0).then(|| sum / n as f32 - size(node).height / 2.0)
                })
                .collect();
            place_column(column, &desired, &mut y, &size, options.row_gap);
        }
    }

    // Normalise to the block's own origin.
    let min_y = (0..count).map(|node| y[node]).fold(f32::INFINITY, f32::min);
    let mut width = 0.0f32;
    let mut height = 0.0f32;
    let placed: Vec<(usize, Point)> = (0..count)
        .map(|node| {
            let point = Point::new(x[node], y[node] - min_y);
            width = width.max(point.x + size(node).width);
            height = height.max(point.y + size(node).height);
            (nodes[node], point)
        })
        .collect();
    let mut placed = placed;
    placed.sort_by_key(|(node, _)| *node);
    Block {
        nodes: placed,
        size: Size::new(width, height),
        origin: Point::default(),
    }
}

/// Keep `column`'s order and spacing, moving its tables as close to their `desired` tops as
/// possible: a forward pass that never overlaps, then one shift of the whole column by the mean
/// remaining error.
fn place_column(
    column: &[usize],
    desired: &[Option<f32>],
    y: &mut [f32],
    size: &dyn Fn(usize) -> Size,
    gap: f32,
) {
    if desired.iter().all(Option::is_none) {
        return;
    }
    let mut previous_bottom = f32::NEG_INFINITY;
    for (slot, &node) in column.iter().enumerate() {
        let want = desired[slot].unwrap_or(y[node]);
        let top = if previous_bottom.is_finite() {
            want.max(previous_bottom + gap)
        } else {
            want
        };
        y[node] = top;
        previous_bottom = top + size(node).height;
    }
    let (error, n) = column
        .iter()
        .zip(desired)
        .filter_map(|(&node, want)| want.map(|want| want - y[node]))
        .fold((0.0f32, 0usize), |(sum, n), error| (sum + error, n + 1));
    if n > 0 {
        let shift = error / n as f32;
        for &node in column {
            y[node] += shift;
        }
    }
}

/// The edges of `out` without the ones that close a cycle.
fn acyclic(out: &[Vec<usize>], in_degree: &[usize]) -> Vec<Vec<usize>> {
    let count = out.len();
    let mut state = vec![0u8; count]; // 0 new, 1 on stack, 2 done
    let mut dag: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut roots: Vec<usize> = (0..count).filter(|&n| in_degree[n] == 0).collect();
    roots.extend((0..count).filter(|&n| in_degree[n] != 0));
    for root in roots {
        if state[root] != 0 {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
        state[root] = 1;
        while let Some(top) = stack.last_mut() {
            let (node, slot) = *top;
            if let Some(&child) = out[node].get(slot) {
                top.1 += 1;
                match state[child] {
                    1 => {} // back edge: drop it
                    0 => {
                        dag[node].push(child);
                        state[child] = 1;
                        stack.push((child, 0));
                    }
                    _ => dag[node].push(child),
                }
            } else {
                state[node] = 2;
                stack.pop();
            }
        }
    }
    dag
}

/// Kahn's order of an acyclic graph, ties broken by index.
fn topological(dag: &[Vec<usize>]) -> Vec<usize> {
    let count = dag.len();
    let mut in_degree = vec![0usize; count];
    for children in dag {
        for &child in children {
            in_degree[child] += 1;
        }
    }
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = (0..count)
        .filter(|&n| in_degree[n] == 0)
        .map(std::cmp::Reverse)
        .collect();
    let mut order = Vec::with_capacity(count);
    while let Some(std::cmp::Reverse(node)) = ready.pop() {
        order.push(node);
        for &child in &dag[node] {
            in_degree[child] -= 1;
            if in_degree[child] == 0 {
                ready.push(std::cmp::Reverse(child));
            }
        }
    }
    debug_assert_eq!(order.len(), count, "graph must be acyclic");
    order
}

/// Reorder each layer by the mean relative position of its neighbours in the layers already
/// swept (down, then up), `sweeps` times.
fn order_layers(
    layers: &mut [Vec<usize>],
    rank: &[usize],
    neighbours: &[Vec<usize>],
    sweeps: usize,
) {
    let mut position = vec![0.0f32; rank.len()];
    let refresh = |layer: &[usize], position: &mut [f32]| {
        let len = layer.len().max(1) as f32;
        for (slot, &node) in layer.iter().enumerate() {
            position[node] = (slot as f32 + 0.5) / len;
        }
    };
    for layer in layers.iter() {
        refresh(layer, &mut position);
    }
    let count = layers.len();
    for _ in 0..sweeps {
        for downward in [true, false] {
            let sequence: Vec<usize> = if downward {
                (1..count).collect()
            } else {
                (0..count.saturating_sub(1)).rev().collect()
            };
            for index in sequence {
                let keys: Vec<(f32, usize)> = layers[index]
                    .iter()
                    .map(|&node| {
                        let (sum, n) = neighbours[node]
                            .iter()
                            .filter(|&&other| {
                                if downward {
                                    rank[other] < index
                                } else {
                                    rank[other] > index
                                }
                            })
                            .fold((0.0f32, 0usize), |(sum, n), &other| {
                                (sum + position[other], n + 1)
                            });
                        let key = if n > 0 {
                            sum / n as f32
                        } else {
                            position[node]
                        };
                        (key, node)
                    })
                    .collect();
                let mut keyed = keys;
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
                layers[index] = keyed.into_iter().map(|(_, node)| node).collect();
                refresh(&layers[index], &mut position);
            }
        }
    }
}

/// Lay `nodes` out as a grid, row by row, about as wide as tall.
fn grid_block(nodes: &[usize], sizes: &[Size], options: &LayoutOptions) -> Block {
    let count = nodes.len();
    let mean_width = nodes.iter().map(|&n| sizes[n].width).sum::<f32>() / count as f32;
    let mean_height = nodes.iter().map(|&n| sizes[n].height).sum::<f32>() / count as f32;
    // Columns so the grid's width and height come out roughly equal.
    let ratio = (mean_height + options.row_gap) / (mean_width + options.column_gap / 2.0);
    let per_row = ((count as f32 * ratio).sqrt().round() as usize).clamp(1, count);
    let gap_x = options.column_gap / 2.0;
    let rows = count.div_ceil(per_row);
    let mut column_widths = vec![0.0f32; per_row];
    let mut row_heights = vec![0.0f32; rows];
    for (slot, &node) in nodes.iter().enumerate() {
        column_widths[slot % per_row] = column_widths[slot % per_row].max(sizes[node].width);
        row_heights[slot / per_row] = row_heights[slot / per_row].max(sizes[node].height);
    }
    let mut column_x = Vec::with_capacity(per_row);
    let mut cursor = 0.0;
    for width in &column_widths {
        column_x.push(cursor);
        cursor += width + gap_x;
    }
    let mut row_y = Vec::with_capacity(rows);
    let mut top = 0.0;
    for height in &row_heights {
        row_y.push(top);
        top += height + options.row_gap;
    }
    let placed = nodes
        .iter()
        .enumerate()
        .map(|(slot, &node)| {
            (
                node,
                Point::new(column_x[slot % per_row], row_y[slot / per_row]),
            )
        })
        .collect();
    Block {
        nodes: placed,
        size: Size::new((cursor - gap_x).max(0.0), (top - options.row_gap).max(0.0)),
        origin: Point::default(),
    }
}

/// Shelf-pack the blocks (in their order) into rows no wider than a roughly square canvas.
fn pack_blocks(blocks: &mut [Block], options: &LayoutOptions) {
    let area: f32 = blocks
        .iter()
        .map(|block| {
            (block.size.width + options.block_gap) * (block.size.height + options.block_gap)
        })
        .sum();
    let widest = blocks
        .iter()
        .map(|block| block.size.width)
        .fold(0.0f32, f32::max);
    let max_width = (area.sqrt() * 1.4).max(widest);
    let mut x = 0.0;
    let mut y = 0.0;
    let mut shelf = 0.0f32;
    for block in blocks.iter_mut() {
        if x > 0.0 && x + block.size.width > max_width {
            x = 0.0;
            y += shelf + options.block_gap;
            shelf = 0.0;
        }
        block.origin = Point::new(x, y);
        x += block.size.width + options.block_gap;
        shelf = shelf.max(block.size.height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{BoxMetrics, Rect};
    use rustgrid_core::{ErColumn, ErForeignKey, ErModel, ErTable};

    fn model(tables: usize, keys: &[(usize, usize)]) -> ErGraph {
        let mut model = ErModel::default();
        for index in 0..tables {
            let mut table = ErTable::new("", format!("t{index:04}"));
            table.columns = vec![ErColumn::new("id", "int"), ErColumn::new("ref_id", "int")];
            table.columns[0].primary_key = true;
            for _ in 0..(index % 7) {
                table.columns.push(ErColumn::new("payload", "varchar(64)"));
            }
            model.tables.push(table);
        }
        for &(child, parent) in keys {
            model.foreign_keys.push(ErForeignKey {
                name: format!("fk{child}_{parent}"),
                table: format!("t{child:04}"),
                columns: vec!["ref_id".into()],
                referenced_table: format!("t{parent:04}"),
                referenced_columns: vec!["id".into()],
                ..ErForeignKey::default()
            });
        }
        ErGraph::build(model)
    }

    fn sizes(graph: &ErGraph) -> Vec<Size> {
        let metrics = BoxMetrics::default();
        graph
            .tables
            .iter()
            .map(|table| metrics.measure(table).size)
            .collect()
    }

    fn rects(positions: &[Point], sizes: &[Size]) -> Vec<Rect> {
        positions
            .iter()
            .zip(sizes)
            .map(|(p, s)| Rect::new(p.x, p.y, s.width, s.height))
            .collect()
    }

    fn assert_no_overlap(rects: &[Rect]) {
        // Sweep by x so the check stays fast on big inputs.
        let mut order: Vec<usize> = (0..rects.len()).collect();
        order.sort_by(|&a, &b| rects[a].left().total_cmp(&rects[b].left()));
        for (i, &a) in order.iter().enumerate() {
            for &b in &order[i + 1..] {
                if rects[b].left() >= rects[a].right() {
                    break;
                }
                assert!(
                    !rects[a].intersects(&rects[b]),
                    "tables {a} and {b} overlap: {:?} {:?}",
                    rects[a],
                    rects[b]
                );
            }
        }
    }

    /// A tiny deterministic generator for random graphs.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % bound
        }
    }

    fn random_keys(tables: usize, keys: usize, seed: u64) -> Vec<(usize, usize)> {
        let mut rng = Lcg(seed);
        (0..keys)
            .map(|_| (rng.next(tables), rng.next(tables)))
            .collect()
    }

    #[test]
    fn empty_graph_has_no_positions() {
        let graph = ErGraph::default();
        assert!(auto_layout(&graph, &[], &LayoutOptions::default()).is_empty());
    }

    #[test]
    fn parents_sit_left_of_their_children() {
        // 0 <- 1 <- 2, 0 <- 3
        let graph = model(4, &[(1, 0), (2, 1), (3, 0)]);
        let sizes = sizes(&graph);
        let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
        let rects = rects(&positions, &sizes);
        assert_no_overlap(&rects);
        assert!(rects[0].right() < rects[1].left());
        assert!(rects[1].right() < rects[2].left());
        assert!(rects[0].right() < rects[3].left());
    }

    #[test]
    fn source_parent_is_pulled_next_to_its_child() {
        // Chain 0 <- 1 <- 2 <- 3 plus a lookup table 4 referenced only by 3.
        let graph = model(5, &[(1, 0), (2, 1), (3, 2), (3, 4)]);
        let sizes = sizes(&graph);
        let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
        // Table 4 shares the layer of table 2 (right before 3), not the first layer.
        assert_eq!(positions[4].x, positions[2].x);
        assert!(positions[4].x > positions[0].x);
    }

    #[test]
    fn cycles_and_self_references_still_lay_out() {
        let graph = model(4, &[(0, 1), (1, 2), (2, 0), (3, 3), (3, 0)]);
        let sizes = sizes(&graph);
        let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
        assert_no_overlap(&rects(&positions, &sizes));
        assert!(positions.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    }

    #[test]
    fn unrelated_tables_form_a_grid_after_components() {
        let graph = model(12, &[(1, 0)]);
        let sizes = sizes(&graph);
        let options = LayoutOptions::default();
        let positions = auto_layout(&graph, &sizes, &options);
        let rects = rects(&positions, &sizes);
        assert_no_overlap(&rects);
        // The component is placed first, at the margin; the parent is centred on its child.
        assert_eq!(positions[0].x, options.margin);
        assert_eq!(positions[0].y.min(positions[1].y), options.margin);
        let centre = |i: usize| positions[i].y + sizes[i].height / 2.0;
        assert!((centre(0) - centre(1)).abs() < 0.5);
        // Ten singles spread over more than one row and more than one column.
        let singles: Vec<&Point> = positions[2..].iter().collect();
        let distinct_x = {
            let mut xs: Vec<i64> = singles.iter().map(|p| p.x as i64).collect();
            xs.sort();
            xs.dedup();
            xs.len()
        };
        let distinct_y = {
            let mut ys: Vec<i64> = singles.iter().map(|p| p.y as i64).collect();
            ys.sort();
            ys.dedup();
            ys.len()
        };
        assert!(
            distinct_x > 1 && distinct_y > 1,
            "{distinct_x} x {distinct_y}"
        );
    }

    #[test]
    fn everything_starts_at_the_margin() {
        let graph = model(30, &random_keys(30, 40, 7));
        let sizes = sizes(&graph);
        let options = LayoutOptions::default();
        let positions = auto_layout(&graph, &sizes, &options);
        let min_x = positions.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let min_y = positions.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        assert_eq!(min_x, options.margin);
        assert_eq!(min_y, options.margin);
    }

    #[test]
    fn random_graphs_never_overlap() {
        for seed in 0..40 {
            let tables = 5 + (seed as usize * 13) % 90;
            let keys = random_keys(tables, tables + seed as usize % 30, seed);
            let graph = model(tables, &keys);
            let sizes = sizes(&graph);
            let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
            assert_no_overlap(&rects(&positions, &sizes));
        }
    }

    #[test]
    fn layout_is_deterministic() {
        let graph = model(60, &random_keys(60, 80, 42));
        let sizes = sizes(&graph);
        let a = auto_layout(&graph, &sizes, &LayoutOptions::default());
        let b = auto_layout(&graph, &sizes, &LayoutOptions::default());
        assert_eq!(a, b);
    }

    #[test]
    fn hub_layers_wrap_into_columns() {
        // One parent with 120 children: the children wrap into several columns instead of one
        // column thousands of pixels tall.
        let keys: Vec<(usize, usize)> = (1..121).map(|child| (child, 0)).collect();
        let graph = model(121, &keys);
        let sizes = sizes(&graph);
        let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
        let rects = rects(&positions, &sizes);
        assert_no_overlap(&rects);
        let mut xs: Vec<i64> = positions[1..].iter().map(|p| p.x as i64).collect();
        xs.sort();
        xs.dedup();
        assert!(xs.len() > 2, "children use {} column(s)", xs.len());
        let all = crate::geometry::bounds(&rects).unwrap();
        let aspect = all.size.width / all.size.height;
        assert!((0.2..5.0).contains(&aspect), "aspect {aspect}");
    }

    #[test]
    fn large_schema_lays_out_quickly() {
        let tables = 1_500;
        let graph = model(tables, &random_keys(tables, 2_000, 3));
        let sizes = sizes(&graph);
        let start = std::time::Instant::now();
        let positions = auto_layout(&graph, &sizes, &LayoutOptions::default());
        let elapsed = start.elapsed();
        assert_no_overlap(&rects(&positions, &sizes));
        // Generous for unoptimised debug builds on slow CI machines.
        assert!(elapsed < std::time::Duration::from_secs(3), "{elapsed:?}");
    }

    #[test]
    fn appended_tables_go_below_the_arrangement() {
        let sizes = vec![Size::new(100.0, 50.0); 4];
        let placed = vec![
            (Point::new(40.0, 40.0), sizes[0]),
            (Point::new(300.0, 200.0), sizes[1]),
        ];
        let options = LayoutOptions::default();
        let added = append_below(&placed, &[2, 3], &sizes, &options);
        assert_eq!(added.len(), 2);
        for (_, point) in &added {
            assert!(point.y >= 250.0 + options.block_gap);
            assert!(point.x >= 40.0);
        }
        let fresh = append_below(&[], &[0], &sizes, &options);
        assert_eq!(fresh, vec![(0, Point::new(options.margin, options.margin))]);
        assert!(append_below(&placed, &[], &sizes, &options).is_empty());
    }
}
