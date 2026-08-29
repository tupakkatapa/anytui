use tuigreat::widgets::{SearchDirection, SelectableList};

fn list(items: &[&str]) -> SelectableList<String> {
    SelectableList::new(
        items.iter().map(ToString::to_string).collect(),
        Clone::clone,
    )
}

fn set(l: &mut SelectableList<String>, items: &[&str]) {
    l.set_items(items.iter().map(ToString::to_string).collect());
}

#[test]
fn test_selection_follows_item_across_reorder() {
    let mut l = list(&["alpha", "beta", "gamma"]);
    l.select(1);
    // "beta" moves to a different index, so an index-preserving set_items
    // would fail this assert
    set(&mut l, &["gamma", "alpha", "beta"]);
    assert_eq!(l.selected().map(String::as_str), Some("beta"));
    assert_eq!(l.selected_index(), Some(2));
}

#[test]
fn test_key_fn_survives_volatile_display() {
    // Display embeds a volatile value (volume); key is the stable name.
    let mut l = SelectableList::new(
        vec![("sink-a", 10), ("sink-b", 20)],
        |(name, vol): &(&str, u8)| format!("{name} {vol}%"),
    )
    .with_key_fn(|(name, _)| (*name).to_string());
    l.select(1);
    // Volume of the selected item changes and the list reorders
    l.set_items(vec![("sink-b", 55), ("sink-a", 10)]);
    assert_eq!(l.selected().map(|(n, _)| *n), Some("sink-b"));
    assert_eq!(l.selected_index(), Some(0));
}

#[test]
fn test_selection_falls_back_when_item_vanishes() {
    let mut l = list(&["a", "b", "c"]);
    l.select(2);
    set(&mut l, &["a", "b"]);
    assert_eq!(l.selected_index(), Some(1));
}

#[test]
fn test_shrink_to_empty_and_grow() {
    let mut l = list(&["a"]);
    set(&mut l, &[]);
    assert_eq!(l.selected_index(), None);
    set(&mut l, &["x", "y"]);
    assert_eq!(l.selected_index(), Some(0));
}

#[test]
fn test_search_survives_refresh() {
    let mut l = list(&["red", "green", "blue"]);
    l.start_search(SearchDirection::Forward);
    l.search_push('e');
    assert!(l.match_info().is_some());
    // Refresh with the same content: matches recomputed, not wiped
    set(&mut l, &["red", "green", "blue"]);
    assert!(l.has_search());
    assert!(l.next_match());
    // Refresh that drops all matching items clears matches but keeps query
    set(&mut l, &["xxx"]);
    assert!(l.has_search());
    assert!(!l.next_match());
}

#[test]
fn test_search_refresh_does_not_jump_selection() {
    let mut l = list(&["red", "green", "blue"]);
    l.start_search(SearchDirection::Forward);
    l.search_push('r');
    l.select(2); // user moved away from the match
    set(&mut l, &["red", "green", "blue"]);
    assert_eq!(l.selected().map(String::as_str), Some("blue"));
}

#[test]
fn test_match_navigation_wraps() {
    let mut l = list(&["ab", "cd", "ab"]);
    l.start_search(SearchDirection::Forward);
    l.search_push('a');
    l.search_push('b');
    assert_eq!(l.match_info(), Some((1, 2)));
    assert!(l.next_match());
    assert_eq!(l.selected_index(), Some(2));
    assert!(l.next_match());
    assert_eq!(l.selected_index(), Some(0));
    assert!(l.prev_match());
    assert_eq!(l.selected_index(), Some(2));
}

#[test]
fn test_jump_to_char_wraps_both_directions() {
    let mut l = list(&["apple", "banana", "avocado"]);
    l.select(1);
    assert!(l.jump_to_char('a', true));
    assert_eq!(l.selected_index(), Some(2));
    assert!(l.jump_to_char('a', true)); // wraps to start
    assert_eq!(l.selected_index(), Some(0));
    assert!(l.jump_to_char('b', false)); // backward wraps
    assert_eq!(l.selected_index(), Some(1));
    assert!(!l.jump_to_char('z', true));
}

#[test]
fn test_empty_list_navigation_is_noop() {
    let mut l = list(&[]);
    l.next();
    l.previous();
    l.first();
    l.last();
    l.half_page_down();
    assert_eq!(l.selected_index(), None);
    assert!(!l.jump_to_char('a', true));
}
