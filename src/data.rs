//! Reading points and cost matrices from CSV, and writing results.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::geo::great_circle_miles;

/// Errors from reading or writing input and output files.
#[derive(Debug, thiserror::Error)]
pub enum DataError {
    /// The CSV reader or writer failed (I/O or malformed CSV).
    #[error("{path}: {source}")]
    Csv {
        /// File being read or written.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: csv::Error,
    },
    /// A value in the file is missing or invalid.
    #[error("{path}, line {line}: {message}")]
    Invalid {
        /// File being read.
        path: PathBuf,
        /// 1-based line number in the file.
        line: u64,
        /// What is wrong.
        message: String,
    },
    /// The file has a structural problem not tied to one line.
    #[error("{path}: {message}")]
    Structure {
        /// File being read.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A matrix was built from inconsistent parts.
    #[error("invalid matrix: {0}")]
    Matrix(String),
}

/// A location that is both a demand point and a candidate facility site.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    /// Unique identifier, used in the matrix headers and outputs.
    pub id: String,
    /// Display name; defaults to the id.
    pub name: String,
    /// Latitude in decimal degrees.
    pub lat: f64,
    /// Longitude in decimal degrees.
    pub lon: f64,
    /// Demand weight such as population; defaults to 1.
    pub weight: f64,
    /// Whether a facility already exists here and must stay open.
    pub existing: bool,
}

fn csv_err(path: &Path) -> impl FnOnce(csv::Error) -> DataError + '_ {
    move |source| DataError::Csv {
        path: path.to_path_buf(),
        source,
    }
}

fn invalid(path: &Path, line: u64, message: impl Into<String>) -> DataError {
    DataError::Invalid {
        path: path.to_path_buf(),
        line,
        message: message.into(),
    }
}

fn parse_f64(path: &Path, line: u64, field: &str, raw: &str) -> Result<f64, DataError> {
    let value: f64 = raw
        .trim()
        .parse()
        .map_err(|_| invalid(path, line, format!("{field} {raw:?} is not a number")))?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(invalid(
            path,
            line,
            format!("{field} {raw:?} is not finite"),
        ))
    }
}

fn parse_bool(path: &Path, line: u64, raw: &str) -> Result<bool, DataError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "n" => Ok(false),
        "1" | "true" | "yes" | "y" => Ok(true),
        _ => Err(invalid(
            path,
            line,
            format!("existing {raw:?} is not a yes/no value"),
        )),
    }
}

/// Reads points from a CSV file with a header row.
///
/// Columns are matched by name, case-insensitively: `id` (required), `lat` or
/// `latitude` (required), `lon`, `lng` or `longitude` (required), `name`,
/// `weight` or `population` (default 1), and `existing` (`1`/`true`/`yes`, default no).
///
/// # Errors
///
/// Returns [`DataError`] if the file cannot be read, a required column is missing,
/// a value is invalid, an id repeats, or the file has no points.
pub fn read_points(path: &Path) -> Result<Vec<Point>, DataError> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_path(path)
        .map_err(csv_err(path))?;
    let headers = reader.headers().map_err(csv_err(path))?.clone();
    let find = |names: &[&str]| {
        headers.iter().position(|h| {
            names
                .iter()
                .any(|n| h.trim_start_matches('\u{feff}').eq_ignore_ascii_case(n))
        })
    };
    let require = |names: &[&str]| {
        find(names).ok_or_else(|| DataError::Structure {
            path: path.to_path_buf(),
            message: format!("missing column {:?}", names[0]),
        })
    };
    let id_col = require(&["id"])?;
    let lat_col = require(&["lat", "latitude"])?;
    let lon_col = require(&["lon", "lng", "long", "longitude"])?;
    let name_col = find(&["name"]);
    let weight_col = find(&["weight", "population", "pop"]);
    let existing_col = find(&["existing"]);

    let mut points = Vec::new();
    let mut seen = HashSet::new();
    for record in reader.records() {
        let record = record.map_err(csv_err(path))?;
        let line = record.position().map_or(0, csv::Position::line);
        let get = |col: usize| record.get(col).unwrap_or("");
        let id = get(id_col).to_string();
        if id.is_empty() {
            return Err(invalid(path, line, "id is empty"));
        }
        if !seen.insert(id.clone()) {
            return Err(invalid(
                path,
                line,
                format!("id {id:?} appears more than once"),
            ));
        }
        let lat = parse_f64(path, line, "lat", get(lat_col))?;
        let lon = parse_f64(path, line, "lon", get(lon_col))?;
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return Err(invalid(path, line, "coordinates out of range"));
        }
        let weight = match weight_col.map(get).filter(|s| !s.is_empty()) {
            Some(raw) => parse_f64(path, line, "weight", raw)?,
            None => 1.0,
        };
        if weight < 0.0 {
            return Err(invalid(path, line, "weight is negative"));
        }
        let existing = match existing_col {
            Some(col) => parse_bool(path, line, get(col))?,
            None => false,
        };
        let name = name_col
            .map(get)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        points.push(Point {
            id,
            name,
            lat,
            lon,
            weight,
            existing,
        });
    }
    if points.is_empty() {
        return Err(DataError::Structure {
            path: path.to_path_buf(),
            message: "no points".into(),
        });
    }
    Ok(points)
}

