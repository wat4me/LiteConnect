use lc_protocol::SessionId;

/// Host tabs keep their opening order even when the first terminal is closed.
#[derive(Default)]
pub(super) struct HostTabs(Vec<HostTab>);

pub(super) struct HostTab {
    pub connection_id: String,
    pub active: SessionId,
    terminals: Vec<SessionId>,
    next_number: usize,
}

impl HostTabs {
    pub fn iter(&self) -> impl Iterator<Item = &HostTab> {
        self.0.iter()
    }

    pub fn open(&mut self, cid: &str, sid: &SessionId) -> usize {
        if let Some(host) = self.0.iter_mut().find(|h| h.connection_id == cid) {
            host.terminals.push(sid.clone());
            host.active = sid.clone();
            host.next_number += 1;
            return host.next_number - 1;
        }
        self.0.push(HostTab {
            connection_id: cid.to_owned(),
            active: sid.clone(),
            terminals: vec![sid.clone()],
            next_number: 2,
        });
        1
    }

    pub fn select(&mut self, cid: &str, sid: &SessionId) {
        if let Some(host) = self.0.iter_mut().find(|h| h.connection_id == cid) {
            debug_assert!(host.terminals.contains(sid));
            host.active = sid.clone();
        }
    }

    pub fn replace_session(&mut self, old: &SessionId, new: &SessionId) {
        for tab in &mut self.0 {
            if let Some(id) = tab.terminals.iter_mut().find(|id| **id == *old) {
                *id = new.clone();
                if tab.active == *old {
                    tab.active = new.clone();
                }
                return;
            }
        }
    }

    pub fn close(&mut self, cid: &str, sid: &SessionId) {
        self.0.retain_mut(|host| {
            if host.connection_id != cid {
                return true;
            }
            host.terminals.retain(|id| id != sid);
            let Some(last) = host.terminals.last() else {
                return false;
            };
            if host.active == *sid {
                host.active = last.clone();
            }
            true
        });
    }

    pub fn selected(&self, cid: &str) -> Option<&SessionId> {
        self.0
            .iter()
            .find(|h| h.connection_id == cid)
            .map(|h| &h.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_terminals_keep_host_order_selection_and_numbering() {
        let mut tabs = HostTabs::default();
        let [a, b, c, d] = ["1", "2", "3", "4"].map(SessionId::from_raw);
        assert_eq!(tabs.open("A", &a), 1);
        assert_eq!(tabs.open("B", &b), 1);
        assert_eq!(tabs.open("A", &c), 2);
        assert_eq!(tabs.iter().count(), 2);
        assert_eq!(tabs.selected("A"), Some(&c));
        tabs.select("A", &a);
        tabs.close("A", &c);
        assert_eq!(tabs.selected("A"), Some(&a));
        assert_eq!(tabs.open("A", &d), 3);
        tabs.close("A", &a);
        assert_eq!(tabs.iter().next().map(|t| &t.active), Some(&d));
        tabs.close("A", &d);
        assert_eq!(tabs.iter().count(), 1);
        assert_eq!(tabs.selected("B"), Some(&b));
    }

    #[test]
    fn closing_selected_terminal_returns_to_last_sibling() {
        let mut tabs = HostTabs::default();
        let [a, b, c] = ["1", "2", "3"].map(SessionId::from_raw);
        for id in [&a, &b, &c] {
            tabs.open("A", id);
        }
        tabs.select("A", &b);
        tabs.close("A", &b);
        assert_eq!(tabs.selected("A"), Some(&c));
    }
}
