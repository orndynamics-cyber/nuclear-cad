# Making tools and first steps

Nuclear's answer to the 2026-11-05 complaints plan (F1, F2, F6, F7, R1–R4, R9). Each tool is one
read-only command, so agents and the CLI get the same results as the window.

| Item | Command | Window (`crates/ui-egui/src/nuclear_tools/`) |
|---|---|---|
| F1 3D Print Check | `inspect.print_check` | `print.rs` |
| F2 2D Drawing | `file.export_drawing` | `drawing.rs` |
| F6 2.5D Tool Path | `cam.toolpath` | `cam.rs` |
| F7 Stress Study | `inspect.stress` | `stress.rs` |
| R1 What Is Slow | `timeline.timings` | `perf.rs` |
| R2 Getting Started | `view.getting_started` | `start.rs` |

## 3D Print Check
Overhangs are triangles whose outward normal points down more than the overhang angle
(10–80°, default 45°), not counting faces resting on the bed. Closed means every edge is shared
by two triangles in opposite directions. Wall thickness is measured by casting rays inward from
up to 600 sample points; places thinner than `min_wall` (default 0.8 mm) are listed. The check
also tries the six axis directions and lists them by overhang area. The advice codes are
`too_big`, `open`, `thin_walls`, `rotate`, `supports` and `ready`. The window can show the
overhangs (Draft Analysis with the chosen up direction), use a better direction, and send the
part to the slicer.

## 2D Drawing
The command lays out front, top, right and isometric views on A4–A1, in first-angle (default)
or third-angle projection. It picks a standard scale that fits, or uses and checks the one you
give. It adds overall dimensions, a border and a title block, and writes PDF, SVG or DXF. With
no `path`, it returns a preview (lines and texts in sheet millimetres), which the window paints.

## 2.5D Tool Path
Pick a flat face that faces up. Pocket clears the inside of the face down to it (zigzag passes,
then a finishing ring a tool radius inside the walls). Profile cuts round the outside, a tool
radius out, through the part. Engrave follows the outline 0.5 mm deep. The G-code (G21 G90 G17,
M3/M5/M30) is written to `.nc`, `.gcode`, `.ngc` or `.tap`. Always check the path in the
machine's own software before cutting.

## Stress Study
This is a quick linear-elastic estimate, not a certified analysis. The part is voxelised
(6–80 cells along its longest side) into hexahedral elements and solved with a
Jacobi-preconditioned conjugate gradient, without assembling a global matrix. Faces you pick are
held still or loaded with a force in newtons. The result gives the highest von Mises stress,
the largest displacement and the safety factor against the material's yield strength, and the
window colours the part by stress. It runs off the window thread.

## What Is Slow and the light display
`timeline.timings` lists the features slowest first with their share of the last rebuild.
Clicking a row selects the feature. The light display sets `display_quality` to `coarse` and
puts the earlier quality back when turned off. Exported geometry is unchanged. After a second, the
"computing" notice gets a Cancel button that stops a long rebuild.

## First steps (R2, R3, R4, R9)
- The Getting Started card opens once, on the desktop app's first design (not in automation
  runs), and stays away once finished or skipped (preference `tour_done`, default false).
  `view.getting_started` opens it again.
- The status bar shows "Saved N min ago", "Unsaved changes" or "Not saved yet".
- The Start page shows three promises: works offline, free with no subscription, exports
  without limits.
- The command search understands questions ("how do I make a hole", "como faço um furo",
  "как сделать отверстие"): question words are dropped and task words are matched against each
  command's keywords.
