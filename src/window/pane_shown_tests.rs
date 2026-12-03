// Uses the probe window from pane_rect_tests.rs: both files are included into the same test module.

#[test]
fn panes_report_the_terminal_shown_in_place_of_their_own() {
    in_own_process("shown_probe");
}

#[gpui::test]
fn shown_probe(cx: &mut TestAppContext) {
    if !running_alone("shown_probe") { return; }
    let (view, cx) = rect_probe_window(cx);
    view.update_in(cx, |this, window, cx| {
        let mut tab = Tab::new("swap", "", "own", "term-own");
        assert!(tab.root.split("own", Axis::Row, crate::model::pane("plain", "term-plain"), "split".into()));
        this.model.add_space("space", "", "", tab);
        this.live.insert("other/t9".into(), json!({"state": "live"}));
        this.swapped.insert("own".into(), "other/t9".into());
        this.sync(window, cx);
    });
    let snapshot = rect_probe_snapshot(cx);
    let own = rect_probe_pane(&snapshot, "own");
    assert_eq!(own["terminal"], "term-own", "the pane keeps its own terminal");
    assert_eq!(own["shown"], "other/t9", "the swapped-in terminal is reported");
    assert_eq!(rect_probe_pane(&snapshot, "plain")["shown"], Value::Null);

    // terminal.show with no terminal puts the pane's own terminal back.
    view.update_in(cx, |this, window, cx| {
        this.swapped.remove("own");
        this.sync(window, cx);
    });
    let snapshot = rect_probe_snapshot(cx);
    assert_eq!(rect_probe_pane(&snapshot, "own")["shown"], Value::Null);
}
