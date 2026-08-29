use tuigreat::widgets::{InputEvent, TextInput};
use tuigreat::{Action, Theme};

#[test]
fn test_insert_at_cursor() {
    let mut input = TextInput::new(false);
    assert_eq!(input.apply(Action::Char('a')), InputEvent::Edited);
    input.apply(Action::Char('c'));
    input.apply(Action::Left);
    input.apply(Action::Char('b'));
    assert_eq!(input.value(), "abc");
}

#[test]
fn test_backspace_and_delete() {
    let mut input = TextInput::new(false);
    input.set_value("abc");
    input.apply(Action::Back);
    assert_eq!(input.value(), "ab");
    input.apply(Action::Top);
    input.apply(Action::Delete);
    assert_eq!(input.value(), "b");
    // Backspace at start is a no-op
    input.apply(Action::Back);
    assert_eq!(input.value(), "b");
    // Delete at end is a no-op
    input.apply(Action::Bottom);
    input.apply(Action::Delete);
    assert_eq!(input.value(), "b");
}

#[test]
fn test_cursor_clamping() {
    let mut input = TextInput::new(false);
    input.set_value("xy");
    input.apply(Action::Right);
    input.apply(Action::Right);
    input.apply(Action::Char('z'));
    assert_eq!(input.value(), "xyz");
    input.apply(Action::Top);
    input.apply(Action::Left);
    input.apply(Action::Char('w'));
    assert_eq!(input.value(), "wxyz");
}

#[test]
fn test_unicode_editing() {
    let mut input = TextInput::new(false);
    input.set_value("äöy");
    input.apply(Action::Left);
    input.apply(Action::Back);
    assert_eq!(input.value(), "äy");
    input.apply(Action::Char('ß'));
    assert_eq!(input.value(), "äßy");
}

#[test]
fn test_submit_and_cancel() {
    let mut input = TextInput::new(true);
    input.set_value("secret");
    assert_eq!(input.apply(Action::Select), InputEvent::Submitted);
    assert_eq!(input.apply(Action::Cancel), InputEvent::Cancelled);
    assert_eq!(input.apply(Action::Quit), InputEvent::Cancelled);
    assert_eq!(input.apply(Action::Help), InputEvent::Ignored);
}

#[test]
fn test_take_resets() {
    let mut input = TextInput::new(false);
    input.set_value("value");
    assert_eq!(input.take(), "value");
    assert!(input.is_empty());
    input.apply(Action::Char('a'));
    assert_eq!(input.value(), "a");
}

#[test]
fn test_paste_str_strips_control_chars() {
    let mut input = TextInput::new(false);
    input.set_value("ab");
    input.apply(Action::Left);
    input.paste_str("pass\nword\t!");
    assert_eq!(input.value(), "apassword!b");
}

#[test]
fn test_paste_str_control_chars_only_is_noop() {
    let mut input = TextInput::new(false);
    input.set_value("ab");
    input.apply(Action::Left);
    input.paste_str("\n\t\r");
    assert_eq!(input.value(), "ab");
    // Cursor unmoved: typing lands where it did before the paste attempt
    input.apply(Action::Char('x'));
    assert_eq!(input.value(), "axb");
}

#[test]
fn test_masked_display() {
    let theme = Theme::default();
    let mut input = TextInput::new(true);
    input.set_value("abc");
    let line = input.display_line(&theme);
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(text.contains("***"));
    assert!(!text.contains("abc"));
}
