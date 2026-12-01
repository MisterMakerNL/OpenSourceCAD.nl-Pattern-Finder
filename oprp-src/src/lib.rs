//! OpensourceCad.nl Pattern recognition Plugin (OPRP): finds bodies that are copies of one another, laid out in a row, a grid or a
//! circle, or mirror images of one another, lists them in a Patterns panel, selects them, and
//! replaces each set with the bodies it was made from and a real Pattern or Mirror feature.

pub mod detect;
pub mod placements;

#[cfg(target_arch = "wasm32")]
mod plugin {
    wit_bindgen::generate!({ path: "wit", world: "panel-plugin" });

    use crate::detect::{self, Body, Kind, Options, Pattern, Skipped, Spin};
    use crate::placements::{self, Placement};
    use craft::plugin::log::{self, Level};
    use craft::plugin::types::{CommandFailure, Datum, FieldFailure, PluginError, Value as Cell};
    use craft::plugin::ui::{self, ButtonSpec, Column, Declarations, DockZone, Layout, Node, PanelSpec, SelectionMode, TableSpec, UiEvent, Widget};
    use craft::plugin::{commands, user_storage};
    use serde_json::{Value, json};

    const PANEL: &str = "patterns";
    /// The options of the last Find and what each of its rows was, so the panel's buttons work on
    /// the same patterns the table shows.
    const LAST_FIND: &str = "last_find";
    const OPTION_KEYS: [&str; 6] = ["bodies", "tolerance", "min_count", "mirrors", "bolts", "parts"];

    struct Plugin;

    /// What happened to one recognized pattern in a Replace run.
    enum Outcome {
        /// Replaced by the feature with this name.
        Replaced(String),
        Skipped,
        /// Built, but not an exact match for the bodies it would replace: left as it was.
        Kept(String),
        /// Not reached: the run used the commands it may call. Replace again does the rest.
        Later,
    }

    impl exports::craft::plugin::entry::Guest for Plugin {
        fn execute(entry: String, params: String) -> Result<String, PluginError> {
            let params: Value = serde_json::from_str(&params).map_err(|e| invalid("params", e))?;
            match entry.as_str() {
                "find" => find(&params),
                "select" => select(&params),
                "replace" => replace_entry(&params),
                _ => Err(invalid("entry", format!("no entry `{entry}`"))),
            }
            .map(|v| v.to_string())
        }
    }

    // ---- Entries ------------------------------------------------------------------------------

    /// Find, fill the panel and open it.
    fn find(params: &Value) -> Result<Value, PluginError> {
        let settings = settings(params)?;
        let (patterns, skipped) = detect_now(&settings)?;
        remember(&settings, &patterns)?;
        show(&patterns, &skipped, &[])?;
        ui::show_panel(PANEL, true)?;
        Ok(report(&patterns, &skipped, None))
    }

    /// Select the bodies of the table's picked rows in the viewport.
    fn select(params: &Value) -> Result<Value, PluginError> {
        let settings = settings(params)?;
        let (patterns, skipped) = detect_now(&settings)?;
        let mut names: Vec<String> = Vec::new();
        for id in rows(params) {
            if id == "left-out" {
                continue; // a note, not bodies of this component
            }
            // A pick left over from an earlier Find's table names no row of this one: skip it.
            if let Some(n) = id.strip_prefix('u') {
                let Some(s) = n.parse::<usize>().ok().and_then(|k| skipped.get(k.wrapping_sub(1))) else { continue };
                names.extend(s.bodies.iter().cloned());
            } else {
                let listed = last_find()?.get("rows").and_then(Value::as_array).map(Vec::len).unwrap_or(patterns.len());
                if !id.trim().parse::<usize>().is_ok_and(|n| n >= 1 && n <= listed) {
                    continue;
                }
                let p = resolve(&id, &patterns)?;
                names.extend(p.seeds.iter().chain(&p.copies).map(|m| m.name.clone()));
            }
        }
        // A placement of a part is selected by its occurrence path, a body by its name.
        let placed = PLACEMENTS.with(|p| p.borrow().clone());
        let items: Vec<Value> = names
            .iter()
            .map(|n| match placed.iter().find(|p| p.name == *n) {
                Some(p) => json!({"type": "occurrence", "path": p.path}),
                None => json!({"type": "body", "name": n}),
            })
            .collect();
        run("select.set", &json!({"items": items}))?;
        Ok(json!({"selected": names.len()}))
    }

    /// Replace the picked rows (or, with none, every pattern but those in `skip`), then show what
    /// is left.
    fn replace_entry(params: &Value) -> Result<Value, PluginError> {
        let settings = settings(params)?;
        let opt = options(&settings)?;
        let (patterns, skipped) = detect_now(&settings)?;
        if patterns.is_empty() {
            return Err(PluginError::Unsupported("no pattern or mirror to replace: run Find patterns to see what was found".into()));
        }
        let mut chosen = vec![false; patterns.len()];
        // A pick left over from an earlier Find's table (row 17 of a list that now has 1 row) is no
        // row of this table: leave it out, as if it was not picked.
        let listed = last_find()?.get("rows").and_then(Value::as_array).map(Vec::len);
        let picked: Vec<String> = rows(params)
            .into_iter()
            .filter(|id| !id.starts_with('u') && id != "left-out")
            .filter(|id| id.trim().parse::<usize>().is_ok_and(|n| n >= 1 && n <= listed.unwrap_or(patterns.len())))
            .collect();
        if picked.is_empty() {
            let skip = numbers(params, "skip")?;
            for (k, c) in chosen.iter_mut().enumerate() {
                *c = !skip.contains(&(k + 1));
            }
        } else {
            for id in &picked {
                let p = resolve(id, &patterns)?;
                if let Some(k) = patterns.iter().position(|q| std::ptr::eq(q, p)) {
                    chosen[k] = true;
                }
            }
        }
        let mut taken = feature_names()?;
        // Top down: bodies first, then placed parts level by level (the assembly's own parts, then
        // those inside its sub-assemblies, and so on), each pattern in the sub-assembly its parts
        // are placed in.
        let depth = |p: &Pattern| p.seeds.first().and_then(|s| s.placed.as_ref()).map_or(0, |q| q.path.len());
        let mut order: Vec<usize> = (0..patterns.len()).collect();
        order.sort_by_key(|&k| depth(&patterns[k]));
        let mut outcomes: Vec<Outcome> = (0..patterns.len()).map(|_| Outcome::Skipped).collect();
        for k in order {
            let p = &patterns[k];
            // Trial, overlap, delete and build: 4 commands, 5 if the trial is not exact, plus a
            // turn for each recognized bolt that is turned or moved, plus activating its
            // sub-assembly and going back for a placed part.
            let turns = p.copies.iter().filter(|c| c.fix.as_ref().is_some_and(|f| !f.is_none())).count();
            let outcome = match (chosen[k], budget_left() >= 7 + turns) {
                (false, _) => Outcome::Skipped,
                (true, true) => {
                    let name = unique(&feature_name(p), &taken);
                    let outcome = replace(k + 1, p, &opt, &name)?;
                    if matches!(outcome, Outcome::Replaced(_)) {
                        taken.push(name);
                    }
                    outcome
                }
                (true, false) => Outcome::Later,
            };
            outcomes[k] = outcome;
        }
        // What is left, with the reason beside each one that was not exact.
        let kept: Vec<(String, String)> = patterns
            .iter()
            .zip(&outcomes)
            .filter_map(|(p, o)| match o {
                Outcome::Kept(reason) => Some((p.seeds[0].name.clone(), reason.clone())),
                _ => None,
            })
            .collect();
        let (left, left_skipped) = detect_now(&settings)?;
        remember(&settings, &left)?;
        show(&left, &left_skipped, &kept)?;
        Ok(report(&patterns, &skipped, Some(&outcomes)))
    }

