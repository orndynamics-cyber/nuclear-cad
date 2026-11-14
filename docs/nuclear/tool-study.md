# Modelling tools: Nuclear compared with Fusion 360, and the tool matrix

Audit of 2026-11-13. For each modelling tool: what a Fusion 360 user expects (from Autodesk's
public documentation and ordinary use), what Nuclear does, the differences, and how the tool is
now exercised automatically. Fusion was used only as a reference for behaviour; no Fusion code,
text, icons or data were used.

The automatic part is the **tool matrix** (`crates/engine/src/tool_matrix_tests.rs`): each tool
run across the situations a user meets, three rounds in a row, each case checked for

- the command does what it says, or is refused with a message (never a panic, never a half-made
  feature left behind silently);
- every body is one closed, valid solid;
- the volume equals its analytic value (or moves the right way where no formula is simple);
- probe points that must be solid are, and points that must be empty are;
- Undo brings back the volume before, Redo the one after;
- the design saved and opened again rebuilds to the same volume;
- all three rounds give the same numbers (a tool that works "most of the time" fails).

Run it with `cargo test -p solidcraft-engine tool_matrix`. Cases that fail are listed with the
reason in `tests/tool_matrix/known_failures.txt` (a ratchet: a new failure fails the test, and so
does a listed case that starts passing).

## Results

171 cases, each run 3 times (513 runs), on 2026-11-13: **0 failing**, `known_failures.txt` is empty.

The first run failed 8 cases. Six were wrong expectations in the matrix, not bugs, and were
corrected to Fusion's behaviour, which Nuclear already had:

- a positive taper widens the profile;
- intersect keeps only the overlap;
- on the XZ plane, sketch y runs along world -Z;
- Press Pull takes `face`, not `faces`.

Two were real gaps against Fusion and are now implemented:

| Gap | Fusion | Now in Nuclear |
|---|---|---|
| Shell with no face selected | Hollows the body (closed inner cavity) | `solid.shell` with `body` and no `faces` hollows it; inside, outside and both directions (`FeatureKind::Shell` in `crates/doc/src/eval.rs`) |
| Extrude / Revolve "New Component" | Puts the result in a new component | `operation: "new_component"` or `new_component: true`, optional `component_name`; one undo removes it (`into_new_component` in `cmd/features.rs`) |

Run time: about 92 s for the 3 rounds on 3 test threads (CI profile).

## Tool by tool

### Extrude (E)

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Profiles and planar faces, several at once | Profiles by index, point or curves; a body face (`face`), several coplanar faces (`faces`) | every profile kind below, `face`, side face |
| Start: Profile Plane / Offset / From Object | `start_offset`, `from` | start offset |
| Direction: One Side / Two Sides / Symmetric | `direction: positive / negative / symmetric`, `distance2` for Two Sides | one side, other side, symmetric, two distances |
| Symmetric measured as half or whole length | `convention: total_distance` (default) or `legacy_per_side` | symmetric |
| Negative distance flips the side | Same | negative distance |
| Extent: Distance / To Object / All | `distance`, `to` (+ `to_offset`), `through_all` | to a face, to the bottom face, through all, through all symmetric |
| Taper angle (positive widens) | `taper`, same sign convention | taper outward, taper inward (analytic frustum volumes) |
| Thin extrude (wall on one side / centre / both) | `thin`, `thickness`, `side`, `thickness2` | thin wall, open profile made thin |
| Operation: Join / Cut / Intersect / New Body / New Component | Join, Cut, Intersect, New Body, Auto; **New Component added in this audit** | join, cut (blind, flipped, through all, deeper than the part, one that misses), intersect, new body, new component, auto join/cut |
| Objects to cut | `targets`, `participants` | join across a gap into one body |
| Expressions and units in fields | Any expression with units (`1 cm`, `4 mm * 2 + 2 mm`) | distance with units, expression |
| Refuses a zero distance, an open profile, nonsense input | Same, with a message, design unchanged | zero distance, not a length, nonsense, open profile, empty sketch, no sketch, bow-tie |

Profiles extruded on XY, XZ and YZ (57 cases): rectangle (2-point, centre, 3-point, rounded),
circle (centre, 2-point, 3-point), inscribed and circumscribed hexagon, edge square, ellipse,
slots (centre to centre, overall), triangle polyline, D shape (line + arc), ring, plate with two
holes, two separate rectangles, closed fit-point spline.

