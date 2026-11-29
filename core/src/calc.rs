//! The ResCad calculators: nearest value and voltage divider, whose search
//! strategies follow the original program, plus networks of up to four
//! resistors, three-resistor dividers, tuning an existing resistor with a
//! second one, and the trimmer circuits.  Results are returned sorted best
//! first.

use crate::eseries::{SeriesMask, neighbours};
use crate::net;

/// Upper bound on loop iterations, so absurd inputs can never hang the UI.
const MAX_STEPS: usize = 100_000;

/// Results longer than this are cut off; nobody scrolls further.
const MAX_ROWS: usize = 2000;

/// The circuit a result row describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One resistor, or a divider R1 / R2.
    Plain,
    /// R1 + R2.
    Series,
    /// R1 ∥ R2.
    Parallel,
    /// A network of two to four resistors, shaped as [`net::NETS`]`[i]`.
    Net(u8),
    /// R1, trimmer, R2 from Vin to ground, output on the wiper.
    PotDivider,
    /// Rs + P.
    PotSeries,
    /// Rs + (P ∥ Rp).
    PotSeriesShunt,
    /// (Rs + P) ∥ Rp.
    PotShunt,
    /// Divider with R1 + R2 on top, R3 at the bottom.
    DividerTopSeries,
    /// Divider with R1 ∥ R2 on top, R3 at the bottom.
    DividerTopParallel,
    /// Divider with R1 on top, R2 + R3 at the bottom.
    DividerBottomSeries,
    /// Divider with R1 on top, R2 ∥ R3 at the bottom.
    DividerBottomParallel,
    /// A two-resistor divider R1 / R2 in the R1 / R2 ∥ R3 layout, with R3
    /// not fitted.
    DividerDnp,
}

impl Kind {
    /// Short circuit description, for the results table.
    pub fn circuit(self) -> &'static str {
        match self {
            Kind::Plain => "",
            Kind::Series => "R1 + R2",
            Kind::Parallel => "R1 || R2",
            Kind::Net(i) => net::circuit(i as usize),
            Kind::PotDivider => "R1 – P – R2",
            Kind::PotSeries => "Rs + P",
            Kind::PotSeriesShunt => "Rs + P||Rp",
            Kind::PotShunt => "(Rs+P) || Rp",
            Kind::DividerTopSeries => "R1+R2 / R3",
            Kind::DividerTopParallel => "R1||R2 / R3",
            Kind::DividerBottomSeries => "R1 / R2+R3",
            Kind::DividerBottomParallel => "R1 / R2||R3",
            Kind::DividerDnp => "R1 / R2||R3, R3 DNP",
        }
    }

    /// Names of the parts in [`Row::resistors`], in order.
    pub fn labels(self, parts: usize) -> &'static [&'static str] {
        match self {
            Kind::Plain if parts == 1 => &["R"],
            Kind::Plain | Kind::Series | Kind::Parallel | Kind::DividerDnp => &["R1", "R2"],
            Kind::Net(_) => &net::LABELS[..parts.min(4)],
            Kind::DividerTopSeries
            | Kind::DividerTopParallel
            | Kind::DividerBottomSeries
            | Kind::DividerBottomParallel => &["R1", "R2", "R3"],
            Kind::PotDivider => &["R1", "P", "R2"],
            Kind::PotSeries => &["Rs", "P"],
            Kind::PotSeriesShunt | Kind::PotShunt => &["Rs", "P", "Rp"],
        }
    }

    /// Index of the trimmer in [`Row::resistors`], if there is one.
    pub fn pot_index(self) -> Option<usize> {
        match self {
            Kind::PotDivider | Kind::PotSeries | Kind::PotSeriesShunt | Kind::PotShunt => Some(1),
            _ => None,
        }
    }

    /// The top (Vin to Vout) and bottom (Vout to ground) resistance of a
    /// divider row, or `None` if the row is not a fixed divider.
    pub fn divider_legs(self, r: &[f64]) -> Option<(f64, f64)> {
        Some(match (self, r) {
            (Kind::Plain | Kind::DividerDnp, &[a, b]) => (a, b),
            (Kind::DividerTopSeries, &[a, b, c]) => (a + b, c),
            (Kind::DividerTopParallel, &[a, b, c]) => (par(a, b), c),
            (Kind::DividerBottomSeries, &[a, b, c]) => (a, b + c),
            (Kind::DividerBottomParallel, &[a, b, c]) => (a, par(b, c)),
            _ => return None,
        })
    }

    /// The resistance of a two-terminal row: a single resistor or a network.
    pub fn total(self, r: &[f64]) -> Option<f64> {
        Some(match (self, r) {
            (Kind::Plain, &[a]) => a,
            (Kind::Series, &[a, b]) => a + b,
            (Kind::Parallel, &[a, b]) => par(a, b),
            (Kind::Net(i), _) => net::NETS[i as usize].value(r),
            _ => return None,
        })
    }
}

