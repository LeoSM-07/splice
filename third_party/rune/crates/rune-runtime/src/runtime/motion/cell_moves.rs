//! Keyed moves in a virtual grid whose cells spring their frames (`El::reflow_motion`).
//!
//! Replacing a grid's keys (a sort, a filter) moves the cells that stay. A cell mounted before
//! and after springs as any reflowing element does, but a virtual grid mounts only its window, so
//! a move can show with either end unmounted:
//!
//! - a cell whose new place is outside the window but whose way there crosses the viewport, or
//!   that is still gliding, is mounted at that place, out of flow, until the glides settle
//!   ([`CellMoves::mount_gliding`]);
//! - a cell mounting whose old place wasn't mounted springs from where the last commit's grid had
//!   it ([`CellMoves::came_from`]).
//!
//! A cell whose way never crosses the viewport lands at once, as in a grid that mounts every cell
//! (`unseen_before_and_after`).
//! Scrolling, new heights and rows appended at the end move no key, so they start nothing.
use super::*;
use crate::el::virtual_list::{Places, RowKey, VirtualList};

#[derive(Default)]
#[doc(hidden)] pub struct CellMoves {
    /// By the list's path: each mounted grid with springing cells, as last committed.
    grids: HashMap<String, MovingGrid>,
}

/// Where a grid's last commit had its cells, and which are on their way to a new place.
struct MovingGrid {
    keys: std::collections::VecDeque<RowKey>,
    places: Places,
    keys_gen: u64,
    layout_gen: u64,
    cols: usize,
    /// Each grid row's top.
    tops: Vec<f32>,
    /// The first column's inset from the start edge, and the step to the next.
    columns: (f32, f32),
    /// The grid's and a cell's width when columns run from the right.
    rtl: Option<(f32, f32)>,
    /// Cells that changed place and have not all settled; they stay mounted meanwhile.
    gliding: Vec<RowKey>,
}

fn columns(v: &VirtualList) -> (f32, f32) {
    (v.pad_left, v.grid_cell_w + v.grid_col_gap)
}

/// Whether `v` lays cells out on one plain lattice: every cell's place follows from its index.
fn plain_grid(v: &VirtualList) -> bool {
    v.indexed && !v.horizontal && v.is_grid() && v.grid_cols > 0 && !v.is_col_windowed()
        && !v.has_grid_full_rows() && v.sticky_headers.is_none()
}

/// The start and top insets of cell `i`, for one mounted outside the window's flow.
#[doc(hidden)] pub fn cell_inset(v: &VirtualList, i: usize) -> [f32; 2] {
    let (first, step) = columns(v);
    [first + (i % v.grid_cols.max(1)) as f32 * step, v.pad_top + (v.item_offset(i) - v.layout_origin) as f32]
}

