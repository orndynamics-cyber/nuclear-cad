# Nuclear Graphite Studio

Nuclear Graphite Studio is the default look of the 3D view: a dark graphite studio, a satin silver
default material, soft studio light, a soft shadow under the model and orange selection. It is a
viewport background preset (`viewport_background = nuclear_studio`) built into the real
interactive renderer, not a picture. Every part of it is drawn live by the wgpu viewport.

## What draws what

| Part | Where | How |
|---|---|---|
| Backdrop | `crates/ui-egui/src/viewport.rs` `studio_backdrop` | A 40 by 30 vertex mesh painted under the 3D frame. Each vertex takes `studio_backdrop_colour(u, v, strength)`: a vertical blend from Upper `#171B1E` to Outer `#202529`, a broad central glow toward Central `#30363B`, a lit region low in the frame toward Lower illuminated `#484E53`, and darker corners. Every term is a smoothstep, so there is no horizon line, and egui-wgpu's dithering removes banding. `studio_gradient` scales the glow (0 is flat graphite). |
| Lighting | `assets/shaders/viewport.wgsl` `studio_lit` | Metal/roughness shading in linear light under an analytic studio environment: a neutral grey room, lighter above, with a key softbox above-left-front, a fill on the right and a rim strip above-behind. The lights are fixed to the camera, so the model stays lit the same way while orbiting. Each light lobe widens with roughness and keeps its energy, which gives broad satin highlights. A soft tone curve keeps highlights from clipping, and half a level of noise removes banding on curved faces. Nothing is loaded from a file, so it works offline. |
| Default material | `theme::with_studio`, shader | Bodies without an assigned appearance take `studio_material` (`#B9B8B3`), shaded with `studio_metalness` 0.65 and `studio_roughness` 0.38. Any other colour (an assigned appearance, a face look) keeps its colour and is shaded as a satin dielectric. The default material is never written into a design. |
| Ground and shadow | `crates/ui-egui/src/studio_ground.rs` | The visible bodies are rasterised from above into a height grid in the camera's up frame. A tight blurred contact term plus a wide soft term give the shadow, which fades to nothing at its border. It is drawn on the transparent layer: never picked, never exported, never measured, behind the model's depth, and placed just under the lowest point, so it never clips the model. The faint lit floor (`studio_ground`) and the shadow (`ground_shadow`) toggle separately. |
| Contact shading | existing ambient occlusion prepass | On by default in the preset. Its strength is 0.9, applied more to the room light than to the highlights. |
| Edges and silhouettes | `viewport.rs`, shader | Shaded with Edges is the default, with 1 px dark grey edges (`#4A4F55`). A thin silhouette darkening makes outlines crisp without a heavy outline. |
| Selection and hover | `theme::with_studio`, `viewport.rs` | Selected edges are orange `#FF7A18`. A selected face gets an orange boundary and a 16% orange tint over its lit shading. Hover is a paler, thinner orange. Highlights are depth tested, and hidden lines are not drawn through the model. |
| Callouts | `canvas.rs` `studio_callout` | Measurements are drawn as a graphite card (`#202529`, 1 px border, 3 px radius) with an orange accent strip, a fine leader line and text `#E7E9EB`. The text is always the measured value. |

## Settings

Preferences, Graphics, Nuclear Graphite Studio: backdrop strength, light, floor, ground shadow,
contact shading, edges, quality (Performance, Balanced, Quality), default material colour,
metalness and roughness, and **Reset to Nuclear Graphite Studio**. The background preset itself is
in the same page's viewport section. All of these are saved in the preferences file and set over
the control channel with `ui.prefs` (see `docs/control-protocol.md`).

Quality sets the occlusion samples (12, 20 or 32 when still; 4, 6 or 8 while moving) and the
shadow grid (48, 72 or 96 cells). While the view moves the renderer uses the lower sample count,
and it renders at full quality again once the view settles.

## Defaults and migration

New installs start in the preset with the grid hidden. Sketches keep their own grid, and the grid
toggle stays on the view toolbar. An install whose saved background is still the old default
(`theme`) and that never turned contact shading on moves to the preset once
(`APPEARANCE_VERSION` 5). Any other saved choice is kept. The previous look is still available as
Background, From theme.