/// One line of results.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Percentage error, or for trimmer circuits half the adjustment range as a
    /// percentage of the target (smaller is finer).
    pub error_pct: f64,
    /// The parts making up the solution, named by [`Kind::labels`].
    pub resistors: Vec<f64>,
    pub kind: Kind,
}

fn par(a: f64, b: f64) -> f64 {
    a * b / (a + b)
}

fn pct(actual: f64, wanted: f64) -> f64 {
    (actual - wanted) / wanted * 100.0
}

fn sort(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        a.error_pct
            .abs()
            .total_cmp(&b.error_pct.abs())
            .then_with(|| a.resistors[0].total_cmp(&b.resistors[0]))
    });
}

/// Like [`sort`], but on equal error fewer parts come first.
fn sort_fewest_first(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        a.error_pct
            .abs()
            .total_cmp(&b.error_pct.abs())
            .then_with(|| a.resistors.len().cmp(&b.resistors.len()))
            .then_with(|| a.resistors[0].total_cmp(&b.resistors[0]))
    });
}

fn usable(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

/// The preferred value closest to `target`, plus its neighbours either side.
pub fn nearest(mask: SeriesMask, target: f64) -> Vec<Row> {
    if mask.is_empty() || !usable(target) {
        return Vec::new();
    }
    let best = neighbours(mask, target).nearest;
    let around = neighbours(mask, best);
    let mut rows: Vec<Row> = [best, around.below, around.above]
        .into_iter()
        .map(|v| Row {
            error_pct: pct(v, target),
            resistors: vec![v],
            kind: Kind::Plain,
        })
        .collect();
    sort(&mut rows);
    rows
}

/// Error (%) below which more parts are not worth searching for: it is far
/// inside the tolerance of any resistor.
const PRECISE_ENOUGH: f64 = 0.001;

/// Results with up to `parts` resistors (1 to 4) near `target`.  One part
/// gives [`nearest`], the closest preferred value and its neighbours.  Each
/// further part only adds networks closer than everything with fewer parts
/// and within `max_err`, so the simplest way to get that close always shows;
/// once something is within [`PRECISE_ENOUGH`], no more parts are tried.
pub fn nearest_upto(mask: SeriesMask, target: f64, max_err: f64, parts: u8) -> Vec<Row> {
    let mut rows = nearest(mask, target);
    let mut best = rows
        .iter()
        .map(|r| r.error_pct.abs())
        .fold(f64::INFINITY, f64::min);
    for n in 2..=parts.min(4) as usize {
        if best < PRECISE_ENOUGH {
            break;
        }
        let more = net::search(mask, target, max_err.min(best), n);
        if let Some(first) = more.first() {
            best = best.min(first.0.abs());
        }
        rows.extend(more.into_iter().map(|(error_pct, resistors, kind)| Row {
            error_pct,
            resistors,
            kind: Kind::Net(kind as u8),
        }));
    }
    sort_fewest_first(&mut rows);
    rows
}

/// Why an existing resistor can't be tuned to the target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TuneError {
    /// A series resistor can only raise the value.
    TooLow,
    /// A parallel resistor can only lower the value.
    TooHigh,
}

/// The preferred value nearest `ideal` and its neighbours either side, each
/// rated by the total `combine` gives with it against `target`.
fn tune(
    mask: SeriesMask,
    existing: f64,
    target: f64,
    ideal: f64,
    kind: Kind,
    combine: fn(f64, f64) -> f64,
) -> Vec<Row> {
    if mask.is_empty() || !usable(ideal) {
        return Vec::new();
    }
    let best = neighbours(mask, ideal).nearest;
    let around = neighbours(mask, best);
    let mut rows: Vec<Row> = [best, around.below, around.above]
        .into_iter()
        .map(|r2| Row {
            error_pct: pct(combine(existing, r2), target),
            resistors: vec![existing, r2],
            kind,
        })
        .collect();
    sort(&mut rows);
    rows.dedup();
    rows
}

/// Tunes an existing resistor `existing` (any value) up to `target` with a
/// preferred value R2 in series: the best R2 and its neighbours.
pub fn add_series(mask: SeriesMask, existing: f64, target: f64) -> Result<Vec<Row>, TuneError> {
    if !usable(existing) || !usable(target) {
        return Ok(Vec::new());
    }
    if target <= existing {
        return Err(TuneError::TooLow);
    }
    Ok(tune(
        mask,
        existing,
        target,
        target - existing,
        Kind::Series,
        |a, b| a + b,
    ))
}

/// Tunes an existing resistor `existing` (any value) down to `target` with a
/// preferred value R2 in parallel: the best R2 and its neighbours.
pub fn add_parallel(mask: SeriesMask, existing: f64, target: f64) -> Result<Vec<Row>, TuneError> {
    if !usable(existing) || !usable(target) {
        return Ok(Vec::new());
    }
    if target >= existing {
        return Err(TuneError::TooHigh);
    }
    Ok(tune(
        mask,
        existing,
        target,
        target * existing / (existing - target),
        Kind::Parallel,
        par,
    ))
}

