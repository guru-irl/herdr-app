use gpui::{Modifiers, MouseButton, VisualTestContext};
use serde_json::{Value, json};
use super::{AppWindow, Axis, Content, Kind, Model, Node, Span, Tab};

fn rect_probe_window(cx: &mut TestAppContext) -> (gpui::Entity<AppWindow>, &mut VisualTestContext) {
    // The title gives the test the mod's actual read and counts renders without
    // setShared's extra refresh. Only the chrome copy subscribes to panes().
    let probe = r#"import { View, div } from "gpui-kit";
import { panes, props, setWindowTitle } from "herdr";
export default class Probe extends View {
  render() {
    if (props().report) {
      this.renders = (this.renders ?? 0) + 1;
      setWindowTitle(JSON.stringify({renders: this.renders, panes: panes()}));
    }
    return div();
  }
}
"#;
    open_window(cx, "rect-probe", probe, json!({
        "id": "chrome", "type": "row", "titlebar": "none", "children": [
            {"id": "active-tab", "type": "block", "content": {"tab": "active"}},
            {"id": "probe", "type": "block", "size": {"px": 96},
             "content": {"mod": "rect-probe", "props": {"report": true}}}
        ]
    }))
}

fn rect_probe_snapshot(cx: &mut VisualTestContext) -> Value {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    let title = cx.window_title().expect("the probe must set a window title");
    serde_json::from_str(&title).unwrap_or_else(|e| panic!("the probe title {title:?} is not JSON: {e}"))
}

fn rect_probe_mod(id: &str) -> Node {
    Node::block(id, Content::Mod { name: "rect-probe".into(), props: Value::Null })
}

fn rect_probe_pair(tab: &str, a: &str, b: &str, axis: Axis) -> Tab {
    let mut tab = Tab::with_pane(tab, "", rect_probe_mod(a));
    assert!(tab.root.split(a, axis, rect_probe_mod(b), format!("{}-split", tab.id)));
    tab
}

fn rect_probe_pane<'a>(snapshot: &'a Value, pane: &str) -> &'a Value {
    snapshot["panes"].as_array().unwrap().iter().find(|p| p["pane"] == pane)
        .unwrap_or_else(|| panic!("pane {pane:?} missing in {snapshot}"))
}

fn rect_probe_assert(pane: &Value, want: [f64; 4]) {
    let got = ["left", "top", "width", "height"].map(|key| pane["rect"][key].as_f64());
    assert_eq!(got, want.map(Some), "rect for {}: {:?}", pane["pane"], pane.get("rect"));
}

#[test]
fn pane_rect_distinguishes_column_first_and_row_first_grids() {
    in_own_process("rect_grid_probe");
}

#[gpui::test]
fn rect_grid_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_grid_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    let mut snapshots = Vec::new();
    for (outer, inner) in [(Axis::Row, Axis::Column), (Axis::Column, Axis::Row)] {
        let mut tab = Tab::new("grid", "", "a", "term-a");
        for (target, axis, new, terminal, split) in [
            ("a", outer, "c", "term-c", "outer"),
            ("a", inner, "b", "term-b", "first"),
            ("c", inner, "d", "term-d", "second"),
        ] {
            assert!(tab.root.split(target, axis, crate::model::pane(new, terminal), split.into()));
        }
        view.update_in(cx, |this, window, cx| {
            this.model = Model::default();
            this.model.add_space("space", "", "", tab);
            this.sync(window, cx);
        });
        snapshots.push(rect_probe_snapshot(cx));
    }
    for (snapshot, b, c, want_order) in [
        (&snapshots[0], [0., 0.5, 0.5, 0.5], [0.5, 0., 0.5, 0.5], ["a", "c", "b", "d"]),
        (&snapshots[1], [0.5, 0., 0.5, 0.5], [0., 0.5, 0.5, 0.5], ["a", "b", "c", "d"]),
    ] {
        let panes = snapshot["panes"].as_array().unwrap();
        let id = |p: &Value| p["pane"].as_str().unwrap().to_owned();
        assert_eq!(panes.iter().map(id).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        for (pane, want) in panes.iter().zip([[0., 0., 0.5, 0.5], b, c, [0.5, 0.5, 0.5, 0.5]]) {
            rect_probe_assert(pane, want);
        }
        let mut sorted = panes.iter().collect::<Vec<_>>();
        sorted.sort_by(|a, b| {
            let coord = |p: &Value, axis: &str| p["rect"][axis].as_f64().unwrap();
            coord(a, "top").total_cmp(&coord(b, "top")).then_with(|| coord(a, "left").total_cmp(&coord(b, "left")))
        });
        assert_eq!(sorted.into_iter().map(id).collect::<Vec<_>>(), want_order);
    }
}

