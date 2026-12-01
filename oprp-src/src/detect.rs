//! Pattern and mirror recognition on measured bodies. Pure geometry on the exact mass properties
//! SolidCraft reports (volume, area, centre of mass, bounding box): no host calls, so it is
//! unit-tested natively.
//!
//! 1. Bodies of one shape: equal volume, area and face/edge/vertex counts.
//! 2. A shape group whose bodies all have the same bounding box (translated copies) is fitted as a
//!    row or a full grid of centres of mass.
//! 3. Otherwise it is fitted as a circle: centres of mass coplanar, at one radius, evenly spaced.
//! 4. Otherwise each set of bodies with the same bounding box is fitted as a row or grid.
//! 5. Two patterns of one shape that are mirror images of each other become a pattern and a mirror.
//! 6. Bodies of one shape left over pair up as mirror images across planes square to X, Y or Z:
//!    centres of mass mirrored and bounding boxes mirrored. Pairs across one plane share a mirror.
//!
//! These are candidates. Centres of mass and bounding boxes cannot tell a part from its mirror
//! image, nor prove a circular copy is the seed turned: `lib.rs` builds each candidate first and
//! keeps it only when every new body overlaps the body it replaces completely (exact booleans).

use std::f64::consts::TAU;

/// One closed body as `inspect.measure` reports it.
#[derive(Clone, Debug)]
pub struct Body {
    pub name: String,
    pub volume: f64,
    pub area: f64,
    pub faces: u64,
    pub edges: u64,
    pub vertices: u64,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    pub com: [f64; 3],
    /// Its own axis, when it can turn about it (see `Spin`); filled only when asked for.
    pub spin: Option<Spin>,
}

impl Body {
    fn bbox_size(&self) -> [f64; 3] {
        sub(self.bbox_max, self.bbox_min)
    }
    /// Where the bounding box sits relative to the centre of mass: equal for translated copies,
    /// different for mirrored ones.
    fn bbox_offset(&self) -> [f64; 3] {
        sub(self.bbox_min, self.com)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// How far a centre of mass or bounding box may be off, in mm.
    pub tolerance: f64,
    /// Relative tolerance on volume and area for "the same shape".
    pub relative: f64,
    /// The fewest bodies a pattern has, the original included.
    pub min_count: usize,
    /// Look for mirror images too.
    pub mirrors: bool,
    /// Recognize bolts: allow copies turned about their own axis (hand-placed bolts), for bodies
    /// with a `spin`. Off by default.
    pub turned: bool,
    /// Find patterns of placed parts too (one part placed several times in an assembly).
    pub parts: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { tolerance: 0.01, relative: 1e-5, min_count: 3, mirrors: true, turned: false, parts: true }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// One or two directions; counts include the original.
    Rectangular { dir1: [f64; 3], spacing1: f64, count1: usize, second: Option<([f64; 3], f64, usize)> },
    /// About an axis through `origin`, counter-clockwise about `axis` from the seed; `angle_deg` is
    /// 360 for a full circle, else the arc from the seed to the last copy.
    Circular { origin: [f64; 3], axis: [f64; 3], count: usize, angle_deg: f64 },
    /// Across the plane through `origin` square to `normal` (X, Y or Z).
    Mirror { origin: [f64; 3], normal: [f64; 3] },
}

/// A body a pattern keeps or replaces.
#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub com: [f64; 3],
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    pub volume: f64,
    /// For a copy turned about its own axis or slightly moved: how, so Replace can prove it.
    pub fix: Option<Fix>,
    /// For a placement of a part (a pattern of placed parts): which one, and how it is turned.
    pub placed: Option<Placed>,
}

/// A placement of a part: its occurrence id, the occurrence path to select it by, and how it is
/// turned (its axes as columns) in its parent.
#[derive(Clone, Debug)]
pub struct Placed {
    pub id: i64,
    pub path: Vec<i64>,
    pub axes: [[f64; 3]; 3],
    /// The sub-assembly (component) it is placed in.
    pub parent: i64,
}

/// What to make and what it replaces. A pattern has one seed and its copies in the order
/// SolidCraft's pattern command makes them; a mirror has seeds and `copies[i]` mirrors `seeds[i]`.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub kind: Kind,
    pub seeds: Vec<Member>,
    pub copies: Vec<Member>,
    /// The shape group, so only patterns of one shape are compared.
    pub shape: usize,
    /// For a pattern of placed parts: the part (component) placed.
    pub part: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Skipped {
    pub bodies: Vec<String>,
    pub reason: String,
    /// The shape group (bodies) they belong to; usize::MAX for placed parts.
    pub shape: usize,
}

/// Patterns first, then mirrors.
pub fn find(bodies: &[Body], opt: &Options) -> (Vec<Pattern>, Vec<Skipped>) {
    let mut patterns = Vec::new();
    // Per shape group: the bodies no pattern took.
    let mut leftovers: Vec<(usize, Vec<&Body>)> = Vec::new();
    for (shape, group) in shape_groups(bodies, opt).into_iter().enumerate() {
        let members: Vec<&Body> = group.iter().map(|&i| &bodies[i]).collect();
        if members.len() < 2 {
            continue;
        }
        let plain = plain_patterns(&members, opt);
        // Recognize bolts: the bodies with an axis of their own go through the turned-copies path
        // (copies turned about their own axes, or rotated with a circle), the rest the plain one.
        // Kept only when it leaves fewer bodies unexplained, so it never finds less.
        let (found, left) = if opt.turned && !same_bbox(&members, opt) && members.iter().any(|b| b.spin.is_some()) {
            let (with, without): (Vec<&Body>, Vec<&Body>) = members.iter().partition(|b| b.spin.is_some());
            let (mut found, mut left) = spin_patterns(&with, opt);
            let (more, rest) = plain_patterns(&without, opt);
            found.extend(more);
            left.extend(rest);
            if left.len() <= plain.1.len() { (found, left) } else { plain }
        } else {
            plain
        };
        patterns.extend(found.into_iter().map(|p| Pattern { shape, ..p }));
        if !left.is_empty() {
            leftovers.push((shape, left));
        }
    }
    let mut mirrors = Vec::new();
    if opt.mirrors {
        mirrors.extend(mirrored_patterns(&mut patterns, opt));
        mirrors.extend(mirrored_pairs(&mut leftovers, opt));
    }
    patterns.extend(mirrors);
    let skipped = leftovers
        .into_iter()
        .filter(|(_, left)| !left.is_empty())
        .map(|(shape, left)| Skipped {
            shape,
            bodies: left.iter().map(|b| b.name.clone()).collect(),
            reason: "alike, but in no regular row, full grid or circle and no mirror image of another".into(),
        })
        .collect();
    (patterns, skipped)
}

