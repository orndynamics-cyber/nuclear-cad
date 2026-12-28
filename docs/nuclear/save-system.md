# How Nuclear saves

Three separate stores, as the specification (section 7) and the autosave correction require:

| Store | Written by | Where | Kept |
|---|---|---|---|
| The design file `Name.sc` | Ctrl+S / File ▸ Save | The project library (may be a synced folder) | Replaced atomically on each save |
| Permanent versions `Nuclear Versions/Name.sc/v000N.sc` | Ctrl+S with changes, Restore | Beside the design | Newest N ordinary versions (Storage ▸ Versions, default 20) plus protected ones |
| Recovery checkpoint `<id>.sc` | Autosave only | `%LOCALAPPDATA%\SolidCraft\recovery` (this PC only, never synced) | Until the design is saved, discarded, or recovered |

Autosave never writes the design file, never makes a version and never touches a synced folder.
Only Ctrl+S publishes. Diagrams of the whole flow: `reports/save-system/save-flow-before.png`
and `save-flow-after.png` in the project files (the audit of 2026-11-13).

## Autosave (recovery checkpoint)

- **When**: every `autosave_minutes` (Storage ▸ Autosave, default 5, 0 = off); right after a
  command that took 1.5 s or more; and, since 2026-11-13, once `autosave_after_changes` changes
  (default 10, 0 = off) are unsaved and the work has paused for 2 s
  (`recovery_ui::IDLE_BEFORE_CHECKPOINT`). A crash then loses at most about ten changes, instead
  of up to five minutes of work.
- **How**: on a worker thread (`recovery::Autosaver::tick`): the design is serialised, opened
  again in memory to check it, and written atomically; the previous checkpoint is kept as
  `<id>.sc.bak` and is used if the newest one is damaged. `<id>.json` holds the name, original path
  and time; `<id>.lock` is held while the app runs.
- **Clean designs** have no entry: when a design is saved, the next tick deletes its checkpoint.
  Edits made while a save runs stay unsaved, so their checkpoint stays.

## Ctrl+S

1. The design is copied to the `save` worker thread (`save_job.rs`); the window keeps drawing and
   the tab says "Saving…".
2. If the file changed on disk since it was opened or last saved, the save stops and asks: Keep
   Both (a conflict copy beside it), Overwrite, Cancel.
3. The design, its evaluated model and its thumbnail are serialised.
4. **The bytes are opened in memory before anything is written** (`cmd/file.rs`, `write_bytes`):
   bytes that would not open never replace the user's file. (Before 2026-11-13 only the version
   copy was checked, after the file had been replaced.)
5. The file is replaced atomically (temp file, fsync, rename). The old file is kept as `Name.sc.bak`
   **only when it is not already the newest version** (`old_file_is_newest_version`): normally it
   is, and the extra copy was one more whole design to write and, in a synced folder, to upload.
   A file changed elsewhere, a save without versions, and retention of 1 still keep the `.bak`.
6. The version is made **from the bytes just written** (`History::publish_checked`): no second
   read of the design file and no second full open; the version file is still read back and its
   SHA-256 compared before the index points at it and before anything is pruned. Saving bytes
   equal to the newest version makes no new version.
7. The window takes the save up; a version that could not be made is reported, never hidden, and
   never undoes the save.

Per Ctrl+S in a synced folder this writes about 2× the design (file + version), down from 3×
(`.bak` + file + version). It reads the design from disk twice (the old file, to compare it with
the newest version, and the new version read back), as before: the read of the new file for the
version is gone, the read of the old one now decides whether a `.bak` is needed at all.

## Close and crash

- Closing a tab with changes offers Save / Don't Save / Cancel; Don't Save deletes that tab's
  checkpoint.
- Quitting writes a checkpoint of every unsaved design now and keeps it for the next launch.
- After a crash the lock is gone; the next launch offers Recover / Open as Copy / Later / Discard
  (Discard asks first). Recover opens the checkpoint unsaved with its original path and never
  overwrites the original file.

## "Unsaved changes" every frame

The app asks every open tab whether it has unsaved changes on every frame. That compared the
design with the saved one field by field whenever they were different values (a design undone back
to what is saved is a different value with the same content, so it compared everything, every
frame). `Session::is_dirty` now remembers the answer for the pair of values it was worked out for
(`dirty_memo`), and lets it go before an edit in place.

## Tests

`cmd::file::tests::a_versioned_save_keeps_a_bak_only_of_what_no_version_holds`,
`cmd::file::tests::saves_record_versions_and_restoring_makes_a_new_one`, the `versions` tests,
`recovery` tests, and in the UI crate
`recovery_ui::tests::a_checkpoint_follows_enough_changes_once_the_work_pauses`,
`cadence_and_big_operations_follow_the_document_and_preferences`, `save_job` and `storage_ui`
tests.
