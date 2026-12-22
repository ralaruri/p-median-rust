//! The p-median model and two solvers: an exact MILP and a fast interchange heuristic.
//!
//! Model, as in the Python version:
//!
//! ```text
//! minimize    sum_i sum_j c[i][j] * y[i][j]
//! subject to  sum_j x[j]   = p
//!             sum_j y[i][j] = 1        for every demand i
//!             y[i][j] <= x[j]          for every i, j
//!             x[j] = 1                 for every fixed (existing) facility j
//!             x binary, 0 <= y <= 1
//! ```
//!
//! `y` can be continuous: once `x` is integral, sending each demand to its nearest
//! open facility is optimal, so that is how assignments are reported.

use std::time::Instant;

use good_lp::{
    Expression, ProblemVariables, ResolutionError, Solution as _, SolutionStatus, SolverModel,
    Variable, WithTimeLimit, constraint, microlp, variable,
};

use crate::data::CostMatrix;

/// Errors from setting up or solving a problem.
#[derive(Debug, thiserror::Error)]
pub enum SolveError {
    /// The parameters do not describe a solvable problem.
    #[error("invalid problem: {0}")]
    Invalid(String),
    /// The MILP solver failed.
    #[error("solver failed: {0}")]
    Solver(#[from] ResolutionError),
}

/// A validated p-median instance.
#[derive(Debug, Clone)]
pub struct Problem<'a> {
    matrix: &'a CostMatrix,
    p: usize,
    fixed: Vec<usize>,
}

impl<'a> Problem<'a> {
    /// Creates an instance that opens `p` facilities, always including the facility
    /// columns in `fixed`.
    ///
    /// # Errors
    ///
    /// Returns [`SolveError::Invalid`] if `p` is zero or exceeds the number of
    /// facilities, a fixed index is out of range, or more than `p` are fixed.
    pub fn new(matrix: &'a CostMatrix, p: usize, fixed: &[usize]) -> Result<Self, SolveError> {
        let n = matrix.n_facilities();
        if p == 0 || p > n {
            return Err(SolveError::Invalid(format!(
                "p must be between 1 and {n}, got {p}"
            )));
        }
        let mut fixed = fixed.to_vec();
        fixed.sort_unstable();
        fixed.dedup();
        if let Some(&bad) = fixed.iter().find(|&&j| j >= n) {
            return Err(SolveError::Invalid(format!(
                "fixed facility index {bad} out of range"
            )));
        }
        if fixed.len() > p {
            return Err(SolveError::Invalid(format!(
                "{} facilities are fixed but p is {p}",
                fixed.len()
            )));
        }
        Ok(Self { matrix, p, fixed })
    }

    /// The cost matrix.
    #[must_use]
    pub fn matrix(&self) -> &CostMatrix {
        self.matrix
    }

    /// Number of facilities to open.
    #[must_use]
    pub fn p(&self) -> usize {
        self.p
    }

    /// Facility columns that must be open, sorted.
    #[must_use]
    pub fn fixed(&self) -> &[usize] {
        &self.fixed
    }
}

/// How good a solution is known to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Proven optimal by the exact solver.
    Optimal,
    /// Feasible, with no optimality proof (heuristic, or exact solver stopped early).
    Feasible,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Optimal => "Optimal",
            Self::Feasible => "Feasible (not proven optimal)",
        })
    }
}

/// A solved instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// Open facility columns, sorted.
    pub medians: Vec<usize>,
    /// For each demand row, the facility column serving it (its nearest open one).
    pub assignment: Vec<usize>,
    /// Total cost of the assignment.
    pub objective: f64,
    /// Whether optimality is proven.
    pub status: Status,
    /// Wall-clock solve time in seconds.
    pub seconds: f64,
}

impl Solution {
    fn from_medians(
        problem: &Problem<'_>,
        mut medians: Vec<usize>,
        status: Status,
        start: Instant,
    ) -> Self {
        medians.sort_unstable();
        let m = problem.matrix;
        let mut objective = 0.0;
        let assignment = (0..m.n_demand())
            .map(|i| {
                let row = m.row(i);
                let best = medians
                    .iter()
                    .copied()
                    .min_by(|&a, &b| row[a].total_cmp(&row[b]))
                    .unwrap_or(0);
                objective += row[best];
                best
            })
            .collect();
        Self {
            medians,
            assignment,
            objective,
            status,
            seconds: start.elapsed().as_secs_f64(),
        }
    }
}

/// Nearest and second-nearest open facility for each demand.
struct Nearest {
    first: Vec<usize>,
    d1: Vec<f64>,
    d2: Vec<f64>,
}

impl Nearest {
    fn compute(m: &CostMatrix, open: &[usize]) -> Self {
        let n = m.n_demand();
        let (mut first, mut d1, mut d2) =
            (vec![0; n], vec![f64::INFINITY; n], vec![f64::INFINITY; n]);
        for i in 0..n {
            let row = m.row(i);
            for &j in open {
                let c = row[j];
                if c < d1[i] {
                    d2[i] = d1[i];
                    d1[i] = c;
                    first[i] = j;
                } else if c < d2[i] {
                    d2[i] = c;
                }
            }
        }
        Self { first, d1, d2 }
    }
}

