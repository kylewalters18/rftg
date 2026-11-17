//! Race for the Galaxy desktop app.
//!
//! Shows the game as the engine plays it and lets the player make their
//! decisions by clicking cards and options.  Decisions the UI cannot make
//! yet (mostly expansion-only ones) can be handed to the AI, as can the
//! whole seat (Auto-play).

mod images;
mod model;
mod stats;
mod stats_view;
mod storage;
#[cfg(test)]
mod tests;
mod view;

use std::borrow::Cow;
use std::time::Duration;

use dioxus::desktop::tao::dpi::LogicalSize;
use dioxus::desktop::tao::window::WindowBuilder;
use dioxus::desktop::wry::http::Response;
use dioxus::desktop::Config;
use dioxus::prelude::*;
use futures_channel::mpsc::UnboundedReceiver;
use futures_util::StreamExt;
use rftg_engine::{
    default_data_dir, resume_game, start_game, Event, GameConfig, GameHandle, Reply, SavedGame,
    EXPANSIONS,
};

use images::ImageBundle;
use model::{Status, Table};
use stats::{GameMeta, GameRecord, Source};
use stats_view::StatsView;
use view::{Board, Controls};

const CSS: &str = include_str!("../assets/style.css");

/// Auto-play speeds: label and delay before the AI answers for the human.
const SPEEDS: [(&str, u64); 4] = [("Slow", 1500), ("Normal", 600), ("Fast", 150), ("Instant", 0)];

fn main() {
    let bundle_path = default_data_dir().join("images.data");
    let bundle = ImageBundle::load(&bundle_path).unwrap_or_else(|err| {
        eprintln!("rftg: card images unavailable: {err}");
        ImageBundle::empty()
    });
    // Lives for the whole process, so responses can borrow from it.
    let bundle: &'static ImageBundle = Box::leak(Box::new(bundle));

    let window = WindowBuilder::new()
        .with_title("Race for the Galaxy")
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0));

    let config = Config::new()
        .with_window(window)
        .with_background_color((13, 17, 28, 255))
        .with_custom_protocol("rftg", move |_webview, request| {
            let key = request.uri().path().trim_start_matches('/');
            match bundle.get(key) {
                Some(bytes) => Response::builder()
                    .status(200)
                    .header("Content-Type", images::mime_type(bytes))
                    .header("Cache-Control", "max-age=31536000, immutable")
                    .body(Cow::Borrowed(bytes))
                    .unwrap(),
                None => Response::builder()
                    .status(404)
                    .body(Cow::Borrowed(&b""[..]))
                    .unwrap(),
            }
        });

    dioxus::LaunchBuilder::desktop().with_cfg(config).launch(App);
}

/// How a game gets going.
enum Begin {
    /// Deal a new game with the options chosen in the top bar.
    New,
    /// Continue from a save.  `same_game` is an undo or redo within the game
    /// on screen, as opposed to loading a different one, which takes its
    /// statistics from `meta` (or counts as loaded from a file).
    Resume { save: SavedGame, same_game: bool, meta: Option<GameMeta> },
}

/// Let the AI answer the pending decision, if there is one.
fn step(mut table: Signal<Table>, session: Signal<Option<GameHandle>>) {
    if table.peek().pending.is_none() {
        return;
    }
    if let Some(game) = session.peek().as_ref() {
        game.reply(Reply::AskAi);
    }
    let mut t = table.write();
    t.note_decision(true);
    t.answered();
}

/// Add the game on `table` to the history (finished, or abandoned if it is
/// still going and the player has taken part in it).
fn record(table: &Table, mut history: Signal<Vec<GameRecord>>) {
    let worth_it = match table.status {
        Status::Finished => true,
        Status::Playing => table.meta.has_played(),
        _ => false,
    };
    if !worth_it || table.meta.id.is_empty() {
        return;
    }
    if let Some(game) = GameRecord::build(table, stats::now_secs()) {
        storage::record_game(&mut history.write(), game);
    }
}