#[derive(Clone, Debug, PartialEq)]
pub enum DividerError {
    RatioOutOfRange,
    BadInput,
    /// The requested trim range would reach 0 or 1.
    TrimOutOfRange,
}

/// Voltage dividers Vout/Vin = R2 / (R1 + R2) ≈ `ratio`, keeping the output
/// (Thévenin) resistance R1 ∥ R2 within `[ro_min, ro_max]`.
///
/// R1 is the top resistor (Vin to Vout) and R2 the bottom (Vout to ground).
/// Since R1 ∥ R2 = R1 · ratio, R1 sweeps the range implied by the output
/// resistance limits and R2 is tried at the preferred values either side of
/// its ideal value.
pub fn divider(
    mask: SeriesMask,
    ratio: f64,
    ro_min: f64,
    ro_max: f64,
    max_err: f64,
) -> Result<Vec<Row>, DividerError> {
    if !ratio.is_finite() || ratio <= 0.0 || ratio > 0.9999 {
        return Err(DividerError::RatioOutOfRange);
    }
    if !usable(ro_min) || !usable(ro_max) {
        return Err(DividerError::BadInput);
    }
    let mut rows = Vec::new();
    if mask.is_empty() {
        return Ok(rows);
    }
    let (ro_min, ro_max) = if ro_min <= ro_max {
        (ro_min, ro_max)
    } else {
        (ro_max, ro_min)
    };

    let r1_end = neighbours(mask, ro_max / ratio).above;
    let mut r1 = neighbours(mask, ro_min / ratio).below;
    for _ in 0..MAX_STEPS {
        if r1 >= r1_end {
            break;
        }
        let ideal_r2 = ratio * r1 / (1.0 - ratio);
        let n = neighbours(mask, ideal_r2);
        let mut candidates = vec![n.below, n.above];
        if n.nearest != n.below && n.nearest != n.above {
            candidates.push(n.nearest);
        }
        for r2 in candidates {
            let ro = r1 * r2 / (r1 + r2);
            if ro < ro_min || ro > ro_max {
                continue;
            }
            let err = pct(r2 / (r1 + r2), ratio);
            if err.abs() < max_err {
                rows.push(Row {
                    error_pct: err,
                    resistors: vec![r1, r2],
                    kind: Kind::Plain,
                });
            }
        }
        r1 = neighbours(mask, r1).above;
    }
    sort(&mut rows);
    Ok(rows)
}

/// The pairs that approximate `x`, each visited once: series pairs a + b with
/// a walking down from `x` to half of it, and parallel pairs a ∥ b with a
/// walking up from `x` to twice it; b is the best match for the remainder.
/// Returns false once `steps` reaches [`MAX_STEPS`].
fn pairs(mask: SeriesMask, x: f64, steps: &mut usize, mut f: impl FnMut(bool, f64, f64)) -> bool {
    let mut a = neighbours(mask, x).below;
    while a >= x / 2.01 {
        if *steps >= MAX_STEPS {
            return false;
        }
        *steps += 1;
        if a < x {
            let b = neighbours(mask, x - a).nearest;
            f(true, a.max(b), a.min(b));
        }
        a = neighbours(mask, a).below;
    }
    let mut a = neighbours(mask, x).above;
    while a <= x * 2.01 {
        if *steps >= MAX_STEPS {
            return false;
        }
        *steps += 1;
        if a > x {
            let b = neighbours(mask, x * a / (a - x)).nearest;
            f(false, a.min(b), a.max(b));
        }
        a = neighbours(mask, a).above;
    }
    true
}

