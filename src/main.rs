//! `pmedian` command-line interface.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};

use pmedian::data::{CostMatrix, Point, read_points};
use pmedian::report::{ReportMeta, render_html, write_edges};
use pmedian::solve::{Problem, Solution, solve_exact, solve_heuristic};

/// Solve p-median facility location problems.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build an origin-destination distance matrix (great-circle miles) from points.
    Matrix {
        /// Points CSV: id, lat, lon, and optional name, weight, existing columns.
        #[arg(long)]
        points: PathBuf,
        /// Multiply each row by its demand weight.
        #[arg(long)]
        weighted: bool,
        /// Output matrix CSV.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Choose p facilities that minimize total distance to demand.
    Solve(SolveArgs),
}

#[derive(Clone, Copy, ValueEnum)]
enum Method {
    /// Mixed-integer program, proven optimal (slower on large inputs).
    Exact,
    /// Greedy plus interchange: fast, near-optimal, no proof.
    Heuristic,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("input").required(true).args(["points", "matrix"]))]
struct SolveArgs {
    /// Points CSV; the matrix is computed from it and every point is both a demand
    /// point and a candidate site. Points marked existing are kept open.
    #[arg(long)]
    points: Option<PathBuf>,
    /// Precomputed matrix CSV: header row of facility ids, then one row per demand.
    #[arg(long)]
    matrix: Option<PathBuf>,
    /// Number of facilities to open, including fixed ones.
    #[arg(short = 'p', long = "facilities", value_name = "N")]
    p: usize,
    /// Weight distances by demand (with --points).
    #[arg(long)]
    weighted: bool,
    /// Facility ids that must stay open, comma separated; integer ranges like 0-10 work.
    #[arg(long, value_delimiter = ',')]
    fixed: Vec<String>,
    /// Do not keep points marked existing open (with --points).
    #[arg(long)]
    ignore_existing: bool,
    /// Solver to use.
    #[arg(long, value_enum, default_value_t = Method::Exact)]
    method: Method,
    /// Stop the exact solver after this many seconds and keep its best answer.
    #[arg(long)]
    time_limit: Option<f64>,
    /// Write the demand-to-facility edge list CSV here.
    #[arg(long)]
    edges: Option<PathBuf>,
    /// Write an interactive HTML map here (requires --points).
    #[arg(long)]
    html: Option<PathBuf>,
    /// Title for the HTML map.
    #[arg(long, default_value = "p-median solution")]
    title: String,
    /// Print every demand-to-facility assignment.
    #[arg(long, short)]
    verbose: bool,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Matrix {
            points,
            weighted,
            out,
        } => {
            let pts = read_points(&points)?;
            let m = CostMatrix::from_points(&pts, weighted)?;
            m.write_csv(&out)?;
            println!("Wrote {0}x{0} matrix to {1}", pts.len(), out.display());
            Ok(())
        }
        Command::Solve(args) => solve(&args),
    }
}

