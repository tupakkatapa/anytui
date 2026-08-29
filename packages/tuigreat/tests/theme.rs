use ratatui::style::{Color, Modifier};
use tuigreat::Theme;

#[test]
fn truecolor_palette_uses_rgb() {
    let theme = Theme::truecolor();
    assert!(matches!(theme.accent, Color::Rgb(..)));
    assert!(!theme.plain);
}

#[test]
fn ordinary_terminals_keep_the_rgb_palette() {
    // COLORTERM is dropped by tmux and over ssh, so requiring it would
    // downgrade terminals that render RGB perfectly well.
    for term in ["xterm-256color", "foot", "screen-256color", "alacritty"] {
        let theme = Theme::for_terminal(Some(term), false);
        assert!(
            matches!(theme.accent, Color::Rgb(..)),
            "{term} should keep the RGB palette"
        );
    }
}

#[test]
fn basic_terminals_step_down_to_sixteen_colours() {
    for term in ["linux", "vt100", "vt220", ""] {
        let theme = Theme::for_terminal(Some(term), false);
        assert!(
            !matches!(theme.accent, Color::Rgb(..)),
            "{term} cannot render RGB"
        );
        assert!(!theme.plain, "{term} still has colour, just less of it");
    }
    assert!(!matches!(
        Theme::for_terminal(None, false).accent,
        Color::Rgb(..)
    ));
}

#[test]
fn no_color_and_dumb_terminals_drop_colour_entirely() {
    assert!(Theme::for_terminal(Some("xterm-256color"), true).plain);
    assert!(Theme::for_terminal(Some("dumb"), false).plain);
}

#[test]
fn the_fallback_palette_uses_the_terminals_own_colours() {
    // RGB on a 16-colour terminal is approximated, and on a light background
    // the fixed dark-on-blue selection becomes unreadable.
    let theme = Theme::ansi16();
    assert!(!matches!(theme.accent, Color::Rgb(..)));
    assert_eq!(theme.fg, Color::Reset);
}

#[test]
fn monochrome_keeps_selection_visible_without_colour() {
    let theme = Theme::monochrome();
    assert!(theme.plain);
    assert!(
        theme.selected().add_modifier.contains(Modifier::REVERSED),
        "with every colour reset, selection has to come from an attribute"
    );
    assert!(theme.error().add_modifier.contains(Modifier::BOLD));
}
