NATIVE WINDOW EDITION
---------------------
CFP now opens in its own application window (embedded WebView2) instead of
Chrome/Edge. No browser, no address bar, no extensions - so download managers
such as IDM no longer pop up. Closing the window quits the program.
Keep WebView2Loader.dll in the same folder as CFP.exe (required).
Exported PGN files are saved to your Downloads folder.
Also: no browser-style dialogs (FEN entry is an in-app dialog), external links open in your default browser, the window fits your screen.
No local web server and no network port are opened in this mode: the window talks to CFP directly, so there is no 127.0.0.1 address at all.
Requires the WebView2 Runtime (built into Windows 11 and up-to-date Windows 10);
if it is missing CFP falls back to the old Chrome/Edge app window.

CFP (Chess for PC) — desktop edition
=====================================

Version: 1.5
Platform: Windows 10 / 11 — 64-bit (a Linux build is included too)
No installation, no internet needed. Everything runs on your machine.
The backend is written entirely in Rust (single executable, no runtime libs).
------------------------------------------------------------
What's new in 1.5
------------------------------------------------------------
* Board editor: place any pieces, pick the side to move (white/black)
  and toggle the four castling rights. "Apply position" sends the
  position straight to analysis. Open it from the "Board editor"
  button or the "Editor" tab.
* Live watch ("Live" tab): type a Chess.com username and press "Watch".
  The app polls the account: online/offline state, games in progress,
  and every finished game lands in the watch log. With "Auto-review"
  on, a finished game is reviewed and opened in the Review tab.
  Note: Chess.com does not publish moves of live blitz/rapid games
  while they are being played — those show up when the game ends;
  daily games update their moves live.
* Move rating UI: each grade is a compact row with the count only
  (plus white/black split); the moves themselves appear when you tap
  the row. A summary strip and "Expand all" were added.
* Tabs are now a vertical icon rail; the analysis and openings tabs got
  a cleaner layout (depth badge + play button per line, opening cards
  with white/black percentages).
* Performance: faster UI loading (gzip + ETag/304 so assets are not
  re-downloaded every launch) and the moves list is appended
  incrementally instead of being rebuilt for long games.
* No CMD window is shown when starting CFP.exe anymore.


------------------------------------------------------------
1) RUN
------------------------------------------------------------
Double-click  CFP.exe

The window opens at once (Chrome, Edge or your default browser) while the
engine loads in the background. Close the window and the program and the
engine exit within a few seconds.

Important: keep CFP.exe next to its folders (UI, Bots, Icons, Pieces,
Sounds, Data, engines). Moved alone, it shows a message saying so.

------------------------------------------------------------
2) FOLDERS
------------------------------------------------------------
CFP\
  CFP.exe      the program (a small local HTTP server written in Rust)
  engines\     stockfish.exe (primary) + stockfish-fallback.exe (fallback).
               Any other UCI engine you drop here appears in Settings.
  UI\          the interface (index.html, app.js, style.css …)
  Icons\       12 move-grade icons + the app icon
  Pieces\      piece images (wp, wn, wb, wr, wq, wk, bp, …)
  Bots\        34 opponent avatars — drop a new picture to add an opponent
  Sounds\      move, capture, check, castle, promote, game-start, game-end,
               illegal
  Data\        openings and traps databases
  User\        created automatically: cfp.log and archive.json

Every file in these folders can be replaced without rebuilding the program.

------------------------------------------------------------
3) FEATURES
------------------------------------------------------------
• Live analysis: depth, evaluation, nodes/s, win/draw/loss
• Engine lines (MultiPV) with board arrows and an evaluation bar
• Move-grade icons on the board (12 types — see 5)
• Drag pieces with mouse, touch or pen, or click-then-click
• Sounds for moves, captures, check, castling, promotion, game start/end
• Game review: quick or deep, with per-player accuracy and an eval graph
• Performance modes: auto / quick / balanced / deep + device speed test
• Play 34 opponents (10 levels, aggressive/defensive)
• Opening book (4728 lines), traps and an opening explorer
• Load/save PGN, copy/paste FEN, move navigation
• Optional Syzygy endgame tablebases
• Switch engines from Settings (any UCI engine: Stockfish, Fairy-Stockfish…)
• Three languages: العربية / English / 中文
• NEW: Chess.com games browser (♟ Chess.com tab) — see 6
• NEW: local archive of reviewed games + “Full review” report — see 7

------------------------------------------------------------
4) PERFORMANCE MODES
------------------------------------------------------------
Analysis tab → buttons above the lines, or Settings → Performance mode:

  Quick     light on CPU/RAM: depth 14, quarter of the threads, 32 MB
  Balanced  half the threads, depth 20
  Deep      most of the machine, depth 28; deep review re-checks the
            critical moves at a greater depth
  Auto      (default) first run does a 2-second speed test and picks
            quick or balanced for your machine
  Custom    set depth, lines, threads and hash yourself

Always on:
• Closing the window stops the engine and exits.
• Analysis pauses when the window is minimised or hidden.
• Searches stop at the requested depth/time, results are cached per
  position, so navigating moves never re-searches.
• The engine quits after 5 idle minutes and comes back on demand
  (CFP_SLEEP_SECONDS changes the delay, 0 disables the feature).
• The engine runs at below-normal priority so your other programs stay
  responsive.

------------------------------------------------------------
5) MOVE GRADES
------------------------------------------------------------
  Brilliant   a sound sacrifice and the best move
  Great       the only good move
  Best        the engine's first choice
  Excellent   very close to the best
  Good
  Book        from the opening book
  Forced      only one legal move
  Inaccuracy / Mistake / Blunder
  Miss        you did not punish your opponent's last mistake
  Missed win  you were clearly winning and let it go

