# Nuclear: map of the code

Nuclear is SolidCraft with the Nuclear identity and the features below. Crate, binary,
file-format and settings names stay `solidcraft` (see AGENTS.md); everything the user sees says
Nuclear. This page says where each Nuclear feature lives, so a change starts in the right file.
Upstream structure is kept as it is: Nuclear code sits beside the upstream modules it extends, so
upstream merges stay simple.

## Documents in this folder

| File | What it is |
|---|---|
| `requirements-matrix.md` | Every requirement of the Nuclear 3D specification, its status and the test that proves it |
| `tool-study.md` | Each modelling tool compared with Fusion 360, and the tool matrix that stress-tests them |
| `save-system.md` | How saving, versions, autosave checkpoints and recovery work, with the two diagrams |
| `interface.md`, `graphite-studio.md` | Look: themes, toolbar density, the Graphite Studio viewport |
| `problems.md`, `making-tools.md` | Model Problems panel; the Manufacture tools (print check, drawing, CAM, stress) |
| `tool-tips.md` | The floating card of how-to, tips, common problems and limits shown while a tool is open |
| `updates.md` | One-click updates: signed manifest, release tool, rollback |
| `expressions.md` | Relative edits in number fields (`/2`, `*3`, `+=`) |

## Where things live

| Feature | Engine (commands, no UI) | UI |
|---|---|---|
| Project library, Storage button beside Start | `crates/engine/src/storage.rs`, `library.rs` | `crates/ui-egui/src/storage_ui.rs`, `library_ui.rs`, `nuclear_tools/start.rs` |
| Save, Save As, conflict copy | `crates/engine/src/cmd/file.rs` (`save`, `write`, `WriteOptions`) | `crates/ui-egui/src/save_job.rs` (worker thread) |
| Permanent versions | `crates/engine/src/versions.rs` | `storage_ui.rs` (Version History window) |
| Autosave checkpoints, crash recovery | `crates/engine/src/recovery.rs` (`Autosaver`) | `crates/ui-egui/src/recovery_ui.rs` (cadence, change count) |
| Atomic writes, `.bak` | `crates/io/src/safe_write.rs` | – |
| Contextual M (face, edge, body) | `solid.offset_face`, `solid.draft`, `solid.move` in `cmd/features.rs` | `dialogs_move.rs`, `move_edge.rs`, `manipulator_step.rs` |
| Fillet edge suggestions (Auto Recognize) | `crates/engine/src/recognize.rs` | `crates/ui-egui/src/edge_suggest.rs`, `fillet_guidance.rs` |
| Shell of revolved bodies | `crates/kernel/src/shell_revolved.rs` | – |
| Hollow shell (no face open) | `FeatureKind::Shell` in `crates/doc/src/eval.rs` | – |
| New Component operation | `into_new_component` in `cmd/features.rs` | – |
| Threads (custom forms, starts) | `cmd/features.rs` (`solid.thread`), `thread_tests.rs` | `dialogs_thread.rs` |
| Selection info, face size in Measure | `cmd/measure_sel.rs` | `selection_info.rs` |
| Model Problems | `cmd/problems.rs` | `problems_ui.rs` |
| Manufacture tools | `cmd/print_check.rs`, `drawing_sheet.rs`, `cam.rs`, `stress.rs` | `nuclear_tools/` |
| Fasteners and seating | `cmd/parts.rs`, `parts_catalog.rs`, `parts_seat.rs` | `dialogs_parts.rs` |
| Updates | – | `crates/ui-egui/src/update.rs`, `update/` |
| Themes, Graphite Studio | – | `theme.rs`, `theme_files.rs`, `studio_ground.rs`, `assets/shaders/viewport.wgsl` |
| Animated tool tips | – | `tool_animation.rs` |
| Languages (English, Português (Brasil), Русский) | – | `assets/locales/`, new strings in `assets/locales/pending/` |

## Tests to run after a change

| Area | Command |
|---|---|
| Modelling tools (matrix, 3 rounds) | `cargo test --profile ci -p solidcraft-engine tool_matrix` |
| Holes | `cargo test --profile ci -p solidcraft-engine hole_matrix` |
| Save, versions, recovery | `cargo test --profile ci -p solidcraft-engine versions recovery cmd::file` and `cargo test --profile ci -p solidcraft-ui-egui recovery_ui save_job storage_ui` |
| Everything CI runs | `cargo xtask ci` |
