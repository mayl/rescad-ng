//! Series-parallel networks of two to four resistors: their shapes, values
//! and circuit text, and the search for the ones nearest a target value.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::eseries::{SeriesMask, neighbours};

/// The shape of a network, without values.
#[derive(Debug, PartialEq, Eq)]
pub enum Net {
    R,
    S(&'static [Net]),
    P(&'static [Net]),
}

use Net::{P, R, S};

/// Every series-parallel shape of two to four resistors, fewest parts first.
/// Within a group, single resistors come first and then sub-networks by size;
/// parts are numbered R1, R2, … in that order, depth first.
pub static NETS: [Net; 16] = [
    S(&[R, R]),
    P(&[R, R]),
    S(&[R, R, R]),
    P(&[R, R, R]),
    S(&[R, P(&[R, R])]),
    P(&[R, S(&[R, R])]),
    S(&[R, R, R, R]),
    P(&[R, R, R, R]),
    S(&[R, R, P(&[R, R])]),
    P(&[R, R, S(&[R, R])]),
    S(&[R, P(&[R, R, R])]),
    P(&[R, S(&[R, R, R])]),
    S(&[P(&[R, R]), P(&[R, R])]),
    P(&[S(&[R, R]), S(&[R, R])]),
    S(&[R, P(&[R, S(&[R, R])])]),
    P(&[R, S(&[R, P(&[R, R])])]),
];

/// Part names, in the order [`Net`] numbers them.
pub static LABELS: [&str; 4] = ["R1", "R2", "R3", "R4"];

/// Search steps allowed per shape, so wide series and four parts stay quick.
const BUDGET: usize = 25_000;

/// Results kept per part count; nobody scrolls further.
const MAX_ROWS: usize = 500;

impl Net {
    pub fn parts(&self) -> usize {
        match self {
            R => 1,
            S(c) | P(c) => c.iter().map(Net::parts).sum(),
        }
    }

    /// The resistance with parts `r`, numbered as in [`NETS`].
    pub fn value(&self, r: &[f64]) -> f64 {
        self.eval(&mut r.iter().copied())
    }

    fn eval(&self, r: &mut impl Iterator<Item = f64>) -> f64 {
        match self {
            R => r.next().unwrap_or(f64::NAN),
            S(c) => c.iter().map(|n| n.eval(r)).sum(),
            P(c) => 1.0 / c.iter().map(|n| 1.0 / n.eval(r)).sum::<f64>(),
        }
    }

    /// Circuit text such as `R1 + R2||R3` or `R1 || (R2+R3)`: spaced at the
    /// top level, and `||` binding tighter than `+`.
    fn text(&self, n: &mut usize, top: bool) -> String {
        match self {
            R => {
                *n += 1;
                format!("R{n}")
            }
            S(c) => {
                let parts: Vec<String> = c.iter().map(|p| p.text(n, false)).collect();
                parts.join(if top { " + " } else { "+" })
            }
            P(c) => {
                let parts: Vec<String> = c
                    .iter()
                    .map(|p| match p {
                        S(_) => format!("({})", p.text(n, false)),
                        _ => p.text(n, false),
                    })
                    .collect();
                parts.join(if top { " || " } else { "||" })
            }
        }
    }
}

static CIRCUITS: LazyLock<Vec<String>> =
    LazyLock::new(|| NETS.iter().map(|n| n.text(&mut 0, true)).collect());

/// The circuit text of [`NETS`]`[i]`.
pub fn circuit(i: usize) -> &'static str {
    &CIRCUITS[i]
}

/// A network with values, as the search builds it.
#[derive(Clone, Debug)]
enum V {
    R(f64),
    S(Vec<V>),
    P(Vec<V>),
}

impl V {
    fn value(&self) -> f64 {
        match self {
            V::R(v) => *v,
            V::S(c) => c.iter().map(V::value).sum(),
            V::P(c) => 1.0 / c.iter().map(|c| 1.0 / c.value()).sum::<f64>(),
        }
    }

    fn parts(&self) -> usize {
        match self {
            V::R(_) => 1,
            V::S(c) | V::P(c) => c.iter().map(V::parts).sum(),
        }
    }

    /// Orders every group as [`NETS`] does: single resistors first, then
    /// sub-networks by size; like parts largest first in series and smallest
    /// first in parallel, as the original program listed pairs.
    fn normalise(&mut self) {
        let series = matches!(self, V::S(_));
        if let V::S(c) | V::P(c) = self {
            c.iter_mut().for_each(V::normalise);
            c.sort_by(|a, b| {
                let (va, vb) = (a.value(), b.value());
                a.parts().cmp(&b.parts()).then(if series {
                    vb.total_cmp(&va)
                } else {
                    va.total_cmp(&vb)
                })
            });
        }
    }

    fn flatten(&self, out: &mut Vec<f64>) {
        match self {
            V::R(v) => out.push(*v),
            V::S(c) | V::P(c) => c.iter().for_each(|c| c.flatten(out)),
        }
    }

    fn is(&self, net: &Net) -> bool {
        match (self, net) {
            (V::R(_), R) => true,
            (V::S(a), S(b)) | (V::P(a), P(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a.is(b))
            }
            _ => false,
        }
    }
}

type Emit<'a> = &'a mut dyn FnMut(&mut Search, V);

/// Builds networks of one shape near a value.  In each group one part at a
/// time walks the preferred values over its share of what is left (the
/// largest share in series, the largest conductance in parallel), and the
/// last part makes up the remainder with the nearest preferred value, as the
/// original program's pair searches did.  Trying each distinct part shape as
/// the walker covers every ordering of the values.
struct Search {
    mask: SeriesMask,
    steps: usize,
}

impl Search {
    fn fill(&mut self, net: &'static Net, target: f64, emit: Emit) {
        match net {
            R => {
                let v = neighbours(self.mask, target).nearest;
                emit(self, V::R(v));
            }
            S(c) => self.group(true, c.iter().collect(), target, Vec::new(), emit),
            P(c) => self.group(false, c.iter().collect(), 1.0 / target, Vec::new(), emit),
        }
    }

