//! Shared depth-first listing for the file and propagation views.

use std::collections::{HashMap, HashSet};

use crate::files::path_order;

/// One row of the directory tree. The index refers to the original input slice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListTreeItem {
    pub path: String,
    pub is_directory: bool,
    pub depth: usize,
    pub is_last: bool,
    pub parent_prefix: String,
    pub index: Option<usize>,
}

impl ListTreeItem {
    /// Last path component, as displayed in a file row.
    pub fn basename(&self) -> &str {
        basename(&self.path)
    }

    /// Escape terminal controls in untrusted paths without changing file identity.
    pub fn display_name(&self) -> String {
        crate::ui::safe_text(self.basename())
    }

    /// Tree connectors including spaces, without terminal styling.
    pub fn prefix(&self) -> String {
        let mut prefix = self.parent_prefix.clone();
        if self.depth > 0 {
            prefix.push_str(if self.is_last { "└─ " } else { "├─ " });
        }
        prefix
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
}

/// Group paths by directory, ordering folders before files and siblings by name.
///
/// A virtual root keeps actual empty path components distinct from the root.
/// Use an explicit stack since a relay can return arbitrarily nested paths.
pub fn list_tree(paths: &[String]) -> Vec<ListTreeItem> {
    build_tree(paths, Order::FoldersFirst)
}

/// The interactive browser sorts files and folders together by UTF-16 code
/// unit. In case of conflicting paths, the first file hides its descendants.
pub fn browse_tree(paths: &[String]) -> Vec<ListTreeItem> {
    build_tree(paths, Order::Browse)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    FoldersFirst,
    Browse,
}

fn build_tree(paths: &[String], order: Order) -> Vec<ListTreeItem> {
    let mut files = HashMap::with_capacity(paths.len());
    let mut children = HashMap::<Option<&str>, Vec<&str>>::new();
    let mut seen = HashSet::new();
    for (index, path) in paths.iter().enumerate() {
        let mut path = path.strip_prefix('/').unwrap_or(path);
        match order {
            Order::FoldersFirst => {
                files.insert(path, index);
            }
            Order::Browse => {
                files.entry(path).or_insert(index);
            }
        }
        while seen.insert(path) {
            let parent = path.rsplit_once('/').map(|(dir, _)| dir);
            children.entry(parent).or_default().push(path);
            let Some(dir) = parent else { break };
            path = dir;
        }
    }

    let mut rows = Vec::with_capacity(seen.len());
    let mut stack = vec![(None, 0, true, String::new())];
    while let Some((parent, depth, is_last, mut prefix)) = stack.pop() {
        let mut entries = children.remove(&parent).unwrap_or_default();
        if let Some(path) = parent {
            if order == Order::Browse && files.contains_key(path) {
                entries.clear();
            }
            rows.push(ListTreeItem {
                path: path.to_owned(),
                is_directory: !entries.is_empty(),
                depth,
                is_last,
                parent_prefix: prefix.clone(),
                index: files.get(path).copied(),
            });
            if depth > 0 {
                prefix.push_str(if is_last { "   " } else { "│  " });
            }
        }
        match order {
            Order::FoldersFirst => entries.sort_by(|&a, &b| {
                children
                    .contains_key(&Some(b))
                    .cmp(&children.contains_key(&Some(a)))
                    .then_with(|| path_order(basename(a), basename(b)))
            }),
            Order::Browse => {
                // The original root concatenates file and directory sets.
                if parent.is_none() {
                    let collisions: Vec<_> = entries
                        .iter()
                        .copied()
                        .filter(|&p| files.contains_key(p) && children.contains_key(&Some(p)))
                        .collect();
                    entries.extend(collisions);
                }
                entries.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            }
        }
        let child_depth = depth + usize::from(parent.is_some());
        for (i, path) in entries.into_iter().rev().enumerate() {
            stack.push((Some(path), child_depth, i == 0, prefix.clone()));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_stay_adjacent_to_descendants_and_before_files() {
        let paths = [
            "/projects/index.html",
            "/favicon.ico",
            "/blog/index.html",
            "/blog/hello-world/index.html",
            "/about/index.html",
        ]
        .map(String::from);
        let rows = list_tree(&paths);
        let order: Vec<_> = rows.iter().map(|row| row.path.as_str()).collect();
        assert_eq!(
            order,
            [
                "about",
                "about/index.html",
                "blog",
                "blog/hello-world",
                "blog/hello-world/index.html",
                "blog/index.html",
                "projects",
                "projects/index.html",
                "favicon.ico",
            ]
        );
        for row in rows {
            if let Some(i) = row.index {
                assert_eq!(paths[i], format!("/{}", row.path));
                assert!(!row.is_directory);
            } else {
                assert!(row.is_directory);
            }
        }
    }

    #[test]
    fn connectors_follow_nested_siblings() {
        let paths = ["/blog/hello-world/index.html", "/blog/index.html"].map(String::from);
        let rows = list_tree(&paths);
        let connectors: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.path.as_str(),
                    r.depth,
                    r.is_last,
                    r.parent_prefix.as_str(),
                )
            })
            .collect();
        assert_eq!(
            connectors,
            [
                ("blog", 0, true, ""),
                ("blog/hello-world", 1, false, ""),
                ("blog/hello-world/index.html", 2, true, "│  "),
                ("blog/index.html", 1, true, ""),
            ]
        );
        let chain = list_tree(&["a/b/c/d".into()]);
        assert_eq!(chain[3].parent_prefix, "      ");
    }

    #[test]
    fn duplicate_paths_retain_last_index_and_folders_can_have_files() {
        assert!(list_tree(&[]).is_empty());
        let paths = ["z", "z/a", "/z/a", "/z", "B", "a", "Z"].map(String::from);
        let rows = list_tree(&paths);
        assert_eq!(rows.len(), 5);
        assert!(rows[0].is_directory);
        assert_eq!(rows[0].index, Some(3));
        assert_eq!(rows[1].index, Some(2));
        assert_eq!(rows[2].path, "a");
        assert_eq!(rows[3].path, "B");
        assert_eq!(rows[4].path, "Z");
    }

    #[test]
    fn browse_sorts_together_by_utf16_and_prefers_first_file() {
        let paths = ["z/a", "z/a", "b", "B", "📁", "\u{e000}", "z/b/a", "z/b"].map(String::from);
        let rows = browse_tree(&paths);
        let order: Vec<_> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(order, ["B", "b", "z", "z/a", "z/b", "📁", "\u{e000}"]);
        assert_eq!(rows[3].index, Some(0));
        assert_eq!(rows[3].prefix(), "├─ ");
        assert_eq!(rows[4].prefix(), "└─ ");
        assert_eq!(rows[4].basename(), "b");
        assert!(!rows[4].is_directory);
        assert_eq!(rows[0].prefix(), "");
        let overlap = browse_tree(&["a".into(), "a/b".into()]);
        assert_eq!(overlap.len(), 2);
        assert!(overlap.iter().all(|row| row.index == Some(0)));
    }

    #[test]
    fn empty_components_cannot_create_cycles() {
        let rows = list_tree(&["/".into(), "//a/".into()]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].path, "");
        assert_eq!(rows[2].path, "/a/");
        assert_eq!(basename(&rows[2].path), "/a/");
    }
}
