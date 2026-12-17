//! Arborescence des catégories et des hôtes.
//!
//! Construit l'arbre affiché par la GUI, la TUI et `rackline ls` à partir
//! des listes plates venues de la base.

use serde::Serialize;

use crate::model::{Category, Host, Id};

/// Nœud de catégorie avec ses enfants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CategoryNode {
    pub category: Category,
    pub children: Vec<CategoryNode>,
    pub hosts: Vec<Host>,
}

/// Arbre complet : catégories racines et hôtes sans catégorie.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Tree {
    pub roots: Vec<CategoryNode>,
    pub uncategorized: Vec<Host>,
}

/// Ligne aplatie de l'arbre, prête à afficher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<'a> {
    Category {
        category: &'a Category,
        depth: usize,
    },
    Host {
        host: &'a Host,
        depth: usize,
    },
}

impl Tree {
    /// Construit l'arbre. Les catégories orphelines (parent absent) sont
    /// placées à la racine ; les hôtes sont triés par nom.
    pub fn build(categories: &[Category], hosts: &[Host]) -> Self {
        let known = |id: Option<Id>| id.filter(|p| categories.iter().any(|c| c.id == *p));

        fn node(
            c: &Category,
            categories: &[Category],
            hosts: &[Host],
            depth: usize,
        ) -> CategoryNode {
            let mut children: Vec<_> = if depth > categories.len() {
                Vec::new()
            } else {
                categories
                    .iter()
                    .filter(|x| x.parent_id == Some(c.id) && x.id != c.id)
                    .map(|x| node(x, categories, hosts, depth + 1))
                    .collect()
            };
            children.sort_by(|a, b| {
                (a.category.position, &a.category.name)
                    .cmp(&(b.category.position, &b.category.name))
            });
            let mut hs: Vec<Host> = hosts
                .iter()
                .filter(|h| h.category_id == Some(c.id))
                .cloned()
                .collect();
            hs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            CategoryNode {
                category: c.clone(),
                children,
                hosts: hs,
            }
        }

        let mut roots: Vec<_> = categories
            .iter()
            .filter(|c| known(c.parent_id).is_none())
            .map(|c| node(c, categories, hosts, 0))
            .collect();
        roots.sort_by(|a, b| {
            (a.category.position, &a.category.name).cmp(&(b.category.position, &b.category.name))
        });
        let mut uncategorized: Vec<Host> = hosts
            .iter()
            .filter(|h| known(h.category_id).is_none())
            .cloned()
            .collect();
        uncategorized.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Self {
            roots,
            uncategorized,
        }
    }

    /// Lignes de l'arbre dans l'ordre d'affichage (profondeur d'abord).
    pub fn rows(&self) -> Vec<Row<'_>> {
        fn walk<'a>(n: &'a CategoryNode, depth: usize, out: &mut Vec<Row<'a>>) {
            out.push(Row::Category {
                category: &n.category,
                depth,
            });
            for c in &n.children {
                walk(c, depth + 1, out);
            }
            for h in &n.hosts {
                out.push(Row::Host {
                    host: h,
                    depth: depth + 1,
                });
            }
        }
        let mut out = Vec::new();
        for r in &self.roots {
            walk(r, 0, &mut out);
        }
        for h in &self.uncategorized {
            out.push(Row::Host { host: h, depth: 0 });
        }
        out
    }

    /// Nœud d'une catégorie par chemin `Homelab/Réseau` (insensible à la
    /// casse).
    pub fn find_path(&self, path: &str) -> Option<&CategoryNode> {
        let mut parts = path.split('/').map(str::trim).filter(|p| !p.is_empty());
        let first = parts.next()?;
        let mut cur = self
            .roots
            .iter()
            .find(|n| n.category.name.eq_ignore_ascii_case(first))?;
        for p in parts {
            cur = cur
                .children
                .iter()
                .find(|n| n.category.name.eq_ignore_ascii_case(p))?;
        }
        Some(cur)
    }

    /// Chemin complet d'une catégorie (`Homelab/Réseau`).
    pub fn path_of(&self, id: Id) -> Option<String> {
        fn search(n: &CategoryNode, id: Id, acc: &mut Vec<String>) -> bool {
            acc.push(n.category.name.clone());
            if n.category.id == id || n.children.iter().any(|c| search(c, id, acc)) {
                return true;
            }
            acc.pop();
            false
        }
        let mut acc = Vec::new();
        self.roots
            .iter()
            .any(|r| search(r, id, &mut acc))
            .then(|| acc.join("/"))
    }

    /// Garde seulement les hôtes dont le nom, l'adresse ou les notes
    /// contiennent `query`, et les catégories qui mènent à eux.
    pub fn filter(&self, query: &str) -> Tree {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.clone();
        }
        let matches = |h: &Host| {
            h.name.to_lowercase().contains(&q)
                || h.address.to_lowercase().contains(&q)
                || h.notes.to_lowercase().contains(&q)
                || h.kind.as_str().contains(&q)
        };
        fn keep(n: &CategoryNode, m: &dyn Fn(&Host) -> bool) -> Option<CategoryNode> {
            let hosts: Vec<_> = n.hosts.iter().filter(|h| m(h)).cloned().collect();
            let children: Vec<_> = n.children.iter().filter_map(|c| keep(c, m)).collect();
            (!hosts.is_empty() || !children.is_empty()).then(|| CategoryNode {
                category: n.category.clone(),
                children,
                hosts,
            })
        }
        Tree {
            roots: self
                .roots
                .iter()
                .filter_map(|r| keep(r, &matches))
                .collect(),
            uncategorized: self
                .uncategorized
                .iter()
                .filter(|h| matches(h))
                .cloned()
                .collect(),
        }
    }

    /// Tous les hôtes de l'arbre, sous-catégories comprises.
    pub fn all_hosts(node: &CategoryNode) -> Vec<&Host> {
        let mut v: Vec<&Host> = node.hosts.iter().collect();
        for c in &node.children {
            v.extend(Self::all_hosts(c));
        }
        v
    }
}