    /// Fills the parts `rest` of a group, given the parts `done` so far and
    /// what they must still add up to: ohms in series, siemens in parallel.
    fn group(
        &mut self,
        series: bool,
        rest: Vec<&'static Net>,
        left: f64,
        done: Vec<V>,
        emit: Emit,
    ) {
        let ohms = |x: f64| if series { x } else { 1.0 / x };
        let make = |c: Vec<V>| if series { V::S(c) } else { V::P(c) };
        if !(left.is_finite() && left > 0.0) {
            return;
        }
        if rest.len() == 1 {
            self.fill(rest[0], ohms(left), &mut |s, v| {
                let mut c = done.clone();
                c.push(v);
                emit(s, make(c));
            });
            return;
        }
        let j = rest.len() as f64;
        for (i, &walker) in rest.iter().enumerate() {
            if rest[..i].contains(&walker) {
                continue;
            }
            let others: Vec<&'static Net> = rest
                .iter()
                .enumerate()
                .filter(|&(k, _)| k != i)
                .map(|(_, &n)| n)
                .collect();
            // Its share of `left` is from 1/j of it (all equal) to nearly all.
            let (lo, hi) = (ohms(left / (j + 0.01)), ohms(left));
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            let mut cont = |s: &mut Search, v: V| {
                let more = left - if series { v.value() } else { 1.0 / v.value() };
                if more > left * 1e-9 {
                    let mut c = done.clone();
                    c.push(v);
                    s.group(series, others.clone(), more, c, &mut *emit);
                }
            };
            let mut x = neighbours(self.mask, lo).nearest;
            if x < lo {
                x = neighbours(self.mask, x).above;
            }
            while x <= hi && self.steps < BUDGET {
                self.steps += 1;
                // The walker never takes all of `left`.
                if x != ohms(left) {
                    match walker {
                        R => cont(self, V::R(x)),
                        net => self.fill(net, x, &mut cont),
                    }
                }
                x = neighbours(self.mask, x).above;
            }
        }
    }
}

/// Networks of exactly `parts` resistors (2 to 4) within `max_err` % of
/// `target`, best first, as (% error, parts, index into [`NETS`]).
pub fn search(
    mask: SeriesMask,
    target: f64,
    max_err: f64,
    parts: usize,
) -> Vec<(f64, Vec<f64>, usize)> {
    let mut rows = Vec::new();
    if mask.is_empty() || !(target.is_finite() && target > 0.0) {
        return rows;
    }
    let mut seen = HashSet::new();
    for (i, net) in NETS.iter().enumerate().filter(|(_, n)| n.parts() == parts) {
        let mut s = Search { mask, steps: 0 };
        s.fill(net, target, &mut |_, mut v| {
            let err = (v.value() - target) / target * 100.0;
            if err.abs() >= max_err {
                return;
            }
            v.normalise();
            debug_assert!(v.is(net), "{v:?} is not {net:?}");
            let mut r = Vec::with_capacity(parts);
            v.flatten(&mut r);
            if seen.insert((i, r.iter().map(|x| x.to_bits()).collect::<Vec<_>>())) {
                rows.push((err, r, i));
            }
        });
    }
    rows.sort_by(|a, b| {
        a.0.abs()
            .total_cmp(&b.0.abs())
            .then_with(|| a.1[0].total_cmp(&b.1[0]))
    });
    rows.truncate(MAX_ROWS);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_distinct_and_named() {
        for (i, a) in NETS.iter().enumerate() {
            for b in &NETS[i + 1..] {
                assert_ne!(a, b);
            }
        }
        let texts: Vec<&str> = (0..NETS.len()).map(circuit).collect();
        assert_eq!(texts[0], "R1 + R2");
        assert_eq!(texts[1], "R1 || R2");
        assert_eq!(texts[4], "R1 + R2||R3");
        assert_eq!(texts[5], "R1 || (R2+R3)");
        assert_eq!(texts[13], "(R1+R2) || (R3+R4)");
        assert_eq!(texts[15], "R1 || (R2+R3||R4)");
        let counts: Vec<usize> = (2..=4)
            .map(|n| NETS.iter().filter(|s| s.parts() == n).count())
            .collect();
        assert_eq!(counts, vec![2, 4, 10]);
    }

    #[test]
    fn rows_are_canonical_and_add_up() {
        let mask = SeriesMask::E12;
        for parts in 2..=4 {
            let rows = search(mask, 1230.0, 2.0, parts);
            assert!(!rows.is_empty(), "{parts}");
            let mut kinds = HashSet::new();
            for (err, r, i) in &rows {
                assert_eq!(r.len(), parts);
                let total = NETS[*i].value(r);
                assert!(((total - 1230.0) / 1230.0 * 100.0 - err).abs() < 1e-9);
                assert!(err.abs() < 2.0);
                kinds.insert(*i);
            }
            // Every shape of that size turns up.
            assert_eq!(kinds.len(), [0, 0, 2, 4, 10][parts], "{parts}");
        }
    }
}