    // ---- Options and rows ---------------------------------------------------------------------

    /// The detection options: those given, else the last Find's (a panel button sends none).
    fn settings(params: &Value) -> Result<Value, PluginError> {
        let given: serde_json::Map<String, Value> =
            OPTION_KEYS.iter().filter_map(|k| params.get(*k).map(|v| ((*k).to_string(), v.clone()))).collect();
        if !given.is_empty() {
            return Ok(Value::Object(given));
        }
        Ok(last_find()?.get("options").cloned().unwrap_or_else(|| json!({})))
    }

    fn last_find() -> Result<Value, PluginError> {
        let stored = user_storage::get(LAST_FIND)?;
        Ok(stored.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null))
    }

    /// Keep the options and each row's identity (its first two bodies) for the panel's buttons.
    fn remember(settings: &Value, patterns: &[Pattern]) -> Result<(), PluginError> {
        let ids: Vec<Value> = patterns.iter().map(|p| json!([p.seeds[0].name, p.copies[0].name])).collect();
        user_storage::set(LAST_FIND, &json!({"options": settings, "rows": ids}).to_string())
    }

    /// The pattern a row id names. Rows are numbers from the last Find; the bodies it showed in
    /// that row must still be the pattern's, or the design changed since.
    fn resolve<'a>(id: &str, patterns: &'a [Pattern]) -> Result<&'a Pattern, PluginError> {
        let n: usize = id.trim().parse().map_err(|_| invalid("row", format!("`{id}` is not a pattern number")))?;
        let last = last_find()?;
        match last.get("rows").and_then(Value::as_array) {
            Some(rows) => {
                let want = rows.get(n.wrapping_sub(1)).ok_or_else(stale)?;
                patterns.iter().find(|p| want[0] == p.seeds[0].name.as_str() && want[1] == p.copies[0].name.as_str()).ok_or_else(stale)
            }
            None => patterns.get(n.wrapping_sub(1)).ok_or_else(|| invalid("row", format!("no pattern {n}"))),
        }
    }

    fn stale() -> PluginError {
        PluginError::Unsupported("the design changed since Find patterns: press Find again".into())
    }

    /// The picked rows: a panel event's `row` ("1,3") or the same given directly.
    fn rows(params: &Value) -> Vec<String> {
        let text = params.get("row").and_then(Value::as_str).unwrap_or("");
        text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
    }

    fn options(settings: &Value) -> Result<Options, PluginError> {
        // Rows, grids and circles of 3 or more by default; mirrors are pairs whatever this says.
        let mut opt = Options { min_count: 3, ..Options::default() };
        if let Some(t) = settings.get("tolerance").and_then(Value::as_f64) {
            if !(t.is_finite() && t > 0.0) {
                return Err(invalid("tolerance", "must be greater than 0"));
            }
            opt.tolerance = t;
        }
        if let Some(m) = settings.get("min_count").and_then(Value::as_u64) {
            opt.min_count = usize::try_from(m).map_err(|e| invalid("min_count", e))?.max(2);
        }
        if let Some(m) = settings.get("mirrors").and_then(Value::as_bool) {
            opt.mirrors = m;
        }
        if let Some(b) = settings.get("bolts").and_then(Value::as_bool) {
            opt.turned = b;
        }
        if let Some(b) = settings.get("parts").and_then(Value::as_bool) {
            opt.parts = b;
        }
        Ok(opt)
    }

    /// "1, 3" -> [1, 3].
    fn numbers(params: &Value, key: &str) -> Result<Vec<usize>, PluginError> {
        let text = params.get(key).and_then(Value::as_str).unwrap_or("");
        text.split([',', ' ', ';']).filter(|s| !s.is_empty()).map(|s| s.parse().map_err(|_| invalid(key, format!("`{s}` is not a pattern number")))).collect()
    }

    // ---- Detection ----------------------------------------------------------------------------

    fn detect_now(settings: &Value) -> Result<(Vec<Pattern>, Vec<Skipped>), PluginError> {
        let opt = options(settings)?;
        let (mut patterns, mut skipped) = detect_bodies(settings, &opt)?;
        // Patterns of placed parts, after those of bodies.
        if opt.parts {
            let placed = PLACEMENTS.with(|p| p.borrow().clone());
            let (found, loose) = placements::find(&placed, &opt);
            patterns.extend(found.iter().map(|p| p.to_pattern()));
            skipped.extend(loose.into_iter().map(|l| Skipped { bodies: l.names, reason: format!("{}: {}", l.part, l.reason), shape: usize::MAX }));
        }
        Ok((patterns, skipped))
    }

    fn detect_bodies(settings: &Value, opt: &Options) -> Result<(Vec<Pattern>, Vec<Skipped>), PluginError> {
        let opt = *opt;
        let mut bodies = measure(settings)?;
        let (patterns, skipped) = detect::find(&bodies, &opt);
        if !opt.turned {
            return Ok((patterns, skipped));
        }
        // Recognize bolts: the bodies that may be turned copies are those that fit nothing and
        // those on circles (turned with the circle, and maybe turned about their own axis too).
        // Read their axes, one command each, and look again.
        let mut ask: Vec<String> = skipped.iter().flat_map(|s| s.bodies.iter().cloned()).collect();
        // And every body of a shape with any left over: a pair among them may be an accident.
        let open: Vec<usize> = skipped.iter().map(|s| s.shape).collect();
        for p in patterns.iter().filter(|p| open.contains(&p.shape)) {
            ask.extend(p.seeds.iter().chain(&p.copies).map(|m| m.name.clone()));
        }
        for p in patterns.iter().filter(|p| matches!(p.kind, Kind::Circular { .. })) {
            ask.extend(p.seeds.iter().chain(&p.copies).map(|m| m.name.clone()));
        }
        let mut any = false;
        for b in bodies.iter_mut().filter(|b| ask.contains(&b.name)) {
            // Keep room for the work itself.
            if budget_left() <= 16 {
                log::log(Level::Warn, "too many bodies to read every bolt's axis in one run: pick fewer bodies");
                break;
            }
            b.spin = spin_of(b, opt.tolerance)?;
            any |= b.spin.is_some();
        }
        if !any {
            return Ok((patterns, skipped));
        }
        Ok(detect::find(&bodies, &opt))
    }

    /// A body's own axis, when it has one through its centre of mass (a bolt, pin or standoff):
    /// its largest cylinder's. The axis points away from where the body's faces lie on average,
    /// a property of the shape, so it points the same way on every copy. The flats are its largest
    /// flat faces along the axis (a hex head's), which show how far it is turned.
    fn spin_of(b: &Body, tol: f64) -> Result<Option<Spin>, PluginError> {
        use detect::{add, dot, norm, scale, sub};
        let reply = run("model.faces", &json!({"body": b.name}))?;
        let empty = Vec::new();
        let faces = reply.get("faces").and_then(Value::as_array).unwrap_or(&empty);
        let cylinder = faces
            .iter()
            .filter_map(|f| {
                let c = f.get("cylinder")?;
                Some((num(f, "area")?, vec3(c.get("origin"))?, vec3(c.get("axis"))?))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, origin, axis)) = cylinder else { return Ok(None) };
        if norm(axis) <= f64::EPSILON {
            return Ok(None);
        }
        let mut dir = scale(axis, 1.0 / norm(axis));
        let point = add(origin, scale(dir, dot(sub(b.com, origin), dir)));
        if norm(sub(b.com, point)) > tol {
            return Ok(None); // the cylinder is a hole or a boss, not the body's own axis
        }
        let (mut sum, mut area) = ([0.0; 3], 0.0);
        for f in faces {
            if let (Some(a), Some(c)) = (num(f, "area"), vec3(f.get("centroid"))) {
                sum = add(sum, scale(c, a));
                area += a;
            }
        }
        // How far the faces' centre lies along the axis from the centre of mass. Next to nothing (a
        // rounding error) for a body alike at both ends, whose axis then has no way it points.
        let along = if area > 0.0 { dot(sub(scale(sum, 1.0 / area), point), dir) } else { 0.0 };
        let symmetric = along.abs() <= 1e-6 * norm(sub(b.bbox_max, b.bbox_min)).max(1.0);
        if !symmetric && along < 0.0 {
            dir = scale(dir, -1.0);
        }
        let flat: Vec<(f64, [f64; 3])> = faces
            .iter()
            .filter_map(|f| Some((num(f, "area")?, vec3(f.get("plane_normal"))?)))
            .filter(|(_, n)| norm(*n) > f64::EPSILON && (dot(*n, dir) / norm(*n)).abs() < 1e-6)
            .collect();
        let largest = flat.iter().map(|f| f.0).fold(0.0_f64, f64::max);
        let flats = flat.iter().filter(|f| detect::close_rel(f.0, largest, 1e-6)).map(|f| scale(f.1, 1.0 / norm(f.1))).collect();
        Ok(Some(Spin { point, dir, flats, symmetric }))
    }

    /// Bodies the last look left out because they belong to another component or placement.
    static LEFT_OUT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// The bodies a pattern or mirror can be made of: those of a component with a timeline of its
    /// own (the design itself, or an imported part) that is placed once, as are its parents. Not a
    /// part inside an imported assembly, which has no features of its own, nor another placement
    /// of a part (`Nut (Asm:1/Nut:3)`): the assembly already holds those repeats as placements.
    fn active_bodies(reply: &Value) -> Vec<String> {
        let empty = Vec::new();
        let components = reply.get("components").and_then(Value::as_array).unwrap_or(&empty);
        let by_id = |id: Option<i64>| components.iter().find(|c| c.get("id").and_then(Value::as_i64) == id && id.is_some());
        // Placed at most once, up to the top (the top itself has no placements).
        let placed_once = |c: &Value| {
            let mut c = Some(c);
            let mut depth = 0;
            while let Some(here) = c {
                if here.get("occurrences").and_then(Value::as_array).is_some_and(|o| o.len() > 1) || depth > 64 {
                    return false;
                }
                c = by_id(here.get("parent").and_then(Value::as_i64));
                depth += 1;
            }
            true
        };
        components
            .iter()
            .filter(|c| has_features(c) && placed_once(c))
            .flat_map(|c| c.get("bodies").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(String::from))
            .collect()
    }

    /// A component with a timeline of its own: `features` is a count in a compact listing and the
    /// features themselves in a full one.
    fn has_features(c: &Value) -> bool {
        match c.get("features") {
            Some(Value::Number(n)) => n.as_u64().is_some_and(|n| n > 0),
            Some(Value::Array(list)) => !list.is_empty(),
            _ => false,
        }
    }

    /// Every placement of a part that is placed more than once, in its parent's frame, except
    /// those a pattern of placed parts already made.
    fn placements(reply: &Value, made: &[i64]) -> Vec<Placement> {
        let empty = Vec::new();
        let components = reply.get("components").and_then(Value::as_array).unwrap_or(&empty);
        let occurrences = |c: &Value| c.get("occurrences").and_then(Value::as_array).cloned().unwrap_or_default();
        // The occurrence ids from the top down to a placement: through each parent's first placement.
        let path_to = |o: &Value| {
            let mut path = vec![o.get("id").and_then(Value::as_i64).unwrap_or(0)];
            let mut parent = o.get("parent").and_then(Value::as_i64);
            while let Some(p) = parent {
                let Some(first) = components.iter().find(|c| c.get("id").and_then(Value::as_i64) == Some(p)).and_then(|c| occurrences(c).into_iter().next()) else {
                    break; // the top: no placement of its own
                };
                path.insert(0, first.get("id").and_then(Value::as_i64).unwrap_or(0));
                parent = first.get("parent").and_then(Value::as_i64);
                if path.len() > 64 {
                    break;
                }
            }
            path
        };
        let mut out = Vec::new();
        for c in components {
            let occ = occurrences(c);
            if occ.len() < 2 {
                continue;
            }
            for (i, o) in occ.iter().enumerate() {
                let Some(id) = o.get("id").and_then(Value::as_i64) else { continue };
                if made.contains(&id) {
                    continue;
                }
                let t = |col: usize| -> [f64; 3] {
                    let v = o.get("transform").and_then(|t| t.get(col)).and_then(Value::as_array);
                    let at = |r: usize| v.and_then(|v| v.get(r)).and_then(Value::as_f64);
                    match (at(0), at(1), at(2)) {
                        (Some(x), Some(y), Some(z)) => [x, y, z],
                        _ => {
                            let mut e = [0.0; 3];
                            if col < 3 {
                                e[col] = 1.0;
                            }
                            e
                        }
                    }
                };
                out.push(Placement {
                    id,
                    name: o.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    component: c.get("id").and_then(Value::as_i64).unwrap_or(-1),
                    part: c.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    parent: o.get("parent").and_then(Value::as_i64).unwrap_or(-1),
                    axes: [t(0), t(1), t(2)],
                    origin: t(3),
                    first: i == 0,
                    siblings: occ.iter().filter(|q| q.get("parent") == o.get("parent")).count(),
                    path: path_to(o),
                });
            }
        }
        out
    }

    thread_local! {
        /// The placements of the last look, so a row of loose placements can be selected.
        static PLACEMENTS: std::cell::RefCell<Vec<Placement>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Every placement's transform in its parent (axes, then origin), parts placed once too.
        static FRAMES: std::cell::RefCell<Vec<(i64, [[f64; 3]; 4])>> = const { std::cell::RefCell::new(Vec::new()) };
        /// The active component when the design was read, and the placement it is active at.
        static ACTIVE: std::cell::RefCell<(Option<i64>, Option<i64>)> = const { std::cell::RefCell::new((None, None)) };
    }

    /// Every placement's transform in its parent: its axes and its origin.
    fn frames(reply: &Value) -> Vec<(i64, [[f64; 3]; 4])> {
        let empty = Vec::new();
        let mut out = Vec::new();
        for c in reply.get("components").and_then(Value::as_array).unwrap_or(&empty) {
            for o in c.get("occurrences").and_then(Value::as_array).unwrap_or(&empty) {
                let Some(id) = o.get("id").and_then(Value::as_i64) else { continue };
                let col = |k: usize| -> [f64; 3] {
                    let v = o.get("transform").and_then(|t| t.get(k)).and_then(Value::as_array);
                    let at = |r: usize| v.and_then(|v| v.get(r)).and_then(Value::as_f64);
                    match (at(0), at(1), at(2)) {
                        (Some(x), Some(y), Some(z)) => [x, y, z],
                        _ if k < 3 => {
                            let mut e = [0.0; 3];
                            e[k] = 1.0;
                            e
                        }
                        _ => [0.0; 3],
                    }
                };
                out.push((id, [col(0), col(1), col(2), col(3)]));
            }
        }
        out
    }

    /// A point (or, with `point` false, a direction) in the frame of a placement's parent, in
    /// world axes: through each placement above it, innermost first.
    fn to_world(path: &[i64], v: [f64; 3], point: bool) -> [f64; 3] {
        FRAMES.with(|f| {
            let f = f.borrow();
            let mut v = v;
            for id in path.iter().rev().skip(1) {
                if let Some((_, m)) = f.iter().find(|(i, _)| i == id) {
                    let mut w = [0.0; 3];
                    for (k, axis) in m.iter().take(3).enumerate() {
                        for r in 0..3 {
                            w[r] += axis[r] * v[k];
                        }
                    }
                    if point {
                        for r in 0..3 {
                            w[r] += m[3][r];
                        }
                    }
                    v = w;
                }
            }
            v
        })
    }

    /// The closed bodies of the active component, not made by a pattern or mirror already: those
    /// are real patterns, not loose copies. Also reads the placements of parts, for `parts`.
    fn measure(settings: &Value) -> Result<Vec<Body>, PluginError> {
        let (made, made_placements) = patterned_bodies()?;
        let assembly = run("component.list", &json!({"bodies": true}))?;
        let own = active_bodies(&assembly);
        let placed = placements(&assembly, &made_placements);
        PLACEMENTS.with(|p| *p.borrow_mut() = placed);
        FRAMES.with(|f| *f.borrow_mut() = frames(&assembly));
        let active = assembly.get("active").and_then(Value::as_i64);
        let active_at = assembly.get("active_path").and_then(Value::as_array).and_then(|p| p.last()).and_then(Value::as_i64);
        ACTIVE.with(|a| *a.borrow_mut() = (active, active_at));
        let mut left_out = 0;
        let mut args = json!({});
        if let Some(list) = settings.get("bodies").and_then(Value::as_array).filter(|l| !l.is_empty()) {
            let names: Vec<&str> = list.iter().filter_map(|v| v.as_str().or_else(|| v.get("name")?.as_str())).collect();
            args = json!({"bodies": names});
        }
        let reply = run("inspect.measure", &args)?;
        let empty = Vec::new();
        let list = reply.get("bodies").and_then(Value::as_array).unwrap_or(&empty);
        let mut bodies = Vec::new();
        for b in list {
            let name = b.get("name").and_then(Value::as_str).unwrap_or_default();
            if !own.iter().any(|o| o == name) {
                left_out += 1;
                continue;
            }
            if name.is_empty() || made.iter().any(|m| m == name) || b.get("closed").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let (Some(volume), Some(com), Some(min), Some(max)) =
                (num(b, "volume_mm3"), vec3(b.get("center_of_mass")), vec3(b.pointer("/bbox/min")), vec3(b.pointer("/bbox/max")))
            else {
                continue;
            };
            bodies.push(Body {
                name: name.into(),
                volume,
                area: num(b, "area_mm2").unwrap_or(0.0),
                faces: b.get("faces").and_then(Value::as_u64).unwrap_or(0),
                edges: b.get("edges").and_then(Value::as_u64).unwrap_or(0),
                vertices: b.get("vertices").and_then(Value::as_u64).unwrap_or(0),
                bbox_min: min,
                bbox_max: max,
                com,
                spin: None,
            });
        }
        LEFT_OUT.store(left_out, std::sync::atomic::Ordering::Relaxed);
        Ok(bodies)
    }

    /// Why bodies were left out, when some were.
    fn left_out_note() -> Option<(usize, &'static str)> {
        let n = LEFT_OUT.load(std::sync::atomic::Ordering::Relaxed);
        (n > 0).then_some((
            n,
            "inside other components or other placements of a part: an assembly already holds its repeats as placements of one part. Activate a component to look inside it",
        ))
    }

    /// Bodies a pattern or mirror feature made, and placements a pattern of placed parts made.
    fn patterned_bodies() -> Result<(Vec<String>, Vec<i64>), PluginError> {
        let reply = run("document.inspect", &json!({"measure": false, "sketches": false, "timeline": "summary", "joints": false}))?;
        let empty = Vec::new();
        let copying: Vec<i64> = reply
            .get("timeline")
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .iter()
            .filter(|f| f.get("type").and_then(Value::as_str).is_some_and(|t| t.contains("Pattern") || t.contains("Mirror")))
            .filter_map(|f| f.get("id").and_then(Value::as_i64))
            .collect();
        let bodies = reply.get("bodies").and_then(Value::as_array).unwrap_or(&empty);
        let mut made: Vec<String> = bodies
            .iter()
            .filter(|b| b.get("feature").and_then(Value::as_i64).is_some_and(|f| copying.contains(&f)))
            .filter_map(|b| b.get("name").and_then(Value::as_str).map(String::from))
            .collect();
        // Each pattern's or mirror's definition names the bodies it copies from (already the first
        // of a real pattern: offering them again would pair sources of different patterns and
        // delete a body a pattern is built from) and, for placed parts, the placements it made.
        let mut placed = Vec::new();
        for f in &copying {
            if budget_left() <= 24 {
                break;
            }
            let feature = run("timeline.inspect", &json!({"feature": f}))?;
            if let Some(list) = feature.pointer("/definition/bodies").and_then(Value::as_array) {
                made.extend(list.iter().filter_map(Value::as_str).map(String::from));
            }
            if let Some(list) = feature.pointer("/definition/occurrences").and_then(Value::as_array) {
                placed.extend(list.iter().filter_map(Value::as_i64));
            }
        }
        Ok((made, placed))
    }

    // ---- Replacing ----------------------------------------------------------------------------

    /// Build the pattern or mirror under temporary names and keep it only if every new body
    /// overlaps the body it replaces completely (exact booleans). Then delete that trial and the
    /// replaced bodies, and build it again under the replaced bodies' names, so features that use
    /// them keep working.
    fn replace(number: usize, p: &Pattern, opt: &Options, name: &str) -> Result<Outcome, PluginError> {
        if let Some(part) = &p.part {
            return replace_placed(number, p, part, opt, name);
        }
        let names: Vec<String> = p.copies.iter().map(|c| c.name.clone()).collect();
        let trial: Vec<String> = (1..=names.len()).map(|i| format!("__oprp_{number}_{i}")).collect();
        let reply = build(p, &format!("OPRP check {number}"), &trial)?;
        let feature = reply.get("feature").cloned().unwrap_or(Value::Null);
        let mut trial_items = vec![json!({"type": "feature", "id": feature})];
        let made = created(&reply) == trial;
        // Recognized bolts: turn and move each trial copy to where its bolt really is, so the exact
        // check proves the bolt is the seed turned about its own axis and moved that little.
        if made {
            for (c, t) in p.copies.iter().zip(&trial) {
                if let Some(fix) = c.fix.as_ref().filter(|f| !f.is_none()) {
                    let moved = run(
                        "solid.move",
                        &json!({"name": format!("OPRP turn {number}"), "bodies": [t], "axis": fix.dir,
                                "origin": fix.origin, "angle": fix.angle_deg, "translate": fix.shift}),
                    )?;
                    trial_items.push(json!({"type": "feature", "id": moved.get("feature").cloned().unwrap_or(Value::Null)}));
                }
            }
        }
        let verdict = if made { check_overlap(p, &trial, opt)? } else { Err(format!("the trial made {:?}", created(&reply))) };
        if let Err(reason) = verdict {
            run("selection.delete", &json!({"items": trial_items}))?;
            log::log(Level::Warn, &format!("{} {number} left as it is: {reason}", noun(p)));
            return Ok(Outcome::Kept(reason));
        }
        remove_copies(trial_items, &names)?;
        let reply = build(p, name, &names)?;
        if created(&reply) != names {
            return Err(PluginError::CommandFailed(CommandFailure {
                command: command(p).into(),
                reason: format!("made {:?} instead of {names:?}", created(&reply)),
            }));
        }
        log::log(Level::Info, &format!("{number}: {} replaced by {name}", names.join(", ")));
        Ok(Outcome::Replaced(name.to_string()))
    }

    /// A pattern of placed parts: build it (it copies the part's first placement, the seed) and
    /// keep it only if every placement it makes stands exactly where one it replaces stands, turned
    /// the same way. Then delete the placements it replaces. The new placements get new names
    /// (`Nut:9`); the part and its geometry are the same.
    fn replace_placed(number: usize, p: &Pattern, part: &str, opt: &Options, name: &str) -> Result<Outcome, PluginError> {
        // The placements' transforms are in their sub-assembly's frame. Some SolidCraft versions
        // read a pattern of components in that frame, others in world axes; on a sub-assembly that
        // is turned (a Y-up STEP stood up) the two differ. Try its own frame first, then world
        // axes, and keep whichever puts every copy exactly where a placement it replaces stands.
        let seed = p.seeds.first().and_then(|s| s.placed.as_ref());
        let path = seed.map(|q| q.path.clone()).unwrap_or_default();
        // The pattern goes in the sub-assembly the parts are placed in: activate it, at the
        // placement its first part is seen through. SolidCraft reads the pattern's numbers in the
        // active component's world placement, so they go in converted to world axes. Should a
        // version read them as given, the sub-assembly's own frame is tried next.
        let parent = seed.map(|q| q.parent);
        let before = ACTIVE.with(|a| *a.borrow());
        let at = if path.len() >= 2 { Some(path[path.len() - 2]) } else { None };
        let own = parent.is_some_and(|c| Some(c) != before.0);
        if own && let Some(c) = parent {
            let mut args = json!({"component": c});
            if let Some(o) = at {
                args["occurrence"] = json!(o);
            }
            run("component.activate", &args)?;
        }
        let mut reason = String::new();
        let mut outcome = None;
        for world in [true, false] {
            match try_placed(p, part, opt, name, world)? {
                Ok(()) => {
                    let old: Vec<i64> = p.copies.iter().filter_map(|c| c.placed.as_ref().map(|q| q.id)).collect();
                    run("selection.delete", &json!({"occurrences": old}))?;
                    log::log(Level::Info, &format!("{number}: {} placements of {part} replaced by {name}", old.len()));
                    outcome = Some(Outcome::Replaced(name.to_string()));
                    break;
                }
                Err(why) => reason = why,
            }
        }
        // Back to what was active.
        if own {
            let mut args = json!({"component": before.0.unwrap_or(0)});
            if let Some(o) = before.1 {
                args["occurrence"] = json!(o);
            }
            run("component.activate", &args)?;
        }
        Ok(outcome.unwrap_or_else(|| {
            log::log(Level::Warn, &format!("pattern {number} of {part} left as it is: {reason}"));
            Outcome::Kept(reason)
        }))
    }

    /// Build the pattern of placed parts (in the sub-assembly's frame, or with `world` in world
    /// axes) and check it; a pattern that does not check out is deleted again.
    fn try_placed(p: &Pattern, part: &str, opt: &Options, name: &str, world: bool) -> Result<Result<(), String>, PluginError> {
        let path = p.seeds.first().and_then(|s| s.placed.as_ref()).map(|q| q.path.clone()).unwrap_or_default();
        let dir = |v: [f64; 3]| if world { to_world(&path, v, false) } else { v };
        let point = |v: [f64; 3]| if world { to_world(&path, v, true) } else { v };
        let args = match &p.kind {
            Kind::Rectangular { dir1, spacing1, count1, second } => {
                let mut args = json!({"name": name, "components": [part], "dir1": dir(*dir1), "count1": count1, "spacing1": tidy(*spacing1)});
                if let Some((dir2, spacing2, count2)) = second {
                    args["dir2"] = json!(dir(*dir2));
                    args["spacing2"] = json!(tidy(*spacing2));
                    args["count2"] = json!(count2);
                }
                args
            }
            Kind::Circular { origin, axis, count, angle_deg } => json!({"name": name, "components": [part],
                "axis": {"origin": point(*origin).map(tidy), "dir": dir(*axis)}, "count": count, "angle": tidy(*angle_deg)}),
            Kind::Mirror { .. } => return Ok(Err("a mirror of placed parts is not supported".into())),
        };
        let reply = run(command(p), &args)?;
        let feature = json!({"type": "feature", "id": reply.get("feature").cloned().unwrap_or(Value::Null)});
        let made: Vec<i64> = reply.get("occurrences").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
        // Where the new placements stand.
        let listing = run("component.list", &json!({}))?;
        let now = placements(&listing, &[]);
        let mut unused: Vec<&Placement> = now.iter().filter(|q| made.contains(&q.id)).collect();
        let mut verdict = if unused.len() == p.copies.len() { Ok(()) } else { Err(format!("the pattern made {} placements for {}", unused.len(), p.copies.len())) };
        if verdict.is_ok() {
            for c in &p.copies {
                let Some(old) = &c.placed else { continue };
                let hit = unused.iter().position(|q| detect::close3(q.origin, c.com, opt.tolerance) && placements::same_axes(q.axes, old.axes));
                match hit {
                    Some(k) => {
                        unused.remove(k);
                    }
                    None => {
                        verdict = Err(format!("no new placement stands where {} does", c.name));
                        break;
                    }
                }
            }
        }
        if verdict.is_err() {
            run("selection.delete", &json!({"items": [feature]}))?;
        }
        Ok(verdict)
    }

    /// Delete the trial and the replaced bodies, taking with them the features that built only
    /// those bodies (and the sketches only those used), so the timeline does not keep them.
    ///
    /// A body with features of its own goes through Remove History, which deletes the features
    /// that built only it and leaves one base feature holding it; deleting that base removes it
    /// without trace. A body whose feature also builds others (an imported file) can only be
    /// deleted, which leaves a Remove feature. A dry run first: if deleting the bases would break a
    /// later feature (one that uses a copy), the bodies are deleted instead.
    fn remove_copies(trial: Vec<Value>, names: &[String]) -> Result<(), PluginError> {
        let bodies = |list: &[String]| list.iter().map(|n| json!({"type": "body", "name": n})).collect::<Vec<_>>();
        // Inspect + one Remove History per copy + dry run + delete + the final build.
        if budget_left() < names.len() + 5 {
            let mut items = trial;
            items.extend(bodies(names));
            run("selection.delete", &json!({"items": items}))?;
            return Ok(());
        }
        let creators = body_creators()?;
        let creator = |n: &String| creators.iter().find(|(b, _)| b == n).map(|(_, f)| *f);
        let mut own: Vec<&String> =
            names.iter().filter(|n| creator(n).is_some_and(|f| creators.iter().filter(|(_, g)| *g == f).count() == 1)).collect();
        // Newest first: a copy made from another copy (M8S3 copied from M8S2) keeps the older one's
        // features in use until its own history is gone, so the older one's would be kept.
        own.sort_by_key(|n| std::cmp::Reverse(creator(n).unwrap_or(0)));
        let shared: Vec<String> = names.iter().filter(|n| !own.contains(n)).cloned().collect();
        let mut bases = Vec::with_capacity(own.len());
        for n in &own {
            let reply = run("body.remove_history", &json!({"body": n}))?;
            bases.push(json!({"type": "feature", "id": reply.get("feature").cloned().unwrap_or(Value::Null)}));
        }
        let mut items = trial.clone();
        items.extend(bases);
        items.extend(bodies(&shared));
        let dry = run("selection.delete", &json!({"items": items, "dry_run": true}))?;
        if dry.get("would_fail").and_then(Value::as_array).is_some_and(|w| !w.is_empty()) {
            log::log(Level::Warn, "a later feature uses these bodies: deleted them, keeping their history");
            let mut items = trial;
            items.extend(bodies(names));
            run("selection.delete", &json!({"items": items}))?;
        } else {
            run("selection.delete", &json!({"items": items}))?;
        }
        Ok(())
    }

    /// Each body of the design with the feature that created it.
    fn body_creators() -> Result<Vec<(String, i64)>, PluginError> {
        let reply = run("document.inspect", &json!({"measure": false, "sketches": false, "timeline": false, "joints": false}))?;
        let empty = Vec::new();
        Ok(reply
            .get("bodies")
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .iter()
            .filter_map(|b| Some((b.get("name")?.as_str()?.to_string(), b.get("feature")?.as_i64()?)))
            .collect())
    }

    /// Each trial body must share its whole volume with the body it would replace.
    fn check_overlap(p: &Pattern, trial: &[String], opt: &Options) -> Result<Result<(), String>, PluginError> {
        let mut bodies: Vec<&str> = trial.iter().map(String::as_str).collect();
        bodies.extend(p.copies.iter().map(|c| c.name.as_str()));
        let reply = run("inspect.interference", &json!({"bodies": bodies}))?;
        let empty = Vec::new();
        let found = reply.get("interferences").and_then(Value::as_array).unwrap_or(&empty);
        for (t, c) in trial.iter().zip(&p.copies) {
            let shared = found
                .iter()
                .find(|i| {
                    let (a, b) = (i.get("a").and_then(Value::as_str), i.get("b").and_then(Value::as_str));
                    (a == Some(t) && b == Some(&c.name)) || (a == Some(&c.name) && b == Some(t))
                })
                .and_then(|i| num(i, "volume_mm3"))
                .unwrap_or(0.0);
            if !detect::close_rel(shared, c.volume, opt.relative) {
                return Ok(Err(format!("its copy of {} shares {shared:.4} of its {:.4} mm³", c.name, c.volume)));
            }
        }
        Ok(Ok(()))
    }

    /// What the feature is called: after the body it copies. "Row1 pattern", "MirA mirror".
    fn feature_name(p: &Pattern) -> String {
        match &p.part {
            Some(part) => format!("{part} pattern"),
            None => format!("{} {}", p.seeds[0].name, noun(p)),
        }
    }

    /// `base`, or `base 2`, `base 3`… when a feature already has that name.
    fn unique(base: &str, taken: &[String]) -> String {
        let mut name = base.to_string();
        let mut n = 2;
        while taken.iter().any(|t| *t == name) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    /// The names of the features in the timeline.
    fn feature_names() -> Result<Vec<String>, PluginError> {
        let reply = run("document.inspect", &json!({"measure": false, "sketches": false, "bodies": false, "timeline": "summary", "joints": false}))?;
        Ok(reply
            .get("timeline")
            .and_then(Value::as_array)
            .map(|t| t.iter().filter_map(|f| f.get("name").and_then(Value::as_str)).map(String::from).collect())
            .unwrap_or_default())
    }

    /// A length or angle as the design keeps it: 9 decimals, so 20.000000000000014 is 20.
    fn tidy(x: f64) -> f64 {
        (x * 1e9).round() / 1e9 + 0.0
    }

    fn build(p: &Pattern, name: &str, body_names: &[String]) -> Result<Value, PluginError> {
        let seeds: Vec<&str> = p.seeds.iter().map(|s| s.name.as_str()).collect();
        let args = match &p.kind {
            Kind::Rectangular { dir1, spacing1, count1, second } => {
                let mut args = json!({"name": name, "bodies": seeds, "dir1": dir1, "count1": count1,
                                      "spacing1": tidy(*spacing1), "body_names": body_names});
                if let Some((dir2, spacing2, count2)) = second {
                    args["dir2"] = json!(dir2);
                    args["spacing2"] = json!(tidy(*spacing2));
                    args["count2"] = json!(count2);
                }
                args
            }
            Kind::Circular { origin, axis, count, angle_deg } => json!({"name": name, "bodies": seeds,
                "axis": {"origin": origin.map(tidy), "dir": axis}, "count": count, "angle": tidy(*angle_deg), "body_names": body_names}),
            Kind::Mirror { origin, normal } => json!({"name": name, "bodies": seeds,
                "plane": {"origin": origin.map(tidy), "normal": normal}, "body_names": body_names}),
        };
        run(command(p), &args)
    }

    fn command(p: &Pattern) -> &'static str {
        match p.kind {
            Kind::Rectangular { .. } => "solid.pattern.rectangular",
            Kind::Circular { .. } => "solid.pattern.circular",
            Kind::Mirror { .. } => "solid.mirror",
        }
    }

    fn noun(p: &Pattern) -> &'static str {
        match p.kind {
            Kind::Mirror { .. } => "mirror",
            _ => "pattern",
        }
    }

    fn created(reply: &Value) -> Vec<String> {
        reply.get("created_bodies").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
    }

    // ---- The panel ----------------------------------------------------------------------------

    /// One row per pattern ("1", "2"…), then one per set of bodies that fit nothing ("u1"…).
    /// `kept`: seed names of patterns Replace left as they were, with why.
    fn show(patterns: &[Pattern], skipped: &[Skipped], kept: &[(String, String)]) -> Result<(), PluginError> {
        let mut cells = Vec::new();
        let mut row = 0;
        let mut put = |id: String, number: Option<i64>, kind: &str, bodies: String, layout: String, status: String| {
            let cell = |key: &str, value: Cell| Datum { path: format!("/patterns/{row}/{key}"), value };
            cells.push(cell("id", Cell::Text(id)));
            cells.push(cell("number", number.map_or(Cell::None, Cell::Integer)));
            cells.push(cell("kind", Cell::Text(kind.into())));
            cells.push(cell("bodies", Cell::Text(bodies)));
            cells.push(cell("layout", Cell::Text(layout)));
            cells.push(cell("status", Cell::Text(status)));
            row += 1;
        };
        for (k, p) in patterns.iter().enumerate() {
            let n = p.copies.len() + p.seeds.len();
            let (kind, layout) = match &p.kind {
                Kind::Rectangular { dir1, spacing1, count1, second: None } => ("Row", format!("{count1} × {} mm along {}", short(*spacing1), axis_name(*dir1))),
                Kind::Rectangular { dir1, spacing1, count1, second: Some((dir2, spacing2, count2)) } => (
                    "Grid",
                    format!("{count1} × {} mm along {}, {count2} × {} mm along {}", short(*spacing1), axis_name(*dir1), short(*spacing2), axis_name(*dir2)),
                ),
                Kind::Circular { origin, axis, count, angle_deg } => (
                    "Circle",
                    format!("{count} over {}° about {} at ({}, {}, {})", short(*angle_deg), axis_name(*axis), short(origin[0]), short(origin[1]), short(origin[2])),
                ),
                Kind::Mirror { origin, normal } => {
                    let k = (0..3).find(|&i| normal[i] != 0.0).unwrap_or(0);
                    ("Mirror", format!("across {} = {} mm", ["X", "Y", "Z"][k], short(origin[k])))
                }
            };
            // A part placed twice, turned or moved: a pair, as a mirror is for bodies.
            let kind = if p.part.is_some() && p.copies.len() == 1 { "Pair" } else { kind };
            let bodies = match p.kind {
                Kind::Mirror { .. } if p.seeds.len() == 1 => format!("{} → {}", p.seeds[0].name, p.copies[0].name),
                Kind::Mirror { .. } => format!("{} bodies → {} copies", p.seeds.len(), p.copies.len()),
                _ if p.part.is_some() => format!("{}, {n} placements", p.part.as_deref().unwrap_or_default()),
                _ => format!("{} + {} copies", p.seeds[0].name, n - 1),
            };
            let status = match (kept.iter().find(|(seed, _)| *seed == p.seeds[0].name), straightened(p)) {
                (Some((_, why)), _) => format!("Not exact: {why}"),
                (None, Some((turn, shift))) => {
                    format!("Bolts turned up to {}°, moved up to {} mm: Replace lines them up like {}", short(turn), short(shift), p.seeds[0].name)
                }
                (None, None) => String::new(),
            };
            put((k + 1).to_string(), Some(k as i64 + 1), kind, bodies, layout, status);
        }
        for (k, s) in skipped.iter().enumerate() {
            put(format!("u{}", k + 1), None, "Not recognized", s.bodies.join(", "), String::new(), s.reason.clone());
        }
        ui::clear_data(PANEL)?;
        ui::set_data(PANEL, &cells)
    }

    fn axis_name(d: [f64; 3]) -> String {
        for (k, name) in ["X", "Y", "Z"].iter().enumerate() {
            if (d[k].abs() - 1.0).abs() < 1e-9 {
                return if d[k] > 0.0 { (*name).into() } else { format!("-{name}") };
            }
        }
        format!("({}, {}, {})", short(d[0]), short(d[1]), short(d[2]))
    }

    /// A number as people write it: at most 3 decimals, no trailing zeros, no -0.
    fn short(x: f64) -> String {
        let s = format!("{:.3}", x + 0.0);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".into() } else { s.into() }
    }

    impl exports::craft::plugin::ui_provider::Guest for Plugin {
        /// The same panel as `runtime.ui` in plugin.json.
        fn describe() -> Declarations {
            let button = |label: &str, entry: &str| ButtonSpec { label: label.into(), icon: None, entry: entry.into() };
            let column = |key: &str, label: &str| Column { key: key.into(), label: label.into(), unit: None };
            let table = TableSpec {
                bind: "/patterns".into(),
                row_id: "id".into(),
                columns: vec![column("number", "#"), column("kind", "Kind"), column("bodies", "What"), column("layout", "Layout"), column("status", "Status")],
                select: SelectionMode::Multi,
                on_select: Some("select".into()),
                on_edit: None,
            };
            let nodes = vec![
                Node { widget: Widget::Group(vec![1, 2]) },
                Node { widget: Widget::Toolbar(vec![button("Find", "find"), button("Replace", "replace")]) },
                Node { widget: Widget::Table(table) },
            ];
            let panel = PanelSpec { id: PANEL.into(), title: "Patterns".into(), zones: vec![DockZone::Right, DockZone::Bottom], layout: Layout { root: 0, nodes } };
            Declarations { ui_version: 1, panels: vec![panel], workspaces: vec![] }
        }

        fn on_event(_event: UiEvent) -> Result<(), PluginError> {
            Ok(())
        }

        fn on_enter(_workspace: String) -> Result<(), PluginError> {
            Ok(())
        }

        fn on_exit(_workspace: String) -> Result<(), PluginError> {
            Ok(())
        }
    }

    // ---- The reply ----------------------------------------------------------------------------

    /// For recognized bolts: the largest turn (degrees) and move (mm) of any copy, when any.
    fn straightened(p: &Pattern) -> Option<(f64, f64)> {
        let fixes: Vec<&detect::Fix> = p.copies.iter().filter_map(|c| c.fix.as_ref()).filter(|f| !f.is_none()).collect();
        if fixes.is_empty() {
            return None;
        }
        let turn = fixes.iter().map(|f| f.angle_deg.abs()).fold(0.0, f64::max);
        let shift = fixes.iter().map(|f| detect::norm(f.shift)).fold(0.0, f64::max);
        Some((turn, shift))
    }

    fn report(patterns: &[Pattern], skipped: &[Skipped], outcomes: Option<&[Outcome]>) -> Value {
        let names = |list: &[detect::Member]| list.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        let list: Vec<Value> = patterns
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let mut v = json!({"number": k + 1, "copies": names(&p.copies)});
                if let Some(part) = &p.part {
                    v["part"] = json!(part);
                }
                match &p.kind {
                    Kind::Rectangular { dir1, spacing1, count1, second: None } => {
                        v["kind"] = json!("linear");
                        v["seed"] = json!(p.seeds[0].name);
                        v["direction"] = json!(round3(*dir1));
                        v["spacing"] = json!(round(*spacing1));
                        v["count"] = json!(count1);
                    }
                    Kind::Rectangular { dir1, spacing1, count1, second: Some((dir2, spacing2, count2)) } => {
                        v["kind"] = json!("grid");
                        v["seed"] = json!(p.seeds[0].name);
                        v["direction1"] = json!(round3(*dir1));
                        v["spacing1"] = json!(round(*spacing1));
                        v["count1"] = json!(count1);
                        v["direction2"] = json!(round3(*dir2));
                        v["spacing2"] = json!(round(*spacing2));
                        v["count2"] = json!(count2);
                    }
                    Kind::Circular { origin, axis, count, angle_deg } => {
                        v["kind"] = json!("circular");
                        v["seed"] = json!(p.seeds[0].name);
                        v["axis_origin"] = json!(round3(*origin));
                        v["axis"] = json!(round3(*axis));
                        v["count"] = json!(count);
                        v["angle_deg"] = json!(round(*angle_deg));
                    }
                    Kind::Mirror { origin, normal } => {
                        v["kind"] = json!("mirror");
                        v["sources"] = json!(names(&p.seeds));
                        v["plane_origin"] = json!(round3(*origin));
                        v["plane_normal"] = json!(round3(*normal));
                    }
                }
                if let Some((turn, shift)) = straightened(p) {
                    v["straightened"] = json!({"max_turn_deg": round(turn), "max_shift_mm": round(shift),
                        "turns_deg": p.copies.iter().map(|c| c.fix.as_ref().map_or(0.0, |f| round(f.angle_deg))).collect::<Vec<_>>()});
                }
                match outcomes.and_then(|o| o.get(k)) {
                    Some(Outcome::Replaced(feature)) => {
                        v["replaced"] = json!(true);
                        v["feature"] = json!(feature);
                    }
                    Some(Outcome::Skipped) => v["replaced"] = json!(false),
                    Some(Outcome::Kept(reason)) => {
                        v["replaced"] = json!(false);
                        v["not_exact"] = json!(reason);
                    }
                    Some(Outcome::Later) => {
                        v["replaced"] = json!(false);
                        v["not_done"] = json!("this run reached its command limit: press Replace again for the rest");
                    }
                    None => {}
                }
                v
            })
            .collect();
        let not_recognized: Vec<Value> = skipped.iter().map(|s| json!({"bodies": s.bodies, "reason": s.reason})).collect();
        let mirrors = patterns.iter().filter(|p| matches!(p.kind, Kind::Mirror { .. })).count();
        let found = format!("{} pattern(s) and {mirrors} mirror(s)", patterns.len() - mirrors);
        let summary = match outcomes {
            None => format!("{found} found"),
            Some(o) => {
                let replaced = o.iter().filter(|o| matches!(o, Outcome::Replaced(_))).count();
                let kept = o.iter().filter(|o| matches!(o, Outcome::Kept(_))).count();
                let later = o.iter().filter(|o| matches!(o, Outcome::Later)).count();
                let rest = if later > 0 { format!("; {later} left for another Replace") } else { String::new() };
                format!("{replaced} of {} replaced; {kept} not exact{rest}", patterns.len())
            }
        };
        let mut reply = json!({"summary": summary, "patterns": list, "not_recognized": not_recognized});
        if let Some((n, why)) = left_out_note() {
            reply["left_out"] = json!({"bodies": n, "reason": why});
        }
        reply
    }

    /// The commands one run may call: the manifest asks for the default, 256.
    const HOST_CALLS: usize = 256;
    /// Kept back for looking at the design again after Replace (inspect and measure) and slack.
    const RESERVE: usize = 4;
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Commands this run may still call, the reserve left out.
    fn budget_left() -> usize {
        HOST_CALLS.saturating_sub(CALLS.load(std::sync::atomic::Ordering::Relaxed) + RESERVE)
    }

    fn run(command: &str, args: &Value) -> Result<Value, PluginError> {
        CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let reply = commands::run(command, &args.to_string())?;
        serde_json::from_str(&reply).map_err(|e| PluginError::CommandFailed(CommandFailure { command: command.into(), reason: e.to_string() }))
    }

    fn num(v: &Value, key: &str) -> Option<f64> {
        v.get(key).and_then(Value::as_f64)
    }

    fn vec3(v: Option<&Value>) -> Option<[f64; 3]> {
        let a = v?.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
    }

    /// Six decimals; `+ 0.0` turns -0.0 into 0.0.
    fn round(x: f64) -> f64 {
        (x * 1e6).round() / 1e6 + 0.0
    }

    fn round3(a: [f64; 3]) -> [f64; 3] {
        a.map(round)
    }

    fn invalid(field: &str, reason: impl ToString) -> PluginError {
        PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.to_string() })
    }

    export!(Plugin);
}
