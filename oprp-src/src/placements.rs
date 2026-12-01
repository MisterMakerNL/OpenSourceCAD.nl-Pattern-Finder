//! Patterns of placed parts: one part placed several times in an assembly, in a row, a grid or a
//! circle. Pure geometry on the placements' exact transforms (`component.list`), so it is
//! unit-tested natively.
//!
//! SolidCraft's Pattern of components copies a part's *first* placement, inside that placement's
//! parent, each copy at (pattern transform) x (first placement). So a pattern here always starts at
//! the part's first placement, among the placements that share its parent:
//!
//! 1. Placements turned exactly as the first one: a row or full grid of their origins with the first
//!    at a corner (the directions are flipped to start there), else the longest row from it.
//! 2. Otherwise a circle: origins evenly spaced and each placement turned with the circle.
//! 3. Otherwise a pair turned half a turn about an axis between them: a circle of two.
//!
//! Replace proves each one by comparing the transforms of the placements it makes with those of
//! the placements they replace.

use crate::detect::{Kind, Member, Options, Pattern, Placed, circle_fit, circumcenter, dot, lattice_fit, norm, positive, rotate, scale, sub};
use std::f64::consts::PI;

/// One placement of a part, in its parent's frame: `axes` are the part's X, Y and Z (the columns
/// of the transform), `origin` where its origin sits.
#[derive(Clone, Debug)]
pub struct Placement {
    pub id: i64,
    pub name: String,
    pub component: i64,
    pub part: String,
    pub parent: i64,
    pub axes: [[f64; 3]; 3],
    pub origin: [f64; 3],
    /// The part's first placement in the design: the one a pattern copies.
    pub first: bool,
    /// Placements of this part in this parent, copies a pattern made included (0: not counted).
    pub siblings: usize,
    /// Occurrence ids from the top down to this placement, for selecting it.
    pub path: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct PartPattern {
    pub kind: Kind,
    pub part: String,
    pub component: i64,
    pub seed: Placement,
    /// In the order the pattern makes them.
    pub copies: Vec<Placement>,
}

/// Placements of a part with no pattern that starts at its first placement.
#[derive(Clone, Debug)]
pub struct Loose {
    pub part: String,
    pub names: Vec<String>,
    pub reason: String,
}

/// Turns that differ by less than this (in each axis' components) are the same.
const ANGLE: f64 = 1e-6;

pub fn find(all: &[Placement], opt: &Options) -> (Vec<PartPattern>, Vec<Loose>) {
    let min = opt.min_count.max(2);
    let mut patterns = Vec::new();
    let mut loose = Vec::new();
    let mut seen: Vec<i64> = Vec::new();
    for first in all.iter().filter(|p| p.first) {
        if seen.contains(&first.component) {
            continue;
        }
        seen.push(first.component);
        // The first placement, then the others that share its parent.
        let mut group: Vec<&Placement> = vec![first];
        group.extend(all.iter().filter(|p| p.component == first.component && p.parent == first.parent && p.id != first.id));
        // A clean pair: the part placed exactly twice here, copies a pattern made counted too.
        let pair = if first.siblings > 0 { first.siblings == 2 } else { group.len() == 2 };
        if group.len() < 2 {
            continue;
        }
        // Every pattern copies the first placement, so one part can have several: take the largest
        // that starts there, then look again among the rest.
        let mut found_any = false;
        loop {
            // A part placed exactly twice in this sub-assembly (its :1 and :2): turned half a turn (left
            // and right hole strips) or moved (two castors side by side), it is a pair as a mirror is
            // for bodies, so it counts whatever the fewest in a pattern is, as mirrors do.
            let candidates = [row_or_grid(&group, opt), circle(&group, opt), (min <= 2 || pair).then(|| half_turn(&group, opt)).flatten()];
            let enough = |p: &PartPattern| p.copies.len() + 1 >= min || (pair && p.copies.len() == 1);
            let Some(best) = candidates.into_iter().flatten().filter(enough).max_by_key(|p| p.copies.len()) else {
                break;
            };
            group.retain(|p| p.id == first.id || !best.copies.iter().any(|c| c.id == p.id));
            patterns.push(best);
            found_any = true;
        }
        let rest: Vec<String> = group.iter().skip(1).map(|p| p.name.clone()).collect();
        if !rest.is_empty() {
            let reason = if found_any {
                "placed apart from the patterns that start at its first placement (a pattern copies a part's first placement)"
            } else {
                "placed by symmetry or unevenly: no row, grid or circle starts at its first placement"
            };
            loose.push(Loose { part: first.part.clone(), names: rest, reason: reason.into() });
        }
    }
    (patterns, loose)
}

/// Placements turned like the first: all of them as a row or grid with the first at a corner,
/// else the longest row starting at the first.
fn row_or_grid(group: &[&Placement], opt: &Options) -> Option<PartPattern> {
    let tol = opt.tolerance;
    let first = group[0];
    let same: Vec<&Placement> = group.iter().copied().filter(|p| same_axes(p.axes, first.axes)).collect();
    if same.len() < 2 {
        return None;
    }
    let pts: Vec<[f64; 3]> = same.iter().map(|p| p.origin).collect();
    if let Some(fit) = lattice_fit(&pts, tol) {
        let s0 = fit.at.iter().position(|&i| i == 0)?;
        let (i0, j0) = (s0 / fit.n2, s0 % fit.n2);
        let flip1 = fit.n1 > 1 && i0 == fit.n1 - 1;
        let flip2 = fit.n2 > 1 && j0 == fit.n2 - 1;
        let corner = (i0 == 0 || flip1) && (j0 == 0 || flip2);
        if corner {
            let d1 = if flip1 { scale(fit.d1, -1.0) } else { fit.d1 };
            let d2 = fit.d2.map(|d| if flip2 { scale(d, -1.0) } else { d });
            let mut copies = Vec::with_capacity(same.len() - 1);
            for i in 0..fit.n1 {
                for j in 0..fit.n2 {
                    if i == 0 && j == 0 {
                        continue;
                    }
                    let oi = if flip1 { fit.n1 - 1 - i } else { i };
                    let oj = if flip2 { fit.n2 - 1 - j } else { j };
                    copies.push(same[fit.at[oi * fit.n2 + oj]].clone());
                }
            }
            let second = d2.filter(|_| fit.n2 > 1).map(|d| (scale(d, 1.0 / norm(d)), norm(d), fit.n2));
            let kind = Kind::Rectangular { dir1: scale(d1, 1.0 / norm(d1)), spacing1: norm(d1), count1: fit.n1, second };
            return Some(PartPattern { kind, part: first.part.clone(), component: first.component, seed: first.clone(), copies });
        }
    }
    // The longest evenly spaced row that starts at the first placement.
    let mut best: Vec<&Placement> = Vec::new();
    for p in &same[1..] {
        let d = sub(p.origin, first.origin);
        if norm(d) <= tol {
            continue;
        }
        let mut run = vec![*p];
        let mut k = 2.0;
        while let Some(next) = same.iter().find(|q| norm(sub(q.origin, add3(first.origin, scale(d, k)))) <= tol) {
            run.push(next);
            k += 1.0;
        }
        if run.len() > best.len() {
            best = run;
        }
    }
    let step = sub(best.first()?.origin, first.origin);
    let kind = Kind::Rectangular { dir1: scale(step, 1.0 / norm(step)), spacing1: norm(step), count1: best.len() + 1, second: None };
    Some(PartPattern { kind, part: first.part.clone(), component: first.component, seed: first.clone(), copies: best.into_iter().cloned().collect() })
}

/// The largest circle starting at the first placement whose placements turn with it.
fn circle(group: &[&Placement], opt: &Options) -> Option<PartPattern> {
    let tol = opt.tolerance;
    let first = group[0];
    let try_ring = |members: &[&Placement]| -> Option<PartPattern> {
        let pts: Vec<[f64; 3]> = members.iter().map(|p| p.origin).collect();
        let fit = circle_fit(&pts, tol)?;
        let n = fit.by_k.len();
        // Seed at the first placement: a full ring starts at index 0 already; an arc may need to
        // run the other way round.
        let (axis, order): ([f64; 3], Vec<usize>) = if fit.by_k[0] == 0 {
            (fit.normal, fit.by_k.clone())
        } else if fit.by_k[n - 1] == 0 && fit.angle_deg < 360.0 {
            (scale(fit.normal, -1.0), fit.by_k.iter().rev().copied().collect())
        } else {
            return None;
        };
        for (k, &m) in order.iter().enumerate() {
            let turn = fit.step * k as f64;
            let p = members[m];
            let want = add3(fit.center, rotate(sub(first.origin, fit.center), axis, turn));
            if norm(sub(p.origin, want)) > tol || !same_axes(p.axes, first.axes.map(|c| rotate(c, axis, turn))) {
                return None;
            }
        }
        let kind = Kind::Circular { origin: fit.center, axis, count: n, angle_deg: fit.angle_deg };
        Some(PartPattern { kind, part: first.part.clone(), component: first.component, seed: first.clone(), copies: order[1..].iter().map(|&m| members[m].clone()).collect() })
    };
    if group.len() >= 3
        && let Some(p) = try_ring(group)
    {
        return Some(p);
    }
    // Circles through the first and two others, with whatever else lies on them.
    let mut best: Option<PartPattern> = None;
    for (x, a) in group.iter().enumerate().skip(1) {
        for b in &group[x + 1..] {
            let Some((center, normal)) = circumcenter(first.origin, a.origin, b.origin) else { continue };
            let r = norm(sub(first.origin, center));
            let on: Vec<&Placement> = group
                .iter()
                .copied()
                .filter(|p| {
                    let q = sub(p.origin, center);
                    dot(q, normal).abs() <= tol && (norm(q) - r).abs() <= tol
                })
                .collect();
            if best.as_ref().is_some_and(|b| on.len() <= b.copies.len() + 1) {
                continue;
            }
            if let Some(p) = try_ring(&on) {
                best = Some(p);
            }
        }
    }
    best
}

/// A pair: the first and another turned half a turn about an axis through the middle between
/// them (the castors on either side of a trolley). A circular pattern of two.
fn half_turn(group: &[&Placement], opt: &Options) -> Option<PartPattern> {
    let first = group[0];
    for p in &group[1..] {
        let Some(axis) = half_turn_axis(first.axes, p.axes) else { continue };
        let mid = scale(add3(first.origin, p.origin), 0.5);
        if norm(sub(p.origin, first.origin)) <= opt.tolerance || dot(sub(first.origin, mid), axis).abs() > opt.tolerance {
            continue;
        }
        let axis = positive(axis);
        let kind = Kind::Circular { origin: mid, axis, count: 2, angle_deg: 360.0 };
        return Some(PartPattern { kind, part: first.part.clone(), component: first.component, seed: first.clone(), copies: vec![(*p).clone()] });
    }
    None
}

/// The axis of the half turn that takes axes `a` to axes `b`, if that is what it is.
fn half_turn_axis(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> Option<[f64; 3]> {
    // Q = B A^T (A and B have the axes as columns); a half turn about u is 2uu^T - I.
    let mut q = [[0.0; 3]; 3];
    for (r, row) in q.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| b[k][r] * a[k][c]).sum();
        }
    }
    let trace = q[0][0] + q[1][1] + q[2][2];
    if (trace + 1.0).abs() > 1e-6 {
        return None; // not a half turn (cos = (trace - 1) / 2 = -1)
    }
    // u u^T = (Q + I) / 2: its largest diagonal entry's column is along u.
    let k = (0..3).max_by(|x, y| q[*x][*x].total_cmp(&q[*y][*y]))?;
    let col = [q[0][k] + if k == 0 { 1.0 } else { 0.0 }, q[1][k] + if k == 1 { 1.0 } else { 0.0 }, q[2][k] + if k == 2 { 1.0 } else { 0.0 }];
    let u = scale(col, 1.0 / norm(col));
    // Check: turning each of a's axes half a turn about u gives b's.
    let turned = a.map(|c| rotate(c, u, PI));
    same_axes(turned, b).then_some(u)
}

