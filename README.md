# OPRP: OpensourceCad.nl Pattern recognition Plugin (beta)

<img width="2581" height="1213" alt="afbeelding" src="https://github.com/user-attachments/assets/a1b1d8f2-08b1-4ce8-a46b-f2683beac34e" />

> **Beta.** This plugin works on the designs it was tested with, but it is still young: save your design before **Replace**, check the result, and use Undo if something looks wrong. Bug reports are welcome in the issues.

A SolidCraft command plugin by OpensourceCad.nl. It finds bodies that are copies of one another, laid out in a row, a
grid or a circle, or mirror images of one another. It replaces each set with the bodies they
were made from plus a real Pattern or Mirror feature. Imported STEP parts often arrive like this:
a bolt circle, a row of ribs or a left and right bracket as loose, unrelated bodies.

## Using it

**Find** on the Model tab asks for the options, then opens the **Patterns** panel:

- A table with one row per pattern or mirror found: number, kind (Row, Grid, Circle, Mirror),
  bodies, layout (count, spacing and direction, axis, or mirror plane) and status. Bodies of one
  shape that fit nothing get a **Not recognized** row too.
- **Select rows** (Ctrl or Shift for several) to select their bodies in the viewport.
- **Replace** replaces the picked rows, or every pattern when none is picked, then refreshes the
  table. Each one that proves exact (see below) becomes a feature named after the body it
  copies: `Row1 pattern`, `MirA mirror` (`Row1 pattern 2` when that name is taken). Spacings
  and angles are kept to 9 decimals, so 20 stays 20. The new copies keep the names of the bodies they replace, so
  features that use those names keep working. One that is not exact stays in the table with
  the reason. One Replace is one undo step.
- **Find** in the panel looks again with the options of the last Find dialog.

Find leaves out bodies a Pattern or Mirror feature already made, so a second Find never offers
the copies of a replaced pattern again. If the design changed since the last Find, Replace and
row selection refuse and ask for Find again rather than act on rows that no longer match.

Find always looks at both loose bodies and placed parts. Options: **Fewest in a pattern**
(default 3, counting the first one; mirrors are always pairs; 2 also finds pairs of parts and bodies), **Tolerance** (mm, default 0.01),
**Find mirrors** (default on), **Recognize bolts** (default off, see below). The panel's buttons
and Replace reuse the last Find's options; they are kept in the plugin's per-user settings.

Bodies that a Pattern or Mirror feature already copies from, or made, are left out, so a design
that was replaced once offers nothing new.

## Placed parts

In an assembly (an assembly STEP opens as one), a repeated part is usually one component placed
several times: SolidCraft already stores it once. Find also looks for rows, grids and circles of
those placements, and Replace turns them into a Pattern of that component, named after the part
(`Bracket pattern`).

- A Pattern of components copies the part's *first* placement, inside that placement's
  sub-assembly. So a pattern here starts at the first placement, among the placements that
  share its sub-assembly: a row or grid with the first at a corner (the directions are flipped
  to start there), a circle starting at it, or a pair turned half a
  turn about an axis between them. A part can have several such patterns; placements in no
  pattern that starts at the first are listed as not recognized.
- Placements carry exact transforms, so Replace proves each pattern by comparing the transform
  of every placement it makes with the one it replaces, then deletes those. The new placements
  get new names (`Bracket:5`); the part is the same.
- Changing a sub-assembly's pattern changes every placement of that sub-assembly.

On the 166-body trolley STEP (Fewest in a pattern 3 finds only its row of 3 crates), the default
finds 28 patterns (mostly half-turn pairs of screws, nuts and castors)
and replaces all of them, the trolley unchanged in bodies and volume.

## Recognize bolts

Bolts in a STEP file were often placed by hand, each head turned a little differently. Their
bounding boxes then differ, so they form no exact pattern. With **Recognize bolts** on:

- **Find** reads the axis of each body that fits nothing (and of those on circles): its largest
  cylinder, if that runs through its centre of mass. It then looks for rows, grids and circles
  of those axis points, splitting bodies of one shape into several patterns where needed (a row
  of 4 and a bolt circle of 6 of the same bolt), and rows that line up into a grid. Axes must run
  alike: along a row or grid all one way, round a circle turning with it. A body alike at both
  ends (a plain pin, a hex prism) may point either way. Bodies of the shape whose axes were not
  read (an exact pattern among them) are matched as plain copies, and the option only ever adds
  to what Find finds without it. The Status column says how far the heads are turned (and
  moved, within the Tolerance).
- **Replace** builds the pattern, turns and moves each trial copy to where its bolt really is,
  and checks the overlap exactly, so each bolt is proven to be the first one turned about its own
  axis. The replaced bolts then all stand like the first one: their heads are lined up.

It reads one body's faces per command, so a run looks at up to about 230 bodies this way.

## Entries (for agents and scripts)

- `oprp.find`: the options above → the patterns found, numbered, with their kind, seed
  or sources, copies, direction, spacing, count, axis, angle or plane, and `not_recognized`.