/// `candidate` est-elle `ancestor` ou une de ses descendantes ?
pub fn is_descendant_or_self(categories: &[Category], candidate: Id, ancestor: Id) -> bool {
    let mut cur = Some(candidate);
    let mut guard = 0;
    while let Some(id) = cur {
        if id == ancestor {
            return true;
        }
        guard += 1;
        if guard > categories.len() {
            return false;
        }
        cur = categories
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.parent_id);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HostKind;

    fn cat(id: Id, parent: Option<Id>, name: &str, position: i32) -> Category {
        Category {
            id,
            parent_id: parent,
            name: name.into(),
            position,
        }
    }

    fn host(id: Id, cat: Option<Id>, name: &str, addr: &str) -> Host {
        Host {
            id,
            category_id: cat,
            name: name.into(),
            address: addr.into(),
            port: 22,
            kind: HostKind::Linux,
            credential_id: None,
            ssh_key_id: None,
            wg_profile_id: None,
            notes: String::new(),
        }
    }

    fn sample() -> Tree {
        let cats = vec![
            cat(1, None, "Homelab", 0),
            cat(2, Some(1), "Réseau", 0),
            cat(3, Some(1), "Proxmox", 1),
            cat(4, None, "Liberanet", 1),
        ];
        let hosts = vec![
            host(1, Some(2), "rb5009", "192.168.88.1"),
            host(2, Some(3), "pve1", "10.0.0.5"),
            host(3, Some(4), "bird-par", "172.20.0.1"),
            host(4, None, "vps-client", "203.0.113.7"),
        ];
        Tree::build(&cats, &hosts)
    }

    #[test]
    fn build_and_rows() {
        let t = sample();
        let rows = t.rows();
        let names: Vec<String> = rows
            .iter()
            .map(|r| match r {
                Row::Category { category, depth } => format!("{depth}:{}", category.name),
                Row::Host { host, depth } => format!("{depth}:{}", host.name),
            })
            .collect();
        assert_eq!(
            names,
            [
                "0:Homelab",
                "1:Réseau",
                "2:rb5009",
                "1:Proxmox",
                "2:pve1",
                "0:Liberanet",
                "1:bird-par",
                "0:vps-client"
            ]
        );
    }

    #[test]
    fn paths() {
        let t = sample();
        assert_eq!(t.find_path("homelab/réseau").unwrap().category.id, 2);
        assert!(t.find_path("Homelab/Inconnu").is_none());
        assert_eq!(t.path_of(3).as_deref(), Some("Homelab/Proxmox"));
        assert_eq!(Tree::all_hosts(t.find_path("Homelab").unwrap()).len(), 2);
    }

    #[test]
    fn filter_keeps_ancestors() {
        let t = sample().filter("10.0.0");
        assert_eq!(t.roots.len(), 1);
        assert_eq!(t.roots[0].children.len(), 1);
        assert_eq!(t.roots[0].children[0].hosts[0].name, "pve1");
        assert!(t.uncategorized.is_empty());
    }

    #[test]
    fn cycle_detection() {
        let cats = vec![
            cat(1, None, "A", 0),
            cat(2, Some(1), "B", 0),
            cat(3, Some(2), "C", 0),
        ];
        assert!(is_descendant_or_self(&cats, 3, 1));
        assert!(is_descendant_or_self(&cats, 1, 1));
        assert!(!is_descendant_or_self(&cats, 1, 3));
    }

    #[test]
    fn orphan_category_goes_to_root() {
        let t = Tree::build(&[cat(5, Some(99), "Orpheline", 0)], &[]);
        assert_eq!(t.roots.len(), 1);
    }
}