/// Three-resistor voltage dividers ≈ `ratio`, for when no pair is close
/// enough: one leg is a single resistor and the other a series or parallel
/// pair (R1+R2 / R3, R1∥R2 / R3, R1 / R2+R3, R1 / R2∥R3).  As in
/// [`divider`], the single resistor sweeps the range the output resistance
/// limits allow, and the pair makes up the other leg.  Two-resistor dividers
/// are listed too, as R1 / R2∥R3 with R3 not fitted, wherever they are at
/// least as good as a three-resistor one; on equal error they come first.
pub fn divider3(
    mask: SeriesMask,
    ratio: f64,
    ro_min: f64,
    ro_max: f64,
    max_err: f64,
) -> Result<Vec<Row>, DividerError> {
    if !ratio.is_finite() || ratio <= 0.0 || ratio > 0.9999 {
        return Err(DividerError::RatioOutOfRange);
    }
    if !usable(ro_min) || !usable(ro_max) {
        return Err(DividerError::BadInput);
    }
    let mut rows = Vec::new();
    if mask.is_empty() {
        return Ok(rows);
    }
    let (ro_min, ro_max) = if ro_min <= ro_max {
        (ro_min, ro_max)
    } else {
        (ro_max, ro_min)
    };
    let mut push = |top: f64, bottom: f64, resistors: Vec<f64>, kind: Kind| {
        let ro = par(top, bottom);
        let err = pct(bottom / (top + bottom), ratio);
        if ro >= ro_min && ro <= ro_max && err.abs() < max_err {
            rows.push(Row {
                error_pct: err,
                resistors,
                kind,
            });
        }
    };

    // Single top resistor R1, since RO = R1 · ratio; the bottom pair makes up
    // ratio · R1 / (1 - ratio).
    let mut steps = 0;
    let end = neighbours(mask, ro_max / ratio).above;
    let mut r1 = neighbours(mask, ro_min / ratio).below;
    while r1 < end {
        let bottom = ratio * r1 / (1.0 - ratio);
        let more = pairs(mask, bottom, &mut steps, |series, a, b| {
            if series {
                push(r1, a + b, vec![r1, a, b], Kind::DividerBottomSeries);
            } else {
                push(r1, par(a, b), vec![r1, a, b], Kind::DividerBottomParallel);
            }
        });
        if !more {
            break;
        }
        r1 = neighbours(mask, r1).above;
    }

    // Single bottom resistor R3, since RO = R3 · (1 - ratio); the top pair
    // makes up R3 · (1 - ratio) / ratio.
    let mut steps = 0;
    let end = neighbours(mask, ro_max / (1.0 - ratio)).above;
    let mut r3 = neighbours(mask, ro_min / (1.0 - ratio)).below;
    while r3 < end {
        let top = r3 * (1.0 - ratio) / ratio;
        let more = pairs(mask, top, &mut steps, |series, a, b| {
            if series {
                push(a + b, r3, vec![a, b, r3], Kind::DividerTopSeries);
            } else {
                push(par(a, b), r3, vec![a, b, r3], Kind::DividerTopParallel);
            }
        });
        if !more {
            break;
        }
        r3 = neighbours(mask, r3).above;
    }

    sort(&mut rows);
    rows.dedup();
    rows.truncate(MAX_ROWS);

    // Pairs at least as good as one of those (fewer parts win a tie), with
    // R3 left off the board.
    let worst = rows.last().map_or(f64::INFINITY, |r| r.error_pct.abs());
    rows.extend(
        divider(mask, ratio, ro_min, ro_max, max_err)?
            .into_iter()
            .filter(|r| r.error_pct.abs() <= worst)
            .map(|r| Row {
                kind: Kind::DividerDnp,
                ..r
            }),
    );
    sort_fewest_first(&mut rows);
    Ok(rows)
}

/// Trimmer tolerance the trim searches allow for; ±20 % is typical for trimmers.
pub const POT_TOLERANCE: f64 = 0.2;

/// Trimmer values searched: the usual 1-2-5 sequence from 10R to 2M.
const POTS: [f64; 17] = [
    10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 10e3, 20e3, 50e3, 100e3, 200e3, 500e3,
    1e6, 2e6,
];

/// The adjustment range `(min, max)` of a trimmer row, with the trimmer
/// scaled by `pot_scale` (1 for nominal).
fn trim_range(kind: Kind, r: &[f64], pot_scale: f64) -> (f64, f64) {
    let p = r[1] * pot_scale;
    match kind {
        Kind::PotDivider => {
            let rt = r[0] + p + r[2];
            (r[2] / rt, (r[2] + p) / rt)
        }
        Kind::PotSeries => (r[0], r[0] + p),
        Kind::PotSeriesShunt => (r[0], r[0] + par(p, r[2])),
        Kind::PotShunt => (par(r[0], r[2]), par(r[0] + p, r[2])),
        _ => (f64::NAN, f64::NAN),
    }
}

/// Wiper position (0–1) at which a trimmer row gives `target`.  For a divider
/// it is measured from the R2 end; for a variable resistor it is the
/// fraction of the track in circuit.
pub fn wiper(row: &Row, target: f64) -> f64 {
    let r = &row.resistors;
    match row.kind {
        Kind::PotDivider => (target * (r[0] + r[1] + r[2]) - r[2]) / r[1],
        Kind::PotSeries => (target - r[0]) / r[1],
        Kind::PotSeriesShunt => {
            let d = target - r[0];
            d * r[2] / (r[2] - d) / r[1]
        }
        Kind::PotShunt => (target * r[2] / (r[2] - target) - r[0]) / r[1],
        _ => f64::NAN,
    }
}

