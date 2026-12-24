//! `grid` and `checks`: a model gives four corners, and Leap works out the lines and the squares.

/// The lines to run instead of `line`; None when it is another command.
pub fn expand(line: &str) -> Option<Result<Vec<String>, String>> {
    let (verb, rest) = line.split_once(' ')?;
    matches!(verb, "grid" | "checks").then(|| lines(verb, rest))
}

fn lines(verb: &str, rest: &str) -> Result<Vec<String>, String> {
    let usage =
        || format!("{verb} needs 4 corners and 2 counts from 1 to 12: {verb} X1 Y1 X2 Y2 X3 Y3 X4 Y4 COLUMNS ROWS");
    let n: Vec<f64> = rest
        .split_whitespace()
        .map(|w| w.parse().map_err(|_| usage()))
        .collect::<Result<_, _>>()?;
    let [ax, ay, bx, by, cx, cy, dx, dy, columns, rows] = n[..] else {
        return Err(usage());
    };
    let count = 1.0..=12.0;
    if !n.iter().all(|v| v.is_finite()) || !count.contains(&columns) || !count.contains(&rows) {
        return Err(usage());
    }
    // u from left to right, v from the first edge (A to B) to the opposite one (D to C).
    let at = |u: f64, v: f64| {
        let mix = |a: f64, b: f64, c: f64, d: f64| (a * (1.0 - u) + b * u) * (1.0 - v) + (d * (1.0 - u) + c * u) * v;
        format!("{} {}", mix(ax, bx, cx, dx).round(), mix(ay, by, cy, dy).round())
    };
    let (columns, rows) = (columns as u32, rows as u32);
    let part = |i: u32, of: u32| f64::from(i) / f64::from(of);
    if verb == "checks" {
        let middle = |i: u32, of: u32| (f64::from(i) + 0.5) / f64::from(of);
        // The square nearest the viewer on the left is dark, as on a real board.
        let mut out: Vec<String> = (0..rows)
            .flat_map(|r| (0..columns).map(move |c| (r, c)))
            .filter(|(r, c)| (rows - 1 - r + c) % 2 == 0)
            .map(|(r, c)| format!("click {}", at(middle(c, columns), middle(r, rows))))
            .collect();
        out.extend(out.first().cloned()); // again, as with the outline below
        return Ok(out);
    }
    let outline = format!(
        "stroke {} {} {} {} {}",
        at(0.0, 0.0),
        at(1.0, 0.0),
        at(1.0, 1.0),
        at(0.0, 1.0),
        at(0.0, 0.0)
    );
    let mut out = vec![outline.clone()];
    out.extend((1..columns).map(|i| format!("stroke {} {}", at(part(i, columns), 0.0), at(part(i, columns), 1.0))));
    out.extend((1..rows).map(|i| format!("stroke {} {}", at(0.0, part(i, rows)), at(1.0, part(i, rows)))));
    // Again: an open tool menu swallows the first stroke, and through a gap in the outline a fill covers everything.
    out.push(outline);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_has_all_its_lines_and_dark_squares() {
        let grid = expand("grid 200 100 400 100 500 300 100 300 8 8").unwrap().unwrap();
        assert_eq!(grid.len(), 1 + 7 + 7 + 1);
        assert_eq!(grid.first(), grid.last());
        assert_eq!(grid[0], "stroke 200 100 400 100 500 300 100 300 200 100");
        assert_eq!(grid[4], "stroke 300 100 300 300", "the middle line");
        assert_eq!(grid[11], "stroke 150 200 450 200");
        let checks = expand("checks 0 0 80 0 80 80 0 80 8 8").unwrap().unwrap();
        assert_eq!(checks.len(), 33);
        assert_eq!(checks.first(), checks.last());
        assert!(checks.contains(&"click 5 75".into()) && !checks.contains(&"click 15 75".into()));
        assert_eq!(checks.iter().collect::<std::collections::HashSet<_>>().len(), 32);
    }

    #[test]
    fn other_lines_and_bad_numbers() {
        assert_eq!(expand("stroke 1 2 3 4"), None);
        assert_eq!(expand("done"), None);
        for bad in [
            "grid 1 2 3 4",
            "grid 0 0 8 0 8 8 0 8 8 0",
            "checks 0 0 8 0 8 8 0 8 99 8",
            "grid 0 0 8 0 8 8 0 nan 8 8",
            "grid a",
        ] {
            assert!(expand(bad).unwrap().is_err(), "{bad}");
        }
    }
}
