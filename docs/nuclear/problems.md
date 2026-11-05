# Model Problems

When a feature does not build, or builds with a warning, Nuclear explains it in plain words and
offers the fixes it can apply. This answers two of the most common CAD complaints: vague
"compute failed" errors, and history that breaks after an earlier edit.

## Where it shows

- A badge in the view's top-left corner counts the problems ("2 problems"). A click opens the
  window. The badge is hidden while a sketch is open, since that corner shows the sketch's state.
- **Explain and Fix…** in a failing feature's History menu opens the window on that feature.
- Agents and scripts: `timeline.problems` and `timeline.fix`.

## What each problem says

| Kind | Means | Fixes offered |
|---|---|---|
| `too_large` | A fillet or chamfer runs into neighbouring faces; the kernel names the largest size that fits | **Use {size}** (rounded down to 0.01 mm), **Shrink Only Where Needed** (fillets: `fit: reduce`), Suppress |
| `lost_reference` | Edges, faces, a sketch plane or a body the feature used are gone after an earlier edit | Show (rings where the picks were), Edit, Suppress |
| `moved_reference` | The references were matched to the nearest edge: the feature built, check it | Show, Edit |
| `no_effect` | A cut or Boolean changed nothing | Edit, Suppress |
| `thickness` | A shell or offset the thickness rules out | Edit, Suppress |
| `boolean` | The kernel could not combine the bodies | Edit, Suppress |
| `other` | Anything else; the original message is shown | Edit, Suppress |

The first failing feature in the timeline is marked **Start here**: later errors often follow
from it. Each row also shows the evaluation's own message.

**Show** selects the feature and draws red rings where its picks are (its edge and face points),
with "was here" beside the first one. Closing the window clears the rings.

Every fix is one undo step. The window recomputes its list only when the model changes.

## Commands

- `timeline.problems {feature?}` → `{problems: [{feature, name, type, severity, kind, message,
  first, size?, points, fixes: [{id, set}]}], errors, warnings}`.
- `timeline.fix {feature, fix}` with `fix` one of the ids listed for that feature (`use_size`,
  `fit_reduce`, `suppress`) → `{feature, fix, problem}`, where `problem` is what is left (null
  when the feature builds cleanly).

Code: `crates/engine/src/cmd/problems.rs`, `crates/ui-egui/src/problems_ui.rs`. Strings:
`assets/locales/pending/nuclear-problems.json`.
