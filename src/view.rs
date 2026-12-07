//! What the Dashboard shows: which hosts are visible for a filter and a search text.
//! Pure functions over the catalog: no UI code here, so they are unit-tested.

use crate::model::{Catalog, Host, Id};

/// The group of hosts selected in the side list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Favorites,
    /// A folder and everything below it.
    Folder(Id),
}

/// True when every word of `query` appears in the name, the address or the notes.
pub fn matches(host: &Host, query: &str) -> bool {
    let haystack = format!("{}\n{}\n{}", host.name, host.address, host.notes).to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

/// Hosts to show, sorted by name. A search text looks through every host, whatever the filter.
pub fn visible_hosts<'a>(catalog: &'a Catalog, filter: Filter, query: &str) -> Vec<&'a Host> {
    let mut hosts: Vec<&Host> = if query.trim().is_empty() {
        match filter {
            Filter::All => catalog.hosts().iter().collect(),
            Filter::Favorites => catalog.favorites().collect(),
            Filter::Folder(id) => {
                let inside = catalog.subtree(id);
                catalog
                    .hosts()
                    .iter()
                    .filter(|h| h.folder.is_some_and(|f| inside.contains(&f)))
                    .collect()
            }
        }
    } else {
        catalog
            .hosts()
            .iter()
            .filter(|h| matches(h, query))
            .collect()
    };
    hosts.sort_by_key(|h| h.name.to_lowercase());
    hosts
}

/// "Clienti › Rossi" for a folder; empty for the top level or an unknown folder.
pub fn folder_path(catalog: &Catalog, folder: Option<Id>) -> String {
    let mut names = Vec::new();
    let mut current = folder;
    for _ in 0..=catalog.folders().len() {
        let Some(found) = current.and_then(|id| catalog.folder(id)) else {
            break;
        };
        names.push(found.name.as_str());
        current = found.parent;
    }
    names.reverse();
    names.join(" › ")
}

/// Every folder with its depth, parents before children, siblings sorted by name.
pub fn folder_tree(catalog: &Catalog) -> Vec<(Id, usize)> {
    fn visit(catalog: &Catalog, parent: Option<Id>, depth: usize, out: &mut Vec<(Id, usize)>) {
        if depth > catalog.folders().len() {
            return;
        }
        let mut children: Vec<_> = catalog.folders_in(parent).collect();
        children.sort_by_key(|f| f.name.to_lowercase());
        for child in children {
            out.push((child.id, depth));
            visit(catalog, Some(child.id), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    visit(catalog, None, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    fn sample() -> (Catalog, Id, Id) {
        let mut catalog = Catalog::default();
        let clients = catalog.add_folder("Clienti", None).unwrap();
        let rossi = catalog.add_folder("Rossi", Some(clients)).unwrap();
        catalog.add_folder("Aaa lab", None).unwrap();
        let mut dc = Host::new("srv-dc01", "10.0.0.5", Protocol::Rdp);
        dc.folder = Some(rossi);
        dc.notes = "Controller di dominio".into();
        catalog.add_host(dc).unwrap();
        let mut nas = Host::new("NAS", "nas.local", Protocol::Ssh);
        nas.favorite = true;
        catalog.add_host(nas).unwrap();
        (catalog, clients, rossi)
    }

    fn names(hosts: Vec<&Host>) -> Vec<&str> {
        hosts.into_iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn filters_select_the_right_hosts_sorted_by_name() {
        let (catalog, clients, _) = sample();
        assert_eq!(
            names(visible_hosts(&catalog, Filter::All, "")),
            ["NAS", "srv-dc01"]
        );
        assert_eq!(
            names(visible_hosts(&catalog, Filter::Favorites, " ")),
            ["NAS"]
        );
        // A folder shows what is in its subfolders too.
        assert_eq!(
            names(visible_hosts(&catalog, Filter::Folder(clients), "")),
            ["srv-dc01"]
        );
    }

    #[test]
    fn search_ignores_case_and_the_filter_and_needs_every_word() {
        let (catalog, _, _) = sample();
        assert_eq!(
            names(visible_hosts(&catalog, Filter::Favorites, "DOMINIO srv")),
            ["srv-dc01"]
        );
        assert_eq!(
            names(visible_hosts(&catalog, Filter::All, "10.0")),
            ["srv-dc01"]
        );
        assert!(visible_hosts(&catalog, Filter::All, "srv nas").is_empty());
    }

    #[test]
    fn folder_paths_and_tree() {
        let (catalog, clients, rossi) = sample();
        assert_eq!(folder_path(&catalog, Some(rossi)), "Clienti › Rossi");
        assert_eq!(folder_path(&catalog, None), "");
        let tree = folder_tree(&catalog);
        assert_eq!(tree.len(), 3);
        assert_eq!(tree[1], (clients, 0));
        assert_eq!(tree[2], (rossi, 1));
    }
}