/// Bodies of one shape as plain copies: one row, grid or circle of them all, else a row or grid per
/// orientation. Returns the patterns and the bodies in none.
fn plain_patterns<'a>(members: &[&'a Body], opt: &Options) -> (Vec<Pattern>, Vec<&'a Body>) {
    let min = opt.min_count.max(2);
    if members.len() < min {
        return (Vec::new(), members.to_vec());
    }
    if same_bbox(members, opt)
        && let Some(p) = fit_lattice(members, opt)
    {
        return (vec![p], Vec::new());
    }
    if let Some(p) = fit_circle(members, opt) {
        return (vec![p], Vec::new());
    }
    // Several patterns of one shape, or a pattern plus strays: try each orientation on its own.
    let mut found = Vec::new();
    let mut left = Vec::new();
    for sub in bbox_groups(members, opt) {
        let part: Vec<&Body> = sub.iter().map(|&i| members[i]).collect();
        match (part.len() >= min).then(|| fit_lattice(&part, opt)).flatten() {
            Some(p) => found.push(p),
            None => left.extend(part),
        }
    }
    (found, left)
}

/// A pattern whose bodies are the mirror images of another pattern's becomes a mirror of that one.
fn mirrored_patterns(patterns: &mut Vec<Pattern>, opt: &Options) -> Vec<Pattern> {
    let mut mirrors = Vec::new();
    let mut gone = vec![false; patterns.len()];
    for a in 0..patterns.len() {
        for b in a + 1..patterns.len() {
            if gone[a] || gone[b] || patterns[a].shape != patterns[b].shape {
                continue;
            }
            let src: Vec<&Member> = patterns[a].seeds.iter().chain(&patterns[a].copies).collect();
            let dst: Vec<&Member> = patterns[b].seeds.iter().chain(&patterns[b].copies).collect();
            if src.len() != dst.len() {
                continue;
            }
            let ca = centroid(src.iter().map(|m| m.com));
            let cb = centroid(dst.iter().map(|m| m.com));
            let Some((k, c)) = mirror_plane(ca, cb, opt.tolerance) else { continue };
            let mut used = vec![false; dst.len()];
            let mut copies = Vec::with_capacity(src.len());
            for s in &src {
                let hit = (0..dst.len()).find(|&j| !used[j] && is_mirror(s, dst[j], k, c, opt.tolerance));
                let Some(j) = hit else { break };
                used[j] = true;
                copies.push(dst[j].clone());
            }
            if copies.len() == src.len() {
                gone[b] = true;
                let seeds = src.into_iter().cloned().collect();
                mirrors.push(Pattern { kind: mirror_kind(k, c), seeds, copies, shape: patterns[a].shape, part: None });
            }
        }
    }
    let mut k = 0;
    patterns.retain(|_| {
        k += 1;
        !gone[k - 1]
    });
    mirrors
}

type Pair = (usize, usize, usize, usize, f64);

/// Leftover bodies of one shape paired as mirror images; pairs across one plane make one mirror,
/// the plane with the most pairs first.
fn mirrored_pairs(leftovers: &mut [(usize, Vec<&Body>)], opt: &Options) -> Vec<Pattern> {
    let tol = opt.tolerance;
    let mut mirrors = Vec::new();
    loop {
        // Every candidate pair: (group, i, j, axis, plane).
        let mut pairs: Vec<Pair> = Vec::new();
        for (g, (_, left)) in leftovers.iter().enumerate() {
            for i in 0..left.len() {
                for j in i + 1..left.len() {
                    let (a, b) = (member(left[i]), member(left[j]));
                    // Handed parts only: a pair that is also a moved copy (a symmetric part) stays
                    // apart, so identical pins or blocks never turn into a chain of mirrors.
                    if same_placement(left[i], left[j], opt) {
                        continue;
                    }
                    if let Some((k, c)) = mirror_plane(a.com, b.com, tol)
                        && is_mirror(&a, &b, k, c, tol)
                    {
                        pairs.push((g, i, j, k, c));
                    }
                }
            }
        }
        let same_plane = |p: &Pair, q: &Pair| p.3 == q.3 && (p.4 - q.4).abs() <= tol;
        let Some(best) = pairs.iter().max_by_key(|p| pairs.iter().filter(|q| same_plane(p, q)).count()).copied() else {
            break;
        };
        let (k, c) = (best.3, best.4);
        let mut taken: Vec<(usize, usize)> = Vec::new();
        let mut seeds = Vec::new();
        let mut copies = Vec::new();
        for p in pairs.iter().filter(|q| same_plane(&best, q)) {
            let (g, i, j) = (p.0, p.1, p.2);
            if taken.contains(&(g, i)) || taken.contains(&(g, j)) {
                continue;
            }
            taken.extend([(g, i), (g, j)]);
            let (a, b) = (leftovers[g].1[i], leftovers[g].1[j]);
            // The seed is the body on the low side of the plane.
            let (s, d) = if a.com[k] < c { (a, b) } else { (b, a) };
            seeds.push(member(s));
            copies.push(member(d));
        }
        let shape = leftovers[best.0].0;
        mirrors.push(Pattern { kind: mirror_kind(k, c), seeds, copies, shape, part: None });
        for (g, (_, left)) in leftovers.iter_mut().enumerate() {
            let mut i = 0;
            left.retain(|_| {
                i += 1;
                !taken.contains(&(g, i - 1))
            });
        }
    }
    mirrors
}

/// The plane square to X, Y or Z halfway between two centres of mass that differ along that axis
/// only: (axis, coordinate of the plane).
fn mirror_plane(a: [f64; 3], b: [f64; 3], tol: f64) -> Option<(usize, f64)> {
    let d = sub(b, a);
    let along: Vec<usize> = (0..3).filter(|&k| d[k].abs() > tol).collect();
    match along[..] {
        [k] => Some((k, (a[k] + b[k]) / 2.0)),
        _ => None,
    }
}

/// `b` sits where `a` mirrored across the plane `x[k] = c` would: centre of mass and bounding box.
fn is_mirror(a: &Member, b: &Member, k: usize, c: f64, tol: f64) -> bool {
    let mut com = a.com;
    com[k] = 2.0 * c - a.com[k];
    let (mut lo, mut hi) = (a.bbox_min, a.bbox_max);
    lo[k] = 2.0 * c - a.bbox_max[k];
    hi[k] = 2.0 * c - a.bbox_min[k];
    close3(com, b.com, tol) && close3(lo, b.bbox_min, tol) && close3(hi, b.bbox_max, tol)
}

fn mirror_kind(k: usize, c: f64) -> Kind {
    let mut origin = [0.0; 3];
    origin[k] = c;
    let mut normal = [0.0; 3];
    normal[k] = 1.0;
    Kind::Mirror { origin, normal }
}

fn centroid(points: impl Iterator<Item = [f64; 3]>) -> [f64; 3] {
    let (mut sum, mut n) = ([0.0; 3], 0.0_f64);
    for p in points {
        sum = add(sum, p);
        n += 1.0;
    }
    scale(sum, 1.0 / n.max(1.0))
}