/// Keep a trimmer candidate if its range covers `[lo_need, hi_need]` even
/// with the trimmer at the low end of its tolerance, and the target lies in
/// the middle half of the trimmer's travel.
fn push_trim(rows: &mut Vec<Row>, kind: Kind, resistors: Vec<f64>, target: f64, need: (f64, f64)) {
    if resistors.iter().any(|&v| !usable(v)) {
        return;
    }
    let (lo, hi) = trim_range(kind, &resistors, 1.0 - POT_TOLERANCE);
    if lo <= need.0 && hi >= need.1 {
        let (lo, hi) = trim_range(kind, &resistors, 1.0);
        let row = Row {
            error_pct: (hi - lo) / 2.0 / target * 100.0,
            resistors,
            kind,
        };
        // A heavily shunted trimmer may only reach the target at the very end
        // of its travel, where the adjustment is coarse; keep it mid-travel.
        if (0.25..=0.75).contains(&wiper(&row, target)) {
            rows.push(row);
        }
    }
}

/// Finest adjustment first, then the target nearest mid-travel.
fn sort_trim(rows: &mut Vec<Row>, target: f64) {
    let offset = |r: &Row| (wiper(r, target) - 0.5).abs();
    rows.sort_by(|a, b| {
        a.error_pct
            .total_cmp(&b.error_pct)
            .then_with(|| offset(a).total_cmp(&offset(b)))
    });
    rows.dedup();
    rows.truncate(MAX_ROWS);
}

/// The preferred values either side of `v` (and `v`'s nearest, if distinct).
fn candidates(mask: SeriesMask, v: f64) -> Vec<f64> {
    let n = neighbours(mask, v);
    let mut out = vec![n.below, n.above];
    if n.nearest != n.below && n.nearest != n.above {
        out.push(n.nearest);
    }
    out
}

/// Trimmable voltage dividers: R1 from Vin to the top of a trimmer P, R2 from
/// its bottom to ground, Vout on the wiper.  The wiper reaches any ratio in
/// `R2 / Rt ..= (R2 + P) / Rt`, where `Rt = R1 + P + R2`.
///
/// A combination qualifies when that range covers `ratio` ± `trim_pct` % even
/// with the trimmer [`POT_TOLERANCE`] low, so the target stays reachable over
/// the part tolerances.  The output resistance with the wiper at the target,
/// `Rt · ratio · (1 - ratio)`, must lie within `[ro_min, ro_max]`.  For each
/// trimmer and R2, R1 is chosen to put the target nearest mid-travel.
pub fn trim_divider(
    mask: SeriesMask,
    ratio: f64,
    ro_min: f64,
    ro_max: f64,
    trim_pct: f64,
) -> Result<Vec<Row>, DividerError> {
    if !ratio.is_finite() || ratio <= 0.0 || ratio > 0.9999 {
        return Err(DividerError::RatioOutOfRange);
    }
    if !usable(ro_min) || !usable(ro_max) {
        return Err(DividerError::BadInput);
    }
    let t = trim_pct / 100.0;
    if !(t > 0.0 && t < 1.0 && ratio * (1.0 + t) < 1.0) {
        return Err(DividerError::TrimOutOfRange);
    }
    let mut rows = Vec::new();
    if mask.is_empty() {
        return Ok(rows);
    }
    let (ro_min, ro_max) = if ro_min <= ro_max {
        (ro_min, ro_max)
    } else {
        (ro_max, ro_min)
    };

    let need = (ratio * (1.0 - t), ratio * (1.0 + t));
    let k = ratio * (1.0 - ratio);
    let (rt_min, rt_max) = (ro_min / k, ro_max / k);
    let mut steps = 0;
    for p in POTS {
        if p >= rt_max {
            break;
        }
        // Coverage needs R2 ≤ lo·Rt, and R2 ≥ hi·Rt - P.
        let start = (need.1 * rt_min - p).max(need.0 * rt_min * 1e-3);
        let mut r2 = neighbours(mask, start).below;
        while r2 <= need.0 * rt_max * 1.01 && steps < MAX_STEPS {
            steps += 1;
            // R1 that puts the target at mid-travel: ratio · Rt = R2 + P / 2.
            let ideal_r1 = (r2 + p / 2.0) / ratio - r2 - p;
            if ideal_r1 > 0.0 {
                for r1 in candidates(mask, ideal_r1) {
                    let rt = r1 + p + r2;
                    if (rt_min..=rt_max).contains(&rt) {
                        push_trim(&mut rows, Kind::PotDivider, vec![r1, p, r2], ratio, need);
                    }
                }
            }
            r2 = neighbours(mask, r2).above;
        }
    }
    sort_trim(&mut rows, ratio);
    Ok(rows)
}

