use serde::{Deserialize, Serialize};

use crate::index::{AssetIndex, FileEntry};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexDiff {
    pub added: Vec<FileEntry>,
    pub removed: Vec<FileEntry>,
    /// (old, new) — same path, different size.
    pub changed: Vec<(FileEntry, FileEntry)>,
    pub shaders_added: Vec<String>,
    pub shaders_removed: Vec<String>,
}

impl IndexDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// Compare two indexes by path and size. Both `files` lists are sorted by path.
pub fn diff(old: &AssetIndex, new: &AssetIndex) -> IndexDiff {
    let mut d = IndexDiff::default();
    let (a, b) = (&old.files, &new.files);
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) if x.path == y.path => {
                if x.size != y.size {
                    d.changed.push((x.clone(), y.clone()));
                }
                i += 1;
                j += 1;
            }
            (Some(x), Some(y)) if x.path < y.path => {
                d.removed.push(x.clone());
                i += 1;
            }
            (Some(_), Some(y)) => {
                d.added.push(y.clone());
                j += 1;
            }
            (Some(x), None) => {
                d.removed.push(x.clone());
                i += 1;
            }
            (None, Some(y)) => {
                d.added.push(y.clone());
                j += 1;
            }
            (None, None) => break,
        }
    }
    let old_names: std::collections::BTreeSet<_> = old.shaders.iter().map(|s| s.name.clone()).collect();
    let new_names: std::collections::BTreeSet<_> = new.shaders.iter().map(|s| s.name.clone()).collect();
    d.shaders_added = new_names.difference(&old_names).cloned().collect();
    d.shaders_removed = old_names.difference(&new_names).cloned().collect();
    d
}