/// Resolves `--fixed` entries (ids or integer ranges) to facility column indexes.
fn resolve_fixed(matrix: &CostMatrix, specs: &[String]) -> Result<Vec<usize>> {
    let index: HashMap<&str, usize> = matrix
        .facility_ids()
        .iter()
        .enumerate()
        .map(|(j, id)| (id.as_str(), j))
        .collect();
    let mut out = Vec::new();
    for spec in specs.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Some(&j) = index.get(spec) {
            out.push(j);
            continue;
        }
        let range = spec.split_once('-').and_then(|(a, b)| {
            Some((a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
        });
        let Some((lo, hi)) = range.filter(|(lo, hi)| lo <= hi) else {
            bail!("--fixed: no facility with id {spec:?}");
        };
        for id in lo..=hi {
            let key = id.to_string();
            let &j = index
                .get(key.as_str())
                .with_context(|| format!("--fixed: no facility with id {key:?}"))?;
            out.push(j);
        }
    }
    Ok(out)
}

fn solve(args: &SolveArgs) -> Result<()> {
    let (points, matrix): (Option<Vec<Point>>, CostMatrix) = match (&args.points, &args.matrix) {
        (Some(path), _) => {
            let pts = read_points(path)?;
            let m = CostMatrix::from_points(&pts, args.weighted)?;
            (Some(pts), m)
        }
        (None, Some(path)) => {
            if args.weighted {
                bail!("--weighted applies to --points; a matrix file is used as given");
            }
            (None, CostMatrix::read_csv(path)?)
        }
        (None, None) => bail!("give --points or --matrix"),
    };
    if args.html.is_some() && points.is_none() {
        bail!("--html needs coordinates: use --points instead of --matrix");
    }

    let mut fixed = resolve_fixed(&matrix, &args.fixed)?;
    if let Some(pts) = &points
        && !args.ignore_existing
    {
        fixed.extend(
            pts.iter()
                .enumerate()
                .filter(|(_, p)| p.existing)
                .map(|(j, _)| j),
        );
    }
    let problem = Problem::new(&matrix, args.p, &fixed)?;
    println!(
        "Demand points: {}  Candidate sites: {}  p: {}  Fixed open: {}",
        matrix.n_demand(),
        matrix.n_facilities(),
        problem.p(),
        problem.fixed().len()
    );

    let (method_name, solution) = match args.method {
        Method::Exact => ("exact", solve_exact(&problem, args.time_limit)?),
        Method::Heuristic => ("heuristic", solve_heuristic(&problem)),
    };
    print_solution(&matrix, points.as_deref(), &solution, args.verbose);

    if let Some(path) = &args.edges {
        write_edges(path, &matrix, &solution)?;
        println!("Edge list: {}", path.display());
    }
    if let (Some(path), Some(pts)) = (&args.html, &points) {
        let meta = ReportMeta {
            title: &args.title,
            method: method_name,
            weighted: args.weighted,
        };
        let html = render_html(pts, &matrix, &solution, &meta)?;
        std::fs::write(path, html).with_context(|| format!("writing {}", path.display()))?;
        println!("Map: {}", path.display());
    }
    Ok(())
}

fn print_solution(matrix: &CostMatrix, points: Option<&[Point]>, sol: &Solution, verbose: bool) {
    let label = |j: usize| {
        let id = &matrix.facility_ids()[j];
        match points.map(|p| &p[j]) {
            Some(p) if p.name != *id => format!("{} ({id})", p.name),
            _ => id.clone(),
        }
    };
    println!();
    println!("Status:    {}", sol.status);
    println!("Objective: {:.4}", sol.objective);
    println!("Time:      {:.3} s", sol.seconds);
    println!();
    let names: Vec<String> = sol
        .medians
        .iter()
        .map(|&j| {
            let tag = if points.is_some_and(|p| p[j].existing) {
                " [existing]"
            } else {
                " [new]"
            };
            format!("{}{}", label(j), if points.is_some() { tag } else { "" })
        })
        .collect();
    let width = names
        .iter()
        .map(String::len)
        .max()
        .unwrap_or(0)
        .max("p-median node".len());
    println!(
        "{:<width$}  {:>7}  {:>16}",
        "p-median node", "served", "cost"
    );
    for (&j, name) in sol.medians.iter().zip(&names) {
        let served: Vec<usize> = (0..matrix.n_demand())
            .filter(|&i| sol.assignment[i] == j)
            .collect();
        let cost: f64 = served.iter().map(|&i| matrix.cost(i, j)).sum();
        println!("{name:<width$}  {:>7}  {cost:>16.2}", served.len());
    }
    if verbose {
        println!();
        for (i, &j) in sol.assignment.iter().enumerate() {
            println!(
                "{} is connected to {}",
                matrix.demand_ids()[i],
                matrix.facility_ids()[j]
            );
        }
    }
}