/// An origin-destination cost matrix: rows are demand points, columns are candidate
/// facilities, and each cell is the cost of serving that demand from that facility.
#[derive(Debug, Clone, PartialEq)]
pub struct CostMatrix {
    demand_ids: Vec<String>,
    facility_ids: Vec<String>,
    /// Row-major, `demand_ids.len() * facility_ids.len()` values.
    costs: Vec<f64>,
}

impl CostMatrix {
    /// Builds a matrix from row-major costs.
    ///
    /// # Errors
    ///
    /// Returns [`DataError::Matrix`] if a dimension is zero, the cost count does not
    /// match, a cost is not finite, or an id repeats.
    pub fn new(
        demand_ids: Vec<String>,
        facility_ids: Vec<String>,
        costs: Vec<f64>,
    ) -> Result<Self, DataError> {
        if demand_ids.is_empty() || facility_ids.is_empty() {
            return Err(DataError::Matrix(
                "needs at least one demand and one facility".into(),
            ));
        }
        if costs.len() != demand_ids.len() * facility_ids.len() {
            return Err(DataError::Matrix(format!(
                "expected {} costs, got {}",
                demand_ids.len() * facility_ids.len(),
                costs.len()
            )));
        }
        if costs.iter().any(|c| !c.is_finite()) {
            return Err(DataError::Matrix("costs must be finite".into()));
        }
        for (kind, ids) in [("demand", &demand_ids), ("facility", &facility_ids)] {
            let mut seen = HashSet::new();
            if let Some(dup) = ids.iter().find(|id| !seen.insert(id.as_str())) {
                return Err(DataError::Matrix(format!("{kind} id {dup:?} repeats")));
            }
        }
        Ok(Self {
            demand_ids,
            facility_ids,
            costs,
        })
    }

    /// Builds a square matrix of great-circle miles between every pair of points.
    /// With `weighted`, each row is multiplied by that demand point's weight, as the
    /// population-weighted run of the Python version did.
    ///
    /// # Errors
    ///
    /// Returns [`DataError::Matrix`] if `points` is empty or ids repeat.
    pub fn from_points(points: &[Point], weighted: bool) -> Result<Self, DataError> {
        let ids: Vec<String> = points.iter().map(|p| p.id.clone()).collect();
        let mut costs = Vec::with_capacity(points.len() * points.len());
        for d in points {
            let w = if weighted { d.weight } else { 1.0 };
            costs.extend(
                points
                    .iter()
                    .map(|f| w * great_circle_miles(d.lat, d.lon, f.lat, f.lon)),
            );
        }
        Self::new(ids.clone(), ids, costs)
    }

    /// Reads a matrix CSV: the header is a corner label followed by facility ids,
    /// and each row is a demand id followed by one cost per facility.
    ///
    /// # Errors
    ///
    /// Returns [`DataError`] if the file cannot be read, a row has the wrong length,
    /// or a cost is not a finite number.
    pub fn read_csv(path: &Path) -> Result<Self, DataError> {
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_path(path)
            .map_err(csv_err(path))?;
        let headers = reader.headers().map_err(csv_err(path))?.clone();
        let facility_ids: Vec<String> = headers.iter().skip(1).map(str::to_string).collect();
        let mut demand_ids = Vec::new();
        let mut costs = Vec::new();
        for record in reader.records() {
            let record = record.map_err(csv_err(path))?;
            let line = record.position().map_or(0, csv::Position::line);
            let mut fields = record.iter();
            demand_ids.push(fields.next().unwrap_or("").to_string());
            for (j, raw) in fields.enumerate() {
                let column = facility_ids.get(j).map_or("?", String::as_str);
                costs.push(parse_f64(
                    path,
                    line,
                    &format!("cost for facility {column}"),
                    raw,
                )?);
            }
        }
        Self::new(demand_ids, facility_ids, costs).map_err(|e| DataError::Structure {
            path: path.to_path_buf(),
            message: e.to_string(),
        })
    }

    /// Writes the matrix in the format [`CostMatrix::read_csv`] reads.
    ///
    /// # Errors
    ///
    /// Returns [`DataError::Csv`] if the file cannot be written.
    pub fn write_csv(&self, path: &Path) -> Result<(), DataError> {
        let mut writer = csv::Writer::from_path(path).map_err(csv_err(path))?;
        let header = std::iter::once("ID").chain(self.facility_ids.iter().map(String::as_str));
        writer.write_record(header).map_err(csv_err(path))?;
        for (i, id) in self.demand_ids.iter().enumerate() {
            let row = std::iter::once(id.clone()).chain(self.row(i).iter().map(f64::to_string));
            writer.write_record(row).map_err(csv_err(path))?;
        }
        writer.flush().map_err(|e| csv_err(path)(e.into()))
    }