Scores are converted to a win percentage (the same logistic curve Lichess
uses) and a move is graded by how much win-% it gave away compared with the
best move (≤2 excellent, ≤5 good, ≤10 inaccuracy, ≤20 mistake, more =
blunder). Brilliant/great/miss are heuristics. Every threshold lives in
UI\review.js (object CFG). The accuracy shown in the report is an
approximation, not an official figure.

------------------------------------------------------------
6) CHESS.COM GAMES BROWSER  (new in 1.4)
------------------------------------------------------------
In the ♟ Chess.com tab:

1. Type a username (e.g. MagnusCarlsen) and press Search or Enter.
   The player card shows name, title, country and latest Rapid / Blitz /
   Bullet / Daily ratings.
2. Their games appear newest first: date, both players with ratings,
   the result from that player's side, time class and opening name.
   • Filter by time class (all / rapid / blitz / bullet / daily) and by
     result (all / win / loss / draw).
   • “Load more…” fetches the next page.
3. Every game has two buttons:
   • ▶ “Watch + evaluate” — the game is loaded on the board and played
     move by move while the engine evaluates each position, updating the
     evaluation bar, lines and arrows. Stop it or change the speed from the
     play bar; you can also navigate manually.
   • 🔍 “Full review” — reviews the whole game (quick or deep, from the
     dropdown) and then opens the full-review report (see 7), saving the
     game to the archive automatically.

Fetching games uses the public Chess.com API and needs internet. All the
analysis itself happens on your machine.

------------------------------------------------------------
7) FULL REVIEW REPORT AND ARCHIVE  (new in 1.4)
------------------------------------------------------------
📋 Review tab:
• Accuracy of both players at the top.
• Every move grouped by its grade, ordered from best to worst:
  Brilliant → Great → Best → Excellent → Good → Book → Forced →
  Inaccuracy → Mistake → Miss → Blunder → Missed win.
• Each group shows its count: total, plus the split between White (W)
  and Black (B).
• Each move inside a group shows its number, SAN and how much win-%
  it lost (e.g. −7). Click any move to jump the board there and have the
  position analysed immediately.
• Click a group header to collapse or expand it.

🗂 Archive tab:
• Every reviewed game is saved automatically to User\archive.json with
  its PGN and the review summary (accuracy and the count of each grade).
• A dropdown selects the player (all players, or one account).
• “Open” reloads the game and its report without re-running the engine;
  🗑 deletes it.
• Reviewing the same game again with another mode updates its entry.

The ⛶ button in the Chess.com tab expands the side panel to the full
window for long reports.

------------------------------------------------------------
8) DRAG AND DROP
------------------------------------------------------------
Drag a piece to a highlighted square. Dropping it on an illegal square or
outside the board returns it. Click-then-click still works. Esc cancels a
drag or a selection.

------------------------------------------------------------
9) SOUNDS AND OPPONENTS
------------------------------------------------------------
Sounds: put files with the same names (move, capture, …) as wav, mp3 or
ogg into Sounds.

Opponents: drop an image (svg/png/jpg/webp) into Bots named
bot-<level>-<agg|def>-<name>-<country>.svg, e.g. bot-07-agg-rex-us.svg.
For full control create Bots\bots.json:
{ "bot-07-agg-rex-us.svg": { "name": "Rex", "elo": 2100 } }

------------------------------------------------------------
10) SHORTCUTS
------------------------------------------------------------
← →      previous / next move     Home / End   first / last move
F        flip the board          U            undo
Esc      cancel drag or selection

------------------------------------------------------------
11) SYZYGY (optional)
------------------------------------------------------------
Download .rtbw/.rtbz files and set the folder in
Settings → Syzygy folder → Apply.

------------------------------------------------------------
12) WHAT'S NEW IN 1.4
------------------------------------------------------------
• The whole backend was rewritten in Rust (single binary, no runtime
  libraries, faster start, less memory).
• Chess.com games browser: player → all their games → watch and evaluate
  every move live.
• “Full review” report: every move grouped from Brilliant to Blunder with
  a count per type and a White/Black split.
• Permanent local archive of reviewed games, with player selection,
  re-opening without re-analysing, and deletion.
• Player card, results and filtering by time class and result.
• Engine stability: FEN validation before it reaches the engine, automatic
  fallback when an engine keeps dying, NUMA pinning disabled at startup.
• Fixed Windows folder paths that stopped engines and opening data from
  being found.

1.3 brought: 12 move-grade icons on the board, drag and drop, sounds,
quick/deep review with an accuracy report, performance modes, and
settings that survive restarts.

------------------------------------------------------------
13) NOTES
------------------------------------------------------------
• Engines, opening data, opponent avatars and piece images come from the
  original app; the desktop interface is written from scratch.
• Not included: board recognition from photos, an EPUB reader, a voice
  coach.
• All analysis is local; the only network request is the Chess.com games
  list, and only when you use that tab.
• Log file: User\cfp.log

------------------------------------------------------------
14) BUILDING FROM SOURCE
------------------------------------------------------------
Requires Rust 1.80+ (https://rustup.rs) — no extra system libraries.

From Linux/macOS:
  rustup target add x86_64-pc-windows-gnu
  cargo build --release --target x86_64-pc-windows-gnu
  → target/x86_64-pc-windows-gnu/release/cfp.exe

On Windows:
  cargo build --release
  → target\release\cfp.exe

Scripts:
  build.bat        (Windows)
  build.sh         (Linux/macOS — builds both Linux and Windows)
  make-release.sh  (release zips)

Run without building:  cargo run -- --root .
Options: --no-browser  --keep-alive  --port N  --root DIR
Tests: cargo test

Keep the executable next to the UI, Bots, Icons, Pieces, Sounds, Data and
engines folders — it looks for UI/index.html beside itself.