/// Indexes of bodies of one shape, each group in the bodies' order.
fn shape_groups(bodies: &[Body], opt: &Options) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, b) in bodies.iter().enumerate() {
        let same = |g: &Vec<usize>| {
            let r = &bodies[g[0]];
            r.faces == b.faces
                && r.edges == b.edges
                && r.vertices == b.vertices
                && close_rel(r.volume, b.volume, opt.relative)
                && close_rel(r.area, b.area, opt.relative)
        };
        match groups.iter_mut().find(|g| same(g)) {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups
}

fn bbox_groups(members: &[&Body], opt: &Options) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, b) in members.iter().enumerate() {
        let same = |g: &Vec<usize>| same_placement(members[g[0]], b, opt);
        match groups.iter_mut().find(|g| same(g)) {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups
}

fn same_bbox(members: &[&Body], opt: &Options) -> bool {
    members.iter().all(|b| same_placement(members[0], b, opt))
}

fn same_placement(a: &Body, b: &Body, opt: &Options) -> bool {
    close3(a.bbox_size(), b.bbox_size(), opt.tolerance) && close3(a.bbox_offset(), b.bbox_offset(), opt.tolerance)
}

/// A row (one direction) or a full grid (two) of points: the steps, the counts, and which point
/// sits at each grid position (direction 1 outer, direction 2 inner, as SolidCraft makes copies).
pub(crate) struct LatticeFit {
    pub(crate) d1: [f64; 3],
    pub(crate) d2: Option<[f64; 3]>,
    pub(crate) n1: usize,
    pub(crate) n2: usize,
    pub(crate) at: Vec<usize>,
}

impl LatticeFit {
    pub(crate) fn kind(&self) -> Kind {
        let second = self.d2.filter(|_| self.n2 > 1).map(|d2| (scale(d2, 1.0 / norm(d2)), norm(d2), self.n2));
        Kind::Rectangular { dir1: scale(self.d1, 1.0 / norm(self.d1)), spacing1: norm(self.d1), count1: self.n1, second }
    }
    /// Where the pattern puts the seed's point for grid position `slot`.
    pub(crate) fn place(&self, seed: [f64; 3], slot: usize) -> [f64; 3] {
        let (i, j) = (slot / self.n2, slot % self.n2);
        add(add(seed, scale(self.d1, i as f64)), self.d2.map_or([0.0; 3], |d2| scale(d2, j as f64)))
    }
}

pub(crate) fn lattice_fit(pts: &[[f64; 3]], tol: f64) -> Option<LatticeFit> {
    let n = pts.len();
    if n < 2 {
        return None;
    }
    // The shortest step between two points, then the shortest one not along it.
    let mut d1: Option<[f64; 3]> = None;
    for i in 0..n {
        for j in i + 1..n {
            let d = sub(pts[j], pts[i]);
            if norm(d) > tol && d1.is_none_or(|e| norm(d) < norm(e) - tol * 1e-3) {
                d1 = Some(d);
            }
        }
    }
    let d1 = positive(d1?);
    let u1 = scale(d1, 1.0 / norm(d1));
    let mut d2: Option<[f64; 3]> = None;
    for i in 0..n {
        for j in i + 1..n {
            let d = sub(pts[j], pts[i]);
            let perp = sub(d, scale(u1, dot(d, u1)));
            if norm(perp) > tol && d2.is_none_or(|e| norm(d) < norm(e) - tol * 1e-3) {
                d2 = Some(d);
            }
        }
    }
    let d2 = d2.map(positive);
    // Lattice coordinates of each point relative to the first.
    let mut ij: Vec<(i64, i64)> = Vec::with_capacity(n);
    for p in pts {
        let q = sub(*p, pts[0]);
        let (a, b) = match d2 {
            None => (dot(q, d1) / dot(d1, d1), 0.0),
            Some(d2) => solve2(d1, d2, q)?,
        };
        let (ia, ib) = (a.round(), b.round());
        let back = add(scale(d1, ia), d2.map_or([0.0; 3], |d2| scale(d2, ib)));
        if norm(sub(q, back)) > tol {
            return None;
        }
        ij.push((ia as i64, ib as i64));
    }
    let min_i = ij.iter().map(|c| c.0).min()?;
    let min_j = ij.iter().map(|c| c.1).min()?;
    let max_i = ij.iter().map(|c| c.0).max()?;
    let max_j = ij.iter().map(|c| c.1).max()?;
    let n1 = usize::try_from(max_i - min_i + 1).ok()?;
    let n2 = usize::try_from(max_j - min_j + 1).ok()?;
    if n1.checked_mul(n2)? != n {
        return None; // gaps or a partial grid
    }
    // Each grid position exactly once.
    let mut at: Vec<Option<usize>> = vec![None; n];
    for (k, &(i, j)) in ij.iter().enumerate() {
        let slot = usize::try_from(i - min_i).ok()? * n2 + usize::try_from(j - min_j).ok()?;
        if at.get(slot)?.is_some() {
            return None;
        }
        at[slot] = Some(k);
    }
    if n2 > 1 && d2.is_none() {
        return None;
    }
    Some(LatticeFit { d1, d2, n1, n2, at: at.into_iter().collect::<Option<Vec<_>>>()? })
}

/// A row or a full grid of centres of mass.
fn fit_lattice(members: &[&Body], opt: &Options) -> Option<Pattern> {
    let pts: Vec<[f64; 3]> = members.iter().map(|b| b.com).collect();
    let fit = lattice_fit(&pts, opt.tolerance)?;
    let copies = fit.at[1..].iter().map(|&k| member(members[k])).collect();
    Some(Pattern { kind: fit.kind(), seeds: vec![member(members[fit.at[0]])], copies, shape: 0, part: None })
}

/// Points evenly spaced on one circle: its centre and axis, the step, and which point is the k-th,
/// counter-clockwise about the axis from the seed.
pub(crate) struct CircleFit {
    pub(crate) center: [f64; 3],
    pub(crate) normal: [f64; 3],
    pub(crate) step: f64,
    pub(crate) angle_deg: f64,
    pub(crate) by_k: Vec<usize>,
}

impl CircleFit {
    pub(crate) fn kind(&self) -> Kind {
        Kind::Circular { origin: self.center, axis: self.normal, count: self.by_k.len(), angle_deg: self.angle_deg }
    }
    /// The turn that takes the seed to the k-th copy.
    pub(crate) fn turn(&self, k: usize) -> f64 {
        self.step * k as f64
    }
}

pub(crate) fn circle_fit(pts: &[[f64; 3]], tol: f64) -> Option<CircleFit> {
    let n = pts.len();
    if n < 3 {
        return None;
    }
    let p0 = pts[0];
    let pa = *pts.iter().max_by(|a, b| norm(sub(**a, p0)).total_cmp(&norm(sub(**b, p0))))?;
    let ua = sub(pa, p0);
    if norm(ua) <= tol {
        return None;
    }
    let off_line = |p: [f64; 3]| norm(cross(sub(p, p0), ua)) / norm(ua);
    let pb = *pts.iter().max_by(|a, b| off_line(**a).total_cmp(&off_line(**b)))?;
    if off_line(pb) <= tol {
        return None; // collinear
    }
    let (center, normal) = circumcenter(p0, pa, pb)?;
    // Point the axis the positive way (+Z for a ring in the XY plane), so copies run
    // counter-clockwise seen from that side, whichever three points spanned the circle.
    let normal = positive(normal);
    let r = norm(sub(p0, center));
    if r <= tol {
        return None;
    }
    for p in pts {
        let q = sub(*p, center);
        if dot(q, normal).abs() > tol || (norm(q) - r).abs() > tol {
            return None;
        }
    }
    let u = scale(sub(p0, center), 1.0 / r);
    let v = cross(normal, u);
    let angle = |p: [f64; 3]| {
        let q = sub(p, center);
        dot(q, v).atan2(dot(q, u)).rem_euclid(TAU)
    };
    let mut order: Vec<(f64, usize)> = pts.iter().enumerate().map(|(i, p)| (angle(*p), i)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Gap before each point (cyclic); the seed follows the largest gap.
    let gaps: Vec<f64> = (0..n).map(|k| (order[k].0 - order[(k + n - 1) % n].0).rem_euclid(TAU)).collect();
    let step = gaps.iter().copied().filter(|g| *g * r > tol).fold(f64::INFINITY, f64::min);
    if !step.is_finite() {
        return None;
    }
    let full = ((n as f64 * step - TAU) * r).abs() <= tol;
    // An arc starts after its gap. A full ring has no start of its own: it starts at the body that
    // comes first in the design (the first member), so Spoke1 seeds Spoke2..Spoke6.
    let start = if full { order.iter().position(|o| o.1 == 0)? } else { (0..n).max_by(|a, b| gaps[*a].total_cmp(&gaps[*b]))? };
    let seed_angle = order[start].0;
    let mut by_k: Vec<Option<usize>> = vec![None; n];
    for &(a, i) in &order {
        let rel = (a - seed_angle).rem_euclid(TAU);
        let k = (rel / step).round();
        if ((rel - k * step) * r).abs() > tol || k < 0.0 || k >= n as f64 {
            return None;
        }
        let slot = by_k.get_mut(k as usize)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(i);
    }
    let angle_deg = if full { 360.0 } else { ((n - 1) as f64 * step).to_degrees() };
    Some(CircleFit { center, normal, step, angle_deg, by_k: by_k.into_iter().collect::<Option<Vec<_>>>()? })
}

/// Centres of mass evenly spaced on one circle.
fn fit_circle(members: &[&Body], opt: &Options) -> Option<Pattern> {
    let pts: Vec<[f64; 3]> = members.iter().map(|b| b.com).collect();
    let fit = circle_fit(&pts, opt.tolerance)?;
    let copies = fit.by_k[1..].iter().map(|&k| member(members[k])).collect();
    Some(Pattern { kind: fit.kind(), seeds: vec![member(members[fit.by_k[0]])], copies, shape: 0, part: None })
}

// ---- Turned copies (hand-placed bolts) ----------------------------------------------------------

/// A body that can turn about its own axis without changing what it is: the largest cylinder's
/// axis passes through its centre of mass. A bolt, a pin, a standoff.
#[derive(Clone, Debug)]
pub struct Spin {
    /// The centre of mass, on the axis: where the body is, whichever way it is turned.
    pub point: [f64; 3],
    /// The axis, pointing the same way on every copy (see `lib.rs`).
    pub dir: [f64; 3],
    /// Normals of its largest flat faces along the axis (a hex head's flats): how far it is turned.
    pub flats: Vec<[f64; 3]>,
    /// The body is alike at both ends (a plain pin or a hex prism): its axis has no way it points.
    pub symmetric: bool,
}

/// How a copy differs from where the pattern puts the seed: turned about its own axis and moved.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    /// The axis of the pattern's copy: through `origin` along `dir`.
    pub origin: [f64; 3],
    pub dir: [f64; 3],
    /// Turn about that axis, degrees, counter-clockwise about `dir`.
    pub angle_deg: f64,
    /// Then this move.
    pub shift: [f64; 3],
}

impl Fix {
    /// Too small to matter: the copy is where the pattern puts it.
    pub fn is_none(&self) -> bool {
        self.angle_deg.abs() < 1e-9 && norm(self.shift) < 1e-9
    }
}

/// Bodies of one shape that may be turned about their own axes: split into rows, grids and
/// circles of their axis points. Returns the patterns and the bodies in none.
fn spin_patterns<'a>(members: &[&'a Body], opt: &Options) -> (Vec<Pattern>, Vec<&'a Body>) {
    let spins: Vec<&Spin> = members.iter().filter_map(|b| b.spin.as_ref()).collect();
    if spins.len() != members.len() {
        return (Vec::new(), members.to_vec());
    }
    let tol = opt.tolerance;
    let min = opt.min_count.max(2);
    let pts: Vec<[f64; 3]> = spins.iter().map(|s| s.point).collect();
    let mut left: Vec<usize> = (0..members.len()).collect();
    let mut rows: Vec<(LatticeFit, Vec<usize>)> = Vec::new();
    let mut circles: Vec<(CircleFit, Vec<usize>)> = Vec::new();
    let mut strays: Vec<usize> = Vec::new();
    while left.len() >= min {
        // All that is left at once, else the largest row or circle through the first one left.
        let sub: Vec<[f64; 3]> = left.iter().map(|&i| pts[i]).collect();
        if let Some(fit) = lattice_fit(&sub, tol).filter(|f| parallel(&spins, &left, &f.at)) {
            rows.push((fit, left.clone()));
            left.clear();
            break;
        }
        if let Some(fit) = circle_fit(&sub, tol).filter(|f| turned_with(&spins, &left, f, tol)) {
            circles.push((fit, left.clone()));
            left.clear();
            break;
        }
        let anchor = left[0];
        let row = best_row(anchor, &left, &pts, &spins, tol);
        let circle = best_circle(anchor, &left, &pts, &spins, tol);
        let take = match (row, circle) {
            (Some(r), Some(c)) => {
                if c.len() > r.len() {
                    c
                } else {
                    r
                }
            }
            (Some(r), None) => r,
            (None, Some(c)) => c,
            (None, None) => Vec::new(),
        };
        if take.len() < min {
            strays.push(anchor);
            left.retain(|&i| i != anchor);
            continue;
        }
        let sub: Vec<[f64; 3]> = take.iter().map(|&i| pts[i]).collect();
        if let Some(fit) = lattice_fit(&sub, tol).filter(|f| parallel(&spins, &take, &f.at)) {
            rows.push((fit, take.clone()));
        } else if let Some(fit) = circle_fit(&sub, tol).filter(|f| turned_with(&spins, &take, f, tol)) {
            circles.push((fit, take.clone()));
        } else {
            strays.push(anchor);
            left.retain(|&i| i != anchor);
            continue;
        }
        left.retain(|i| !take.contains(i));
    }
    strays.extend(left);
    // Rows alike (direction, spacing, count) that together make a full grid become that grid.
    let mut merged: Vec<(LatticeFit, Vec<usize>)> = Vec::new();
    let mut used = vec![false; rows.len()];
    for a in 0..rows.len() {
        if used[a] || rows[a].0.n2 > 1 {
            continue;
        }
        let alike: Vec<usize> = (a..rows.len())
            .filter(|&b| !used[b] && rows[b].0.n2 == 1 && rows[b].0.n1 == rows[a].0.n1 && close3(rows[b].0.d1, rows[a].0.d1, tol))
            .collect();
        if alike.len() > 1 {
            let idx: Vec<usize> = alike.iter().flat_map(|&b| rows[b].1.clone()).collect();
            let sub: Vec<[f64; 3]> = idx.iter().map(|&i| pts[i]).collect();
            if let Some(fit) = lattice_fit(&sub, tol).filter(|f| f.n2 > 1 && parallel(&spins, &idx, &f.at)) {
                for &b in &alike {
                    used[b] = true;
                }
                merged.push((fit, idx));
            }
        }
    }
    let mut patterns = Vec::new();
    for (k, (fit, idx)) in rows.into_iter().enumerate() {
        if !used[k] {
            patterns.push(lattice_pattern(&fit, &idx, members, &spins));
        }
    }
    for (fit, idx) in merged {
        patterns.push(lattice_pattern(&fit, &idx, members, &spins));
    }
    for (fit, idx) in circles {
        patterns.push(circle_pattern(&fit, &idx, members, &spins));
    }
    (patterns, strays.into_iter().map(|i| members[i]).collect())
}

