# Rust frontend work

Groundwork for a new desktop UI. The rules engine and AI stay in C
(`../src/engine.c`, `ai.c`, `init.c`, `net.c`); only the GTK frontend
(`gui.c`) is being replaced.

- **`rftg-engine`** builds the C engine into a static library, generates
  bindings from `rftg.h`, and runs the game on a dedicated thread. The
  engine's blocking `make_choice` callback becomes an `Event::Choice` sent
  over a channel; the frontend answers with a `Reply`. See the crate docs in
  `rftg-engine/src/lib.rs`.
- **`rftg-cli`** is a terminal frontend that exercises the bridge.
- **`rftg-app`** is the Dioxus desktop app. For now it only watches: it
  draws every tableau, your hand and the game log, highlights the cards a
  pending decision is about, and lets the AI answer for you (Step or
  Auto-play). Card art is served to the webview straight from
  `../src/images.data` over an `rftg://` protocol.

```sh
just app                    # open the desktop app
just cli                    # play a 2-player base game against the AI
just cli --players 4 -e 2   # more players / expansions
just cli --auto --seed 42   # the AI plays your seat too (smoke test)
just test-rust
```

Building needs a Rust toolchain and libclang (for bindgen; the Xcode command
line tools provide it). Data files (`cards.txt`, `network/`) are read from
`../src` by default; set `RFTG_DATA_DIR` to override.

## Limits

- One game per process at a time: the C engine and AI use global state.
- The engine thread changes the process working directory to the data
  directory, because the C code opens its files relative to it.
- Answers are checked before they reach the engine for the choice kinds
  listed in `ChoiceKind::is_validated`. The rest (takeovers, prestige/search,
  and other expansion-only choices) are passed through unchecked, so a
  frontend should reply `AskAi` for those until they are implemented.
- The app cannot make decisions yet, and it does not show goals, the
  action cards, or readable descriptions of card powers.
- No undo, save/load, or online play yet.
