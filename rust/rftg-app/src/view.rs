//! Components that draw a [`Table`].  They only read state; everything that
//! talks to the engine lives in `main.rs`.

use dioxus::prelude::*;
use rftg_engine::{action_name, CardType, CardView, PlayerView, GOOD_NAMES};

use crate::images;
use crate::model::{describe_choice, LogLine, Status, Table};

/// Lines of log kept in the DOM.
const VISIBLE_LOG_LINES: usize = 400;

/// Most face-down cards drawn for an opponent's hand before just counting.
const MAX_HAND_BACKS: i32 = 12;

/// The card under the mouse, shown enlarged in the side panel.
#[derive(Clone, Copy)]
struct Hovered(Signal<Option<CardView>>);

fn card_summary(card: &CardView) -> String {
    let kind = match card.card_type {
        CardType::World if card.is_military() => "Military world",
        CardType::World => "World",
        CardType::Development => "Development",
        CardType::Other => "Card",
    };
    let mut out = format!("{} - {kind}, cost {}, {} VP", card.name, card.cost, card.vp);
    if card.good_type > 0 {
        let good = GOOD_NAMES.get(card.good_type as usize).copied().unwrap_or("?");
        out.push_str(&format!(
            ", {good}{}",
            if card.is_windfall() { " windfall" } else { " production" }
        ));
    }
    out
}

/// The whole table: every player's tableau, the human's hand, and the side
/// panel with the card preview, the pending decision and the game log.
#[component]
pub fn Board(table: ReadSignal<Table>) -> Element {
    let hovered = use_signal(|| None::<CardView>);
    use_context_provider(|| Hovered(hovered));

    let t = table.read();
    let eligible = t.eligible();

    let seats = t.state.as_ref().map(|state| {
        // Opponents in turn order after the human, then the human last so
        // their tableau sits right above their hand.
        let n = state.players.len();
        let order: Vec<usize> = (1..n).map(|i| (state.human + i) % n).collect();
        let show_prestige = state.expansion == 3;
        rsx! {
            for seat in order {
                PlayerPanel {
                    key: "{seat}",
                    player: state.players[seat].clone(),
                    is_you: false,
                    show_prestige,
                    eligible: eligible.clone(),
                }
            }
            PlayerPanel {
                player: state.players[state.human].clone(),
                is_you: true,
                show_prestige,
                eligible: eligible.clone(),
            }
            section { class: "hand",
                h2 { class: "hand-title",
                    "Your hand"
                    span { class: "count", "{state.hand.len()}" }
                }
                div { class: "cards hand-cards",
                    for card in state.hand.iter() {
                        Card {
                            key: "{card.index}",
                            card: card.clone(),
                            eligible: eligible.contains(&card.index),
                        }
                    }
                    if state.hand.is_empty() {
                        p { class: "empty", "No cards in hand" }
                    }
                }
            }
            if !state.extra.is_empty() {
                section { class: "hand",
                    h2 { class: "hand-title", "Also on offer" }
                    div { class: "cards hand-cards",
                        for card in state.extra.iter() {
                            Card {
                                key: "{card.index}",
                                card: card.clone(),
                                eligible: eligible.contains(&card.index),
                            }
                        }
                    }
                }
            }
        }
    });

    rsx! {
        div { class: "board",
            main { class: "seats",
                if let Some(seats) = seats {
                    {seats}
                } else {
                    p { class: "empty big", "No game in progress" }
                }
            }
            aside { class: "side",
                Preview { card: hovered() }
                Prompt { table }
                Log { lines: t.log.clone() }
            }
        }
    }
}

#[component]
fn PlayerPanel(
    player: PlayerView,
    is_you: bool,
    show_prestige: bool,
    eligible: Vec<i32>,
) -> Element {
    let backs = player.hand_size.clamp(0, MAX_HAND_BACKS);
    let back_url = images::url("cardback");
    let actions: Vec<String> = player
        .actions
        .iter()
        .filter(|&&a| a >= 0)
        .map(|&a| action_name(a))
        .collect();

    rsx! {
        section { class: if is_you { "seat you" } else { "seat" },
            header { class: "seat-head",
                h2 { class: "seat-name",
                    "{player.name}"
                    if is_you {
                        span { class: "tag", "you" }
                    }
                }
                div { class: "seat-stats",
                    for action in actions {
                        span { class: "chip action", "{action}" }
                    }
                    span { class: "chip", title: "Victory point chips",
                        b { "{player.vp_chips}" }
                        " VP"
                    }
                    if show_prestige {
                        span { class: "chip", title: "Prestige",
                            b { "{player.prestige}" }
                            " prestige"
                        }
                    }
                    span { class: "chip", title: "Cards in hand",
                        b { "{player.hand_size}" }
                        " in hand"
                    }
                    if !is_you {
                        span { class: "backs", "aria-hidden": "true",
                            for i in 0..backs {
                                img { key: "{i}", class: "back", src: "{back_url}", alt: "" }
                            }
                        }
                    }
                }
            }
            div { class: "cards tableau",
                for card in player.tableau.iter() {
                    Card {
                        key: "{card.index}",
                        card: card.clone(),
                        eligible: eligible.contains(&card.index),
                    }
                }
                if player.tableau.is_empty() {
                    p { class: "empty", "Nothing in play yet" }
                }
            }
        }
    }
}