/// Solves with greedy construction followed by Teitz-Bart vertex interchange.
///
/// Fast (well under a second for thousands of points) and usually optimal or very
/// close, but without proof. Fixed facilities are never swapped out.
#[must_use]
pub fn solve_heuristic(problem: &Problem<'_>) -> Solution {
    let start = Instant::now();
    let m = problem.matrix;
    let (nd, nf) = (m.n_demand(), m.n_facilities());
    let mut is_open = vec![false; nf];
    let mut open = problem.fixed.clone();
    for &j in &open {
        is_open[j] = true;
    }

    // Greedy: repeatedly add the facility that lowers total cost the most.
    let mut best = vec![f64::INFINITY; nd];
    for &j in &open {
        for (i, b) in best.iter_mut().enumerate() {
            *b = b.min(m.cost(i, j));
        }
    }
    while open.len() < problem.p {
        let mut pick = None;
        let mut pick_cost = f64::INFINITY;
        for j in (0..nf).filter(|&j| !is_open[j]) {
            let total: f64 = (0..nd).map(|i| best[i].min(m.cost(i, j))).sum();
            if total < pick_cost || pick.is_none() {
                pick = Some(j);
                pick_cost = total;
            }
        }
        let Some(j) = pick else { break };
        is_open[j] = true;
        open.push(j);
        for (i, b) in best.iter_mut().enumerate() {
            *b = b.min(m.cost(i, j));
        }
    }

    // Interchange: swap an open, non-fixed facility for a closed one while it helps.
    let mut is_fixed = vec![false; nf];
    for &j in &problem.fixed {
        is_fixed[j] = true;
    }
    let mut near = Nearest::compute(m, &open);
    let mut current: f64 = near.d1.iter().sum();
    loop {
        let mut improved = false;
        'search: for slot in 0..open.len() {
            let out = open[slot];
            if is_fixed[out] {
                continue;
            }
            for cand in (0..nf).filter(|&j| !is_open[j]) {
                let total: f64 = (0..nd)
                    .map(|i| {
                        let keep = if near.first[i] == out {
                            near.d2[i]
                        } else {
                            near.d1[i]
                        };
                        keep.min(m.cost(i, cand))
                    })
                    .sum();
                if total < current - 1e-9 * current.abs().max(1.0) {
                    is_open[out] = false;
                    is_open[cand] = true;
                    open[slot] = cand;
                    near = Nearest::compute(m, &open);
                    current = near.d1.iter().sum();
                    improved = true;
                    break 'search;
                }
            }
        }
        if !improved {
            break;
        }
    }
    Solution::from_medians(problem, open, Status::Feasible, start)
}

