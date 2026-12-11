//! A screen's short-lived placement history for restarted Spider sessions.

use crate::{
    layout::{Axis, Content, Kind, Node, Size},
    model::{Model, Tab},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct PaneSlots(BTreeMap<String, BTreeMap<String, Slot>>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Slot {
    closed_at: u64,
    space: String,
    space_name: String,
    space_index: usize,
    folder: String,
    tab: String,
    tab_name: String,
    tab_index: usize,
    pane: String,
    size: Option<Size>,
    split: Option<Split>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Split {
    parent: String,
    parent_size: Option<Size>,
    column: bool,
    neighbour: String,
    before: bool,
    neighbour_size: Option<Size>,
    after_close: Option<Size>,
    outer_parent: Option<String>,
}

fn machine(address: &str) -> Option<&str> {
    address.split_once('/').map(|(machine, _)| machine)
}

impl PaneSlots {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn prune(&mut self, now: u64) {
        self.0.retain(|_, slots| {
            slots.retain(|_, slot| now.saturating_sub(slot.closed_at) < MAX_AGE_MS);
            !slots.is_empty()
        });
    }

    pub(crate) fn remember(&mut self, model: &Model, pane: &str, session: &str, now: u64) {
        let Some((space_index, space, tab_index, tab)) =
            model.spaces.iter().enumerate().find_map(|(i, s)| {
                s.tabs
                    .iter()
                    .enumerate()
                    .find(|(_, t)| t.root.find(pane).is_some())
                    .map(|(j, t)| (i, s, j, t))
            })
        else {
            return;
        };
        let Some(node) = tab.root.find(pane) else {
            return;
        };
        let Some(address) = node.terminal() else {
            return;
        };
        let on = machine(address);
        if space.machine.as_deref() != on {
            return;
        }
        let split = (|| {
            let parent = tab.root.parent_of(pane)?;
            let axis = parent.axis()?;
            let index = parent.children().iter().position(|n| n.id == pane)?;
            let neighbour = parent
                .children()
                .get(if index == 0 { 1 } else { index - 1 })?;
            // Removal can collapse the split and gives its share to this neighbour.
            let mut closed = tab.root.clone();
            closed.remove(pane)?;
            Some(Split {
                parent: parent.id.clone(),
                parent_size: parent.size,
                column: axis == Axis::Column,
                neighbour: neighbour.id.clone(),
                before: index == 0,
                neighbour_size: neighbour.size,
                after_close: closed.find(&neighbour.id)?.size,
                outer_parent: tab.root.parent_of(&parent.id).map(|p| p.id.clone()),
            })
        })();
        self.prune(now);
        self.0
            .entry(on.unwrap_or("").to_owned())
            .or_default()
            .insert(
                session.to_owned(),
                Slot {
                    closed_at: now,
                    space: space.id.clone(),
                    space_name: space.name.clone(),
                    space_index,
                    folder: space.folder.clone(),
                    tab: tab.id.clone(),
                    tab_name: tab.name.clone(),
                    tab_index,
                    pane: pane.to_owned(),
                    size: node.size,
                    split,
                },
            );
    }

    /// The caller checks the new address and knows which old addresses are gone
    /// and carry this session. With no unique match, normal adoption can proceed.
    pub(crate) fn adopt(
        &mut self,
        model: &mut Model,
        address: &str,
        session: &str,
        now: u64,
        old_is_gone: impl Fn(&str) -> bool,
    ) -> bool {
        let on = machine(address);
        self.prune(now);
        let mut existing = model
            .spaces
            .iter()
            .filter(|s| s.machine.as_deref() == on)
            .flat_map(|s| &s.tabs)
            .flat_map(|t| t.root.terminals())
            .filter(|n| {
                n.terminal()
                    .is_some_and(|a| a != address && machine(a) == on && old_is_gone(a))
            });
        let matched = existing
            .next()
            .filter(|_| existing.next().is_none())
            .map(|n| n.id.clone());
        let slot = self
            .0
            .get_mut(on.unwrap_or(""))
            .and_then(|slots| slots.remove(session));
        self.0.retain(|_, slots| !slots.is_empty());
        if let Some(pane) = matched {
            let tab = model.tab_of(&pane).unwrap().id.clone();
            let node = model.tab_mut(&tab).unwrap().root.find_mut(&pane).unwrap();
            if let Kind::Block {
                content: Content::Terminal { terminal },
            } = &mut node.kind
            {
                *terminal = address.to_owned();
                return true;
            }
        }
        slot.is_some_and(|slot| slot.restore(model, address, on))
    }
}

impl Slot {
    fn restore(self, model: &mut Model, address: &str, on: Option<&str>) -> bool {
        if model.tab_of(&self.pane).is_some()
            || model
                .space(&self.space)
                .is_some_and(|space| space.machine.as_deref() != on)
        {
            return false;
        }
        let mut pane = Node::block(
            self.pane,
            Content::Terminal {
                terminal: address.to_owned(),
            },
        );
        pane.size = self.size;
        if model.tab(&self.tab).is_some() {
            let Some(space) = model.space(&self.space) else {
                return false;
            };
            if space.tab(&self.tab).is_none() {
                return false;
            }
            let Some(split) = self.split else {
                return false;
            };
            return split.insert(&mut model.tab_mut(&self.tab).unwrap().root, pane);
        }
        let ctx = Tab::with_pane(&self.tab, &self.tab_name, pane);
        if let Some(space) = model.space_mut(&self.space) {
            if space.active.is_none() {
                space.active = Some(ctx.id.clone());
            }
            space.tabs.insert(self.tab_index.min(space.tabs.len()), ctx);
        } else {
            let active = model.active.clone();
            model.add_space(&self.space, &self.space_name, &self.folder, ctx);
            let i = model
                .spaces
                .iter()
                .position(|s| s.id == self.space)
                .unwrap();
            let mut space = model.spaces.remove(i);
            space.machine = on.map(str::to_owned);
            model
                .spaces
                .insert(self.space_index.min(model.spaces.len()), space);
            model.active = active.or(Some(self.space));
        }
        true
    }
}

impl Split {
    fn insert(self, root: &mut Node, pane: Node) -> bool {
        let axis = if self.column { Axis::Column } else { Axis::Row };
        if let Some(parent) = root.find_mut(&self.parent) {
            if parent.axis() != Some(axis) {
                return false;
            }
            let children = parent.children_mut().unwrap();
            let Some(index) = children
                .iter()
                .position(|n| n.id == self.neighbour && n.size == self.after_close)
            else {
                return false;
            };
            children[index].size = self.neighbour_size;
            children.insert(index + usize::from(!self.before), pane);
            return true;
        }
        // If closing the pane collapsed its split, put that split around the
        // same neighbour only if the neighbour is still in the old split's place.
        if root.parent_of(&self.neighbour).map(|p| &p.id) != self.outer_parent.as_ref() {
            return false;
        }
        let Some(neighbour) = root
            .find_mut(&self.neighbour)
            .filter(|n| n.size == self.after_close)
        else {
            return false;
        };
        let mut old = neighbour.clone();
        old.size = self.neighbour_size;
        *neighbour = Node::container(
            self.parent,
            axis,
            if self.before {
                vec![pane, old]
            } else {
                vec![old, pane]
            },
        );
        neighbour.size = self.parent_size;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        layout::{Axis, Size},
        model::Tab,
    };

    fn split() -> Model {
        let mut model = Model::default();
        model.add_space(
            "box/s1",
            "Build",
            "/project",
            Tab::new("box/tab", "Agents", "box/p1", "box/t1"),
        );
        model.space_mut("box/s1").unwrap().machine = Some("box".into());
        assert!(model.split("box/p1", Axis::Row, "box/p2", "box/t2"));
        let root = &mut model.tab_mut("box/tab").unwrap().root;
        root.find_mut("box/p1").unwrap().size = Some(Size::Weight { weight: 0.3 });
        root.find_mut("box/p2").unwrap().size = Some(Size::Weight { weight: 0.7 });
        model
    }

    fn visible(model: &Model) -> Vec<(&str, &str, Option<Size>)> {
        model
            .tab("box/tab")
            .unwrap()
            .root
            .terminals()
            .into_iter()
            .map(|n| (n.id.as_str(), n.terminal().unwrap(), n.size))
            .collect()
    }

    #[test]
    fn pane_slot_close_first_preserves_order_and_weights() {
        let mut model = split();
        let mut slots = PaneSlots::default();
        slots.remember(&model, "box/p1", "writer", 10);
        model.remove_pane("box/p1");
        assert_eq!(visible(&model).len(), 1);
        assert!(slots.adopt(&mut model, "box/t3", "writer", 11, |_| false));
        assert_eq!(
            visible(&model),
            vec![
                ("box/p1", "box/t3", Some(Size::Weight { weight: 0.3 })),
                ("box/p2", "box/t2", Some(Size::Weight { weight: 0.7 }))
            ]
        );
    }

    #[test]
    fn pane_slot_adoption_first_preserves_order_and_weights() {
        let mut model = split();
        assert!(
            PaneSlots::default().adopt(&mut model, "box/t3", "writer", 11, |old| old == "box/t1")
        );
        assert!(model.pane_of("box/t1").is_none());
        assert_eq!(
            visible(&model),
            vec![
                ("box/p1", "box/t3", Some(Size::Weight { weight: 0.3 })),
                ("box/p2", "box/t2", Some(Size::Weight { weight: 0.7 }))
            ]
        );
    }

    #[test]
    fn pane_slot_recreates_an_empty_named_space_after_reload() {
        let mut model = Model::default();
        model.add_space(
            "box/s1",
            "Build",
            "/project",
            Tab::new("box/tab", "Agents", "box/p1", "box/t1"),
        );
        model.space_mut("box/s1").unwrap().machine = Some("box".into());
        let mut slots = PaneSlots::default();
        slots.remember(&model, "box/p1", "writer", 10);
        model.remove_pane("box/p1");
        assert!(model.spaces.is_empty());
        let mut reloaded: PaneSlots =
            serde_json::from_str(&serde_json::to_string(&slots).unwrap()).unwrap();
        assert!(reloaded.adopt(&mut model, "box/t3", "writer", 11, |_| false));
        assert_eq!(model.space("box/s1").unwrap().name, "Build");
        assert_eq!(model.tab("box/tab").unwrap().name, "Agents");
        assert_eq!(model.address_of("box/p1").as_deref(), Some("box/t3"));
    }

    #[test]
    fn pane_slot_leaves_other_machines_sessions_and_old_entries_to_normal_adoption() {
        let mut model = split();
        let mut slots = PaneSlots::default();
        slots.remember(&model, "box/p1", "writer", 10);
        model.remove_pane("box/p1");
        assert!(!slots.adopt(&mut model, "other/t3", "writer", 11, |_| false));
        assert!(!slots.adopt(&mut model, "box/t3", "reviewer", 11, |_| false));
        assert!(!slots.adopt(
            &mut model,
            "box/t3",
            "writer",
            10 + 7 * 24 * 60 * 60 * 1000,
            |_| false
        ));
        assert_eq!(visible(&model).len(), 1);
    }

    #[test]
    fn pane_slot_does_not_replace_a_live_duplicate() {
        let mut model = split();
        assert!(!PaneSlots::default().adopt(&mut model, "box/t3", "writer", 11, |_| false));
        assert_eq!(model.address_of("box/p1").as_deref(), Some("box/t1"));
    }
}
