//! A screen's short-lived placement history for restarted Spider sessions.

use crate::{
    layout::{Axis, Content, Kind, Node, Size},
    model::{Model, Space, Tab},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const CLOSE_GAP_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct PaneSlots(BTreeMap<String, BTreeMap<String, Slot>>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Slot {
    closed_at: u64,
    #[serde(flatten)]
    location: Location,
    pane: String,
    size: Option<Size>,
    split: Option<Split>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Location {
    space: String,
    space_name: String,
    space_index: usize,
    folder: String,
    tab: String,
    tab_name: String,
    tab_index: usize,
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

fn matches_placement(space: &str, tab: &str, wanted: (&str, Option<&str>)) -> bool {
    space == wanted.0 && wanted.1.is_none_or(|id| id == tab)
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
        let Some((location, space, tab)) = Location::of_pane(model, pane) else {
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
                    location,
                    pane: pane.to_owned(),
                    size: node.size,
                    split,
                },
            );
    }

    pub(crate) fn forget_tab(&mut self, tab: &str) {
        self.forget(|location| location.tab == tab);
    }

    pub(crate) fn forget_space(&mut self, space: &str) {
        self.forget(|location| location.space == space);
    }

    fn forget(&mut self, matches: impl Fn(&Location) -> bool) {
        self.0.retain(|_, slots| {
            slots.retain(|_, slot| !matches(&slot.location));
            !slots.is_empty()
        });
    }

    /// The caller checks the new address and knows which old addresses are gone
    /// and carry this session. With no unique match, normal adoption can proceed.
    pub(crate) fn adopt(
        &mut self,
        model: &mut Model,
        address: &str,
        session: &str,
        wanted: (&str, Option<&str>),
        now: u64,
        old_is_gone: impl Fn(&str) -> bool,
    ) -> bool {
        let on = machine(address);
        self.prune(now);
        let mut existing = model
            .spaces
            .iter()
            .filter(|s| s.machine.as_deref() == on)
            .flat_map(|s| s.tabs.iter().filter(|t| matches_placement(&s.id, &t.id, wanted)))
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
            .and_then(|slots| {
                let slot = slots.get(session)?;
                if matches_placement(&slot.location.space, &slot.location.tab, wanted) {
                    slots.remove(session)
                } else {
                    None
                }
            });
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

impl Location {
    fn of_pane<'a>(model: &'a Model, pane: &str) -> Option<(Self, &'a Space, &'a Tab)> {
        model.spaces.iter().enumerate().find_map(|(i, space)| {
            space.tabs.iter().enumerate().find_map(|(j, tab)| {
                tab.root.find(pane)?;
                Some((
                    Self {
                        space: space.id.clone(),
                        space_name: space.name.clone(),
                        space_index: i,
                        folder: space.folder.clone(),
                        tab: tab.id.clone(),
                        tab_name: tab.name.clone(),
                        tab_index: j,
                    },
                    space,
                    tab,
                ))
            })
        })
    }

    fn fits(&self, model: &Model, on: Option<&str>) -> bool {
        let space = model.space(&self.space);
        space.is_none_or(|s| s.machine.as_deref() == on)
            && (model.tab(&self.tab).is_none() || space.and_then(|s| s.tab(&self.tab)).is_some())
    }

    fn reopen(&self, model: &mut Model, ctx: Tab, on: Option<&str>) {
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
            model.active = active.or_else(|| Some(self.space.clone()));
        }
    }
}

impl Slot {
    fn restore(self, model: &mut Model, address: &str, on: Option<&str>) -> bool {
        if model.tab_of(&self.pane).is_some() || !self.location.fits(model, on) {
            return false;
        }
        let mut pane = Node::block(
            self.pane,
            Content::Terminal {
                terminal: address.to_owned(),
            },
        );
        pane.size = self.size;
        if let Some(tab) = model.tab_mut(&self.location.tab) {
            return self
                .split
                .is_some_and(|split| split.insert(&mut tab.root, pane));
        }
        let tab = Tab::with_pane(&self.location.tab, &self.location.tab_name, pane);
        self.location.reopen(model, tab, on);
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

/// Full split trees for tabs with interrupted sessions, private to this screen.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct TabSnapshots(BTreeMap<String, TabSnapshot>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TabSnapshot {
    since: u64,
    #[serde(default)]
    last_close: Option<u64>,
    location: Location,
    machine: Option<String>,
    template: Node,
    // Each leaf has a saved session on `machine`, or is an ordinary pane
    // (not in this map). The template does not supply terminal addresses.
    sessions: BTreeMap<String, String>,
    expected: ExpectedTab,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum ExpectedTab {
    Present(Box<Node>),
    Missing,
    // Removing a machine from the inventory hides the whole document. When
    // it returns, either the unchanged tab or no tab is safe to restore.
    Unloaded(Box<Node>),
}

impl TabSnapshot {
    fn gap_elapsed(&self, now: u64) -> bool {
        now.saturating_sub(self.last_close.unwrap_or(self.since)) >= CLOSE_GAP_MS
    }
}

impl TabSnapshots {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn forget_tab(&mut self, tab: &str) {
        self.0.remove(tab);
    }

    pub(crate) fn forget_space(&mut self, space: &str) {
        self.0
            .retain(|_, snapshot| snapshot.location.space != space);
    }

    pub(crate) fn reconcile(
        &mut self,
        model: &Model,
        now: u64,
        loaded: impl Fn(Option<&str>) -> bool,
    ) {
        self.0.retain(|id, snapshot| {
            let on = snapshot.machine.as_deref();
            if now.saturating_sub(snapshot.since) >= MAX_AGE_MS
                || !snapshot.location.fits(model, on)
            {
                return false;
            }
            let tab = model.tab(id);
            if tab.is_none() && !loaded(on) {
                return true; // The document has not loaded yet, e.g. after app startup.
            }
            match (&snapshot.expected, tab) {
                (ExpectedTab::Present(expected), Some(tab)) => {
                    **expected == layout_copy(&tab.root, false)
                }
                (ExpectedTab::Missing, None) => true,
                (ExpectedTab::Unloaded(_), None) => {
                    snapshot.expected = ExpectedTab::Missing;
                    true
                }
                (ExpectedTab::Unloaded(expected), Some(tab))
                    if **expected == layout_copy(&tab.root, false) =>
                {
                    snapshot.expected = ExpectedTab::Present(expected.clone());
                    true
                }
                _ => false, // A manual or remote edit supersedes the saved tree.
            }
        });
    }

    pub(crate) fn remember<'a>(
        &mut self,
        model: &Model,
        pane: &str,
        session: &str,
        session_at: impl Fn(&str) -> Option<&'a str>,
        now: u64,
    ) -> Option<String> {
        let (location, space, tab) = Location::of_pane(model, pane)?;
        let on = space.machine.as_deref();
        if machine(tab.root.find(pane)?.terminal()?) != on {
            return None;
        }
        if let Some(snapshot) = self.0.get_mut(&tab.id) {
            if !snapshot.gap_elapsed(now) {
                snapshot.last_close = Some(now);
                return Some(tab.id.clone());
            }
            // A new outage starts from the layout the person was just using.
            self.0.remove(&tab.id);
        }
        let mut sessions = BTreeMap::new();
        let mut labels = std::collections::BTreeSet::new();
        for leaf in tab.root.terminals() {
            let label = if leaf.id == pane {
                Some(session)
            } else {
                leaf.terminal()
                    .filter(|a| machine(a) == on)
                    .and_then(&session_at)
            };
            if let Some(label) = label {
                if !labels.insert(label) {
                    return None; // A session label must identify one saved leaf.
                }
                sessions.insert(leaf.id.clone(), label.to_owned());
            }
        }
        let template = layout_copy(&tab.root, true);
        self.0.insert(
            tab.id.clone(),
            TabSnapshot {
                since: now,
                last_close: Some(now),
                location,
                machine: space.machine.clone(),
                template,
                sessions,
                expected: expected_tab(Some(tab)),
            },
        );
        Some(tab.id.clone())
    }

    /// Advance the comparison baseline only for changes made by recovery.
    pub(crate) fn note_projection(&mut self, model: &Model, tab: &str) {
        if let Some(snapshot) = self.0.get_mut(tab) {
            snapshot.expected = expected_tab(model.tab(tab));
        }
    }

    pub(crate) fn unload(&mut self, removes_machine: impl Fn(&str) -> bool) {
        for snapshot in self.0.values_mut() {
            if snapshot.machine.as_deref().is_some_and(&removes_machine)
                && let ExpectedTab::Present(node) = &snapshot.expected
            {
                snapshot.expected = ExpectedTab::Unloaded(node.clone());
            }
        }
    }

    pub(crate) fn adopt(
        &mut self,
        model: &mut Model,
        address: &str,
        session: &str,
        wanted: (&str, Option<&str>),
        now: u64,
        live: impl Fn(&str) -> bool,
    ) -> bool {
        let on = machine(address);
        let mut candidates = self
            .0
            .iter()
            .filter(|(_, s)| s.machine.as_deref() == on
                && matches_placement(&s.location.space, &s.location.tab, wanted))
            .flat_map(|(tab, s)| {
                s.sessions
                    .iter()
                    .filter(move |(_, label)| *label == session)
                    .map(move |(pane, _)| (tab, s, pane))
            });
        let Some((id, snapshot, pane)) = candidates.next() else {
            return false;
        };
        if candidates.next().is_some() {
            return false;
        }
        let current = model.tab(id).map(|tab| &tab.root);
        let displaced = current.and_then(|root| root.find(pane)).and_then(Node::terminal);
        if displaced.is_some_and(&live) {
            return false; // Do not replace a live duplicate.
        }
        if displaced.is_some() && snapshot.gap_elapsed(now) {
            // A replacement can arrive before this outage's first close reply.
            // Keep the current proportions and let the in-place path swap it.
            let id = id.clone();
            self.forget_tab(&id);
            return false;
        }
        let mut root = snapshot.template.clone();
        if !keep_present(&mut root, current, pane, address, &live) {
            return false;
        }
        if root
            .walk()
            .iter()
            .any(|node| model.tab_of(&node.id).is_some_and(|tab| tab.id != *id))
        {
            return false;
        }
        let complete = snapshot
            .sessions
            .keys()
            .all(|pane| root.find(pane).is_some());
        let location = &snapshot.location;
        let id = id.clone();
        if let Some(tab) = model.tab_mut(&id) {
            tab.root = root;
            tab.before.retain(|p| tab.root.find(p).is_some());
            if tab
                .focused
                .as_ref()
                .is_none_or(|p| tab.root.find(p).is_none())
            {
                tab.focused = tab
                    .before
                    .pop()
                    .or_else(|| tab.root.panes().first().map(|p| p.id.clone()));
            }
            tab.zoomed = tab.zoomed.take().filter(|p| tab.root.find(p).is_some());
        } else {
            let mut tab = Tab::new(&id, &location.tab_name, pane, address);
            tab.root = root;
            location.reopen(model, tab, on);
        }
        if complete {
            self.forget_tab(&id);
        } else {
            self.note_projection(model, &id);
        }
        true
    }
}

fn expected_tab(tab: Option<&Tab>) -> ExpectedTab {
    tab.map_or(ExpectedTab::Missing, |tab| {
        ExpectedTab::Present(Box::new(layout_copy(&tab.root, false)))
    })
}

fn layout_copy(root: &Node, template: bool) -> Node {
    // Only the shape and terminal placement matter. Don't copy arbitrary mod
    // data to view.json. Live blocks supply their own content on restoration.
    fn scrub(content: &mut Content, template: bool) {
        match content {
            Content::Terminal { terminal } if template => terminal.clear(),
            Content::Mod { props, .. } => *props = serde_json::Value::Null,
            _ => {}
        }
    }
    fn walk(node: &mut Node, template: bool) {
        if let Kind::Block { content } = &mut node.kind {
            scrub(content, template);
        }
        for float in &mut node.floating {
            scrub(&mut float.content, template);
        }
        if let Some(children) = node.children_mut() {
            for child in children {
                walk(child, template);
            }
        }
    }
    let mut node = root.clone();
    walk(&mut node, template);
    node
}

fn keep_present(
    node: &mut Node,
    current: Option<&Node>,
    pane: &str,
    address: &str,
    live: &impl Fn(&str) -> bool,
) -> bool {
    let placed = current.and_then(|root| root.find(&node.id));
    if let Kind::Block { content } = &mut node.kind {
        *content = if node.id == pane {
            Content::Terminal {
                terminal: address.to_owned(),
            }
        } else {
            let Some(placed) = placed.filter(|n| n.terminal().is_none_or(live)) else {
                return false;
            };
            let Some(content) = placed.content() else {
                return false;
            };
            content.clone()
        };
    } else {
        let split = node.axis().is_some();
        let children = node.children_mut().unwrap();
        let count = children.len();
        children.retain_mut(|child| keep_present(child, current, pane, address, live));
        if children.is_empty() {
            return false;
        }
        if split && children.len() != count {
            normalize(children);
        }
        if let Kind::Stack {
            children, active, ..
        } = &mut node.kind
        {
            *active = active
                .take()
                .filter(|id| children.iter().any(|c| c.id == *id));
        }
    }
    node.floating = placed
        .into_iter()
        .flat_map(|n| &n.floating)
        .filter(|f| match &f.content {
            Content::Terminal { terminal } => live(terminal),
            _ => true,
        })
        .cloned()
        .collect();
    true
}

fn normalize(children: &mut [Node]) {
    let weight = |child: &Node| match child.size {
        Some(Size::Weight { weight }) => Some(weight),
        Some(Size::Px { .. }) => None,
        None => Some(1.0),
    };
    let total: f32 = children.iter().filter_map(weight).sum();
    if total.is_finite() && total > 0.0 {
        for child in children {
            if let Some(weight) = weight(child) {
                child.size = Some(Size::Weight {
                    weight: weight / total,
                });
            }
        }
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
        assert!(slots.adopt(&mut model, "box/t3", "writer", ("box/s1", Some("box/tab")), 11, |_| false));
        assert_eq!(
            visible(&model),
            vec![
                ("box/p1", "box/t3", Some(Size::Weight { weight: 0.3 })),
                ("box/p2", "box/t2", Some(Size::Weight { weight: 0.7 }))
            ]
        );
    }

    #[test]
    fn pane_slot_quiet_gap_starts_a_new_snapshot_at_ten_minutes() {
        for (gap, new_burst) in [(599_999, false), (600_000, true)] {
            let mut model = split();
            assert!(model.split("box/p2", Axis::Row, "box/p3", "box/t3"));
            let root = &mut model.tab_mut("box/tab").unwrap().root;
            for (id, weight) in [("box/p1", 0.2), ("box/p2", 0.3), ("box/p3", 0.5)] {
                root.find_mut(id).unwrap().size = Some(Size::Weight { weight });
            }
            let session_at = |address: &str| match address {
                "box/t1" => Some("one"), "box/t2" => Some("two"), "box/t3" => Some("three"), _ => None,
            };
            let close = |tabs: &mut TabSnapshots, model: &mut Model, pane, session, at| {
                assert!(tabs.remember(model, pane, session, session_at, at).is_some());
                model.remove_pane(pane);
                tabs.note_projection(model, "box/tab");
            };
            let mut tabs = TabSnapshots::default();
            close(&mut tabs, &mut model, "box/p1", "one", 10);
            let saved = serde_json::to_string(&tabs).unwrap();
            let mut tabs: TabSnapshots = serde_json::from_str(&saved).unwrap();
            close(&mut tabs, &mut model, "box/p2", "two", 10 + gap);
            close(&mut tabs, &mut model, "box/p3", "three", 11 + gap);
            let live = |address: &str| address.starts_with("box/new");
            assert!(tabs.adopt(&mut model, "box/new3", "three", ("box/s1", Some("box/tab")), 11 + gap, live));
            assert!(tabs.adopt(&mut model, "box/new2", "two", ("box/s1", Some("box/tab")), 11 + gap, live));
            let weights = if new_burst { [0.5, 0.5] } else { [0.3 / 0.8, 0.5 / 0.8] };
            assert_eq!(visible(&model), vec![
                ("box/p2", "box/new2", Some(Size::Weight { weight: weights[0] })),
                ("box/p3", "box/new3", Some(Size::Weight { weight: weights[1] })),
            ], "close gap {gap} ms");
        }
    }

    #[test]
    fn pane_slot_saved_tab_expires_seven_days_after_first_close() {
        let mut model = split();
        let mut tabs = TabSnapshots::default();
        tabs.remember(&model, "box/p1", "writer", |_| Some("reviewer"), 10);
        model.remove_pane("box/p1");
        tabs.note_projection(&model, "box/tab");
        tabs.remember(&model, "box/p2", "reviewer", |_| None, 100);
        model.remove_pane("box/p2");
        tabs.note_projection(&model, "box/tab");
        let saved = serde_json::to_string(&tabs).unwrap();

        let mut before: TabSnapshots = serde_json::from_str(&saved).unwrap();
        before.reconcile(&model, 10 + MAX_AGE_MS - 1, |_| true);
        assert!(before.adopt(&mut model, "box/new1", "writer", ("box/s1", Some("box/tab")), 10 + MAX_AGE_MS - 1, |_| true));
        assert_eq!(model.address_of("box/p1").as_deref(), Some("box/new1"));
        model.remove_pane("box/p1");

        let mut expired: TabSnapshots = serde_json::from_str(&saved).unwrap();
        expired.reconcile(&model, 10 + MAX_AGE_MS, |_| true);
        assert!(!expired.adopt(&mut model, "box/new2", "reviewer", ("box/s1", Some("box/tab")), 10 + MAX_AGE_MS, |_| true));
        assert!(model.tab("box/tab").is_none());
    }

    #[test]
    fn pane_slot_adoption_first_preserves_order_and_weights() {
        let mut model = split();
        assert!(
            PaneSlots::default().adopt(&mut model, "box/t3", "writer", ("box/s1", Some("box/tab")), 11, |old| old == "box/t1")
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
        assert!(reloaded.adopt(&mut model, "box/t3", "writer", ("box/s1", Some("box/tab")), 11, |_| false));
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
        assert!(!slots.adopt(&mut model, "other/t3", "writer", ("other/s1", Some("other/tab")), 11, |_| false));
        assert!(!slots.adopt(&mut model, "box/t3", "reviewer", ("box/s1", Some("box/tab")), 11, |_| false));
        assert!(!slots.adopt(
            &mut model,
            "box/t3",
            "writer",
            ("box/s1", Some("box/tab")),
            10 + 7 * 24 * 60 * 60 * 1000,
            |_| false
        ));
        assert_eq!(visible(&model).len(), 1);
    }

    #[test]
    fn pane_slot_does_not_replace_a_live_duplicate() {
        let mut model = split();
        assert!(!PaneSlots::default().adopt(&mut model, "box/t3", "writer", ("box/s1", Some("box/tab")), 11, |_| false));
        assert_eq!(model.address_of("box/p1").as_deref(), Some("box/t1"));
    }
}
