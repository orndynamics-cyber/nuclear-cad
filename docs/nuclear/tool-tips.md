# Floating tool tips

While a tool is open, Nuclear shows a small card in the view's bottom-left corner (the toasts
keep the bottom-right). It has four pages: **How to use**, **Tip**, **Avoid problems** and
**Limits**. Code: `crates/ui-egui/src/tool_tips.rs`; tests: `tool_tips_tests.rs`.

## Behaviour
- The card follows the tool in use: the open dialog's command, else the running sketch tool,
  else one of Nuclear's tool windows (print check, drawing, tool path, stress, what is slow),
  else `_sketch` while a sketch is open with no tool running. Home shows no card.
- It opens unfolded the first 5 times a tool is used (`OPEN_UNTIL`), then starts folded to its
  title row. Folding it by hand keeps it folded for that tool from then on. The counts are the
  preference `tool_tips_seen`.
- The close button hides it until the tool is opened again. Settings › Interface ›
  "Show tool tips while a tool is open" (`tool_tips`, on by default) turns all cards off;
  "Unfold every tool's tips again" clears the counts.
- The card takes no keyboard focus and only its own clicks. The scenario harness turns it off
  (like the selection info panel) so older scenarios keep their clicks; its tests turn it on.

## The text
- `assets/tips/en.json`, `pt-BR.json` and `ru.json`: a map from command id to four strings.
  A key ending in `.*` covers every command under it without its own entry
  (`sketch.rectangle.*`). Other languages fall back to English.
- Every toolbar command that opens a window or a sketch tool must have tips
  (`every_toolbar_window_and_sketch_tool_has_tips`), every language must have the same keys
  (`every_language_reads_and_covers_the_english_tools`), and every key must name a real
  command (`keys_name_real_commands`).
- The tips were checked against each command's parameter documentation (`CommandSpec::params`),
  the tool matrix in `docs/nuclear/tool-study.md`, and research of 277 real user complaints
  (December 2026) about what goes wrong with each kind of tool: radius or wall larger than the
  geometry beside it, fillets made too early, profiles that look closed but are not, cuts that
  miss their body, cosmetic threads that do not print.
- Keep each page short (at most 420 characters, checked); the card is about 290 points wide.
- The card's own labels are in `assets/locales/pending/nuclear-tool-tips.json`.