### Revolve

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Axis: sketch line, edge, construction axis, origin axis | `axis`: sketch line id, sketch `x`/`y`, world `X`/`Y`/`Z`, construction axis name, `{origin, dir}`, a model edge or round face | sketch y axis, world X/Z, world axis object, origin+direction, a drawn line |
| Type: Angle / To / Full | `angle` (default 360 deg), `to` | full turn, 360 written, half, quarter, three quarters, 1 deg, radians |
| Direction: One Side / Two Sides / Symmetric | `angle2`, `direction: symmetric` | two angles, symmetric, negative angle |
| Operation incl. New Component | Join, Cut, Intersect, New Body; **New Component added** | cut a groove, join a flange, new component |
| Profile touching the axis makes a solid | Same | solid cylinder, sphere (half disc), cone (triangle), torus (circle) |
| Refuses a profile across the axis, a zero angle | Zero angle and a length as angle refused; across the axis refused or made valid | profile across the axis, zero angle, 720 deg, open profile |

Note (same as Fusion): on the XZ plane the sketch's y runs along world −Z.

### Fillet (F)

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Constant radius, tangent chain | `radius`; tangent chains followed | one edge, four edges, all twelve, inside corner of an L (analytic), cylinder rim |
| Chord length | `type: chord` | chord length |
| Variable radius | `type: variable`, `radius2`, `mid` points; also `spline` | variable radius |
| Curvature continuous (G2) | `type: curvature` / `g2` | curvature (G2) |
| Rule Fillet (all edges / between faces), Full Round | Not as such; Fillet's Auto Recognize suggests edges that follow the picked ones' rule (offline, geometry based) | – |
| Refuses a radius too large | Same, with the reason | radius too large, zero, negative, no edge there |

### Chamfer

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Equal distance / Two distances / Distance and angle | `distance`, `distance2`, `angle` | one edge (analytic), two distances (analytic), distance and angle (analytic) |
| Refuses a size too large | Same | too large |

### Shell

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Faces to remove, inside / outside / both thickness, tangent chain | `faces`, `thickness`, `direction`, `tangent_chain` | open top, two faces, outside, both sides, cylinder (analytic), revolved vase |
| Select the body with no face: hollow body with a closed cavity | **Added in this audit**: `body` with no `faces` (inside, outside or both) | hollow (analytic), hollow outside (analytic) |
| Refuses a thickness the part can't take | Same | thicker than the part, zero thickness, no face and no body |

### Press Pull (Q), Offset Face, Move Face (M on a face), Draft

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Press Pull: a face offsets, an edge fillets, a profile extrudes | Same (`solid.press_pull` with `face` or `edges`) | face out, face in (analytic) |
| Offset Face | `solid.offset_face`, planar and curved faces | out, in (analytic), through the part (refused) |
| Move face: free / along a vector, rotate about an axis | M on a face: Move Along the Normal (Offset Face), Rotate About an Edge (Draft with the edge as hinge), Press Pull; M on an edge: Move Edge | draft side face 5 deg (and the app tests listed in the requirements matrix) |
| Draft: pull direction, faces, angle | `solid.draft`: `faces`, `angle`, `neutral`, `pull` | draft side face |

### Move/Copy (M on a body), Combine, Sweep, Loft, primitives

| Fusion 360 | Nuclear | Matrix cases |
|---|---|---|
| Move/Copy: translate, rotate, point to point, copy, pivot | `solid.move` (`translate`, `axis`, `angle`, copy), pivot and World/Local frame in the dialog | translate (probes moved), rotate |
| Combine: Join / Cut / Intersect, Keep Tools, New Component | Same, incl. Keep Tools and New Component | join 12000, cut 4000, intersect 4000, cut keeping the tool |
| Sweep along a path | `solid.sweep` (orientation, twist, rails) | circle along a line (analytic) |
| Loft between sections | `solid.loft` (rails, centre line) | square to square (frustum, analytic) |
| Box, Cylinder, Sphere | Same | analytic volumes, negative and zero size |

### Measure, Undo/Redo, Sketch

- **Measure**: Fusion's Inspect > Measure shows distance, angle, area, perimeter and position of
  one or two selections. Nuclear's `inspect.measure` gives volume, area, mass, counts and bounds
  per body and in total; selecting a face shows its type, area and size in a local frame
  (requirements matrix rows 14 and 31). Every matrix case measures through `inspect.measure`.
- **Undo/Redo**: one step per command (a drag is one step), timeline features editable. Every
  matrix case undoes and redoes its tool and compares the volumes.
- **Sketch**: every Fusion sketch creation tool has a Nuclear command (lines, rectangles, circles,
  arcs, polygons, ellipse, slots, splines, conics, points, text) plus the constraints and
  dimensions; their profiles are what the extrude part of the matrix extrudes.

## Differences that remain

- **Rule Fillet and Full Round Fillet**: no dedicated modes. Auto Recognize suggests the edges a
  rule would pick; a full round needs the radius entered.
- **Thread root and crest radii, tolerance classes**: kernel limitation (unchanged).
- **Profile across the revolve axis**: Fusion refuses it; Nuclear either refuses it or makes the
  valid part, never an invalid body (the matrix accepts both and checks validity).
