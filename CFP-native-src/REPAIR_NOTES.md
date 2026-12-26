# CFP 2.4.0 source repair notes

This archive contains the repaired source tree. The original uploaded archives were not modified.

## Changes
- Corrected automatic draw handling: the 50-move and threefold-repetition thresholds no longer terminate games automatically. Automatic draws now use the 75-move and fivefold-repetition thresholds.
- Corrected terminal-position precedence so checkmate is checked before the 75-move rule, and stalemate / insufficient material are identified separately.
- Fixed PGN semicolon comments so the remainder of a line is ignored; retained brace comments and nested variation skipping; improved handling of attached move numbers and annotation suffixes.
- Removed permanent leaked allocations from sound-pack loading and volume scaling by storing owned reference-counted audio buffers.
- Stop asynchronous Windows sound playback before swapping the backing audio buffers.
- Ensure clearing the Syzygy path is sent to Stockfish instead of leaving a stale path active.
- Prevent Undo from silently deleting the last move while the board is displaying an earlier historical position; Undo is disabled until the game head is selected.
- Updated translated draw-result labels to reflect the automatic 75-move / fivefold rules.

## Validation limits
- Static source checks were completed, and no old `End::FiftyMove` / `End::Repetition` references or `Box::leak` calls remain.
- `cargo test --locked` and `rustfmt` could not be run because Cargo and rustfmt are not installed in the execution environment.
- The uploaded Windows executable was not rebuilt. It therefore remains the original executable and does not contain these source changes. Build the repaired source with the project's documented Rust toolchain to produce a matching Windows binary.

## Follow-up fixes
- No takebacks in timed free games; review is blocked until a timed game ends.
- Threefold / 50-move draws can be claimed with a button.
- PGN: zero-style castling, first game only in multi-game files, Result header kept.
- Chess.com live view keeps the newest games; auto-review never replaces a game in play.
- With a single engine line, "Brilliant" is given only for a mating sacrifice; bound scores are ignored.
- Version set to 2.4.0. The note above about CFP.exe not being rebuilt may be outdated; rebuild after these changes.