/// Every body of the fit has its axis along the first one's: they are moved copies, turned at most
/// about their own axes.
fn parallel(spins: &[&Spin], idx: &[usize], at: &[usize]) -> bool {
    let first = spins[idx[at[0]]].dir;
    at.iter().all(|&k| same_axis(spins[idx[k]], first))
}

/// The body's axis runs along `dir`: pointing the same way, or either way for a body that is alike
/// at both ends.
fn same_axis(s: &Spin, dir: [f64; 3]) -> bool {
    let d = dot(s.dir, dir);
    if s.symmetric { d.abs() > 1.0 - 1e-6 } else { d > 1.0 - 1e-6 }
}

/// Every body of the circle has its axis where turning the seed's about the circle's axis puts it.
fn turned_with(spins: &[&Spin], idx: &[usize], fit: &CircleFit, tol: f64) -> bool {
    let seed = spins[idx[fit.by_k[0]]];
    fit.by_k.iter().enumerate().all(|(k, &m)| {
        let dir = rotate(seed.dir, fit.normal, fit.turn(k));
        same_axis(spins[idx[m]], dir) && norm(sub(spins[idx[m]].point, add(fit.center, rotate(sub(seed.point, fit.center), fit.normal, fit.turn(k))))) <= tol
    })
}

/// The longest evenly spaced row through `anchor`, of bodies whose axes run alike.
fn best_row(anchor: usize, left: &[usize], pts: &[[f64; 3]], spins: &[&Spin], tol: f64) -> Option<Vec<usize>> {
    let pa = pts[anchor];
    let mut best: Option<Vec<usize>> = None;
    for &j in left {
        let d = sub(pts[j], pa);
        let g = norm(d);
        if j == anchor || g <= tol {
            continue;
        }
        let u = scale(d, 1.0 / g);
        let on_line: Vec<(f64, usize)> = left
            .iter()
            .filter(|&&i| norm(cross(sub(pts[i], pa), u)) <= tol && same_axis(spins[i], spins[anchor].dir))
            .map(|&i| (dot(sub(pts[i], pa), u), i))
            .collect();
        // Steps of `g` both ways from the anchor, as far as they go.
        let mut run = vec![anchor];
        for sign in [1.0, -1.0] {
            let mut k = 1.0;
            while let Some(&(_, i)) = on_line.iter().find(|(t, _)| (t - sign * k * g).abs() <= tol) {
                run.push(i);
                k += 1.0;
            }
        }
        if best.as_ref().is_none_or(|b| run.len() > b.len()) {
            best = Some(run);
        }
    }
    best
}

