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
- **`rftg-app`** is the Dioxus desktop app. It draws every tableau, your
  hand and the game log, and you play by clicking: cards and options that a
  decision is about are highlighted, and the prompt panel confirms your
  picks. Any decision can be handed to the AI, as can the whole seat
  (Auto-play). Card art is served to the webview straight from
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
- In the app, the decisions of the base game can be made by clicking.
  Expansion-only decisions (takeovers, prestige and search actions, and so
  on) and one-at-a-time action choices in the advanced game still have to
  be handed to the AI. A world holding several goods can only be picked
  once when consuming.
- The app does not show goals or the action cards yet.
- No undo, save/load, or online play yet.
