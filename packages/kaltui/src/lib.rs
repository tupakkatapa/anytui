use std::fmt::Write;

/// Validate that parentheses are balanced.
#[must_use]
pub fn validate_parens(expr: &str) -> bool {
    let mut depth = 0i32;
    for c in expr.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Parse and evaluate a mathematical expression.
///
/// Supports: `+`, `-`, `*`, `/`, `^` (power), parentheses, unary minus.
/// Thousands separators (`'`) and spaces are stripped.
///
/// # Errors
/// Returns an error for invalid expressions, unmatched parentheses, or division by zero.
pub fn parse_and_eval(expr: &str) -> Result<f64, &'static str> {
    let expr = expr.replace([' ', '\''], "");
    if expr.is_empty() {
        return Err("Empty expression");
    }

    if !validate_parens(&expr) {
        return Err("Unmatched parentheses");
    }

    parse_expr(&expr)
}

fn parse_expr(expr: &str) -> Result<f64, &'static str> {
    let bytes = expr.as_bytes();

    // Handle addition and subtraction (lowest precedence, right-to-left scan)
    let mut depth: i32 = 0;
    for (i, &c) in bytes.iter().enumerate().rev() {
        match c {
            b')' => depth += 1,
            b'(' => depth = depth.saturating_sub(1),
            b'+' | b'-' if depth == 0 && i > 0 => {
                let prev = bytes[i - 1];
                if prev != b'+' && prev != b'-' && prev != b'*' && prev != b'/' && prev != b'(' {
                    if i + 1 >= expr.len() {
                        return Err("Invalid expression");
                    }
                    let left = parse_expr(&expr[..i])?;
                    let right = parse_expr(&expr[i + 1..])?;
                    return Ok(if c == b'+' {
                        left + right
                    } else {
                        left - right
                    });
                }
            }
            _ => {}
        }
    }

    // Handle multiplication and division
    depth = 0;
    for (i, &c) in bytes.iter().enumerate().rev() {
        match c {
            b')' => depth += 1,
            b'(' => depth = depth.saturating_sub(1),
            b'*' | b'/' if depth == 0 => {
                if i == 0 || i + 1 >= expr.len() {
                    return Err("Invalid expression");
                }
                let left = parse_expr(&expr[..i])?;
                let right = parse_expr(&expr[i + 1..])?;
                return Ok(if c == b'*' {
                    left * right
                } else {
                    if right.abs() < f64::EPSILON {
                        return Err("Division by zero");
                    }
                    left / right
                });
            }
            _ => {}
        }
    }

    // Handle exponentiation (right-to-left associativity, left-to-right scan)
    depth = 0;
    for (i, &c) in bytes.iter().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'^' if depth == 0 => {
                if i == 0 || i + 1 >= expr.len() {
                    return Err("Invalid expression");
                }
                let left = parse_expr(&expr[..i])?;
                let right = parse_expr(&expr[i + 1..])?;
                let result = left.powf(right);
                if !result.is_finite() {
                    return Err("Invalid result");
                }
                return Ok(result);
            }
            _ => {}
        }
    }

    // Handle parentheses
    if expr.starts_with('(') && expr.ends_with(')') {
        return parse_expr(&expr[1..expr.len() - 1]);
    }

    // Handle unary minus
    if let Some(rest) = expr.strip_prefix('-') {
        return Ok(-parse_expr(rest)?);
    }

    // Parse number
    expr.parse::<f64>().map_err(|_| "Invalid number")
}

/// Format a number with thousands separators (apostrophe).
#[must_use]
pub fn format_number(n: f64) -> String {
    // Try to format as integer if it's a whole number
    if n.fract().abs() < f64::EPSILON
        && let Ok(int_val) = format!("{n:.0}").parse::<i64>()
    {
        return format_with_thousands(int_val);
    }

    // Fall back to decimal formatting
    let s = format!("{n:.10}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string();

    // Format the integer part with thousands separator
    if let Some(dot_pos) = s.find('.') {
        let (int_part, dec_part) = s.split_at(dot_pos);
        if let Ok(i) = int_part.parse::<i64>() {
            format!("{}{}", format_with_thousands(i), dec_part)
        } else {
            s
        }
    } else {
        s
    }
}

/// Format an integer with thousands separators (apostrophe).
#[must_use]
pub fn format_with_thousands(n: i64) -> String {
    let (negative, abs_str) = if n == i64::MIN {
        (true, "9223372036854775808".to_string())
    } else {
        (n < 0, n.abs().to_string())
    };
    let chars: Vec<char> = abs_str.chars().collect();
    let mut result = String::new();

    for (i, c) in chars.iter().enumerate() {
        if i > 0 && (chars.len() - i).is_multiple_of(3) {
            result.push('\'');
        }
        result.push(*c);
    }

    if negative {
        format!("-{result}")
    } else {
        result
    }
}

/// What a unit measures. Conversion only makes sense within one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Length,
    Mass,
    Time,
    Data,
}