#[component]
fn App() -> Element {
    let mut table = use_signal(Table::default);
    let mut session = use_signal(|| None::<GameHandle>);
    // Bumped for every new game, so late events from an old one are ignored.
    let mut generation = use_signal(|| 0u64);

    let mut auto = use_signal(|| false);
    let mut speed = use_signal(|| 1usize);

    let mut players = use_signal(|| 2u8);
    let mut expansion = use_signal(|| 0u8);
    let mut advanced = use_signal(|| true);

    let history = use_signal(storage::load_history);
    let mut show_stats = use_signal(|| false);

    // Engine events arrive here from a forwarding thread (see `begin`).
    let events = use_coroutine(move |mut rx: UnboundedReceiver<(u64, Event)>| async move {
        while let Some((game, event)) = rx.next().await {
            if game != *generation.peek() {
                continue;
            }
            let is_choice = matches!(event, Event::Choice(_));
            let is_end = matches!(event, Event::GameOver { .. });
            table.write().apply(event);

            // Keep the game in progress on disk, so it survives closing
            // the window; a finished game has nothing left to resume.
            if is_choice {
                let t = table.peek();
                if let Some(save) = t.current_save() {
                    storage::write_autosave(&save, &t.meta);
                }
            } else if is_end {
                storage::clear_autosave();
                record(&table.peek(), history);
            }

            if is_choice && *auto.peek() {
                let seq = table.peek().choice_seq;
                let delay = SPEEDS[*speed.peek()].1;
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    // Only if nothing else answered it (or restarted) meanwhile.
                    if *auto.peek() && *generation.peek() == game && table.peek().choice_seq == seq {
                        step(table, session);
                    }
                });
            }
        }
    });

    let mut begin = move |how: Begin| {
        // Leaving a game unfinished for another one gives it up.
        if !matches!(how, Begin::Resume { same_game: true, .. }) {
            record(&table.peek(), history);
        }
        if let Some(old) = session.write().take() {
            old.quit();
        }
        let game = *generation.peek() + 1;
        generation.set(game);

        let (started, fresh) = match how {
            Begin::New => {
                let config = GameConfig {
                    num_players: players(),
                    expansion: expansion(),
                    advanced: advanced() && players() == 2,
                    // The engine writes names into its log lines ("X discards
                    // ..."), so this has to read well in the third person.
                    human_name: "Player".to_string(),
                    ..GameConfig::default()
                };
                (start_game(config, default_data_dir()), Table::new_game())
            }
            Begin::Resume { save, same_game, meta } => {
                let mut fresh = table.peek().resuming(same_game);
                if !same_game {
                    // Show the loaded game's options in the top bar.
                    players.set(save.num_players);
                    expansion.set(save.expansion);
                    advanced.set(save.advanced);
                    fresh.meta = meta.unwrap_or_else(|| GameMeta::new(Source::Loaded));
                }
                (resume_game(save, default_data_dir()), fresh)
            }
        };

        match started {
            Ok(mut handle) => {
                table.set(fresh);
                let rx = handle.take_events().expect("fresh game has its events");
                let tx = events.tx();
                std::thread::spawn(move || {
                    for event in rx {
                        if tx.unbounded_send((game, event)).is_err() {
                            break;
                        }
                    }
                });
                session.set(Some(handle));
            }
            Err(err) => {
                table.set(Table { error: Some(err.to_string()), ..Table::default() });
            }
        }
    };

    // When the window opens, pick up the game that was in progress last
    // time, or deal a new one.  (After the first render, so the signal
    // writes do not happen while rendering.)
    use_hook(|| {
        spawn(async move {
            match storage::take_autosave() {
                Some((save, meta)) => begin(Begin::Resume { save, same_game: false, meta }),
                None => begin(Begin::New),
            }
        });
    });

    // Undo, redo and loading all hand the seat back to the player.
    let mut go_to = move |save: Option<SavedGame>, redo: bool| {
        if let Some(save) = save {
            auto.set(false);
            {
                let mut t = table.write();
                if redo {
                    t.meta.redos += 1;
                } else {
                    t.meta.undos += 1;
                }
            }
            begin(Begin::Resume { save, same_game: true, meta: None });
        }
    };

    let save_to_file = move |_| {
        let Some(save) = table.peek().current_save() else { return };
        spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Save game")
                .set_file_name("game.rftg")
                .save_file()
                .await;
            if let Some(file) = picked {
                if let Err(err) = std::fs::write(file.path(), save.to_text()) {
                    table.write().error = Some(format!("Could not save the game: {err}"));
                }
            }
        });
    };

    let load_from_file = move |_| {
        spawn(async move {
            let picked = rfd::AsyncFileDialog::new().set_title("Load game").pick_file().await;
            let Some(file) = picked else { return };
            let loaded = std::fs::read_to_string(file.path())
                .map_err(|err| err.to_string())
                .and_then(|text| SavedGame::from_text(&text));
            match loaded {
                Ok(save) => {
                    auto.set(false);
                    show_stats.set(false);
                    begin(Begin::Resume { save, same_game: false, meta: None });
                }
                Err(err) => table.write().error = Some(format!("Could not load that file: {err}")),
            }
        });
    };

    let controls = Controls {
        card: use_callback(move |index| table.write().toggle_card(index)),
        others: use_callback(move |index| table.write().select_others(index)),
        option: use_callback(move |option| table.write().toggle_option(option)),
        confirm: use_callback(move |()| {
            let answer = table.peek().answer();
            if let Ok(answer) = answer {
                if let Some(game) = session.peek().as_ref() {
                    game.reply(Reply::Answer(answer));
                }
                let mut t = table.write();
                t.note_decision(false);
                t.answered();
            }
        }),
        ai: use_callback(move |()| step(table, session)),
    };

    let t = table.read();
    let max_players = EXPANSIONS[expansion() as usize].max_players;
    let undo = t.undo_target();
    let redo = t.redo_target();
    let round = t.round_target();
    let can_save = t.current_save().is_some();

    rsx! {
        style { {CSS} }
        div { class: "app",
            header { class: "topbar",
                h1 { class: "brand", "Race for the Galaxy" }

                div { class: "controls",
                    button {
                        class: "btn",
                        disabled: undo.is_none(),
                        title: "Take back your last decision",
                        onclick: move |_| go_to(table.peek().undo_target(), false),
                        "Undo"
                    }
                    button {
                        class: "btn",
                        disabled: round.is_none(),
                        title: "Go back to choosing actions for this round",
                        onclick: move |_| go_to(table.peek().round_target(), false),
                        "Undo round"
                    }
                    button {
                        class: "btn",
                        disabled: redo.is_none(),
                        title: "Redo the decision you took back",
                        onclick: move |_| go_to(table.peek().redo_target(), true),
                        "Redo"
                    }

                    span { class: "divider" }

                    label { class: "toggle", title: "Let the AI answer all of your decisions",
                        input {
                            r#type: "checkbox",
                            checked: auto(),
                            onchange: move |e| {
                                auto.set(e.checked());
                                if e.checked() {
                                    step(table, session);
                                }
                            },
                        }
                        "Auto-play"
                    }
                    select {
                        class: "select",
                        "aria-label": "Auto-play speed",
                        onchange: move |e| speed.set(e.value().parse().unwrap_or(1)),
                        for (i, (name, _)) in SPEEDS.iter().enumerate() {
                            option { key: "{i}", value: "{i}", selected: i == speed(), "{name}" }
                        }
                    }

                    span { class: "divider" }

                    select {
                        class: "select",
                        "aria-label": "Expansion",
                        onchange: move |e| {
                            let level: u8 = e.value().parse().unwrap_or(0);
                            expansion.set(level);
                            let limit = EXPANSIONS[level as usize].max_players;
                            if players() > limit {
                                players.set(limit);
                            }
                        },
                        for (i, info) in EXPANSIONS.iter().enumerate() {
                            option { key: "{i}", value: "{i}", selected: i == expansion() as usize, "{info.name}" }
                        }
                    }
                    select {
                        class: "select",
                        "aria-label": "Number of players",
                        onchange: move |e| players.set(e.value().parse().unwrap_or(2)),
                        for n in 2..=max_players {
                            option { key: "{n}", value: "{n}", selected: n == players(), "{n} players" }
                        }
                    }
                    label {
                        class: if players() == 2 { "toggle" } else { "toggle disabled" },
                        title: "Two-player advanced game: two actions each round",
                        input {
                            r#type: "checkbox",
                            checked: advanced() && players() == 2,
                            disabled: players() != 2,
                            onchange: move |e| advanced.set(e.checked()),
                        }
                        "Advanced"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            show_stats.set(false);
                            begin(Begin::New);
                        },
                        "New game"
                    }

                    span { class: "divider" }

                    button { class: "btn", disabled: !can_save, onclick: save_to_file, "Save" }
                    button { class: "btn", onclick: load_from_file, "Load" }

                    span { class: "divider" }

                    button {
                        class: if show_stats() { "btn primary" } else { "btn" },
                        title: "Statistics over all the games you have played",
                        onclick: move |_| show_stats.toggle(),
                        if show_stats() { "Back to game" } else { "Stats" }
                    }
                }
            }

            if show_stats() {
                StatsView {
                    history,
                    open: move |text: String| match SavedGame::from_text(&text) {
                        Ok(save) => {
                            auto.set(false);
                            show_stats.set(false);
                            begin(Begin::Resume { save, same_game: false, meta: None });
                        }
                        Err(err) => table.write().error = Some(format!("Could not open that game: {err}")),
                    },
                }
            } else {
                Board { table, controls }
            }
        }
    }
}