#[component]
fn Card(card: CardView, eligible: bool) -> Element {
    let mut hovered = use_context::<Hovered>().0;
    let url = images::card_url(card.design);
    let summary = card_summary(&card);
    let goods = card.num_goods.clamp(0, 6);
    let good_class = format!("good g{}", card.good_type);
    let entered = card.clone();

    rsx! {
        div {
            class: if eligible { "card eligible" } else { "card" },
            title: "{summary}",
            onmouseenter: move |_| hovered.set(Some(entered.clone())),
            // Shown only if the card art is missing.
            span { class: "card-name", "{card.name}" }
            img {
                class: "card-art",
                src: "{url}",
                alt: "{card.name}",
                draggable: "false",
                "onerror": "this.style.display='none'",
            }
            if goods > 0 {
                div { class: "goods", title: "Goods on this world",
                    for i in 0..goods {
                        span { key: "{i}", class: "{good_class}" }
                    }
                }
            }
        }
    }
}

#[component]
fn Preview(card: Option<CardView>) -> Element {
    rsx! {
        section { class: "panel preview",
            if let Some(card) = card {
                img {
                    class: "preview-art",
                    src: images::card_url(card.design),
                    alt: "{card.name}",
                    "onerror": "this.style.visibility='hidden'",
                }
                p { class: "preview-caption", {card_summary(&card)} }
            } else {
                div { class: "preview-art placeholder",
                    img { src: images::url("cardback"), alt: "", "onerror": "this.style.display='none'" }
                }
                p { class: "preview-caption muted", "Hover a card to see it here" }
            }
        }
    }
}

/// What the game is waiting for right now.
#[component]
fn Prompt(table: ReadSignal<Table>) -> Element {
    let t = table.read();

    let body = match (&t.status, &t.pending) {
        (Status::Idle, _) => rsx! {
            p { class: "prompt-title", "No game yet" }
            p { class: "muted", "Pick the options above and press New game." }
        },
        (Status::Playing, Some(request)) => rsx! {
            p { class: "prompt-kicker", "Your decision" }
            p { class: "prompt-title", {describe_choice(request)} }
            p { class: "muted",
                "This build only watches the game. Press Step to let the AI answer for you, or turn on Auto-play."
            }
        },
        (Status::Playing, None) => rsx! {
            p { class: "prompt-kicker", "Working" }
            p { class: "prompt-title thinking", "The other players are deciding" }
        },
        (Status::Finished, _) => rsx! {
            p { class: "prompt-kicker", "Game over" }
            ol { class: "results",
                for result in ranked(&t.results) {
                    li { class: if result.winner { "winner" } else { "" },
                        span { "{result.name}" }
                        b { "{result.score}" }
                    }
                }
            }
        },
        (Status::Aborted, _) => rsx! {
            p { class: "prompt-title", "Game abandoned" }
        },
    };

    rsx! {
        section { class: "panel prompt",
            {body}
            if let Some(error) = &t.error {
                p { class: "error", role: "alert", "{error}" }
            }
        }
    }
}

fn ranked(results: &[rftg_engine::PlayerResult]) -> Vec<rftg_engine::PlayerResult> {
    let mut sorted = results.to_vec();
    sorted.sort_by_key(|r| (!r.winner, -r.score));
    sorted
}

#[component]
fn Log(lines: Vec<LogLine>) -> Element {
    let skip = lines.len().saturating_sub(VISIBLE_LOG_LINES);
    // Newest first in the DOM: the list is a reversed column, which keeps it
    // scrolled to the latest line without any scripting.
    let recent = lines.iter().enumerate().skip(skip).rev();

    rsx! {
        section { class: "panel log",
            h2 { class: "panel-title", "Game log" }
            div { class: "log-lines",
                for (i, line) in recent {
                    p {
                        key: "{i}",
                        class: log_class(line),
                        "{line.text}"
                    }
                }
            }
        }
    }
}

fn log_class(line: &LogLine) -> String {
    let mut class = String::from("line");
    if let Some(tag) = &line.tag {
        class.push_str(" t-");
        class.push_str(tag);
    }
    if line.private {
        class.push_str(" private");
    }
    class
}
