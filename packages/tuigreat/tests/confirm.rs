use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tuigreat::{
    Action, KeyHandler,
    widgets::{ConfirmEvent, ConfirmPopup},
};

fn popup() -> ConfirmPopup<String> {
    ConfirmPopup::new("Remove Headphones?", "AA:BB:CC:DD:EE:FF".to_string())
}

/// Answer the prompt with a real keypress, parsed the way an app with a
/// confirmation open parses it.
fn press(code: KeyCode) -> ConfirmEvent {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    popup().apply(KeyHandler::parse_input_mode(key))
}

#[test]
fn a_real_keypress_answers_the_prompt() {
    // Regression: apps first reported normal mode while a confirmation was
    // open, where `y` parses as Yank and `n` as SearchNext -- so the prompt
    // never saw an answer and the action it guarded became unreachable.
    assert_eq!(press(KeyCode::Char('y')), ConfirmEvent::Accepted);
    assert_eq!(press(KeyCode::Char('n')), ConfirmEvent::Rejected);
    assert_eq!(press(KeyCode::Esc), ConfirmEvent::Rejected);

    // The key that opens the prompt must not also answer it.
    assert_eq!(press(KeyCode::Char('d')), ConfirmEvent::Pending);
}

#[test]
fn normal_mode_parsing_would_not_answer_the_prompt() {
    // Pins why apps must report input mode: this is what the popup would see
    // otherwise.
    let key = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
    assert_eq!(KeyHandler::parse(key), Action::Yank);
    assert_eq!(popup().apply(Action::Yank), ConfirmEvent::Pending);
}

#[test]
fn only_y_confirms() {
    assert_eq!(popup().apply(Action::Char('y')), ConfirmEvent::Accepted);
    assert_eq!(popup().apply(Action::Char('Y')), ConfirmEvent::Accepted);
}

#[test]
fn n_and_escape_reject() {
    assert_eq!(popup().apply(Action::Char('n')), ConfirmEvent::Rejected);
    assert_eq!(popup().apply(Action::Char('N')), ConfirmEvent::Rejected);
    assert_eq!(popup().apply(Action::Back), ConfirmEvent::Rejected);
    assert_eq!(popup().apply(Action::Cancel), ConfirmEvent::Rejected);
}

#[test]
fn unrelated_keys_leave_the_prompt_open() {
    // A prompt that treated any key as an answer would be worse than no
    // prompt at all, since the keypress that opened it often repeats.
    assert_eq!(popup().apply(Action::Down), ConfirmEvent::Pending);
    assert_eq!(popup().apply(Action::Delete), ConfirmEvent::Pending);
    assert_eq!(popup().apply(Action::Select), ConfirmEvent::Pending);
    assert_eq!(popup().apply(Action::Char('d')), ConfirmEvent::Pending);
}

#[test]
fn the_prompt_remembers_what_it_asked_about() {
    // Lists refresh in the background, so the answer must act on the item the
    // question named -- not on whatever is selected when the answer arrives.
    let confirm = popup();
    assert_eq!(confirm.target(), "AA:BB:CC:DD:EE:FF");

    let by_index: ConfirmPopup<u32> = ConfirmPopup::new("Remove Combined?", 7);
    assert_eq!(*by_index.target(), 7);
}
