use ratatui::{Terminal, backend::TestBackend};
use tuigreat::{Theme, widgets::Tabs};

/// Render a tab bar and return the text of its single line.
fn rendered(tabs: &Tabs, width: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, 1)).expect("terminal");
    terminal
        .draw(|frame| tabs.render(frame, frame.area(), &Theme::truecolor()))
        .expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn a_lone_tab_leaves_no_empty_box() {
    // Drawing one tab as a choice is noise, but the borders that framed it
    // must go too, or an empty box is left behind.
    let tabs = Tabs::new(vec!["Calculator".to_string()]).with_app_title("Calculator v1");
    let line = rendered(&tabs, 40);
    assert!(
        !line.contains('┌'),
        "left border drawn with no tabs: {line:?}"
    );
    assert!(!line.contains("┌┐"), "an empty tab box was drawn: {line:?}");
    assert!(
        line.contains("Calculator v1"),
        "app title missing: {line:?}"
    );
}

#[test]
fn several_tabs_are_still_drawn() {
    let tabs = Tabs::new(vec!["One".to_string(), "Two".to_string()]);
    let line = rendered(&tabs, 40);
    assert!(line.contains("One") && line.contains("Two"));
    assert!(line.contains('┌') && line.contains('┬'));
}