- `oprp.replace`: `row` (pattern numbers, such as `1,3`; empty: all) or `skip`, plus
  optionally the options (default: the last Find's) → what happened to each.
- `oprp.select`: `row` (such as `1,3,u1`) → selects those rows' bodies.

## How it recognizes a pattern

It works from the exact mass properties `inspect.measure` reports, not from meshes.

1. **Same shape**: equal volume and area (within 1e-5 relative) and equal face, edge and vertex
   counts.
2. **Row or grid**: if every body of a shape has the same bounding box, sitting the same way
   around its centre of mass (moved copies, not mirrored ones), their centres of mass are
   fitted to a lattice: a row with even spacing, or a complete grid in two directions.
3. **Circle**: otherwise (turned copies have different bounding boxes) the centres of mass must
   lie in one plane, at one radius, at even angles: a full circle or an arc.
4. Otherwise each set with the same bounding box is tried as a row or grid on its own.
5. **Mirrored pattern**: a pattern whose bodies are the mirror images of another pattern's
   becomes a mirror of that pattern.
6. **Mirrored pairs**: the bodies of one shape left over pair up when one is the mirror image of
   the other across a plane square to X, Y or Z: centres of mass and bounding boxes mirrored.
   Pairs across one plane share one Mirror; the plane with the most pairs goes first.
   Only handed parts pair up: two copies of a symmetric part are moved copies as much as mirror
   images, so they are left alone rather than turned into mirrors.

## How it proves a replacement

Centres of mass and bounding boxes are candidates, not proof: they cannot tell a Z-shaped part
from its S-shaped mirror image, or a turned copy from one that was only moved. So Replace, for
each one:

1. builds the pattern or mirror under temporary body names;
2. asks `inspect.interference` (exact booleans) how much volume each new body shares with the
   body it would replace, which must be all of it;
3. if so, deletes the trial and the replaced bodies, and builds it again under their names;
   if not, deletes the trial only and leaves those bodies as they were.

## What happens to the replaced bodies' features

- **A body with features of its own** (a design built one feature per body): Remove History
  deletes the features that built only that body, and the sketches only they used; the base
  feature left holding the body is deleted with it. The timeline keeps no trace of the copy.
- **A body whose feature also builds others** (a STEP import, where one base feature holds every
  body): the body can only be deleted, which adds a **Remove** feature before the pattern.
- **A copy a later feature uses** (a combine, say): a dry run sees that deleting its history
  would break that feature, so the body is deleted instead and its history stays.

## Limits of this version

- Mirror planes must be square to X, Y or Z, at any offset.
- A grid must be complete: a grid with a missing position is not recognized.
- Two separate patterns of the same shape and the same orientation (two rows of different
  lengths, two rings) are not split apart yet; they are reported as not recognized.
- Bodies are looked at only in a component with a timeline of its own that is placed once (the
  design, or an imported part). Inside an assembly, Find looks at the placements of its parts
  instead, and says how many bodies it left out.
- Placed parts: no mirrors, no turned bolts, and a pattern must start at the part's first
  placement (SolidCraft's Pattern of components copies that one).
- A run may call 256 commands (the default limit). Each pattern or mirror takes 4, plus 1 per
  copy whose history is removed. Replace counts them: when the copies' history no longer fits it
  deletes the bodies instead, and what it cannot reach at all it leaves for the next Replace.

## Build

Needs Rust with `wasm32-unknown-unknown`, `wasm-tools` and `solidcraft-cli`. In Git Bash:

```bash
./build.sh
```

This runs the unit tests (`oprp-src/src/detect.rs`), builds the component, runs
`solidcraft-cli plugin check` and `plugin test --require-cases` (cases in `oprp/tests`,
on the test designs there), and writes `oprp.zip`. Install the zip from
**Preferences › Plugins › Install plugin…**.

Test designs, all opened from STEP so their bodies are loose:

- `loose-patterns.sc`: a row of 4 blocks, a 3 × 2 grid of pins, a ring of 6 turned blocks.
- `loose-mirrors.sc`: an L-bracket and its mirror image, a row of 3 small L's and its mirrored row.
- `turned-bolts.sc`: 10 hex bolts, a row of 4 and a bolt circle of 6, each head turned a few
  degrees: found only with Recognize bolts.
- `placed-parts.sc`: an assembly: a Bracket part placed 4 times in a row, a Clip placed 6 times
  round a ring (each turned with it) and once apart.
- `unturned-ring.sc`: 6 L-brackets on a circle, all facing the same way: it looks like a circular
  pattern but is not one, so Replace must leave it alone.

`oprp-src/wit/plugin.wit` is copied from SolidCraft's `crates/craft-plugin/wit/plugin.wit`
(`craft:plugin@0.2.0`). Copy it again when SolidCraft's WIT changes.

## Licence

Copyright (c) 2026 MisterMakerNL (OpensourceCad.nl).

Licensed under [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/): free to
share and adapt for non-commercial purposes, with credit to MisterMakerNL (OpensourceCad.nl).
See [LICENSE](LICENSE). Third-party parts (SolidCraft's plugin interface, the Rust libraries
in the built plugin) keep their own licences; see [NOTICE](NOTICE).