impl CellMoves {
    #[inline]
    #[doc(hidden)] pub fn tracks(&self, path: &str) -> bool {
        !self.grids.is_empty() && self.grids.contains_key(path)
    }

    /// Mounts cells that glide to a place outside the window `v` just picked. When this commit
    /// replaces the keys, those are the ones already gliding and the ones that cross `view`, the
    /// viewport's extent in the list (`None` when the commit moves nothing); until they settle,
    /// later commits keep the same ones.
    #[doc(hidden)] pub fn mount_gliding(&self, path: &str, v: &mut VirtualList, view: Option<[f64; 2]>) {
        if self.grids.is_empty() || !plain_grid(v) { return; }
        let Some(grid) = self.grids.get(path) else { return };
        let mut pins = v.pinned_headers.clone();
        let mut pin = |key: &RowKey| {
            if let Some(i) = v.index_of(key) && !v.is_mounted(i) && !pins.contains(i) { pins.insert_row(i); }
        };
        if grid.keys_gen == v.keys_gen {
            grid.gliding.iter().for_each(&mut pin);
        } else if let Some([start, end]) = view {
            grid.gliding.iter().for_each(&mut pin);
            for (i, key) in v.keys.iter().enumerate() {
                if v.range.contains(&i) { continue; }
                let Some(old) = grid.places.get(&grid.keys, key).and_then(|old| grid.tops.get(old / grid.cols)) else { continue };
                let (old, new) = (f64::from(*old), f64::from(cell_inset(v, i)[1]));
                if old.min(new) < end && old.max(new) + v.item_extent_f64(i) > start { pin(key); }
            }
        }
        if pins != v.pinned_headers { v.pinned_headers = pins; }
    }

    /// Where the last commit had cell `key` in the grid at `path`, when this commit replaces the
    /// grid's keys.
    #[doc(hidden)] pub fn came_from(&self, path: &str, v: &VirtualList, key: &str) -> Option<[f32; 2]> {
        let grid = self.grids.get(path).filter(|g| g.keys_gen != v.keys_gen)?;
        let i = grid.places.get(&grid.keys, key)?;
        let x = grid.columns.0 + (i % grid.cols) as f32 * grid.columns.1;
        let x = grid.rtl.map_or(x, |(width, cell)| width - x - cell);
        Some([x, *grid.tops.get(i / grid.cols)?])
    }

    /// Notes where this commit has every cell of the grids at `lists`, for the next one.
    #[doc(hidden)] pub fn record(&mut self, nodes: &[Node], geom: types::NodeGeom<'_>, lists: &[usize], virtuals: &HashMap<String, VirtualList>) {
        if !self.grids.is_empty() { self.grids.retain(|path, _| virtuals.contains_key(path)); }
        for &i in lists {
            let path = nodes[i].path.as_str();
            let Some(v) = virtuals.get(path) else { continue };
            let cell = nodes.get(i + 1).filter(|c| c.parent() == Some(i));
            // An emptied grid still moves its cells: they come back.
            if !plain_grid(v) || !cell.map_or_else(|| self.grids.contains_key(path), |c| c.vis.reflow_motion) {
                self.grids.remove(path);
                continue;
            }
            if !self.grids.contains_key(path) {
                self.grids.insert(path.to_owned(), MovingGrid {
                    keys: Default::default(), places: Places::default(), keys_gen: v.keys_gen.wrapping_sub(1), layout_gen: 0,
                    cols: 1, tops: Vec::new(), columns: (0.0, 0.0), rtl: None, gliding: Vec::new(),
                });
            }
            let grid = self.grids.get_mut(path).expect("inserted above");
            let rekeyed = grid.keys_gen != v.keys_gen;
            if rekeyed {
                let before = std::mem::take(&mut grid.gliding);
                grid.gliding.extend(v.mounted_indices().filter(|&c| {
                    let key = v.keys[c].as_str();
                    grid.places.get(&grid.keys, key).is_some_and(|old| old != c) || before.iter().any(|k| k.as_str() == key)
                }).map(|c| v.keys[c].clone()));
                grid.keys.clone_from(&v.keys);
                grid.places.clone_from(&v.places);
                grid.keys_gen = v.keys_gen;
            }
            if rekeyed || grid.layout_gen != v.layout_gen || grid.cols != v.grid_cols {
                grid.cols = v.grid_cols;
                grid.layout_gen = v.layout_gen;
                grid.tops.clear();
                grid.tops.extend((0..v.keys.len()).step_by(v.grid_cols).map(|first| cell_inset(v, first)[1]));
            }
            grid.columns = columns(v);
            grid.rtl = (nodes[i].flow() == crate::el::Flow::Rtl).then(|| (geom.w(&nodes[i]), v.grid_cell_w));
        }
    }
}

impl RuntimeCore {
    /// Where the last commit had node `i` of the commit's `nodes`, a virtual grid's cell this
    /// commit gives a new place ([`CellMoves::came_from`]).
    #[doc(hidden)] pub fn cell_came_from(&self, nodes: &[Node], i: usize) -> Option<[f32; 2]> {
        if self.motion.cell_moves.grids.is_empty() || !nodes[i].vis.reflow_motion { return None; }
        let path = nodes[nodes[i].parent()?].path.as_str();
        self.motion.cell_moves.came_from(path, self.commit.virtuals.get(path)?, nodes[i].key.as_deref()?)
    }

    /// Forgets a grid's glides once all have settled: whether that leaves cells mounted outside
    /// its window, for a commit to drop.
    #[doc(hidden)] pub fn release_settled_cells(&mut self) -> bool {
        let mut released = false;
        for (path, grid) in &mut self.motion.cell_moves.grids {
            if grid.gliding.is_empty() { continue; }
            let moving = grid.gliding.iter().any(|key| {
                self.tree.id_of_path(&node_path(path, Some(key), 0)).is_some_and(|id| self.scene.store().is_animating(id, prop::FRAME))
            });
            if !moving {
                grid.gliding.clear();
                released |= self.commit.virtuals.get(path).is_some_and(|v| !v.pinned_headers.is_empty());
            }
        }
        released
    }
}