/// The largest circle through `anchor` of evenly spaced bodies, each turned with the circle.
fn best_circle(anchor: usize, left: &[usize], pts: &[[f64; 3]], spins: &[&Spin], tol: f64) -> Option<Vec<usize>> {
    let pa = pts[anchor];
    let mut best: Option<Vec<usize>> = None;
    for (x, &j) in left.iter().enumerate() {
        for &k in &left[x + 1..] {
            if j == anchor || k == anchor {
                continue;
            }
            let Some((center, normal)) = circumcenter(pa, pts[j], pts[k]) else { continue };
            let r = norm(sub(pa, center));
            let on: Vec<usize> = left
                .iter()
                .copied()
                .filter(|&i| {
                    let q = sub(pts[i], center);
                    dot(q, normal).abs() <= tol && (norm(q) - r).abs() <= tol
                })
                .collect();
            if best.as_ref().is_some_and(|b| on.len() <= b.len()) {
                continue;
            }
            // Anchor first, so a full ring starts at it.
            let mut idx = vec![anchor];
            idx.extend(on.iter().copied().filter(|&i| i != anchor));
            let sub: Vec<[f64; 3]> = idx.iter().map(|&i| pts[i]).collect();
            if circle_fit(&sub, tol).is_some_and(|f| turned_with(spins, &idx, &f, tol)) {
                best = Some(idx);
            }
        }
    }
    best
}

fn lattice_pattern(fit: &LatticeFit, idx: &[usize], members: &[&Body], spins: &[&Spin]) -> Pattern {
    let seed = spins[idx[fit.at[0]]];
    let copies = (1..fit.at.len())
        .map(|slot| {
            let m = idx[fit.at[slot]];
            let fix = spin_fix(seed, spins[m], fit.place(seed.point, slot), seed.dir, &|v| v);
            Member { fix: Some(fix), ..member(members[m]) }
        })
        .collect();
    Pattern { kind: fit.kind(), seeds: vec![member(members[idx[fit.at[0]]])], copies, shape: 0, part: None }
}

fn circle_pattern(fit: &CircleFit, idx: &[usize], members: &[&Body], spins: &[&Spin]) -> Pattern {
    let seed = spins[idx[fit.by_k[0]]];
    let copies = (1..fit.by_k.len())
        .map(|k| {
            let m = idx[fit.by_k[k]];
            let turn = |v: [f64; 3]| rotate(v, fit.normal, fit.turn(k));
            let place = add(fit.center, turn(sub(seed.point, fit.center)));
            let fix = spin_fix(seed, spins[m], place, turn(seed.dir), &turn);
            Member { fix: Some(fix), ..member(members[m]) }
        })
        .collect();
    Pattern { kind: fit.kind(), seeds: vec![member(members[idx[fit.by_k[0]]])], copies, shape: 0, part: None }
}

