// Uses the isolated probe window from pane_rect_tests.rs.
#[test]
fn close_commands_park_labelled_terminals() {
    in_own_process("close_policy_probe");
}

#[gpui::test]
fn close_policy_probe(cx: &mut TestAppContext) {
    if !running_alone("close_policy_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    for (command, args) in [
        ("pane.close", json!({"pane": "park-pane"})),
        ("tab.close", json!({"id": "tab"})),
        ("space.close", json!({"id": "space", "confirmed": true})),
    ] {
        view.update_in(cx, |this, window, cx| {
            this.model = Model::default();
            this.documents.entry(String::new()).or_default().available = true;
            let mut tab = Tab::new("tab", "", "park-pane", "t-park");
            assert!(tab.root.split("park-pane", Axis::Row, crate::model::pane("plain-pane", "t-plain"), "split".into()));
            this.model.add_space("space", "", "", tab);
            assert!(this.model.add_tab_unselected("space", Tab::new("other", "", "other-pane", "t-other")));
            this.live = [
                ("t-park".into(), json!({"state": "live", "parent": "t-plain", "labels": {"herdr.close": "park", "herdr.space": "space", "herdr.tab": "tab"}})),
                ("t-plain".into(), json!({"state": "live"})),
                ("t-other".into(), json!({"state": "live"})),
            ].into_iter().collect();

            let reply = this.run_as(command, args, false, window, cx);
            assert_eq!(reply, json!({"ok": true}), "{command}");
            assert!(this.model.pane_of("t-park").is_none(), "{command}");
            assert!(!this.closing_terminals.contains_key("t-park"), "{command} must not kill t-park");
            assert_eq!(this.closing_terminals.contains_key("t-plain"), command != "pane.close");
            assert_eq!(this.closing_terminals.contains_key("t-other"), command == "space.close");
            assert!(this.changing_terminals.contains("t-park"), "a stale listing must not re-adopt t-park while park is pending");
        });
        // The offline core rejects the label call; the park must finish without a kill fallback.
        cx.run_until_parked();
        view.update_in(cx, |this, _, _| {
            assert!(!this.changing_terminals.contains("t-park"));
            assert!(!this.closing_terminals.contains_key("t-park"));
            assert_eq!(this.live["t-park"]["labels"]["herdr.space"], "space");
        });
    }
}

#[test]
fn close_policy_rejects_invalid_values_and_unknown_terminals() {
    in_own_process("close_policy_validation_probe");
}

#[gpui::test]
fn close_policy_validation_probe(cx: &mut TestAppContext) {
    if !running_alone("close_policy_validation_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), json!({"state": "live"}));
        let invalid = this.run_as("terminal.close_policy", json!({"terminal": "t1", "policy": "keep"}), false, window, cx);
        assert!(invalid["error"].as_str().is_some_and(|e| e.contains("policy is")), "{invalid}");
        let unknown = this.run_as("terminal.close_policy", json!({"terminal": "t-missing", "policy": "park"}), false, window, cx);
        assert!(unknown["error"].as_str().is_some_and(|e| e.contains("no running terminal")), "{unknown}");
    });
}

#[test]
fn close_policy_split_parks_only_park_labels_in_order() {
    use super::split_parked;
    use serde_json::{json, Value};
    use std::collections::HashMap;

    let live: HashMap<String, Value> = [
        ("a".into(), json!({"state": "live", "labels": {"herdr.close": "park"}})),
        ("b".into(), json!({"state": "live", "labels": {"herdr.close": "kill"}})),
        ("c".into(), json!({"state": "live", "labels": {}})),
        ("d".into(), json!({"state": "live", "labels": {"herdr.close": "park"}})),
    ].into_iter().collect();
    let (parked, ended) = split_parked(vec!["a".into(), "b".into(), "c".into(), "d".into(), "gone".into()], &live);
    assert_eq!(parked, vec!["a", "d"]);
    assert_eq!(ended, vec!["b", "c", "gone"]);
}

#[test]
fn kill_walks_stop_at_parked_children() {
    use super::{Model, kill_targets};
    use serde_json::{json, Value};
    use std::collections::HashMap;

    let model = Model::default();
    let live: HashMap<String, Value> = [
        ("parent".into(), json!({"state": "live"})),
        ("parked".into(), json!({"state": "live", "parent": "parent", "labels": {"herdr.close": "park"}})),
        ("child".into(), json!({"state": "live", "parent": "parent"})),
    ].into_iter().collect();
    let mut doomed = kill_targets(vec!["parent".into()], &model, &live, |_| true);
    doomed.sort();
    assert_eq!(doomed, vec!["child", "parent"]);
    // An explicit kill of the parked terminal itself still ends it.
    assert_eq!(kill_targets(vec!["parked".into()], &model, &live, |_| true), vec!["parked"]);
}
