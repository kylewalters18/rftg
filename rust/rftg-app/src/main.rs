//! Race for the Galaxy desktop app.
//!
//! Shows the game as the engine plays it and lets the player make their
//! decisions by clicking cards and options.  Decisions the UI cannot make
//! yet (mostly expansion-only ones) can be handed to the AI, as can the
//! whole seat (Auto-play).

mod images;
mod model;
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
    default_data_dir, start_game, Event, GameConfig, GameHandle, Reply, EXPANSIONS,
};

use images::ImageBundle;
use model::{Status, Table};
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

/// Let the AI answer the pending decision, if there is one.
fn step(mut table: Signal<Table>, session: Signal<Option<GameHandle>>) {
    if table.peek().pending.is_none() {
        return;
    }
    if let Some(game) = session.peek().as_ref() {
        game.reply(Reply::AskAi);
    }
    table.write().answered();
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
    let mut advanced = use_signal(|| false);

    // Engine events arrive here from a forwarding thread (see `new_game`).
    let events = use_coroutine(move |mut rx: UnboundedReceiver<(u64, Event)>| async move {
        while let Some((game, event)) = rx.next().await {
            if game != *generation.peek() {
                continue;
            }
            let is_choice = matches!(event, Event::Choice(_));
            table.write().apply(event);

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

    let mut new_game = move || {
        if let Some(old) = session.write().take() {
            old.quit();
        }
        let game = *generation.peek() + 1;
        generation.set(game);

        let config = GameConfig {
            num_players: players(),
            expansion: expansion(),
            advanced: advanced() && players() == 2,
            human_name: "You".to_string(),
            ..GameConfig::default()
        };

        match start_game(config, default_data_dir()) {
            Ok(mut handle) => {
                table.set(Table::new_game());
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

    // Deal a game as soon as the window opens (after the first render, so
    // the signal writes do not happen while rendering).
    use_hook(|| {
        spawn(async move { new_game() });
    });

    let controls = Controls {
        card: use_callback(move |index| table.write().toggle_card(index)),
        option: use_callback(move |option| table.write().toggle_option(option)),
        confirm: use_callback(move |()| {
            let answer = table.peek().answer();
            if let Ok(answer) = answer {
                if let Some(game) = session.peek().as_ref() {
                    game.reply(Reply::Answer(answer));
                }
                table.write().answered();
            }
        }),
        ai: use_callback(move |()| step(table, session)),
    };

    let t = table.read();
    let max_players = EXPANSIONS[expansion() as usize].max_players;
    let playing = t.status == Status::Playing;

    rsx! {
        style { {CSS} }
        div { class: "app",
            header { class: "topbar",
                h1 { class: "brand", "Race for the Galaxy" }

                if let Some(state) = &t.state {
                    div { class: "stats",
                        span { class: "stat", "Round " b { "{state.round}" } }
                        span { class: "stat", b { "{state.vp_pool}" } " VP left" }
                        span { class: "stat", b { "{state.deck_size}" } " in deck" }
                        span { class: "stat", b { "{state.discard_size}" } " discarded" }
                    }
                }

                div { class: "controls",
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
                        onclick: move |_| new_game(),
                        if playing { "Restart" } else { "New game" }
                    }
                }
            }

            Board { table, controls }
        }
    }
}
