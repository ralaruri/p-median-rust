# pmedian

A Rust port of [p-median-python](https://github.com/ralaruri/p-median-python): solve
p-median facility location problems from the command line and get an interactive map
of the result.

Given demand points and candidate sites, the p-median problem picks `p` sites so that
the total (optionally population-weighted) distance from every demand point to its
nearest open site is as small as possible. Existing facilities can be kept open, so you
can ask "where should the next 5 go?".

| Python version | This port |
|---|---|
| `DistanceMatrix2.py` (great-circle OD matrix) | `pmedian matrix` |
| `PMedianRamziEditFinal.py` (PuLP + CBC model) | `pmedian solve --method exact` (pure-Rust `microlp` MILP) |
| hard-coded `X[0..10] == 1` | `--fixed 0-10`, or an `existing` column |
| edge-list CSV for Gephi | `--edges edges.csv` |
| NetworkX / matplotlib plot | `--html map.html` (interactive, self-contained) |
| `GecodingTesla.py` (Google Maps API) | not ported: supply lat/lon in the points CSV |

![Population-weighted solution map](docs/screenshots/map-weighted-light.png)

The map is a single offline HTML file: open it in any browser, or send it to someone
as an attachment. It needs no server, account or internet connection.

| Unweighted | Dark mode |
|---|---|
| ![Unweighted solution](docs/screenshots/map-unweighted-light.png) | ![Dark mode](docs/screenshots/map-weighted-dark.png) |

## Build

Needs a stable Rust toolchain. No C/C++ solver or cmake is required.

```bash
cargo build --release
# binary: target/release/pmedian   (or: cargo install --path .)
```

## Quick start

`examples/virginia.csv` has the 11 Virginia Tesla Superchargers from the original
project (ids 0-10, `existing=1`) and the 134 Virginia county and city 2010 Census
mean centers of population (ids 11-144, population as `weight`).

```bash
# Place 5 new sites next to the 11 existing ones (p = 16), weighted by population
pmedian solve --points examples/virginia.csv -p 16 --weighted \
  --html out/map.html --edges out/edges.csv

open out/map.html     # macOS; any browser works, offline
```

Output:

```
Demand points: 145  Candidate sites: 145  p: 16  Fixed open: 11

Status:    Optimal
Objective: 100351282.1609
Time:      0.137 s

p-median node                                 served              cost
...
Fairfax County (39) [new]                          7        9482294.55
Pittsylvania County (79) [new]                     6        5360746.08
Roanoke County (87) [new]                         11        7479253.02
Russell County (90) [new]                         10        6745203.64
Newport News city (129) [new]                     17       10097089.97
```

## Example data and outputs

| File | What it is |
|---|---|
| `examples/virginia.csv` | Input: 11 Superchargers and 134 county and city population centers |
| `examples/output/virginia-weighted.html` | Interactive map, population weighted, p = 16 |
| `examples/output/virginia-unweighted.html` | Interactive map, plain distance, p = 16 |
| `examples/output/*-edges.csv` | Demand-to-facility edge lists, for Gephi or a spreadsheet |
| `examples/output/od-matrix.csv` | 145 x 145 distance matrix in miles |
| `examples/recreate.sh` | Rebuilds everything in `examples/output` |

To reproduce all of it:

```bash
./examples/recreate.sh
```

Results:

| Run | New sites chosen | Total cost | Avg distance |
|---|---|---|---|
| Weighted | Fairfax, Pittsylvania, Roanoke, Russell Counties; Newport News city | 100,351,282 person-miles | 12.5 mi per person |
| Unweighted | Appomattox, Middlesex, Roanoke, Wise Counties; Martinsville city | 2,703.5 miles | 18.6 mi per point |

**Data sources.** Supercharger coordinates come from `TelsaNetwork.py` in the original
repo. County and independent-city centers of population and 2010 populations come from
the U.S. Census Bureau's
[2010 county centers of population](https://www2.census.gov/geo/docs/reference/cenpop2010/county/CenPop2010_Mean_CO51.txt)
for Virginia (state FIPS 51). Superchargers have `weight` 0, so they count as candidate
sites but add no demand in weighted runs.

## Commands

### `pmedian solve`

```
--points FILE        Points CSV. Every point is a demand point and a candidate site;
                     points with existing=1 are kept open.
--matrix FILE        Or: a precomputed matrix CSV (rows = demand, columns = sites).
-p, --facilities N   Facilities to open, including fixed/existing ones.
--weighted           Multiply distances by each demand point's weight (with --points).
--fixed IDS          Ids that must stay open: 3,7,12 or ranges like 0-10.
--ignore-existing    Do not force open points marked existing.
--method M           exact (default) or heuristic.
--time-limit SECS    Stop the exact solver early and keep its best answer.
--edges FILE         Write demand,facility,cost rows.
--html FILE          Write the interactive map (needs --points).
--title TEXT         Map title.
-v, --verbose        Print every "<demand> is connected to <facility>" line.
```

### `pmedian matrix`

Builds the origin-destination matrix of great-circle miles, as `DistanceMatrix2.py` did.

```bash
pmedian matrix --points examples/virginia.csv --out od.csv            # plain miles
pmedian matrix --points examples/virginia.csv --weighted --out od.csv # miles x weight
pmedian solve --matrix od.csv -p 16 --fixed 0-10
```

Use `--matrix` to bring your own costs (road distance, drive time). The format is the
one the Python script read with `pd.read_csv(..., index_col='ID')`:

```csv
ID,0,1,2
0,0,12.5,40.1
1,12.5,0,31.7
```

The matrix does not have to be square: columns are candidate sites, rows are demand.

## Input format

```csv
id,name,lat,lon,weight,existing
0,Supercharger Richmond,37.5280639,-77.3554433,0,1
11,Accomack County,37.784132,-75.641008,33164,0
```

Only `id`, `lat` and `lon` are required. Column names are case-insensitive, and
`latitude`, `longitude`/`lng` and `population` are accepted too. `weight` defaults to 1
and `existing` to no.

## The map

`--html` writes one file with the data and the drawing code embedded. It needs no
server, CDN or network access.

- Blue squares are existing facilities and orange diamonds are newly chosen ones. Gray
  dots are demand points, sized by weight, and lines show which facility serves each one.
- Hover any point to see its demand, assigned facility, distance and cost.
- Click a facility, on the map or in the table, to highlight its service area.
- Summary tiles show total cost, average and worst distance, and solver status. The
  full assignment table is under "All assignments".
- The map follows the system light or dark mode.

## Exact vs heuristic

The exact solver uses the same formulation as the Python version, with
`x[j]` binary, `y[i][j]` relaxed to [0, 1] and each demand assigned to its nearest open
site. It is warm-started from the heuristic and reports `Optimal` when proven.

Measured on this machine:

| Instance | exact | heuristic |
|---|---|---|
| Virginia, 145 points, p=16, 11 fixed | 0.14 s, optimal | <0.01 s, 1.0% above optimal (unweighted), optimal (weighted) |
| Random, 400 points, p=10, none fixed | 95 s, optimal | 0.02 s, 0.3% above optimal |

Use `exact` for up to a few hundred points. Beyond that, use `--method heuristic`
(greedy plus Teitz-Bart interchange), or `--time-limit` to cap the exact run, which
returns the better of its best answer and the warm start.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo audit
```

The tests check the exact and heuristic solvers against brute-force enumeration,
including runs with fixed facilities.