/// Variable resistors adjustable over `target` ± `trim_pct` %, built from a
/// trimmer P padded with fixed resistors: Rs + P, Rs + (P ∥ Rp) and
/// (Rs + P) ∥ Rp.  The padding narrows the range to just what is needed, so
/// the adjustment is much finer than a bare trimmer's.  Coverage allows for
/// [`POT_TOLERANCE`] as in [`trim_divider`].  Returns `None` for an invalid
/// trim range.
pub fn trim_resistor(mask: SeriesMask, target: f64, trim_pct: f64) -> Option<Vec<Row>> {
    let t = trim_pct / 100.0;
    if !(t > 0.0 && t < 1.0) {
        return None;
    }
    let mut rows = Vec::new();
    if mask.is_empty() || !usable(target) {
        return Some(rows);
    }
    let need = (target * (1.0 - t), target * (1.0 + t));
    let mut steps = 0;
    for p in POTS {
        // Rs + P, centred: Rs = target - P/2.
        if target - p / 2.0 > 0.0 {
            for rs in candidates(mask, target - p / 2.0) {
                push_trim(&mut rows, Kind::PotSeries, vec![rs, p], target, need);
            }
        }

        // Rs + (P ∥ Rp): Rs is the main part; the shunted trimmer spans
        // twice the remainder.
        let mut rs = neighbours(mask, need.0 * 1.001).below;
        while rs >= target / 2.0 && rs > target - p / 2.0 && steps < MAX_STEPS {
            steps += 1;
            let q = 2.0 * (target - rs);
            for rp in candidates(mask, q * p / (p - q)) {
                push_trim(
                    &mut rows,
                    Kind::PotSeriesShunt,
                    vec![rs, p, rp],
                    target,
                    need,
                );
            }
            rs = neighbours(mask, rs).below;
        }

        // (Rs + P) ∥ Rp: Rp shunts the branch down; Rp walks up to 10× target.
        let mut rp = neighbours(mask, need.1).above;
        while rp <= target * 10.0 && steps < MAX_STEPS {
            steps += 1;
            let rs = target * rp / (rp - target) - p / 2.0;
            if rs > 0.0 {
                for rs in candidates(mask, rs) {
                    push_trim(&mut rows, Kind::PotShunt, vec![rs, p, rp], target, need);
                }
            }
            rp = neighbours(mask, rp).above;
        }
    }
    sort_trim(&mut rows, target);
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const E12: SeriesMask = SeriesMask::E12;
    const E24: SeriesMask = SeriesMask::E24;

    #[test]
    fn nearest_lists_neighbours() {
        let rows = nearest(E12, 1230.0);
        let vals: Vec<f64> = rows.iter().map(|r| r.resistors[0]).collect();
        assert_eq!(vals, vec![1200.0, 1000.0, 1500.0]);
        assert!((rows[0].error_pct - (-2.439)).abs() < 0.01);
    }

    #[test]
    fn pairs_match_the_original_searches() {
        // 2k = 1k + 1k is exact in E6, and so is 500R = 1k || 1k.
        let rows = nearest_upto(SeriesMask::E6, 2000.0, 9.99, 2);
        assert_eq!(rows[0].resistors, vec![1000.0, 1000.0]);
        assert_eq!(rows[0].kind.circuit(), "R1 + R2");
        assert_eq!(rows[0].error_pct, 0.0);
        let rows = nearest_upto(SeriesMask::E6, 500.0, 9.99, 2);
        assert_eq!(rows[0].resistors, vec![1000.0, 1000.0]);
        assert_eq!(rows[0].kind.circuit(), "R1 || R2");
        // 750R || 3k = 600R, smaller first as the original listed them.
        let rows = nearest_upto(E24, 600.0, 8.0, 2);
        assert!(
            rows.iter()
                .any(|r| r.resistors == vec![750.0, 3000.0] && r.error_pct == 0.0)
        );
    }

    #[test]
    fn more_parts_only_when_closer() {
        // 1k23 from E12: one part is 1k2 (-2.44 %), the best pair 1k5 || 6k8
        // (-0.09 %), and 680R + 330R + 220R is exact, so four parts add nothing.
        let one = nearest_upto(E12, 1230.0, 9.99, 1);
        assert_eq!(one, nearest(E12, 1230.0));
        let rows = nearest_upto(E12, 1230.0, 9.99, 4);
        assert!(rows.iter().any(|r| r.resistors == vec![1200.0]));
        assert!(rows.iter().any(|r| r.resistors == vec![1500.0, 6800.0]));
        assert!(
            rows.iter()
                .any(|r| r.resistors == vec![680.0, 330.0, 220.0])
        );
        assert!(rows.iter().all(|r| r.resistors.len() < 4));
        // 4k321 needs all four: each count must beat everything before it.
        let rows = nearest_upto(E12, 4321.0, 9.99, 4);
        let mut best = f64::INFINITY;
        for n in 1..=4 {
            let these: Vec<&Row> = rows.iter().filter(|r| r.resistors.len() == n).collect();
            assert!(!these.is_empty(), "{n}");
            if n > 1 {
                assert!(these.iter().all(|r| r.error_pct.abs() < best), "{n}");
            }
            best = these.iter().map(|r| r.error_pct.abs()).fold(best, f64::min);
        }
        for r in &rows {
            let total = r.kind.total(&r.resistors).unwrap();
            assert!((pct(total, 4321.0) - r.error_pct).abs() < 1e-9);
        }
        assert!(
            rows.windows(2)
                .all(|w| w[0].error_pct.abs() <= w[1].error_pct.abs())
        );
        // An exact single value needs nothing more.
        let rows = nearest_upto(E24, 1200.0, 9.99, 4);
        assert!(rows.iter().all(|r| r.resistors.len() == 1));
    }

    #[test]
    fn tuning_adds_one_resistor() {
        // A measured 1k03 up to 1k1: 68R in series is closest (1k098).
        let rows = add_series(E12, 1030.0, 1100.0).unwrap();
        assert_eq!(rows[0].resistors, vec![1030.0, 68.0]);
        assert_eq!(rows.len(), 3);
        for r in &rows {
            let sum = r.resistors[0] + r.resistors[1];
            assert!((pct(sum, 1100.0) - r.error_pct).abs() < 1e-9);
        }
        // 1k down to 500R: 1k in parallel is exact.
        let rows = add_parallel(SeriesMask::E6, 1000.0, 500.0).unwrap();
        assert_eq!(rows[0].resistors, vec![1000.0, 1000.0]);
        assert_eq!(rows[0].error_pct, 0.0);
        assert!(
            rows.windows(2)
                .all(|w| w[0].error_pct.abs() <= w[1].error_pct.abs())
        );
        // Series can only go up, parallel only down.
        assert_eq!(add_series(E12, 1000.0, 1000.0), Err(TuneError::TooLow));
        assert_eq!(add_parallel(E12, 1000.0, 1200.0), Err(TuneError::TooHigh));
    }

    #[test]
    fn divider_half() {
        let rows = divider(E12, 0.5, 1000.0, 10000.0, 9.99).unwrap();
        assert!(!rows.is_empty());
        let best = &rows[0];
        assert_eq!(best.error_pct, 0.0);
        assert_eq!(best.resistors[0], best.resistors[1]);
        for r in &rows {
            let (r1, r2) = (r.resistors[0], r.resistors[1]);
            let ro = r1 * r2 / (r1 + r2);
            assert!((1000.0..=10000.0).contains(&ro));
        }
    }

    #[test]
    fn divider_rejects_bad_ratio() {
        assert_eq!(
            divider(E12, 1.0, 1e3, 1e4, 5.0),
            Err(DividerError::RatioOutOfRange)
        );
        assert_eq!(
            divider(E12, 0.0, 1e3, 1e4, 5.0),
            Err(DividerError::RatioOutOfRange)
        );
        assert_eq!(
            divider(E12, 0.5, 0.0, 1e4, 5.0),
            Err(DividerError::BadInput)
        );
    }

    #[test]
    fn empty_mask_is_harmless() {
        let none = SeriesMask::default();
        assert!(nearest(none, 1000.0).is_empty());
        assert!(nearest_upto(none, 1000.0, 5.0, 4).is_empty());
        assert!(add_series(none, 1000.0, 1100.0).unwrap().is_empty());
        assert!(add_parallel(none, 1000.0, 900.0).unwrap().is_empty());
        assert!(divider(none, 0.5, 1e3, 1e4, 5.0).unwrap().is_empty());
        assert!(divider3(none, 0.5, 1e3, 1e4, 5.0).unwrap().is_empty());
        assert!(trim_divider(none, 0.5, 1e3, 1e4, 1.0).unwrap().is_empty());
        assert!(trim_resistor(none, 1000.0, 1.0).unwrap().is_empty());
    }

    #[test]
    fn extreme_inputs_terminate() {
        let all = SeriesMask(0x3f);
        let _ = nearest_upto(all, 1e15, 50.0, 4);
        let _ = nearest_upto(all, 1e-15, 50.0, 4);
        let _ = add_series(all, 1.0, 1e15).unwrap();
        let _ = add_parallel(all, 1e15, 1e-15).unwrap();
        let _ = add_parallel(all, 1000.0, 999.999_999).unwrap();
        let _ = divider(all, 0.0001, 1e-3, 1e12, 2.0).unwrap();
        let _ = divider3(all, 0.0001, 1e-3, 1e12, 2.0).unwrap();
        let _ = divider3(all, 0.9999, 1e-3, 1e12, 2.0).unwrap();
        let _ = trim_divider(all, 0.0001, 1e-3, 1e12, 0.01).unwrap();
        let _ = trim_divider(all, 0.99, 1e-3, 1e12, 0.5).unwrap();
        let _ = trim_resistor(all, 1e-6, 0.01).unwrap();
        let _ = trim_resistor(all, 1e12, 90.0).unwrap();
    }

    #[test]
    fn divider3_beats_pairs() {
        // 0.3 from E12 with RO 1k..10k: the best pair is 27k / 12k (+2.56 %);
        // three resistors get far closer (2k7+1k5 / 1k8 is exact).
        let pairs = divider(E12, 0.3, 1e3, 1e4, 10.0).unwrap();
        let rows = divider3(E12, 0.3, 1e3, 1e4, 2.0).unwrap();
        assert!(rows[0].error_pct.abs() < pairs[0].error_pct.abs() / 10.0);
        for kind in [
            Kind::DividerTopSeries,
            Kind::DividerTopParallel,
            Kind::DividerBottomSeries,
            Kind::DividerBottomParallel,
        ] {
            assert!(rows.iter().any(|r| r.kind == kind), "{kind:?}");
        }
        for r in &rows {
            let (top, bottom) = r.kind.divider_legs(&r.resistors).unwrap();
            assert!((pct(bottom / (top + bottom), 0.3) - r.error_pct).abs() < 1e-9);
            assert!((1e3..=1e4).contains(&par(top, bottom)));
        }
        // No pair beats the worst three-resistor row within 2 %.
        assert!(rows.iter().all(|r| r.kind != Kind::DividerDnp));
        // With a wide limit the pairs that do beat some of them are listed,
        // with R3 not fitted.
        let rows = divider3(E12, 0.3, 1e3, 1e4, 9.99).unwrap();
        let dnp: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::DividerDnp).collect();
        assert!(dnp.iter().any(|r| r.resistors == vec![27e3, 12e3]));
        let worst3 = rows
            .iter()
            .filter(|r| r.resistors.len() == 3)
            .map(|r| r.error_pct.abs())
            .fold(0.0, f64::max);
        assert!(dnp.iter().all(|r| r.error_pct.abs() <= worst3));
        // An exact pair still shows when every three-resistor row is exact too.
        let rows = divider3(E12, 0.5, 1e3, 1e4, 0.01).unwrap();
        assert!(rows.iter().all(|r| r.error_pct == 0.0));
        assert_eq!(rows[0].kind, Kind::DividerDnp);
        assert_eq!(
            divider3(E12, 1.5, 1e3, 1e4, 1.0),
            Err(DividerError::RatioOutOfRange)
        );
    }

    #[test]
    fn trim_divider_covers_target_with_low_trimmer() {
        let ratio = 2.5 / 3.3;
        let rows = trim_divider(SeriesMask::E96, ratio, 1e3, 10e3, 0.5).unwrap();
        assert!(!rows.is_empty());
        for r in &rows {
            let [r1, p, r2] = r.resistors[..] else {
                panic!()
            };
            assert!(POTS.contains(&p));
            let pl = p * (1.0 - POT_TOLERANCE);
            let rt = r1 + pl + r2;
            assert!(r2 / rt <= ratio * 0.995 + 1e-12);
            assert!((r2 + pl) / rt >= ratio * 1.005 - 1e-12);
            let ro = (r1 + p + r2) * ratio * (1.0 - ratio);
            assert!((1e3..=10e3).contains(&ro));
            assert!((0.0..=1.0).contains(&wiper(r, ratio)));
        }
        assert!(rows.windows(2).all(|w| w[0].error_pct <= w[1].error_pct));
        // Much finer than a bare trimmer, yet it still covers ±0.5 %.
        assert!(rows[0].error_pct < 2.0);
    }

    #[test]
    fn trim_resistor_covers_target() {
        let target = 3570.0;
        let rows = trim_resistor(E24, target, 5.0).unwrap();
        for kind in [Kind::PotSeries, Kind::PotSeriesShunt, Kind::PotShunt] {
            assert!(rows.iter().any(|r| r.kind == kind), "{kind:?}");
        }
        for r in &rows {
            let (lo, hi) = trim_range(r.kind, &r.resistors, 1.0 - POT_TOLERANCE);
            assert!(lo <= target * 0.95 + 1e-9 && hi >= target * 1.05 - 1e-9);
            let w = wiper(r, target);
            assert!((0.25..=0.75).contains(&w), "{r:?} wiper {w}");
        }
        assert!(rows.windows(2).all(|w| w[0].error_pct <= w[1].error_pct));
        // Padding gets the range close to the ±5 % needed (±5 % / 0.8 = ±6.25 %).
        assert!(rows[0].error_pct < 8.0);
    }

    #[test]
    fn trim_rejects_bad_range() {
        assert_eq!(
            trim_divider(E12, 0.9, 1e3, 1e4, 20.0),
            Err(DividerError::TrimOutOfRange)
        );
        assert_eq!(
            trim_divider(E12, 0.5, 1e3, 1e4, 0.0),
            Err(DividerError::TrimOutOfRange)
        );
        assert_eq!(
            trim_divider(E12, 1.5, 1e3, 1e4, 1.0),
            Err(DividerError::RatioOutOfRange)
        );
        assert_eq!(trim_resistor(E12, 1e3, 0.0), None);
    }
}