/// How far the copy is turned about its axis and moved from where the pattern puts the seed
/// (`place`, its axis `dir`; `carry` turns a seed direction as the pattern does). The turn is the
/// smallest that brings the pattern's first flat onto one of the copy's.
fn spin_fix(seed: &Spin, copy: &Spin, place: [f64; 3], dir: [f64; 3], carry: &dyn Fn([f64; 3]) -> [f64; 3]) -> Fix {
    let angle = seed.flats.first().map_or(0.0, |&f| {
        let from = carry(f);
        copy.flats
            .iter()
            .map(|&to| dot(cross(from, to), dir).atan2(dot(from, to)))
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.0)
    });
    Fix { origin: place, dir, angle_deg: angle.to_degrees(), shift: sub(copy.point, place) }
}

/// `v` turned by `angle` radians about the unit axis `a` (Rodrigues).
pub(crate) fn rotate(v: [f64; 3], a: [f64; 3], angle: f64) -> [f64; 3] {
    let (s, c) = angle.sin_cos();
    add(add(scale(v, c), scale(cross(a, v), s)), scale(a, dot(a, v) * (1.0 - c)))
}

/// The direction flipped, if needed, so its largest component is positive: the seed is then the
/// corner with the lowest coordinates.
pub(crate) fn positive(d: [f64; 3]) -> [f64; 3] {
    let big = d.iter().copied().fold(0.0_f64, |m, x| if x.abs() > m.abs() + 1e-12 { x } else { m });
    if big < 0.0 { scale(d, -1.0) } else { d }
}

fn member(b: &Body) -> Member {
    Member { name: b.name.clone(), com: b.com, bbox_min: b.bbox_min, bbox_max: b.bbox_max, volume: b.volume, fix: None, placed: None }
}

/// Centre and unit normal of the circle through three points.
pub(crate) fn circumcenter(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let n = cross(ab, ac);
    let nn = dot(n, n);
    if nn <= f64::EPSILON {
        return None;
    }
    let t1 = scale(cross(n, ab), dot(ac, ac));
    let t2 = scale(cross(ac, n), dot(ab, ab));
    let center = add(a, scale(add(t1, t2), 0.5 / nn));
    Some((center, scale(n, 1.0 / nn.sqrt())))
}

/// a, b with a*d1 + b*d2 closest to q.
fn solve2(d1: [f64; 3], d2: [f64; 3], q: [f64; 3]) -> Option<(f64, f64)> {
    let (a11, a12, a22) = (dot(d1, d1), dot(d1, d2), dot(d2, d2));
    let (b1, b2) = (dot(d1, q), dot(d2, q));
    let det = a11 * a22 - a12 * a12;
    if det.abs() <= f64::EPSILON * a11 * a22 {
        return None;
    }
    Some(((b1 * a22 - b2 * a12) / det, (a11 * b2 - a12 * b1) / det))
}