/// Units and how many base units each is worth.
///
/// Bases: metre, gram, second, byte. Deliberately a short table of units that
/// come up on a desktop, not a units database.
const UNITS: &[(&str, Dimension, f64)] = &[
    // Length (base: metre)
    ("mm", Dimension::Length, 0.001),
    ("cm", Dimension::Length, 0.01),
    ("m", Dimension::Length, 1.0),
    ("km", Dimension::Length, 1000.0),
    ("in", Dimension::Length, 0.0254),
    ("ft", Dimension::Length, 0.3048),
    ("yd", Dimension::Length, 0.9144),
    ("mi", Dimension::Length, 1609.344),
    // Mass (base: gram)
    ("mg", Dimension::Mass, 0.001),
    ("g", Dimension::Mass, 1.0),
    ("kg", Dimension::Mass, 1000.0),
    ("t", Dimension::Mass, 1_000_000.0),
    ("oz", Dimension::Mass, 28.349_523_125),
    ("lb", Dimension::Mass, 453.592_37),
    // Time (base: second)
    ("s", Dimension::Time, 1.0),
    ("min", Dimension::Time, 60.0),
    ("h", Dimension::Time, 3600.0),
    ("d", Dimension::Time, 86400.0),
    // Data (base: byte; decimal and binary both, bits not supported)
    ("b", Dimension::Data, 1.0),
    ("kb", Dimension::Data, 1e3),
    ("mb", Dimension::Data, 1e6),
    ("gb", Dimension::Data, 1e9),
    ("tb", Dimension::Data, 1e12),
    ("kib", Dimension::Data, 1024.0),
    ("mib", Dimension::Data, 1_048_576.0),
    ("gib", Dimension::Data, 1_073_741_824.0),
    ("tib", Dimension::Data, 1_099_511_627_776.0),
];

/// Temperature is affine rather than a factor, so it converts via Celsius.
fn to_celsius(value: f64, unit: &str) -> Option<f64> {
    match unit {
        "c" => Some(value),
        "f" => Some((value - 32.0) * 5.0 / 9.0),
        "k" => Some(value - 273.15),
        _ => None,
    }
}

fn from_celsius(celsius: f64, unit: &str) -> Option<f64> {
    match unit {
        "c" => Some(celsius),
        "f" => Some(celsius * 9.0 / 5.0 + 32.0),
        "k" => Some(celsius + 273.15),
        _ => None,
    }
}

fn lookup(unit: &str) -> Option<(Dimension, f64)> {
    UNITS
        .iter()
        .find(|(name, _, _)| *name == unit)
        .map(|(_, dim, factor)| (*dim, *factor))
}

/// Convert `value` between two units.
///
/// # Errors
/// Returns an error for an unknown unit, or for units measuring different
/// things.
pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, &'static str> {
    let from = from.trim().to_lowercase();
    let to = to.trim().to_lowercase();

    if let (Some(celsius), Some(_)) = (to_celsius(value, &from), from_celsius(0.0, &to)) {
        return from_celsius(celsius, &to).ok_or("Unknown unit");
    }

    let (from_dim, from_factor) = lookup(&from).ok_or("Unknown unit")?;
    let (to_dim, to_factor) = lookup(&to).ok_or("Unknown unit")?;

    if from_dim != to_dim {
        return Err("Units measure different things");
    }
    Ok(value * from_factor / to_factor)
}

/// Find a conversion separator that is not inside parentheses.
///
/// Returns the byte range to cut out: everything before it is the value,
/// everything after is the target unit.
fn find_conversion(input: &str) -> Option<(usize, usize)> {
    let lower = input.to_lowercase();
    let bytes = lower.as_bytes();
    let mut depth = 0i32;

    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ if depth == 0 => {
                if lower[i..].starts_with("->") {
                    return Some((i, i + 2));
                }
                if lower[i..].starts_with(" to ") {
                    return Some((i, i + 4));
                }
            }
            _ => {}
        }
    }
    None
}

/// Replace each parenthesised group holding a conversion with its value.
///
/// This is what lets a conversion be used like any other term:
/// `(10 km to mi) + 10`. Groups are evaluated by recursion, so nesting works.
fn fold_conversion_groups(input: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(open) = rest.find('(') {
        let mut depth = 0i32;
        let mut close = None;
        for (i, c) in rest[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            return Err("Unmatched parentheses");
        };

        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..close];

        if find_conversion(inner).is_some() || inner.contains('(') {
            // Recursion handles a conversion at any depth inside the group.
            let value = parse_and_eval_units(inner)?;
            let _ = write!(out, "({value})");
        } else {
            out.push_str(&rest[open..=close]);
        }
        rest = &rest[close + 1..];
    }

    out.push_str(rest);
    Ok(out)
}

