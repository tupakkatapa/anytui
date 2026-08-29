use kaltui::{format_number, format_with_thousands, parse_and_eval, validate_parens};

#[test]
fn test_format_with_thousands() {
    assert_eq!(format_with_thousands(0), "0");
    assert_eq!(format_with_thousands(123), "123");
    assert_eq!(format_with_thousands(1234), "1'234");
    assert_eq!(format_with_thousands(1234567), "1'234'567");
    assert_eq!(format_with_thousands(-1234), "-1'234");
    assert_eq!(format_with_thousands(i64::MAX), "9'223'372'036'854'775'807");
}

#[test]
fn test_format_number() {
    assert_eq!(format_number(0.0), "0");
    assert_eq!(format_number(1000.0), "1'000");
    assert_eq!(format_number(1234.5), "1'234.5");
    assert_eq!(format_number(1000000.123), "1'000'000.123");
    assert_eq!(format_number(-1234.0), "-1'234");
}

#[test]
fn test_validate_parens() {
    assert!(validate_parens(""));
    assert!(validate_parens("()"));
    assert!(validate_parens("(())"));
    assert!(validate_parens("(()())"));
    assert!(validate_parens("2+(3*4)"));
    assert!(!validate_parens("("));
    assert!(!validate_parens(")"));
    assert!(!validate_parens(")("));
    assert!(!validate_parens("(()"));
}

#[test]
fn test_basic_arithmetic() {
    assert_eq!(parse_and_eval("2+3").unwrap(), 5.0);
    assert_eq!(parse_and_eval("10-3").unwrap(), 7.0);
    assert_eq!(parse_and_eval("4*5").unwrap(), 20.0);
    assert_eq!(parse_and_eval("20/4").unwrap(), 5.0);
}

#[test]
fn test_precedence() {
    assert_eq!(parse_and_eval("2+3*4").unwrap(), 14.0);
    assert_eq!(parse_and_eval("10-2*3").unwrap(), 4.0);
    assert_eq!(parse_and_eval("20/4+1").unwrap(), 6.0);
}

#[test]
fn test_parentheses() {
    assert_eq!(parse_and_eval("(2+3)*4").unwrap(), 20.0);
    assert_eq!(parse_and_eval("2*(3+4)").unwrap(), 14.0);
    assert_eq!(parse_and_eval("((5))").unwrap(), 5.0);
}

#[test]
fn test_power() {
    assert_eq!(parse_and_eval("2^3").unwrap(), 8.0);
    assert_eq!(parse_and_eval("2^3^2").unwrap(), 512.0); // right-associative
}

#[test]
fn test_unary_minus() {
    assert_eq!(parse_and_eval("-5").unwrap(), -5.0);
    assert_eq!(parse_and_eval("-(3+2)").unwrap(), -5.0);
    assert_eq!(parse_and_eval("-(-5)").unwrap(), 5.0);
    assert_eq!(parse_and_eval("3+-2").unwrap(), 1.0);
}

#[test]
fn test_thousands_separator() {
    assert_eq!(parse_and_eval("1'000").unwrap(), 1000.0);
    assert_eq!(parse_and_eval("1'000'000+1").unwrap(), 1000001.0);
}

#[test]
fn test_errors() {
    assert!(parse_and_eval("").is_err());
    assert!(parse_and_eval("(").is_err());
    assert!(parse_and_eval("1/0").is_err());
    assert!(parse_and_eval("abc").is_err());
}

// ============================================================================
// Unit conversion
// ============================================================================

use kaltui::{convert, parse_and_eval_units};

#[test]
fn converts_within_a_dimension() {
    assert!((convert(10.0, "km", "mi").unwrap() - 6.213_711_922).abs() < 1e-6);
    assert!((convert(1.0, "lb", "g").unwrap() - 453.592_37).abs() < 1e-9);
    assert!((convert(90.0, "min", "h").unwrap() - 1.5).abs() < 1e-12);
    assert!((convert(1.0, "gib", "mib").unwrap() - 1024.0).abs() < 1e-9);
}

#[test]
fn temperature_converts_by_offset_not_factor() {
    assert!((convert(100.0, "c", "f").unwrap() - 212.0).abs() < 1e-9);
    assert!((convert(32.0, "f", "c").unwrap()).abs() < 1e-9);
    assert!((convert(0.0, "c", "k").unwrap() - 273.15).abs() < 1e-9);
}

#[test]
fn units_measuring_different_things_are_refused() {
    assert!(convert(1.0, "kg", "km").is_err());
    assert!(convert(1.0, "c", "kg").is_err());
    assert!(convert(1.0, "furlong", "m").is_err());
}

#[test]
fn conversion_reads_an_expression_on_the_left() {
    // The value may be computed, not just typed.
    assert!((parse_and_eval_units("2*5 km to m").unwrap() - 10000.0).abs() < 1e-9);
    assert!((parse_and_eval_units("10km to m").unwrap() - 10000.0).abs() < 1e-9);
    assert!((parse_and_eval_units("10 km -> m").unwrap() - 10000.0).abs() < 1e-9);
}

#[test]
fn case_does_not_matter() {
    assert!((parse_and_eval_units("1 KM to M").unwrap() - 1000.0).abs() < 1e-9);
    assert!((parse_and_eval_units("1 GiB to MiB").unwrap() - 1024.0).abs() < 1e-9);
}