pub fn close_rel(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * a.abs().max(b.abs()).max(1e-9)
}
pub fn close3(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}
pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(name: &str, min: [f64; 3], size: [f64; 3]) -> Body {
        let max = add(min, size);
        Body {
            name: name.into(),
            volume: size[0] * size[1] * size[2],
            area: 2.0 * (size[0] * size[1] + size[1] * size[2] + size[0] * size[2]),
            faces: 6,
            edges: 12,
            vertices: 8,
            bbox_min: min,
            bbox_max: max,
            com: scale(add(min, max), 0.5),
            spin: None,
        }
    }

    /// A 8 x 3 x 2 block centred at radius 10 from (100, 0), turned by `deg` about Z.
    fn tooth(name: &str, deg: f64) -> Body {
        let t = deg.to_radians();
        let com = [100.0 + 10.0 * t.cos(), 10.0 * t.sin(), 1.0];
        let (c, s) = (t.cos().abs(), t.sin().abs());
        let half = [(8.0 * c + 3.0 * s) / 2.0, (8.0 * s + 3.0 * c) / 2.0, 1.0];
        Body {
            name: name.into(),
            volume: 48.0,
            area: 92.0,
            faces: 6,
            edges: 12,
            vertices: 8,
            bbox_min: sub(com, half),
            bbox_max: add(com, half),
            com,
            spin: None,
        }
    }

    /// A hex-head bolt standing on Z at (x, y), its head turned `deg`: its flats every 60 degrees.
    fn bolt(name: &str, x: f64, y: f64, deg: f64) -> Body {
        let a = deg.to_radians();
        let half = [6.5 + 1.0 * (3.0 * a).sin().abs(), 7.5 - 1.0 * (3.0 * a).sin().abs(), 15.0];
        let com = [x, y, 11.98];
        let flats = (0..6).map(|m| {
            let t = a + m as f64 * TAU / 6.0;
            [t.cos(), t.sin(), 0.0]
        });
        Body {
            name: name.into(),
            volume: 1988.43,
            area: 1100.0,
            faces: 10,
            edges: 24,
            vertices: 12,
            bbox_min: [x - half[0], y - half[1], 0.0],
            bbox_max: [x + half[0], y + half[1], 30.0],
            com,
            spin: Some(Spin { point: com, dir: [0.0, 0.0, 1.0], flats: flats.collect(), symmetric: false }),
        }
    }

    /// The defaults with Recognize bolts on.
    const BOLTS: Options = Options { tolerance: 0.01, relative: 1e-5, min_count: 3, mirrors: true, turned: true, parts: true };

    fn turns(p: &Pattern) -> Vec<f64> {
        p.copies.iter().map(|c| (c.fix.as_ref().unwrap().angle_deg * 1e6).round() / 1e6).collect()
    }

    #[test]
    fn hand_placed_bolts_split_into_a_row_and_a_ring() {
        let mut bodies = vec![bolt("Bolt", 0.0, 0.0, 0.0), bolt("Row2", 30.0, 0.0, 7.0), bolt("Row3", 60.0, 0.0, -4.0), bolt("Row4", 90.0, 0.0, 12.0)];
        let off = [3.0, -5.0, 8.0, 0.0, -2.0, 6.0];
        for (k, e) in off.iter().enumerate() {
            let t = k as f64 * TAU / 6.0;
            bodies.push(bolt(&format!("Ring{}", k + 1), 200.0 + 40.0 * t.cos(), 40.0 * t.sin(), 60.0 * k as f64 + e));
        }
        let (p, s) = find(&bodies, &BOLTS);
        assert!(s.is_empty(), "{s:?}");
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(matches!(p[0].kind, Kind::Rectangular { count1: 4, second: None, .. }));
        assert_eq!(p[0].seeds[0].name, "Bolt");
        assert_eq!(turns(&p[0]), [7.0, -4.0, 12.0]);
        let Kind::Circular { count: 6, origin, .. } = p[1].kind else { panic!("{:?}", p[1].kind) };
        assert!(close3(origin, [200.0, 0.0, 11.98], 1e-9));
        assert_eq!(p[1].seeds[0].name, "Ring1");
        let copies: Vec<_> = p[1].copies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(copies, ["Ring2", "Ring3", "Ring4", "Ring5", "Ring6"]);
        // Each relative to Ring1, which is turned 3 degrees itself.
        assert_eq!(turns(&p[1]), [-8.0, 5.0, -3.0, -5.0, 3.0]);
        assert!(p.iter().flat_map(|p| &p.copies).all(|c| norm(c.fix.as_ref().unwrap().shift) < 1e-9));
    }

    #[test]
    fn turned_bolts_in_two_rows_make_a_grid_and_a_stray_is_left() {
        let mut bodies = Vec::new();
        let turn = [[0.0, 11.0, -7.0], [5.0, -13.0, 2.0]];
        for (j, row) in turn.iter().enumerate() {
            for (i, d) in row.iter().enumerate() {
                bodies.push(bolt(&format!("B{i}{j}"), 25.0 * i as f64, 40.0 * j as f64, *d));
            }
        }
        bodies.push(bolt("Stray", 37.0, 2.0, 4.0));
        let (p, s) = find(&bodies, &BOLTS);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(matches!(p[0].kind, Kind::Rectangular { count1: 3, second: Some((_, _, 2)), .. }), "{:?}", p[0].kind);
        assert_eq!(p[0].seeds[0].name, "B00");
        assert_eq!(s[0].bodies, ["Stray"]);
    }

    #[test]
    fn bodies_without_an_axis_do_not_stop_the_rest_of_their_shape() {
        // A plain row whose axes were never read, beside a ring of bolts turned with it.
        let mut bodies: Vec<Body> = (0..4).map(|i| Body { spin: None, ..bolt(&format!("Plain{i}"), 20.0 * i as f64, -100.0, 0.0) }).collect();
        for k in 0..6 {
            let t = k as f64 * TAU / 6.0;
            bodies.push(bolt(&format!("Ring{k}"), 40.0 * t.cos(), 40.0 * t.sin(), 60.0 * k as f64 + [0.0, 4.0, -3.0, 2.0, 7.0, -1.0][k]));
        }
        let (p, s) = find(&bodies, &BOLTS);
        assert!(s.is_empty(), "{s:?}");
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p.iter().any(|p| matches!(p.kind, Kind::Circular { count: 6, .. })));
        assert!(p.iter().any(|p| matches!(p.kind, Kind::Rectangular { count1: 4, .. })));
    }

    #[test]
    fn pins_alike_at_both_ends_ring_whichever_way_their_axes_point() {
        // Radial pins round a hub, as spokes: plain cylinders, so their axes point either way.
        let bodies: Vec<Body> = (0..6)
            .map(|k| {
                let t = k as f64 * TAU / 6.0;
                let r = [t.cos(), t.sin(), 0.0];
                let com = [-60.0 + 27.5 * r[0], 30.0 + 27.5 * r[1], 3.0];
                let flip = if k % 2 == 0 { 1.0 } else { -1.0 };
                Body {
                    name: format!("Spoke{}", k + 1),
                    volume: 300.0,
                    area: 250.0,
                    faces: 3,
                    edges: 2,
                    vertices: 0,
                    bbox_min: sub(com, [5.0 + 3.0 * r[0].abs(), 5.0 + 3.0 * r[1].abs(), 3.0]),
                    bbox_max: add(com, [5.0 + 3.0 * r[0].abs(), 5.0 + 3.0 * r[1].abs(), 3.0]),
                    com,
                    spin: Some(Spin { point: com, dir: scale(r, flip), flats: Vec::new(), symmetric: true }),
                }
            })
            .collect();
        let (p, s) = find(&bodies, &BOLTS);
        assert!(s.is_empty(), "{s:?}");
        assert_eq!(p.len(), 1);
        assert!(matches!(p[0].kind, Kind::Circular { count: 6, .. }));
    }

    #[test]
    fn without_turned_copies_hand_placed_bolts_are_not_recognized() {
        let bodies = vec![bolt("A", 0.0, 0.0, 0.0), bolt("B", 30.0, 0.0, 7.0), bolt("C", 60.0, 0.0, -4.0)];
        let (p, _) = find(&bodies, &Options::default());
        assert!(p.is_empty(), "{p:?}");
        let (p, _) = find(&bodies, &BOLTS);
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn row_of_four_in_any_order() {
        let s = [10.0, 6.0, 4.0];
        let bodies = vec![block("c", [40.0, 0.0, 0.0], s), block("a", [0.0, 0.0, 0.0], s), block("d", [60.0, 0.0, 0.0], s), block("b", [20.0, 0.0, 0.0], s)];
        let (p, skipped) = find(&bodies, &Options::default());
        assert!(skipped.is_empty());
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].seeds[0].name, "a");
        let names: Vec<_> = p[0].copies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["b", "c", "d"]);
        let Kind::Rectangular { spacing1, count1, second, dir1 } = p[0].kind else { panic!("{:?}", p[0].kind) };
        assert!((spacing1 - 20.0).abs() < 1e-9 && count1 == 4 && second.is_none());
        assert!(close3(dir1, [1.0, 0.0, 0.0], 1e-9));
    }

    #[test]
    fn grid_three_by_two_in_command_order() {
        let s = [5.0, 5.0, 8.0];
        let mut bodies = Vec::new();
        for (n, (i, j)) in [(2, 1), (0, 0), (1, 0), (0, 1), (2, 0), (1, 1)].iter().enumerate() {
            bodies.push(block(&format!("g{i}{j}_{n}"), [12.0 * *i as f64, 40.0 + 15.0 * *j as f64, 0.0], s));
        }
        let (p, _) = find(&bodies, &Options::default());
        assert_eq!(p.len(), 1);
        assert!(p[0].seeds[0].name.starts_with("g00"));
        let names: Vec<_> = p[0].copies.iter().map(|c| &c.name[..3]).collect();
        assert_eq!(names, ["g01", "g10", "g11", "g20", "g21"]);
    }

    #[test]
    fn partial_grid_is_skipped() {
        let s = [5.0, 5.0, 8.0];
        let bodies: Vec<_> = [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1)]
            .iter()
            .map(|(i, j)| block(&format!("g{i}{j}"), [12.0 * *i as f64, 15.0 * *j as f64, 0.0], s))
            .collect();
        let (p, skipped) = find(&bodies, &Options::default());
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn full_ring_of_rotated_teeth() {
        let bodies: Vec<_> = [120.0, 0.0, 300.0, 60.0, 240.0, 180.0].iter().map(|d| tooth(&format!("t{d}"), *d)).collect();
        let (p, _) = find(&bodies, &Options::default());
        assert_eq!(p.len(), 1);
        let Kind::Circular { origin, axis, count, angle_deg } = p[0].kind else { panic!() };
        assert!(close3(origin, [100.0, 0.0, 1.0], 1e-9));
        assert_eq!(count, 6);
        assert_eq!(angle_deg, 360.0);
        // Axis +Z, seeded at the first body, copies counter-clockwise from above.
        assert!(close3(axis, [0.0, 0.0, 1.0], 1e-9), "{axis:?}");
        assert_eq!(p[0].seeds[0].name, "t120");
        let copies: Vec<_> = p[0].copies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(copies, ["t180", "t240", "t300", "t0", "t60"]);
    }

    #[test]
    fn a_ring_whose_first_points_turn_clockwise_still_runs_counter_clockwise() {
        // The circle is spanned from the first body and the ones farthest from it; listing the
        // bodies clockwise used to give a -Z axis and a seed in the middle of the list.
        let bodies: Vec<_> = (1..=6).map(|i| tooth(&format!("s{i}"), -60.0 * i as f64)).collect();
        let (p, _) = find(&bodies, &Options::default());
        let Kind::Circular { axis, .. } = p[0].kind else { panic!() };
        assert!(close3(axis, [0.0, 0.0, 1.0], 1e-9), "{axis:?}");
        assert_eq!(p[0].seeds[0].name, "s1");
        let copies: Vec<_> = p[0].copies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(copies, ["s6", "s5", "s4", "s3", "s2"]);
    }

    #[test]
    fn partial_arc_starts_after_the_gap() {
        let bodies: Vec<_> = [90.0, 30.0, 60.0, 120.0].iter().map(|d| tooth(&format!("t{d}"), *d)).collect();
        let (p, _) = find(&bodies, &Options::default());
        assert_eq!(p.len(), 1);
        let Kind::Circular { count, angle_deg, axis, .. } = p[0].kind else { panic!() };
        assert_eq!(count, 4);
        assert!((angle_deg - 90.0).abs() < 1e-9);
        let expected = if axis[2] > 0.0 { "t30" } else { "t120" };
        assert_eq!(p[0].seeds[0].name, expected);
    }

    #[test]
    fn different_shapes_never_group_and_two_is_below_the_minimum() {
        let bodies = vec![block("a", [0.0; 3], [1.0, 2.0, 3.0]), block("b", [10.0, 0.0, 0.0], [1.0, 2.0, 3.0]), block("c", [20.0, 0.0, 0.0], [3.0, 2.0, 1.0001])];
        // a and b are alike but only two, and a symmetric block is no handed part to mirror.
        let (p, s) = find(&bodies, &Options::default());
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].bodies, ["a", "b"]);
    }

    /// An L: a 10 x 4 x 4 foot with a 2 x 4 x 10 post at its low-x end (as in tests/loose-mirrors.sc),
    /// or its mirror image with the post at the high-x end.
    fn bracket(name: &str, x: f64, y: f64, mirrored: bool) -> Body {
        let com_x = 4.076_923_076_923_077;
        let com = [x + if mirrored { 10.0 - com_x } else { com_x }, y + 2.0, 3.153_846_153_846_154];
        Body {
            name: name.into(),
            volume: 208.0,
            area: 264.0,
            faces: 8,
            edges: 18,
            vertices: 12,
            bbox_min: [x, y, 0.0],
            bbox_max: [x + 10.0, y + 4.0, 10.0],
            com,
            spin: None,
        }
    }

    #[test]
    fn a_bracket_and_its_mirror_image() {
        let bodies = vec![bracket("right", 160.0, 0.0, true), bracket("left", 130.0, 0.0, false)];
        let (p, s) = find(&bodies, &Options::default());
        assert!(s.is_empty());
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, Kind::Mirror { origin: [150.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0] });
        assert_eq!(p[0].seeds[0].name, "left");
        assert_eq!(p[0].copies[0].name, "right");
    }

    #[test]
    fn two_brackets_side_by_side_are_no_mirror() {
        // Both the same way round: their bounding boxes do not mirror.
        let bodies = vec![bracket("a", 0.0, 0.0, false), bracket("b", 20.0, 0.0, false)];
        let (p, s) = find(&bodies, &Options::default());
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(s[0].bodies.len(), 2);
    }

    #[test]
    fn pairs_across_one_plane_share_a_mirror() {
        let bodies = vec![
            bracket("l1", 0.0, 0.0, false),
            bracket("r1", 30.0, 0.0, true),
            bracket("l2", 5.0, 20.0, false),
            bracket("r2", 25.0, 20.0, true),
            bracket("odd", 100.0, 50.0, false),
        ];
        let (p, s) = find(&bodies, &Options::default());
        assert_eq!(p.len(), 1, "{p:?}");
        let seeds: Vec<_> = p[0].seeds.iter().map(|m| m.name.as_str()).collect();
        let copies: Vec<_> = p[0].copies.iter().map(|m| m.name.as_str()).collect();
        assert_eq!((seeds.as_slice(), copies.as_slice()), (["l1", "l2"].as_slice(), ["r1", "r2"].as_slice()));
        assert_eq!(s[0].bodies, ["odd"]);
    }

    #[test]
    fn a_row_and_its_mirrored_row_are_a_pattern_and_a_mirror() {
        let mut bodies = Vec::new();
        for i in 0..3 {
            bodies.push(bracket(&format!("l{i}"), 15.0 * i as f64, 0.0, false));
            bodies.push(bracket(&format!("r{i}"), 100.0 - 15.0 * i as f64, 0.0, true));
        }
        let (p, s) = find(&bodies, &Options::default());
        assert!(s.is_empty());
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(matches!(p[0].kind, Kind::Rectangular { count1: 3, second: None, .. }));
        assert_eq!(p[1].kind, Kind::Mirror { origin: [55.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0] });
        let seeds: Vec<_> = p[1].seeds.iter().map(|m| m.name.clone()).collect();
        let pattern: Vec<_> = p[0].seeds.iter().chain(&p[0].copies).map(|m| m.name.clone()).collect();
        assert_eq!(seeds, pattern, "the mirror copies the pattern's bodies");
        for (a, b) in p[1].seeds.iter().zip(&p[1].copies) {
            assert_eq!(a.name[1..], b.name[1..]);
        }
    }

    #[test]
    fn two_rows_of_one_shape_are_found_apart_only_as_a_grid() {
        // Two rows of 3 at different y: a full 3 x 2 grid.
        let s = [2.0, 2.0, 2.0];
        let mut bodies = Vec::new();
        for i in 0..3 {
            bodies.push(block(&format!("a{i}"), [10.0 * i as f64, 0.0, 0.0], s));
            bodies.push(block(&format!("b{i}"), [10.0 * i as f64, 50.0, 0.0], s));
        }
        let (p, _) = find(&bodies, &Options::default());
        assert_eq!(p.len(), 1);
        assert!(matches!(p[0].kind, Kind::Rectangular { second: Some(_), .. }));
    }

    #[test]
    fn mirrored_copies_are_not_translations() {
        // Same size, but the centre of mass sits at the other end of the box: an L shape and its mirror.
        let mut a = block("a", [0.0; 3], [4.0, 2.0, 2.0]);
        let mut b = block("b", [10.0, 0.0, 0.0], [4.0, 2.0, 2.0]);
        let mut c = block("c", [20.0, 0.0, 0.0], [4.0, 2.0, 2.0]);
        a.com[0] -= 0.5;
        b.com[0] += 0.5;
        c.com[0] -= 0.5;
        let (p, s) = find(&[a, b, c], &Options::default());
        // Not a row of three; b mirrors a (across x = 7) or c (across x = 17), the other is left over.
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(matches!(p[0].kind, Kind::Mirror { normal: [1.0, 0.0, 0.0], .. }));
        assert_eq!(p[0].seeds.len(), 1);
        assert_eq!(s[0].bodies.len(), 1);
    }
}