/// Evaluate an expression, converting units written as `<expr><unit> to <unit>`.
///
/// `10 km to mi`, `2*10 kg to lb` and `100 f to c` all work, and a conversion
/// in parentheses is a term like any other: `(10 km to mi) + 10`.
///
/// # Errors
/// Returns an error for an invalid expression or an unusable conversion.
pub fn parse_and_eval_units(input: &str) -> Result<f64, &'static str> {
    let Some((end, resume)) = find_conversion(input) else {
        // No conversion out here, but there may be one in a bracketed term.
        if input.contains('(') {
            let folded = fold_conversion_groups(input)?;
            return parse_and_eval(&folded);
        }
        return parse_and_eval(input);
    };

    let (left, target) = (&input[..end], input[resume..].trim());
    if target.is_empty() {
        return Err("Missing target unit");
    }

    // The source unit is the trailing run of letters on the left.
    let left = left.trim_end();
    let unit_at = left
        .rfind(|c: char| !c.is_ascii_alphabetic())
        .map_or(0, |i| i + 1);
    let (expr, source) = left.split_at(unit_at);

    if source.is_empty() {
        return Err("Missing source unit");
    }

    let value = parse_and_eval_units(expr)?;
    convert(value, source, target)
}

/// Substitute a value for the unknown `x`.
///
/// A bare `x` only; a letter either side means it belongs to a unit name. A
/// digit or closing bracket before it implies multiplication, so `2x` is `2*x`.
fn substitute_x(expr: &str, value: f64) -> String {
    let mut out = String::with_capacity(expr.len() + 8);
    let chars: Vec<char> = expr.chars().collect();

    for (i, &c) in chars.iter().enumerate() {
        if c == 'x' || c == 'X' {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1).copied();
            let attached =
                prev.is_some_and(char::is_alphabetic) || next.is_some_and(char::is_alphabetic);

            if !attached {
                if prev.is_some_and(|p| p.is_ascii_digit() || p == ')' || p == '.') {
                    out.push('*');
                }
                let _ = write!(out, "({value})");
                continue;
            }
        }
        out.push(c);
    }

    out
}

/// Solve a linear equation in `x`, such as `2x + 3 = 7`.
///
/// `lhs - rhs` is `a*x + b` when the equation is linear, so evaluating it at 0
/// and 1 yields both coefficients with no symbolic manipulation. The answer is
/// substituted back, which is what catches an equation that was not linear.
///
/// # Errors
/// Returns an error for a malformed equation, one with no unique solution, or
/// one that is not linear.
pub fn solve_for_x(input: &str) -> Result<f64, &'static str> {
    let (lhs, rhs) = input.split_once('=').ok_or("Not an equation")?;
    if rhs.contains('=') {
        return Err("Too many '=' signs");
    }

    let residual = |x: f64| -> Result<f64, &'static str> {
        let left = parse_and_eval_units(&substitute_x(lhs, x))?;
        let right = parse_and_eval_units(&substitute_x(rhs, x))?;
        Ok(left - right)
    };

    let at_zero = residual(0.0)?;
    let slope = residual(1.0)? - at_zero;

    if slope.abs() < 1e-12 {
        return if at_zero.abs() < 1e-12 {
            Err("Any value of x works")
        } else {
            Err("No solution")
        };
    }

    let x = -at_zero / slope;
    if !x.is_finite() {
        return Err("No solution");
    }

    // A non-linear equation still yields a number above; only substituting it
    // back shows that it does not actually solve anything.
    let check = residual(x)?;
    if check.abs() > 1e-6 * at_zero.abs().max(1.0) {
        return Err("Not a linear equation");
    }

    Ok(x)
}

/// Evaluate whatever was typed: an equation to solve, or an expression.
///
/// # Errors
/// Returns an error for anything that does not evaluate.
pub fn evaluate(input: &str) -> Result<f64, &'static str> {
    if input.contains('=') {
        solve_for_x(input)
    } else {
        parse_and_eval_units(input)
    }
}

/// Map a typed or pasted char to its expression equivalent; anything the
/// evaluator can't consume is dropped (':' is a common alias for '/').
#[must_use]
pub fn remap_expr_char(c: char) -> Option<char> {
    match c {
        ':' => Some('/'),
        '0'..='9'
        | 'a'..='z'
        | 'A'..='Z'
        | '.'
        | '+'
        | '-'
        | '*'
        | '/'
        | '^'
        | '('
        | ')'
        | '\''
        | '='
        | ' ' => Some(c),
        _ => None,
    }
}