#[test]
fn plain_expressions_still_evaluate() {
    assert!((parse_and_eval_units("2+3*4").unwrap() - 14.0).abs() < 1e-12);
    assert!((parse_and_eval_units("(1+2)^2").unwrap() - 9.0).abs() < 1e-12);
}

#[test]
fn an_incomplete_conversion_is_an_error_not_a_wrong_answer() {
    assert!(parse_and_eval_units("10 km to").is_err());
    assert!(parse_and_eval_units("10 to m").is_err());
}

// ============================================================================
// Composition and solving
// ============================================================================

use kaltui::{evaluate, solve_for_x};

#[test]
fn a_conversion_in_brackets_is_a_term_like_any_other() {
    assert!((evaluate("(10 km to mi) + 10").unwrap() - 16.213_711_922).abs() < 1e-6);
    assert!((evaluate("2 * (1 kg to g)").unwrap() - 2000.0).abs() < 1e-9);
    assert!((evaluate("(1 kg to g) + (1 km to m)").unwrap() - 2000.0).abs() < 1e-9);
}

#[test]
fn nested_brackets_around_a_conversion_still_work() {
    assert!((evaluate("((1 km to m) + 1000) * 2").unwrap() - 4000.0).abs() < 1e-9);
}

#[test]
fn solves_a_linear_equation() {
    assert!((solve_for_x("2x + 3 = 7").unwrap() - 2.0).abs() < 1e-9);
    assert!((solve_for_x("x = 5").unwrap() - 5.0).abs() < 1e-9);
    assert!((solve_for_x("(x + 1) / 2 = 5").unwrap() - 9.0).abs() < 1e-9);
    assert!((solve_for_x("3x = x + 8").unwrap() - 4.0).abs() < 1e-9);
}

#[test]
fn an_equation_without_a_unique_solution_says_so() {
    assert_eq!(solve_for_x("x = x"), Err("Any value of x works"));
    assert_eq!(solve_for_x("x + 1 = x"), Err("No solution"));
}

#[test]
fn a_non_linear_equation_is_refused_rather_than_answered_wrongly() {
    // Two evaluations cannot solve this, and guessing would be worse than
    // saying so.
    assert_eq!(solve_for_x("x^2 = 4"), Err("Not a linear equation"));
}

#[test]
fn solving_composes_with_units() {
    // 1 km converts to 1000 m, so x is 500.
    assert!((solve_for_x("2x = 1 km to m").unwrap() - 500.0).abs() < 1e-9);
}

#[test]
fn expressions_without_an_equals_sign_are_untouched() {
    assert!((evaluate("2+3*4").unwrap() - 14.0).abs() < 1e-12);
    assert!((evaluate("10 km to mi").unwrap() - 6.213_711_922).abs() < 1e-6);
}

#[test]
fn an_equation_can_actually_be_typed() {
    // '=' used to trigger evaluation instead of being inserted, so an
    // equation could never be entered and solving was unreachable.
    for c in "2x+3=7".chars() {
        assert!(
            kaltui::remap_expr_char(c).is_some(),
            "'{c}' cannot be typed into an expression"
        );
    }
}

#[test]
fn every_unit_name_can_be_typed() {
    for unit in ["km", "mi", "yd", "lb", "oz", "kg", "gib", "min", "c", "f"] {
        for c in unit.chars() {
            assert!(
                kaltui::remap_expr_char(c).is_some_and(|m| m == c),
                "'{c}' of unit \"{unit}\" does not type as itself"
            );
        }
    }
}

// ============================================================================
// Input filter: what a key does versus what an expression needs
// ============================================================================

#[test]
fn characters_the_evaluator_needs_all_survive_typing() {
    // Every character appearing in a documented example must reach the field.
    for example in [
        "2+3*4",
        "(1+2)^2",
        "1'000'000+1",
        "10 km to mi",
        "(10 km to mi) + 10",
        "2x + 3 = 7",
        "100 f to c",
    ] {
        for c in example.chars() {
            let mapped = kaltui::remap_expr_char(c);
            assert!(mapped.is_some(), "'{c}' in \"{example}\" cannot be typed");
        }
    }
}

#[test]
fn typed_examples_evaluate_after_going_through_the_filter() {
    // Type each example the way a keypress would, then evaluate the result.
    // This is the path a user takes; testing the evaluator alone missed that
    // '=' and 'y' never reached it.
    let cases = [("2+3*4", 14.0), ("2x+3=7", 2.0), ("(1 km to m)+5", 1005.0)];

    for (typed, expected) in cases {
        let entered: String = typed.chars().filter_map(kaltui::remap_expr_char).collect();
        let value = kaltui::evaluate(&entered)
            .unwrap_or_else(|e| panic!("typing \"{typed}\" gave \"{entered}\", which failed: {e}"));
        assert!(
            (value - expected).abs() < 1e-9,
            "typing \"{typed}\" gave {value}, expected {expected}"
        );
    }
}

#[test]
fn the_multiplication_aliases_still_work() {
    assert_eq!(kaltui::remap_expr_char(':'), Some('/'));
    // 'x' is the unknown now, so it must type as itself.
    assert_eq!(kaltui::remap_expr_char('x'), Some('x'));
}

#[test]
fn keys_that_are_not_expression_characters_are_rejected() {
    for c in ['?', '!', '@', '\n', '\t'] {
        assert!(
            kaltui::remap_expr_char(c).is_none(),
            "'{c}' should not enter the expression"
        );
    }
}