#[test]
fn pane_rect_covers_an_l_split_including_its_mod_pane() {
    in_own_process("rect_l_probe");
}

#[gpui::test]
fn rect_l_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_l_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        let mut tab = Tab::new("l", "", "a", "term-a");
        assert!(tab.root.split("a", Axis::Row, crate::model::pane("c", "term-c"), "outer".into()));
        assert!(tab.root.split("a", Axis::Column, rect_probe_mod("b"), "inner".into()));
        tab.root.find_mut("inner").unwrap().size = Some(Span::Weight { weight: 1.5 });
        this.model.add_space("space", "", "", tab);
        this.sync(window, cx);
    });
    let snapshot = rect_probe_snapshot(cx);
    for (pane, want) in [("a", [0., 0., 0.75, 0.5]), ("b", [0., 0.5, 0.75, 0.5]), ("c", [0.75, 0., 0.25, 1.])] {
        rect_probe_assert(rect_probe_pane(&snapshot, pane), want);
    }
    let b = rect_probe_pane(&snapshot, "b");
    assert_eq!(b["mod"], "rect-probe");
    assert_eq!(b["terminal"], Value::Null);
}

#[test]
fn pane_rect_covers_inactive_tabs_before_they_are_drawn() {
    in_own_process("rect_inactive_probe");
}

#[gpui::test]
fn rect_inactive_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_inactive_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        this.model.add_space("space", "", "", Tab::with_pane("shown", "", rect_probe_mod("shown-pane")));
        assert!(this.model.add_tab_unselected("space", rect_probe_pair("inactive", "a", "b", Axis::Column)));
        this.sync(window, cx);
    });
    for viewport in [size(px(960.), px(600.)), size(px(721.), px(951.))] {
        cx.simulate_resize(viewport);
        let snapshot = rect_probe_snapshot(cx);
        rect_probe_assert(rect_probe_pane(&snapshot, "shown-pane"), [0., 0., 1., 1.]);
        for (pane, top) in [("a", 0.), ("b", 0.5)] {
            let p = rect_probe_pane(&snapshot, pane);
            assert_eq!(p["tab"], "inactive");
            assert_eq!(p["focused"], false);
            rect_probe_assert(p, [0., top, 1., 0.5]);
        }
    }
}

#[test]
fn pane_rect_is_null_without_a_split_slot() {
    in_own_process("rect_unplaced_probe");
}

#[gpui::test]
fn rect_unplaced_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_unplaced_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        let mut tab = Tab::with_pane("tab", "", rect_probe_mod("placed"));
        tab.root.kind = Kind::Stack {
            children: vec![rect_probe_mod("placed"), rect_probe_mod("unplaced")],
            active: Some("placed".into()), header: None,
        };
        this.model.add_space("space", "", "", tab);
        this.sync(window, cx);
    });
    let snapshot = rect_probe_snapshot(cx);
    assert_eq!(rect_probe_pane(&snapshot, "unplaced").get("rect"), Some(&Value::Null));
    rect_probe_assert(rect_probe_pane(&snapshot, "placed"), [0., 0., 1., 1.]);
}

#[test]
fn pane_rect_reports_the_unzoomed_layout() {
    in_own_process("rect_zoom_probe");
}

#[gpui::test]
fn rect_zoom_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_zoom_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        this.model.add_space("space", "", "", rect_probe_pair("tab", "a", "b", Axis::Row));
        this.sync(window, cx);
        let reply = this.run_as("pane.zoom", json!({"pane": "a"}), false, window, cx);
        assert!(reply.get("error").is_none(), "{reply}");
    });
    let snapshot = rect_probe_snapshot(cx);
    let a = rect_probe_pane(&snapshot, "a");
    assert_eq!(a["zoomed"], true);
    rect_probe_assert(a, [0., 0., 0.5, 1.]);
    rect_probe_assert(rect_probe_pane(&snapshot, "b"), [0.5, 0., 0.5, 1.]);
}

#[test]
fn pane_rect_updates_when_a_command_changes_a_split_ratio() {
    in_own_process("rect_ratio_probe");
}