pub fn same_axes(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> bool {
    (0..3).all(|c| (0..3).all(|r| (a[c][r] - b[c][r]).abs() <= ANGLE))
}

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

impl PartPattern {
    /// As the pattern the rest of the plugin lists, selects and replaces: its members are the
    /// placements, named as the assembly names them.
    pub fn to_pattern(&self) -> Pattern {
        let member = |p: &Placement| Member {
            name: p.name.clone(),
            com: p.origin,
            bbox_min: p.origin,
            bbox_max: p.origin,
            volume: 0.0,
            fix: None,
            placed: Some(Placed { id: p.id, path: p.path.clone(), axes: p.axes, parent: p.parent }),
        };
        Pattern {
            kind: self.kind.clone(),
            seeds: vec![member(&self.seed)],
            copies: self.copies.iter().map(member).collect(),
            shape: usize::try_from(self.component).unwrap_or(usize::MAX),
            part: Some(self.part.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    fn place(id: i64, part: i64, parent: i64, origin: [f64; 3], axes: [[f64; 3]; 3], first: bool) -> Placement {
        Placement { id, name: format!("P{part}:{id}"), component: part, part: format!("Part{part}"), parent, axes, origin, first, siblings: 0, path: vec![id] }
    }

    fn opt(min: usize) -> Options {
        Options { min_count: min, ..Options::default() }
    }

    #[test]
    fn three_crates_in_a_row_start_at_the_first_even_at_the_far_end() {
        // The trolley's crates: the first placement at x = 405, the others at -405 and 0.
        let axes = [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]];
        let all = vec![place(39, 38, 18, [405.0, -9.0, 0.0], axes, true), place(40, 38, 18, [-405.0, -9.0, 0.0], axes, false), place(50, 38, 18, [0.0, -9.0, 0.0], axes, false)];
        let (p, loose) = find(&all, &opt(3));
        assert!(loose.is_empty(), "{loose:?}");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].seed.id, 39);
        let Kind::Rectangular { dir1, spacing1, count1: 3, second: None } = p[0].kind else { panic!("{:?}", p[0].kind) };
        assert!((spacing1 - 405.0).abs() < 1e-9 && (dir1[0] + 1.0).abs() < 1e-12, "{dir1:?}");
        assert_eq!(p[0].copies.iter().map(|c| c.id).collect::<Vec<_>>(), [50, 40]);
    }

    #[test]
    fn placements_in_another_parent_are_left_alone() {
        let all = vec![
            place(1, 7, 18, [0.0, 0.0, 0.0], I, true),
            place(2, 7, 18, [10.0, 0.0, 0.0], I, false),
            place(3, 7, 18, [20.0, 0.0, 0.0], I, false),
            place(4, 7, 1, [30.0, 0.0, 0.0], I, false),
        ];
        let (p, _) = find(&all, &opt(3));
        assert_eq!(p[0].copies.len(), 2);
        assert!(p[0].copies.iter().all(|c| c.parent == 18));
    }

    #[test]
    fn a_grid_starting_in_the_middle_is_not_offered_but_its_row_from_the_first_is() {
        // 3 x 2 grid, the first placement in the middle of a long side.
        let mut all = vec![place(1, 7, 0, [10.0, 0.0, 0.0], I, true)];
        let mut id = 2;
        for (x, y) in [(0.0, 0.0), (20.0, 0.0), (0.0, 10.0), (10.0, 10.0), (20.0, 10.0)] {
            all.push(place(id, 7, 0, [x, y, 0.0], I, false));
            id += 1;
        }
        // No row of 3 starts at the first placement.
        let (p, loose) = find(&all, &opt(3));
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(loose[0].names.len(), 5);
        // In pairs, each of the others is a pattern of two with it.
        let (p, loose) = find(&all, &opt(2));
        assert_eq!(p.len(), 5);
        assert!(p.iter().all(|p| p.copies.len() == 1 && p.seed.id == 1));
        assert!(loose.is_empty());
    }

    #[test]
    fn a_ring_of_parts_turned_with_it() {
        let all: Vec<Placement> = (0..6)
            .map(|k| {
                let t = k as f64 * PI / 3.0;
                let axes = I.map(|c| rotate(c, [0.0, 0.0, 1.0], t));
                place(k + 1, 5, 0, [50.0 * t.cos(), 50.0 * t.sin(), 3.0], axes, k == 0)
            })
            .collect();
        let (p, loose) = find(&all, &opt(3));
        assert!(loose.is_empty());
        assert!(matches!(p[0].kind, Kind::Circular { count: 6, .. }));
        assert_eq!(p[0].copies.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_ring_whose_parts_do_not_turn_is_no_circular_pattern() {
        let all: Vec<Placement> = (0..6)
            .map(|k| {
                let t = k as f64 * PI / 3.0;
                place(k + 1, 5, 0, [50.0 * t.cos(), 50.0 * t.sin(), 3.0], I, k == 0)
            })
            .collect();
        let (p, _) = find(&all, &opt(3));
        assert!(p.iter().all(|p| !matches!(p.kind, Kind::Circular { .. })), "{p:?}");
    }

    #[test]
    fn castors_turned_half_a_turn_make_a_circle_of_two() {
        // The trolley's fixed castors: z = +-253.5, turned half a turn about Y.
        let a = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
        let b = [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let all = vec![place(52, 51, 1, [-624.5, -20.0, 253.5], a, true), place(91, 51, 1, [-624.5, -20.0, -253.5], b, false)];
        let (p, _) = find(&all, &opt(2));
        assert_eq!(p.len(), 1);
        let Kind::Circular { origin, axis, count: 2, .. } = p[0].kind else { panic!("{:?}", p[0].kind) };
        assert!(norm(sub(origin, [-624.5, -20.0, 0.0])) < 1e-9);
        assert!(norm(sub(axis, [0.0, 1.0, 0.0])) < 1e-9, "{axis:?}");
        // A part placed exactly twice, turned half a turn, is a pair like a mirror: offered at 3 too.
        assert_eq!(find(&all, &opt(3)).0.len(), 1);
    }

    #[test]
    fn half_turn_pairs_among_more_placements_wait_for_pairs() {
        // Four corners turned in pairs (the shelf's holders): not a clean pair, so not at 3.
        let a = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
        let b = [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let all = vec![
            place(1, 22, 18, [10.0, 0.0, 5.0], a, true),
            place(2, 22, 18, [10.0, 0.0, -5.0], b, false),
            place(3, 22, 18, [-10.0, 0.0, 5.0], b, false),
            place(4, 22, 18, [-10.0, 0.0, -5.0], a, false),
        ];
        assert!(find(&all, &opt(3)).0.iter().all(|p| !matches!(p.kind, Kind::Circular { count: 2, .. })));
    }

    #[test]
    fn a_pair_turned_alike_is_a_row_of_two() {
        let a = [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let all = vec![place(72, 71, 1, [624.5, -20.0, 253.5], a, true), place(92, 71, 1, [624.5, -20.0, -253.5], a, false)];
        let (p, _) = find(&all, &opt(2));
        assert!(matches!(p[0].kind, Kind::Rectangular { count1: 2, .. }));
    }
}