/// Solves the MILP exactly with the pure-Rust `microlp` branch-and-bound solver.
///
/// The heuristic solution is used as a warm start. With `time_limit` (seconds), the
/// solver stops early and returns its best solution with [`Status::Feasible`].
///
/// # Errors
///
/// Returns [`SolveError::Solver`] if the solver fails or finds no solution in time.
pub fn solve_exact(problem: &Problem<'_>, time_limit: Option<f64>) -> Result<Solution, SolveError> {
    let start = Instant::now();
    let m = problem.matrix;
    let (nd, nf) = (m.n_demand(), m.n_facilities());
    let warm = solve_heuristic(problem);
    let mut warm_open = vec![false; nf];
    for &j in &warm.medians {
        warm_open[j] = true;
    }

    let mut vars = ProblemVariables::new();
    let x: Vec<Variable> = (0..nf)
        .map(|j| {
            let def = variable()
                .binary()
                .initial(if warm_open[j] { 1.0 } else { 0.0 });
            vars.add(if problem.fixed.contains(&j) {
                def.min(1.0)
            } else {
                def
            })
        })
        .collect();
    let y: Vec<Vec<Variable>> = (0..nd)
        .map(|i| {
            (0..nf)
                .map(|j| {
                    let v = if warm.assignment[i] == j { 1.0 } else { 0.0 };
                    vars.add(variable().min(0.0).max(1.0).initial(v))
                })
                .collect()
        })
        .collect();

    let objective: Expression = (0..nd)
        .flat_map(|i| (0..nf).map(move |j| (i, j)))
        .map(|(i, j)| m.cost(i, j) * y[i][j])
        .sum();
    let mut model = vars.minimise(objective).using(microlp);
    if let Some(seconds) = time_limit {
        model = model.with_time_limit(seconds);
    }
    let open_count: Expression = x.iter().copied().sum();
    model = model.with(constraint!(open_count == problem.p as f64));
    for row in &y {
        let assigned: Expression = row.iter().copied().sum();
        model = model.with(constraint!(assigned == 1.0));
        for (&yij, &xj) in row.iter().zip(&x) {
            model = model.with(constraint!(yij <= xj));
        }
    }

    let solved = model.solve()?;
    let status = match solved.status() {
        SolutionStatus::Optimal => Status::Optimal,
        _ => Status::Feasible,
    };
    let medians: Vec<usize> = (0..nf).filter(|&j| solved.value(x[j]) > 0.5).collect();
    if medians.len() != problem.p {
        return Err(SolveError::Invalid(format!(
            "solver returned {} open facilities, expected {}",
            medians.len(),
            problem.p
        )));
    }
    let exact = Solution::from_medians(problem, medians, status, start);
    // A time-limited run can stop above the warm start; never report worse.
    if exact.status == Status::Feasible && warm.objective < exact.objective {
        return Ok(Solution {
            seconds: start.elapsed().as_secs_f64(),
            ..warm
        });
    }
    Ok(exact)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix(n_d: usize, n_f: usize, costs: Vec<f64>) -> CostMatrix {
        let ids = |n: usize| (0..n).map(|k| k.to_string()).collect();
        CostMatrix::new(ids(n_d), ids(n_f), costs).expect("matrix")
    }

    /// Deterministic pseudo-random points on a line-free plane, as a square matrix.
    fn random_instance(n: usize, seed: u64) -> CostMatrix {
        let mut s = seed;
        let mut next = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 11) as f64 / (1u64 << 53) as f64
        };
        let pts: Vec<(f64, f64, f64)> = (0..n)
            .map(|_| (next() * 100.0, next() * 100.0, 1.0 + next() * 9.0))
            .collect();
        let costs = pts
            .iter()
            .flat_map(|a| {
                pts.iter()
                    .map(move |b| a.2 * ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt())
            })
            .collect();
        matrix(n, n, costs)
    }

    fn brute_force(problem: &Problem<'_>) -> f64 {
        let m = problem.matrix();
        let nf = m.n_facilities();
        let mut best = f64::INFINITY;
        for mask in 0u32..(1 << nf) {
            if mask.count_ones() as usize != problem.p()
                || problem.fixed().iter().any(|&j| mask & (1 << j) == 0)
            {
                continue;
            }
            let open: Vec<usize> = (0..nf).filter(|&j| mask & (1 << j) != 0).collect();
            let total: f64 = (0..m.n_demand())
                .map(|i| {
                    open.iter()
                        .map(|&j| m.cost(i, j))
                        .fold(f64::INFINITY, f64::min)
                })
                .sum();
            best = best.min(total);
        }
        best
    }

    #[test]
    fn validates_parameters() {
        let m = matrix(2, 2, vec![0.0, 1.0, 1.0, 0.0]);
        assert!(Problem::new(&m, 0, &[]).is_err());
        assert!(Problem::new(&m, 3, &[]).is_err());
        assert!(Problem::new(&m, 1, &[0, 1]).is_err());
        assert!(Problem::new(&m, 1, &[5]).is_err());
        assert_eq!(Problem::new(&m, 2, &[1, 1]).expect("ok").fixed(), &[1]);
    }

    #[test]
    fn exact_and_heuristic_match_brute_force() {
        for (seed, p, fixed) in [
            (1, 3, vec![]),
            (2, 4, vec![0, 5]),
            (3, 2, vec![7]),
            (4, 5, vec![]),
        ] {
            let m = random_instance(12, seed);
            let problem = Problem::new(&m, p, &fixed).expect("problem");
            let want = brute_force(&problem);
            let exact = solve_exact(&problem, None).expect("exact");
            assert_eq!(exact.status, Status::Optimal);
            assert!(
                (exact.objective - want).abs() < 1e-6,
                "seed {seed}: {} vs {want}",
                exact.objective
            );
            assert_eq!(exact.medians.len(), p);
            assert!(fixed.iter().all(|j| exact.medians.contains(j)));
            let heur = solve_heuristic(&problem);
            assert!(heur.objective >= want - 1e-6);
            assert!(
                heur.objective <= want * 1.05,
                "seed {seed}: heuristic {} vs {want}",
                heur.objective
            );
            assert!(fixed.iter().all(|j| heur.medians.contains(j)));
        }
    }

    #[test]
    fn assignment_is_nearest_open() {
        let m = random_instance(20, 9);
        let sol = solve_heuristic(&Problem::new(&m, 4, &[]).expect("problem"));
        for (i, &j) in sol.assignment.iter().enumerate() {
            assert!(sol.medians.contains(&j));
            assert!(sol.medians.iter().all(|&k| m.cost(i, j) <= m.cost(i, k)));
        }
    }

    #[test]
    fn rectangular_matrix() {
        // 3 demands, 2 candidate sites.
        let m = matrix(3, 2, vec![1.0, 9.0, 2.0, 8.0, 7.0, 1.0]);
        let sol = solve_exact(&Problem::new(&m, 1, &[]).expect("problem"), None).expect("exact");
        assert_eq!(sol.medians, vec![0]);
        assert!((sol.objective - 10.0).abs() < 1e-9);
    }
}
