use gtk4::prelude::*;
use std::rc::Rc;

use super::{Open, check_manager_running, fill, group};
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::services::network::net::{Connection, Connections, VIRTUAL_KINDS, VPN_KINDS};

#[derive(Clone, Copy)]
pub enum ConnectionKind {
    Vpn,
    Virtual,
}

impl ConnectionKind {
    pub fn select(self, list: &[Connection]) -> Vec<Connection> {
        let kinds: &[&str] = match self {
            ConnectionKind::Vpn => &VPN_KINDS,
            ConnectionKind::Virtual => &VIRTUAL_KINDS,
        };
        list.iter()
            .filter(|connection| kinds.contains(&connection.kind.as_str()))
            .cloned()
            .collect()
    }

    pub fn empty_text(self) -> String {
        match self {
            ConnectionKind::Vpn => tr("No VPN is set up"),
            ConnectionKind::Virtual => tr("No VLAN, bridge or bond is set up"),
        }
    }

    pub fn summarize(self, list: &[Connection]) -> String {
        let connections = self.select(list);
        if connections.is_empty() {
            return self.empty_text();
        }
        let names: Vec<&str> = connections
            .iter()
            .map(|connection| connection.name.as_str())
            .collect();
        names.join(", ")
    }
}

pub fn build(context: &Context, kind: ConnectionKind) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let status = page.section("", "");
    if !check_manager_running(&page, &status) {
        return page;
    }
    if let Some(section) = status.parent() {
        section.set_visible(false);
    }
    let connections = Connections::new();
    let open: Open = Rc::new(context.subpage_opener_with("connection"));
    let section = page.section("", "");
    let rows = group(&section, &kind.empty_text());
    let show_connections = {
        let connections = Rc::downgrade(&connections);
        let theme = page.theme.clone();
        let page = Rc::downgrade(&page);
        move || {
            let (Some(connections), Some(page)) = (connections.upgrade(), page.upgrade()) else {
                return;
            };
            let list = kind.select(&connections.list.borrow());
            fill(&theme, &page, &connections, &open, &rows, list);
        }
    };
    show_connections();
    connections.connect_changed(show_connections);
    page.keep(connections);
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(name: &str, kind: &str) -> Connection {
        Connection {
            name: name.to_owned(),
            uuid: String::new(),
            kind: kind.to_owned(),
            is_active: false,
            device: String::new(),
            is_port: false,
        }
    }

    #[test]
    fn each_kind_lists_its_own_connections_and_names_them_in_the_summary() {
        let list = [
            connection("Home", "wireguard"),
            connection("Office", "vpn"),
            connection("Lab", "vlan"),
            connection("Wired", "802-3-ethernet"),
        ];
        let names = |kind: ConnectionKind| -> Vec<String> {
            kind.select(&list)
                .into_iter()
                .map(|connection| connection.name)
                .collect()
        };
        assert_eq!(names(ConnectionKind::Vpn), ["Home", "Office"]);
        assert_eq!(names(ConnectionKind::Virtual), ["Lab"]);
        assert_eq!(ConnectionKind::Vpn.summarize(&list), "Home, Office");
        assert_eq!(
            ConnectionKind::Virtual.summarize(&list[..2]),
            ConnectionKind::Virtual.empty_text()
        );
    }
}
