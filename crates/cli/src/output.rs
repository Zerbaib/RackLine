//! Affichage en terminal.

use rackline_core::model::Host;
use rackline_core::tree::{CategoryNode, Tree};

/// Dessine l'arbre avec des traits Unicode.
pub fn print_tree(tree: &Tree) {
    let total = tree.roots.len() + usize::from(!tree.uncategorized.is_empty());
    for (i, n) in tree.roots.iter().enumerate() {
        print_node(n, "", i + 1 == total);
    }
    if !tree.uncategorized.is_empty() {
        println!("└── (sans catégorie)");
        print_hosts(&tree.uncategorized, "    ");
    }
    if tree.roots.is_empty() && tree.uncategorized.is_empty() {
        println!("(aucun hôte)");
    }
}

/// Dessine un sous-arbre.
pub fn print_node(n: &CategoryNode, prefix: &str, last: bool) {
    println!(
        "{prefix}{}{}/",
        if last { "└── " } else { "├── " },
        n.category.name
    );
    let child_prefix = format!("{prefix}{}", if last { "    " } else { "│   " });
    let count = n.children.len() + n.hosts.len();
    for (i, c) in n.children.iter().enumerate() {
        print_node(c, &child_prefix, i + 1 == count);
    }
    for (i, h) in n.hosts.iter().enumerate() {
        let last = n.children.len() + i + 1 == count;
        println!(
            "{child_prefix}{}{}",
            if last { "└── " } else { "├── " },
            host_line(h)
        );
    }
}

fn print_hosts(hosts: &[Host], prefix: &str) {
    for (i, h) in hosts.iter().enumerate() {
        let last = i + 1 == hosts.len();
        println!(
            "{prefix}{}{}",
            if last { "└── " } else { "├── " },
            host_line(h)
        );
    }
}

/// Une ligne d'hôte : nom, adresse, type.
pub fn host_line(h: &Host) -> String {
    let port = if h.port == 22 {
        String::new()
    } else {
        format!(":{}", h.port)
    };
    format!("{}  {}{}  [{}]", h.name, h.address, port, h.kind)
}
