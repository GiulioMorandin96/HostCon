//! What the Dashboard shows: which hosts are visible for a filter and a search text.
//! Pure functions over the catalog: no UI code here, so they are unit-tested.

use crate::model::{Catalog, Host, Id, Protocol};
use crate::settings::StartView;

/// The group of hosts selected in the side list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Favorites,
    /// A folder and everything below it.
    Folder(Id),
}

/// The filter HostCon starts with: the one chosen in the settings, or «Tutte» when that
/// folder is gone.
pub fn start_filter(catalog: &Catalog, start: StartView) -> Filter {
    match start {
        StartView::All => Filter::All,
        StartView::Favorites => Filter::Favorites,
        StartView::Folder(id) if catalog.folder(id).is_some() => Filter::Folder(id),
        StartView::Folder(_) => Filter::All,
    }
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

/// A connection typed in the search box, to open without saving it: `rdp 10.0.0.5`,
/// `rdp srv:3390`, `ssh root@host`, `ssh host:2222`, `ssh [fe80::1]:22`, `telnet sw:2323`. `None`
/// when the text is an ordinary search. The host has no id yet and no profile.
pub fn quick_connect(query: &str) -> Option<Host> {
    let mut words = query.split_whitespace();
    let (Some(kind), Some(target), None) = (words.next(), words.next(), words.next()) else {
        return None;
    };
    let protocol = match kind.to_lowercase().as_str() {
        "rdp" => Protocol::Rdp,
        "ssh" => Protocol::Ssh,
        "telnet" => Protocol::Telnet,
        "vnc" => Protocol::Vnc,
        _ => return None,
    };
    let (user, rest) = match target.rsplit_once('@') {
        Some((user, rest)) if protocol == Protocol::Ssh && !user.is_empty() => (Some(user), rest),
        Some(_) => return None,
        None => (None, target),
    };
    let (address, port) = address_and_port(rest)?;
    // Nothing that `ssh` or `mstsc` could take for an option.
    if address.is_empty() || address.starts_with('-') {
        return None;
    }
    let mut host = Host::new(
        format!("{} {target}", kind.to_lowercase()),
        address,
        protocol,
    );
    host.port = port.filter(|p| *p != protocol.default_port());
    host.ssh.user = user.map(str::to_owned);
    Some(host)
}

/// `host`, `host:port`, `[v6]`, `[v6]:port`, or a bare IPv6 address. `None` for a bad port.
fn address_and_port(text: &str) -> Option<(String, Option<u16>)> {
    let port = |p: &str| p.parse::<u16>().ok().filter(|p| *p != 0);
    if let Some(rest) = text.strip_prefix('[') {
        let (address, after) = rest.split_once(']')?;
        return match after {
            "" => Some((address.to_owned(), None)),
            _ => Some((address.to_owned(), Some(port(after.strip_prefix(':')?)?))),
        };
    }
    match text.split_once(':') {
        Some((address, p)) if !p.contains(':') => Some((address.to_owned(), Some(port(p)?))),
        _ => Some((text.to_owned(), None)),
    }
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
    fn quick_connections_are_read_from_the_search_text() {
        let host = quick_connect("ssh root@web.lab.test:2222").unwrap();
        assert_eq!(
            (host.protocol, host.address.as_str(), host.port),
            (Protocol::Ssh, "web.lab.test", Some(2222))
        );
        assert_eq!(host.ssh.user.as_deref(), Some("root"));
        assert_eq!(host.name, "ssh root@web.lab.test:2222");

        let host = quick_connect("telnet sw.lab.test:2323").unwrap();
        assert_eq!(
            (host.protocol, host.address.as_str(), host.port),
            (Protocol::Telnet, "sw.lab.test", Some(2323))
        );
        assert!(quick_connect("telnet admin@sw.lab.test").is_none());

        let host = quick_connect("  RDP   10.0.0.5:3389 ").unwrap();
        assert_eq!(
            (host.protocol, host.address.as_str(), host.port),
            (Protocol::Rdp, "10.0.0.5", None)
        );
        assert_eq!(
            quick_connect("ssh [fe80::1]:22").unwrap().address,
            "fe80::1"
        );
        assert_eq!(quick_connect("ssh fe80::1").unwrap().address, "fe80::1");

        // Ordinary searches, and texts that cannot be a connection.
        for text in [
            "srv-dc01",
            "rdp",
            "ssh web 22",
            "ftp 10.0.0.5",
            "rdp user@host",
            "ssh host:99999",
            "ssh host:abc",
            "ssh -oProxyCommand=x",
            "ssh @host",
        ] {
            assert!(quick_connect(text).is_none(), "{text}");
        }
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

    #[test]
    fn the_start_filter_falls_back_to_all_without_its_folder() {
        let (mut catalog, clients, rossi) = sample();
        assert_eq!(start_filter(&catalog, StartView::All), Filter::All);
        assert_eq!(
            start_filter(&catalog, StartView::Favorites),
            Filter::Favorites
        );
        assert_eq!(
            start_filter(&catalog, StartView::Folder(rossi)),
            Filter::Folder(rossi)
        );
        catalog.remove_folder(clients).unwrap();
        assert_eq!(
            start_filter(&catalog, StartView::Folder(rossi)),
            Filter::All
        );
    }
}
