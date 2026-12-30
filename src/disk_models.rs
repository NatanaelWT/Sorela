// Lazy virtual Slint models for Ruang Disk so Tree, File View, and File Types
// can hold hundreds of thousands of rows while formatting only the ~30 visible rows.
use crate::{
    DiskExtRow, DiskFileRow, DiskTreeRow,
    disk::{self, DiskViewOptions, ExtStat, ScanResult, VisibleTreeEntry},
};
use slint::{Color, Model, ModelNotify, ModelTracker};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[inline]
fn to_color((r, g, b): (u8, u8, u8)) -> Color {
    Color::from_rgb_u8(r, g, b)
}

#[derive(Default)]
pub struct DiskModelState {
    pub scan: Option<ScanResult>,
    pub tree_entries: Vec<VisibleTreeEntry>,
    pub file_indices: Vec<u32>,
    pub ext_rows: Vec<ExtStat>,
    pub expanded: HashSet<usize>,
    pub dup_map: HashMap<u32, (u32, u64)>,
    pub opts: DiskViewOptions,
}

#[derive(Clone)]
pub struct DiskTreeModel {
    pub state: Rc<RefCell<DiskModelState>>,
    notify: Rc<ModelNotify>,
}
impl DiskTreeModel {
    pub fn new(state: Rc<RefCell<DiskModelState>>) -> Self {
        Self {
            state,
            notify: Rc::new(ModelNotify::default()),
        }
    }
    pub fn reset(&self) {
        self.notify.reset();
    }
}
impl Model for DiskTreeModel {
    type Data = DiskTreeRow;
    fn row_count(&self) -> usize {
        self.state.borrow().tree_entries.len()
    }
    fn row_data(&self, row: usize) -> Option<DiskTreeRow> {
        let st = self.state.borrow();
        let entry = st.tree_entries.get(row)?;
        let res = st.scan.as_ref()?;
        let idx = entry.node_idx as usize;
        if !res.is_valid(idx) {
            return None;
        }
        let n = res.nodes[idx];
        let name = res.node_name(idx);
        let alloc = res.node_alloc(idx);
        let parent_m = if st.opts.use_allocated {
            entry.parent_alloc
        } else {
            entry.parent_size
        };
        let self_m = if st.opts.use_allocated { alloc } else { n.size };
        let pct = if parent_m > 0 {
            (self_m as f64 / parent_m as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let color_rgb = if n.is_dir() {
            if st.opts.classic_theme {
                (212, 168, 72)
            } else {
                (97, 187, 167)
            }
        } else {
            disk::ext_color_from_name(name, st.opts.palette)
        };
        let path = res.node_path(idx);
        let items = n.files as u64 + n.folders as u64;
        Some(DiskTreeRow {
            node_idx: idx as i32,
            depth: entry.depth as i32,
            name: name.into(),
            path: path.into(),
            size_label: disk::format_size_unit(n.size, st.opts.unit, st.opts.decimals).into(),
            alloc_label: disk::format_size_unit(alloc, st.opts.unit, st.opts.decimals).into(),
            pct,
            pct_label: format!("{:.1}%", pct * 100.0).into(),
            items_label: if n.is_dir() {
                disk::format_count(items).into()
            } else {
                "1".into()
            },
            files_label: if n.is_dir() {
                disk::format_count(n.files as u64).into()
            } else {
                "1".into()
            },
            folders_label: if n.is_dir() {
                disk::format_count(n.folders as u64).into()
            } else {
                "-".into()
            },
            modified: disk::format_unix_date(res.node_mod(idx, st.opts.max_modified_date) as i64)
                .into(),
            attrs: disk::format_attrs(res.node_attrs(idx)).into(),
            is_dir: n.is_dir(),
            expanded: st.expanded.contains(&idx),
            has_children: n.is_dir() && res.has_live_children(idx),
            accent: to_color(color_rgb),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        self.notify.as_ref()
    }
}

#[derive(Clone)]
pub struct DiskFileModel {
    pub state: Rc<RefCell<DiskModelState>>,
    notify: Rc<ModelNotify>,
}
impl DiskFileModel {
    pub fn new(state: Rc<RefCell<DiskModelState>>) -> Self {
        Self {
            state,
            notify: Rc::new(ModelNotify::default()),
        }
    }
    pub fn reset(&self) {
        self.notify.reset();
    }
}
impl Model for DiskFileModel {
    type Data = DiskFileRow;
    fn row_count(&self) -> usize {
        self.state.borrow().file_indices.len()
    }
    fn row_data(&self, row: usize) -> Option<DiskFileRow> {
        let st = self.state.borrow();
        let idx = *st.file_indices.get(row)? as usize;
        let res = st.scan.as_ref()?;
        if !res.is_valid(idx) {
            return None;
        }
        let n = res.nodes[idx];
        let name = res.node_name(idx);
        let path = res.node_path(idx);
        let ext = disk::ext_of_name(name);
        let alloc = res.node_alloc(idx);
        let base = if st.opts.use_allocated {
            res.root_allocated.max(1)
        } else {
            res.root_size.max(1)
        };
        let self_m = if st.opts.use_allocated { alloc } else { n.size };
        let pct = (self_m as f64 / base as f64).clamp(0.0, 1.0) as f32;
        Some(DiskFileRow {
            node_idx: idx as i32,
            name: name.into(),
            dir_path: disk::dir_of_path(&path).into(),
            path: path.into(),
            ext: if n.is_dir() {
                "<Folder>".into()
            } else if ext.is_empty() {
                "-".into()
            } else {
                ext.clone().into()
            },
            size_label: disk::format_size_unit(n.size, st.opts.unit, st.opts.decimals).into(),
            alloc_label: disk::format_size_unit(alloc, st.opts.unit, st.opts.decimals).into(),
            pct,
            pct_label: format!("{:.1}%", pct * 100.0).into(),
            modified: disk::format_unix_date(res.node_mod(idx, st.opts.max_modified_date) as i64)
                .into(),
            attrs: disk::format_attrs(res.node_attrs(idx)).into(),
            dup_count: st
                .dup_map
                .get(&(idx as u32))
                .map(|&(c, _)| disk::format_count(c as u64))
                .unwrap_or_else(|| "-".into())
                .into(),
            dup_size: st
                .dup_map
                .get(&(idx as u32))
                .map(|&(_, s)| disk::format_size_unit(s, st.opts.unit, st.opts.decimals))
                .unwrap_or_else(|| "-".into())
                .into(),
            is_dir: n.is_dir(),
            accent: to_color(if n.is_dir() {
                (97, 187, 167)
            } else {
                disk::ext_color_with_palette(&ext, st.opts.palette)
            }),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        self.notify.as_ref()
    }
}

#[derive(Clone)]
pub struct DiskExtModel {
    pub state: Rc<RefCell<DiskModelState>>,
    notify: Rc<ModelNotify>,
}
impl DiskExtModel {
    pub fn new(state: Rc<RefCell<DiskModelState>>) -> Self {
        Self {
            state,
            notify: Rc::new(ModelNotify::default()),
        }
    }
    pub fn reset(&self) {
        self.notify.reset();
    }
}
impl Model for DiskExtModel {
    type Data = DiskExtRow;
    fn row_count(&self) -> usize {
        self.state.borrow().ext_rows.len()
    }
    fn row_data(&self, row: usize) -> Option<DiskExtRow> {
        let st = self.state.borrow();
        let ex = st.ext_rows.get(row)?;
        Some(DiskExtRow {
            ext: ex.ext.as_str().into(),
            category: ex.category.into(),
            size_label: disk::format_size_unit(ex.size, st.opts.unit, st.opts.decimals).into(),
            alloc_label: disk::format_size_unit(ex.allocated, st.opts.unit, st.opts.decimals).into(),
            count_label: disk::format_count(ex.count).into(),
            pct: ex.pct,
            pct_label: format!("{:.1}%", ex.pct * 100.0).into(),
            accent: to_color(ex.color_rgb),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        self.notify.as_ref()
    }
}
