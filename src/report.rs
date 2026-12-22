//! Self-contained interactive HTML map of a solution, plus the edge-list CSV.
//!
//! The page has no external dependencies: data is embedded as JSON and drawn as SVG
//! by a small inline script, so the file opens offline in any browser.

use std::fmt::Write as _;
use std::path::Path;

use crate::data::{CostMatrix, DataError, Point};
use crate::geo::great_circle_miles;
use crate::solve::{Solution, Status};

/// Labels describing how a solution was produced, shown in the report.
#[derive(Debug, Clone)]
pub struct ReportMeta<'a> {
    /// Page title.
    pub title: &'a str,
    /// Solver name, such as `exact` or `heuristic`.
    pub method: &'a str,
    /// Whether costs were weighted by demand.
    pub weighted: bool,
}

/// Escapes text for HTML element content and attribute values.
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Encodes a JSON string literal that is also safe inside a `<script>` element.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Formats a finite number for JSON (non-finite values become 0).
fn json_number(x: f64) -> String {
    if x.is_finite() {
        format!("{x}")
    } else {
        "0".into()
    }
}

/// Renders the solution as a standalone HTML page.
///
/// `points` must be the points `matrix` was built from, in the same order.
///
/// # Errors
///
/// Returns [`DataError::Matrix`] if `points`, `matrix` and `solution` do not line up.
pub fn render_html(
    points: &[Point],
    matrix: &CostMatrix,
    solution: &Solution,
    meta: &ReportMeta<'_>,
) -> Result<String, DataError> {
    let aligned = points.len() == matrix.n_demand()
        && points.len() == matrix.n_facilities()
        && solution.assignment.len() == points.len()
        && points
            .iter()
            .zip(matrix.demand_ids())
            .all(|(p, id)| &p.id == id)
        && points
            .iter()
            .zip(matrix.facility_ids())
            .all(|(p, id)| &p.id == id);
    if !aligned {
        return Err(DataError::Matrix(
            "the map needs the points the matrix was built from, in the same order".into(),
        ));
    }

    let mut json = String::from("{");
    let _ = write!(
        json,
        "\"title\":{},\"method\":{},\"weighted\":{},\"p\":{},\"objective\":{},\"optimal\":{},\"seconds\":{},\"medians\":[{}],\"points\":[",
        json_string(meta.title),
        json_string(meta.method),
        meta.weighted,
        solution.medians.len(),
        json_number(solution.objective),
        solution.status == Status::Optimal,
        json_number(solution.seconds),
        solution
            .medians
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(","),
    );
    for (i, pt) in points.iter().enumerate() {
        let a = solution.assignment[i];
        let f = &points[a];
        if i > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            "{{\"id\":{},\"name\":{},\"lat\":{},\"lon\":{},\"w\":{},\"ex\":{},\"a\":{},\"mi\":{},\"c\":{}}}",
            json_string(&pt.id),
            json_string(&pt.name),
            json_number(pt.lat),
            json_number(pt.lon),
            json_number(pt.weight),
            pt.existing,
            a,
            json_number(great_circle_miles(pt.lat, pt.lon, f.lat, f.lon)),
            json_number(matrix.cost(i, a)),
        );
    }
    json.push_str("]}");

    // Fill placeholders positionally so user text can never be re-substituted.
    let (head, rest) = TEMPLATE.split_once("{{TITLE}}").unwrap_or((TEMPLATE, ""));
    let (mid, tail) = rest.split_once("{{DATA}}").unwrap_or((rest, ""));
    Ok([head, &escape_html(meta.title), mid, &json, tail].concat())
}

/// Writes the edge list: one row per demand point with the facility serving it.
///
/// # Errors
///
/// Returns [`DataError::Csv`] if the file cannot be written.
pub fn write_edges(path: &Path, matrix: &CostMatrix, solution: &Solution) -> Result<(), DataError> {
    let err = |source: csv::Error| DataError::Csv {
        path: path.to_path_buf(),
        source,
    };
    let mut w = csv::Writer::from_path(path).map_err(err)?;
    w.write_record(["demand", "facility", "cost"])
        .map_err(err)?;
    for (i, &j) in solution.assignment.iter().enumerate() {
        w.write_record([
            matrix.demand_ids()[i].as_str(),
            matrix.facility_ids()[j].as_str(),
            &matrix.cost(i, j).to_string(),
        ])
        .map_err(err)?;
    }
    w.flush().map_err(|e| err(e.into()))
}

const TEMPLATE: &str = include_str!("report.html");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solve::{Problem, solve_heuristic};

    #[test]
    fn json_string_is_script_safe() {
        let s = json_string("a\"b\\c</script><!--\n\u{2028}");
        assert!(!s.contains('<') && !s.contains('>'));
        assert_eq!(
            s,
            "\"a\\\"b\\\\c\\u003c/script\\u003e\\u003c!--\\u000a\\u2028\""
        );
        assert_eq!(
            escape_html("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    #[test]
    fn renders_aligned_points_only() {
        let pts: Vec<Point> = (0..4)
            .map(|k| Point {
                id: k.to_string(),
                name: format!("</script>{k}"),
                lat: 37.0 + f64::from(k),
                lon: -78.0,
                weight: 1.0,
                existing: k == 0,
            })
            .collect();
        let m = CostMatrix::from_points(&pts, false).expect("matrix");
        let sol = solve_heuristic(&Problem::new(&m, 2, &[0]).expect("problem"));
        let meta = ReportMeta {
            title: "<T>",
            method: "heuristic",
            weighted: false,
        };
        let html = render_html(&pts, &m, &sol, &meta).expect("html");
        assert!(html.contains("<title>&lt;T&gt;</title>"));
        assert_eq!(
            html.matches("</script>").count(),
            2,
            "names must not close the script"
        );
        assert!(render_html(&pts[..3], &m, &sol, &meta).is_err());
    }
}