#[gpui::test]
fn rect_ratio_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_ratio_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        this.model.add_space("space", "", "", rect_probe_pair("tab", "a", "b", Axis::Row));
        this.documents.get_mut("").unwrap().available = true;
        this.sync(window, cx);
    });
    let before = rect_probe_snapshot(cx);
    let resize = |cx: &mut VisualTestContext| view.update_in(cx, |this, window, cx| {
        let reply = this.run_as("layout.resize", json!({"id": "a", "weight": 1.5}), false, window, cx);
        assert!(reply.get("error").is_none(), "{reply}");
    });
    resize(cx);
    let after = rect_probe_snapshot(cx);
    rect_probe_assert(rect_probe_pane(&after, "a"), [0., 0., 0.75, 1.]);
    rect_probe_assert(rect_probe_pane(&after, "b"), [0.75, 0., 0.25, 1.]);
    assert!(after["renders"].as_u64() > before["renders"].as_u64());
    resize(cx);
    assert_eq!(rect_probe_snapshot(cx), after, "the same ratio does not refresh pane readers");
}

#[test]
fn pane_rect_republishes_once_on_divider_release() {
    in_own_process("rect_drag_probe");
}

#[gpui::test]
fn rect_drag_probe(cx: &mut TestAppContext) {
    if !running_alone("rect_drag_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    cx.simulate_resize(size(px(1000.), px(600.)));
    view.update_in(cx, |this, window, cx| {
        this.model.add_space("space", "", "", rect_probe_pair("tab", "a", "b", Axis::Row));
        this.documents.get_mut("").unwrap().available = true;
        this.sync(window, cx);
    });
    rect_probe_snapshot(cx);
    let (divider, three_quarters) = view.read_with(cx, |this, _| {
        let bounds = this.bounds.borrow();
        let (a, b) = (bounds["a"], bounds["b"]);
        let y = a.center().y;
        (point(a.right(), y), point(a.left() + (a.size.width + b.size.width) * 0.75, y))
    });
    cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::default());
    assert!(view.read_with(cx, |this, _| this.drag.is_some()), "the divider received the press");
    // The press can focus a pane. Count only refreshes from the resize itself.
    let before = rect_probe_snapshot(cx);
    let renders_before = before["renders"].as_u64().unwrap();
    cx.simulate_mouse_move(three_quarters, MouseButton::Left, Modifiers::default());
    let during = rect_probe_snapshot(cx);
    assert_eq!(during["renders"].as_u64(), Some(renders_before), "pane readers must not refresh during divider motion");
    assert_eq!(during["panes"], before["panes"], "pane rectangles must not change before release");
    cx.simulate_mouse_up(three_quarters, MouseButton::Left, Modifiers::default());
    let after = rect_probe_snapshot(cx);
    assert_eq!(after["renders"].as_u64(), Some(renders_before + 1), "pane readers must refresh once on release");
    rect_probe_assert(rect_probe_pane(&after, "a"), [0., 0., 0.75, 1.]);
    rect_probe_assert(rect_probe_pane(&after, "b"), [0.75, 0., 0.25, 1.]);
}

#[test]
fn pane_rect_republishes_when_a_tab_changes_space_without_changing_flat_order() {
    in_own_process("rect_moved_tab_probe");
}

#[gpui::test]
fn rect_moved_tab_probe(cx: &mut TestAppContext) {
    use crate::{mirror::Document, mirror_sync::Outcome};
    if !running_alone("rect_moved_tab_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    let apply = |cx: &mut VisualTestContext, version, owner, source_name| {
        let mut model = Model::default();
        model.add_space("active", "Active", "", Tab::with_pane("main", "", rect_probe_mod("main-pane")));
        model.add_space_unshown("source", source_name, "", Tab::with_pane("s", "", rect_probe_mod("source-pane")));
        model.add_space_unshown("destination", "Destination", "", Tab::with_pane("d", "", rect_probe_mod("destination-pane")));
        let tab = rect_probe_pair("moving", "a", "b", Axis::Row);
        if owner == "source" {
            assert!(model.add_tab_unselected(owner, tab));
        } else {
            model.space_mut(owner).unwrap().tabs.insert(0, tab);
        }
        let doc = Document::capture(&model, None);
        view.update_in(cx, |this, window, cx| {
            assert!(this.documents_updated(None, vec![(String::new(), Outcome::Read(doc, version))], window, cx));
            this.sync(window, cx);
            assert_eq!(this.model.space_of("moving").unwrap().id, owner);
        });
        rect_probe_snapshot(cx)
    };
    let before = apply(cx, 1, "source", "Source");
    let renamed = apply(cx, 2, "source", "Renamed source");
    assert_eq!(renamed, before, "a rename does not move a tab or pane");
    let moved = apply(cx, 3, "destination", "Renamed source");
    assert_eq!(moved["panes"], before["panes"], "the flat pane records are identical after transfer");
    assert!(moved["renders"].as_u64() > before["renders"].as_u64(), "panes() reader was not refreshed after the transfer");
}