    /// Demand point ids, one per row.
    #[must_use]
    pub fn demand_ids(&self) -> &[String] {
        &self.demand_ids
    }

    /// Candidate facility ids, one per column.
    #[must_use]
    pub fn facility_ids(&self) -> &[String] {
        &self.facility_ids
    }

    /// Number of demand points (rows).
    #[must_use]
    pub fn n_demand(&self) -> usize {
        self.demand_ids.len()
    }

    /// Number of candidate facilities (columns).
    #[must_use]
    pub fn n_facilities(&self) -> usize {
        self.facility_ids.len()
    }

    /// Costs from demand `i` to every facility.
    ///
    /// # Panics
    ///
    /// Panics if `i` is out of range.
    #[must_use]
    pub fn row(&self, i: usize) -> &[f64] {
        let n = self.facility_ids.len();
        &self.costs[i * n..(i + 1) * n]
    }

    /// Cost of serving demand `i` from facility `j`.
    ///
    /// # Panics
    ///
    /// Panics if `i` or `j` is out of range.
    #[must_use]
    pub fn cost(&self, i: usize, j: usize) -> f64 {
        self.row(i)[j]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(dir: &tempfile::TempDir, name: &str, body: &str) -> PathBuf {
        let path = dir.path().join(name);
        let mut f = std::fs::File::create(&path).expect("create");
        f.write_all(body.as_bytes()).expect("write");
        path
    }

    #[test]
    fn reads_points_with_optional_columns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = write(
            &dir,
            "p.csv",
            "ID,Name,Latitude,Longitude,Population,Existing\na,Alpha,38,-78,100,yes\nb,,37,-77,,0\n",
        );
        let pts = read_points(&path).expect("read");
        assert_eq!(pts.len(), 2);
        assert_eq!(pts[0].name, "Alpha");
        assert!(pts[0].existing);
        assert_eq!(pts[0].weight, 100.0);
        assert_eq!(pts[1].name, "b");
        assert_eq!(pts[1].weight, 1.0);
        assert!(!pts[1].existing);
    }

    #[test]
    fn rejects_bad_points() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (body, needle) in [
            ("id,lat\na,1\n", "missing column \"lon\""),
            ("id,lat,lon\na,1,2\na,3,4\n", "more than once"),
            ("id,lat,lon\na,91,2\n", "out of range"),
            ("id,lat,lon\na,x,2\n", "not a number"),
            ("id,lat,lon,weight\na,1,2,-1\n", "negative"),
            ("id,lat,lon,existing\na,1,2,maybe\n", "yes/no"),
            ("id,lat,lon\n", "no points"),
        ] {
            let err = read_points(&write(&dir, "p.csv", body))
                .expect_err(body)
                .to_string();
            assert!(err.contains(needle), "{body:?}: {err}");
        }
    }

    #[test]
    fn matrix_round_trip_and_weighting() {
        let pts = vec![
            Point {
                id: "a".into(),
                name: "a".into(),
                lat: 0.0,
                lon: 0.0,
                weight: 2.0,
                existing: false,
            },
            Point {
                id: "b".into(),
                name: "b".into(),
                lat: 0.0,
                lon: 1.0,
                weight: 3.0,
                existing: false,
            },
        ];
        let plain = CostMatrix::from_points(&pts, false).expect("plain");
        let weighted = CostMatrix::from_points(&pts, true).expect("weighted");
        assert_eq!(plain.cost(0, 0), 0.0);
        assert!((weighted.cost(0, 1) - 2.0 * plain.cost(0, 1)).abs() < 1e-9);
        assert!((weighted.cost(1, 0) - 3.0 * plain.cost(1, 0)).abs() < 1e-9);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.csv");
        weighted.write_csv(&path).expect("write");
        assert_eq!(CostMatrix::read_csv(&path).expect("read"), weighted);
    }

    #[test]
    fn rejects_bad_matrix() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ragged = write(&dir, "m.csv", "ID,0,1\n0,1,2\n1,3\n");
        assert!(CostMatrix::read_csv(&ragged).is_err());
        let nan = write(&dir, "n.csv", "ID,0\n0,NaN\n");
        assert!(
            CostMatrix::read_csv(&nan)
                .expect_err("nan")
                .to_string()
                .contains("finite")
        );
        assert!(
            CostMatrix::new(
                vec!["a".into(), "a".into()],
                vec!["x".into()],
                vec![1.0, 2.0]
            )
            .is_err()
        );
    }
}
