//! Components that draw a [`Table`].  They only read state; everything that
//! talks to the engine lives in `main.rs`.
//!
//! The arrangement follows the original GTK client: on the left the card
//! preview, the deck counters, the round's phases and the game log; on the
//! right each player's tableau with a status bar under it, then the action
//! bar where decisions are made, and the player's hand along the bottom.

use dioxus::prelude::*;
use rftg_engine::{action_name, CardType, CardView, ChoiceKind, PlayerView, Snapshot, GOOD_NAMES};

use crate::images;
use crate::model::{
    confirm_label, describe_choice, hint, is_interactive, offered_actions, options,
    selectable_cards, LogLine, Status, Table,
};

/// Lines of log kept in the DOM.
const VISIBLE_LOG_LINES: usize = 400;

/// The card under the mouse, shown enlarged in the side panel.
#[derive(Clone, Copy)]
struct Hovered(Signal<Option<CardView>>);

/// What the board asks its owner to do in response to clicks.
#[derive(Clone, Copy, PartialEq)]
pub struct Controls {
    /// A selectable card was clicked (deck index).
    pub card: Callback<i32>,
    /// A selectable card was right-clicked: pick all the others.
    pub others: Callback<i32>,
    /// One of the listed options was clicked.
    pub option: Callback<usize>,
    /// Submit the current picks.
    pub confirm: Callback<()>,
    /// Let the AI make the pending decision.
    pub ai: Callback<()>,
}

/// How a card takes part in the pending decision.
#[derive(Clone, Copy, PartialEq, Default)]
struct Marks {
    eligible: bool,
    selectable: bool,
    selected: bool,
    /// Picking this card means throwing it away (shown crossed out).
    discard: bool,
    /// A card decision is open and this card is not part of it.
    dimmed: bool,
}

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

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

/// The small symbols of the game, redrawn as vector art so they sit well
/// on a dark background.
#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    /// An `ACT_*` action (1..=9).
    Action(i32),
    /// No action chosen (yet).
    NoAction,
    Hand,
    Vp,
    Military,
    Prestige,
    Deck,
    Discard,
    /// Phase markers that differ from the action icons.
    Explore,
    Consume,
}

#[component]
fn Icon(glyph: Glyph) -> Element {
    let art = match glyph {
        Glyph::Action(1) | Glyph::Action(2) | Glyph::Explore => {
            let label = match glyph {
                Glyph::Action(1) => "+5",
                Glyph::Action(2) => "+1",
                _ => "",
            };
            rsx! {
                ellipse { cx: "20", cy: "20", rx: "18.5", ry: "12.5", fill: "none", stroke: "currentColor", stroke_width: "2.4" }
                circle { cx: "20", cy: "20", r: "10", fill: "currentColor", fill_opacity: "0.14", stroke: "currentColor", stroke_width: "1.2" }
                text { x: "20", y: "24.4", text_anchor: "middle", font_size: "12.5", font_weight: "800", fill: "currentColor", "{label}" }
            }
        }
        Glyph::Action(3) | Glyph::Action(4) => rsx! {
            polygon { points: "20,4 31,20 20,36 9,20", fill: "#f3d9a6", stroke: "#8a6a2c", stroke_width: "1.6", stroke_linejoin: "round" }
        },
        Glyph::Action(5) | Glyph::Action(6) => rsx! {
            circle { cx: "20", cy: "20", r: "13", fill: "#eef1f8", stroke: "#2b3350", stroke_width: "3" }
            path { d: "M20 7 A13 13 0 0 1 20 33", fill: "none", stroke: "#ff5a5a", stroke_width: "3.4", stroke_linecap: "round" }
        },
        Glyph::Action(7) => rsx! {
            text { x: "20", y: "29.5", text_anchor: "middle", font_size: "27", font_weight: "600", fill: "currentColor", "$" }
        },
        Glyph::Action(8) => rsx! {
            text { x: "20", y: "27.5", text_anchor: "middle", font_size: "20", font_weight: "700", fill: "currentColor", "×2" }
        },
        Glyph::Consume => rsx! {
            path { d: "M5 11 H25 V5 L37 20 L25 35 V29 H5 Z", fill: "currentColor", fill_opacity: "0.18", stroke: "currentColor", stroke_width: "1.8", stroke_linejoin: "round" }
            text { x: "17", y: "25", text_anchor: "middle", font_size: "13", font_weight: "800", fill: "currentColor", "IV" }
        },
        Glyph::Action(_) => rsx! {
            rect { x: "10", y: "6", width: "10", height: "14", fill: "#4fc3f7" }
            rect { x: "20", y: "6", width: "10", height: "14", fill: "#c98a4b" }
            rect { x: "10", y: "20", width: "10", height: "14", fill: "#6ccf70" }
            rect { x: "20", y: "20", width: "10", height: "14", fill: "#f4d84a" }
            rect { x: "10", y: "6", width: "20", height: "28", rx: "2.5", fill: "none", stroke: "#10131f", stroke_width: "1.8" }
        },
        Glyph::NoAction => rsx! {
            path { d: "M11 11 L29 29 M29 11 L11 29", stroke: "currentColor", stroke_width: "3.2", stroke_linecap: "round", stroke_opacity: "0.45" }
        },
        Glyph::Hand => rsx! {
            rect { x: "8", y: "9", width: "15", height: "22", rx: "2.5", fill: "currentColor", fill_opacity: "0.25", stroke: "currentColor", stroke_width: "1.6", transform: "rotate(-14 15 20)" }
            rect { x: "17", y: "9", width: "15", height: "22", rx: "2.5", fill: "currentColor", fill_opacity: "0.4", stroke: "currentColor", stroke_width: "1.6", transform: "rotate(10 25 20)" }
        },
        Glyph::Vp => rsx! {
            polygon { points: "20,4 34,12 34,28 20,36 6,28 6,12", fill: "currentColor", fill_opacity: "0.2", stroke: "currentColor", stroke_width: "2", stroke_linejoin: "round" }
        },
        Glyph::Military => rsx! {
            circle { cx: "20", cy: "20", r: "13", fill: "#ff5a5a", fill_opacity: "0.16", stroke: "#ff5a5a", stroke_width: "3" }
        },
        Glyph::Prestige => rsx! {
            polygon { points: "20,4 24.5,14.5 36,15.5 27.3,23 30,34.5 20,28.3 10,34.5 12.7,23 4,15.5 15.5,14.5", fill: "#c9a0ff", fill_opacity: "0.35", stroke: "#c9a0ff", stroke_width: "1.8", stroke_linejoin: "round" }
        },
        Glyph::Deck => rsx! {
            rect { x: "9", y: "6", width: "18", height: "25", rx: "2.5", fill: "currentColor", fill_opacity: "0.15", stroke: "currentColor", stroke_width: "1.5" }
            rect { x: "13", y: "9", width: "18", height: "25", rx: "2.5", fill: "currentColor", fill_opacity: "0.3", stroke: "currentColor", stroke_width: "1.5" }
        },
        Glyph::Discard => rsx! {
            rect { x: "11", y: "8", width: "17", height: "24", rx: "2.5", fill: "currentColor", fill_opacity: "0.15", stroke: "currentColor", stroke_width: "1.5", transform: "rotate(-18 20 20)" }
            rect { x: "12", y: "8", width: "17", height: "24", rx: "2.5", fill: "currentColor", fill_opacity: "0.3", stroke: "currentColor", stroke_width: "1.5", transform: "rotate(12 20 20)" }
        },
    };

    rsx! {
        svg { class: "icon", view_box: "0 0 40 40", "aria-hidden": "true", {art} }
    }
}

// ---------------------------------------------------------------------------
// Board
// ---------------------------------------------------------------------------

/// The whole table.
#[component]
pub fn Board(table: ReadSignal<Table>, controls: Controls) -> Element {
    let hovered = use_signal(|| None::<CardView>);
    use_context_provider(|| Hovered(hovered));
    use_context_provider(|| controls);

    let t = table.read();
    let eligible = t.eligible();
    let selectable = t.pending.as_ref().map(selectable_cards).unwrap_or_default();
    let discarding = |index: i32| match &t.pending {
        Some(r) => match r.kind {
            ChoiceKind::Discard | ChoiceKind::ConsumeHand => true,
            ChoiceKind::Start | ChoiceKind::Payment => r.list.contains(&index),
            _ => false,
        },
        None => false,
    };
    let marks = |index: i32| Marks {
        eligible: eligible.contains(&index),
        selectable: selectable.contains(&index),
        selected: t.draft.cards.contains(&index),
        discard: discarding(index),
        dimmed: false,
    };
    // In the hand, cards a decision does not involve are dimmed.  They stay
    // where they are: the hand is never rearranged.
    let hand_marks = |index: i32| Marks {
        dimmed: !selectable.is_empty() && !selectable.contains(&index),
        ..marks(index)
    };
    let choosing_start = t.pending.as_ref().is_some_and(|r| r.kind == ChoiceKind::Start);

    let seats = t.state.as_ref().map(|state| {
        // Opponents in turn order after the human, then the human last so
        // their tableau sits right above the action bar and their hand.
        let n = state.players.len();
        let order: Vec<usize> = (1..=n).map(|i| (state.human + i) % n).collect();
        let hand_count = state.hand.len() + state.extra.len();
        let separators = !state.extra.is_empty() as usize;
        rsx! {
            for (slot, seat) in order.into_iter().enumerate() {
                Seat {
                    key: "{seat}",
                    player: state.players[seat].clone(),
                    is_you: seat == state.human,
                    // The human is always blue; the others take the rest.
                    tint: if seat == state.human { 0 } else { slot + 1 },
                    show_prestige: state.expansion == 3,
                    show_actions: state.current_phase >= 0,
                    marks: state.players[seat].tableau.iter().map(|c| marks(c.index)).collect::<Vec<_>>(),
                }
            }
            ActionBar { table }
            section { class: "hand", "aria-label": "Your hand",
                // Full-height cards that overlap when they do not fit.
                div { class: "fit overlap", style: "--n: {hand_count.max(1)}; --seps: {separators}",
                    for card in state.hand.iter() {
                        Card { key: "{card.index}", card: card.clone(), marks: hand_marks(card.index) }
                    }
                    if !state.extra.is_empty() {
                        span { class: "hand-split",
                            if choosing_start { "Start worlds" } else { "On offer" }
                        }
                    }
                    for card in state.extra.iter() {
                        Card { key: "{card.index}", card: card.clone(), marks: marks(card.index) }
                    }
                    if hand_count == 0 {
                        p { class: "empty", "No cards in hand" }
                    }
                }
            }
        }
    });

    rsx! {
        div { class: "board",
            aside { class: "side",
                Preview { card: hovered() }
                if let Some(state) = &t.state {
                    Counters { state: state.clone() }
                    Phases { state: state.clone() }
                }
                Log { lines: t.log.clone() }
            }
            main { class: "play",
                if let Some(seats) = seats {
                    {seats}
                } else {
                    p { class: "empty big",
                        if t.rewinding { "Loading the game" } else { "No game in progress" }
                    }
                    ActionBar { table }
                }
            }
        }
    }
}

/// One player's tableau with the status bar under it.
#[component]
fn Seat(
    player: PlayerView,
    is_you: bool,
    tint: usize,
    show_prestige: bool,
    /// Whether this round's actions have been revealed.
    show_actions: bool,
    /// Decision marks for each tableau card, in tableau order.
    marks: Vec<Marks>,
) -> Element {
    let actions: Vec<i32> = player.actions.iter().copied().filter(|&a| a >= 0).collect();
    // As in the original client: six columns spanning the full width, and
    // the height shared by at least two rows, which overlap as needed.
    let rows = player.tableau.len().div_ceil(TABLEAU_COLUMNS).max(2);
    let military = if player.military >= 0 {
        format!("+{}", player.military)
    } else {
        player.military.to_string()
    };

    rsx! {
        section { class: "seat tint-{tint % 6}",
            div { class: "tableau",
                div { class: "fit rows", style: "--rows: {rows}; --cols: {TABLEAU_COLUMNS}",
                    for (i, card) in player.tableau.iter().enumerate() {
                        Card {
                            key: "{card.index}",
                            card: card.clone(),
                            marks: marks.get(i).copied().unwrap_or_default(),
                            slot: (i % TABLEAU_COLUMNS, i / TABLEAU_COLUMNS),
                        }
                    }
                }
            }
            footer { class: "status",
                span { class: "who",
                    "{player.name}"
                    if is_you {
                        span { class: "tag", "you" }
                    }
                }
                span { class: "status-items",
                    if show_actions && !actions.is_empty() {
                        for (i, action) in actions.into_iter().enumerate() {
                            span { key: "{i}", class: "stat picked", title: action_name(action),
                                Icon { glyph: Glyph::Action(action & 0x7f) }
                            }
                        }
                    } else {
                        span { class: "stat", title: "No action chosen yet", Icon { glyph: Glyph::NoAction } }
                    }
                    span { class: "stat", title: "Cards in hand",
                        Icon { glyph: Glyph::Hand }
                        b { "{player.hand_size}" }
                    }
                    span { class: "stat", title: "VP chips / total score so far",
                        Icon { glyph: Glyph::Vp }
                        b { "{player.vp_chips}" }
                        span { class: "of", "/ {player.total_vp}" }
                    }
                    span { class: "stat", title: "Military",
                        Icon { glyph: Glyph::Military }
                        b { "{military}" }
                    }
                    if show_prestige {
                        span { class: "stat", title: "Prestige",
                            Icon { glyph: Glyph::Prestige }
                            b { "{player.prestige}" }
                        }
                    }
                }
            }
        }
    }
}

/// Columns of a tableau.
const TABLEAU_COLUMNS: usize = 6;

/// `slot` is a (column, row) place in a tableau grid.
#[component]
fn Card(card: CardView, marks: Marks, slot: Option<(usize, usize)>) -> Element {
    let mut hovered = use_context::<Hovered>().0;
    let controls = use_context::<Controls>();
    let url = images::card_url(card.design);
    let summary = card_summary(&card);
    let goods = card.num_goods.clamp(0, 6);
    let back_url = images::url("cardback");
    let entered = card.clone();
    let index = card.index;

    let mut class = String::from("card");
    for (on, name) in [
        (marks.eligible, " eligible"),
        (marks.selectable, " selectable"),
        (marks.selected, " selected"),
        (marks.selected && marks.discard, " discard"),
        (marks.dimmed, " dimmed"),
    ] {
        if on {
            class.push_str(name);
        }
    }

    rsx! {
        div {
            class: "{class}",
            style: slot.map(|(col, row)| format!("--col: {col}; --row: {row}; --odd: {}", row % 2)),
            title: "{summary}",
            role: if marks.selectable { "button" },
            tabindex: if marks.selectable { "0" },
            "aria-pressed": if marks.selectable { "{marks.selected}" },
            onmouseenter: move |_| hovered.set(Some(entered.clone())),
            onclick: move |_| {
                if marks.selectable {
                    controls.card.call(index);
                }
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                if marks.selectable {
                    controls.others.call(index);
                }
            },
            onkeydown: move |e| {
                if marks.selectable && matches!(e.key(), Key::Enter) {
                    controls.card.call(index);
                }
            },
            // Shown only if the card art is missing.
            span { class: "card-name", "{card.name}" }
            img {
                class: "card-art",
                src: "{url}",
                alt: "{card.name}",
                draggable: "false",
                "onerror": "this.style.display='none'",
            }
            // A good is a face-down card lying on its world, as on the table.
            for i in 0..goods {
                img {
                    key: "{i}",
                    class: "good-card",
                    style: "--i: {i}",
                    src: "{back_url}",
                    alt: if i == 0 { "Good" } else { "" },
                    draggable: "false",
                    "onerror": "this.style.display='none'",
                }
            }
            if marks.selected && marks.discard {
                svg { class: "cross", view_box: "0 0 100 140", preserve_aspect_ratio: "none", "aria-hidden": "true",
                    path { d: "M12 14 L88 126 M88 14 L12 126" }
                }
            } else if marks.selected {
                span { class: "check", "aria-hidden": "true", "✓" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Action bar
// ---------------------------------------------------------------------------

/// Where decisions are made: what is being asked, the options, and Done.
#[component]
fn ActionBar(table: ReadSignal<Table>) -> Element {
    let mut hovered = use_context::<Hovered>().0;
    let controls = use_context::<Controls>();
    let t = table.read();

    let (prompt, note, middle, buttons) = match (&t.status, &t.pending) {
        (Status::Idle, _) => (
            "No game yet".to_string(),
            Some("Press New game to deal one.".to_string()),
            rsx! {},
            rsx! {},
        ),
        (Status::Playing, Some(request)) if is_interactive(request) => {
            let answer = t.answer();
            let state = &request.state;
            let actions = (request.kind == ChoiceKind::Action).then(|| offered_actions(request));
            let is_power = matches!(request.kind, ChoiceKind::Consume | ChoiceKind::Produce);
            let picked = t.draft.options.first().copied();
            let power_cards: Vec<Option<rftg_engine::CardView>> = options(request)
                .iter()
                .map(|o| o.card.and_then(|c| state.card(c)).cloned())
                .collect();
            let none_label = if request.kind == ChoiceKind::Consume && request.args[0] != 0 {
                "Stop consuming"
            } else {
                "Choose a power…"
            };
            let middle = if is_power {
                rsx! {
                    // A dropdown keeps the bar the same size however many
                    // powers there are and however long their names.
                    select {
                        class: "select power-select",
                        "aria-label": "Power to use",
                        onchange: move |e| {
                            match e.value().parse::<usize>() {
                                Ok(i) => {
                                    if picked != Some(i) {
                                        controls.option.call(i);
                                    }
                                    if let Some(Some(card)) = power_cards.get(i) {
                                        hovered.set(Some(card.clone()));
                                    }
                                }
                                // Back to nothing picked.
                                Err(_) => {
                                    if let Some(i) = picked {
                                        controls.option.call(i);
                                    }
                                }
                            }
                        },
                        option { value: "", selected: picked.is_none(), "{none_label}" }
                        for (i, option) in options(request).into_iter().enumerate() {
                            option { key: "{i}", value: "{i}", selected: picked == Some(i), "{option.label}" }
                        }
                    }
                }
            } else {
                rsx! {
                for (i, option) in options(request).into_iter().enumerate() {
                    button {
                        key: "{i}",
                        class: match (&actions, t.draft.options.contains(&i)) {
                            (Some(_), true) => "option tile selected",
                            (Some(_), false) => "option tile",
                            (None, true) => "option selected",
                            (None, false) => "option",
                        },
                        title: "{option.label}",
                        "aria-label": "{option.label}",
                        "aria-pressed": "{t.draft.options.contains(&i)}",
                        onmouseenter: {
                            let card = option.card.and_then(|c| state.card(c)).cloned();
                            move |_| {
                                if let Some(card) = &card {
                                    hovered.set(Some(card.clone()));
                                }
                            }
                        },
                        onclick: move |_| controls.option.call(i),
                        if let Some(actions) = &actions {
                            Icon { glyph: Glyph::Action(actions[i]) }
                            span { class: "tile-label", {short_action(actions[i])} }
                        } else {
                            "{option.label}"
                        }
                    }
                }
                }
            };
            let buttons = rsx! {
                button {
                    class: "btn primary done",
                    disabled: answer.is_err(),
                    onclick: move |_| controls.confirm.call(()),
                    {confirm_label(request, &t.draft)}
                }
            };
            // Before anything is picked, the hint says more than what is missing.
            let untouched = t.draft.cards.is_empty() && t.draft.options.is_empty();
            let note = match answer.err() {
                Some(missing) if untouched => hint(request).or(Some(missing)),
                missing => missing.or_else(|| hint(request)),
            };
            (describe_choice(request), note, middle, buttons)
        }
        (Status::Playing, Some(request)) => (
            describe_choice(request),
            Some("This kind of decision cannot be made here yet.".to_string()),
            rsx! {},
            rsx! {
                button {
                    class: "btn primary done",
                    onclick: move |_| controls.ai.call(()),
                    "Let the AI decide"
                }
            },
        ),
        (Status::Playing, None) if t.rewinding => {
            ("Replaying the game to that point".to_string(), None, rsx! {}, rsx! {})
        }
        (Status::Playing, None) => {
            ("The other players are deciding".to_string(), None, rsx! {}, rsx! {})
        }
        (Status::Finished, _) => (
            "Game over".to_string(),
            None,
            rsx! {
                for result in ranked(&t.results) {
                    span { class: if result.winner { "result winner" } else { "result" },
                        "{result.name}"
                        b { "{result.score}" }
                    }
                }
            },
            rsx! {},
        ),
        (Status::Aborted, _) => ("Game abandoned".to_string(), None, rsx! {}, rsx! {}),
    };

    let waiting = t.status == Status::Playing && t.pending.is_none();
    let is_actions = t.pending.as_ref().is_some_and(|r| r.kind == ChoiceKind::Action && is_interactive(r));

    rsx! {
        section { class: if waiting { "actionbar waiting" } else { "actionbar" },
            div { class: "ask",
                p { class: "ask-title", "{prompt}" }
                if let Some(error) = &t.error {
                    p { class: "ask-note error", role: "alert", "{error}" }
                } else if let Some(note) = note {
                    p { class: "ask-note", "{note}" }
                }
            }
            div { class: if is_actions { "choices tiles" } else { "choices" }, {middle} }
            div { class: "ask-buttons", {buttons} }
        }
    }
}

/// Caption under an action button.
fn short_action(action: i32) -> &'static str {
    match action {
        1 | 2 => "Explore",
        3 | 4 => "Develop",
        5 | 6 => "Settle",
        7 => "Trade",
        8 => "Consume",
        9 => "Produce",
        _ => "",
    }
}

fn ranked(results: &[rftg_engine::PlayerResult]) -> Vec<rftg_engine::PlayerResult> {
    let mut sorted = results.to_vec();
    sorted.sort_by_key(|r| (!r.winner, -r.score));
    sorted
}

// ---------------------------------------------------------------------------
// Side column
// ---------------------------------------------------------------------------

#[component]
fn Preview(card: Option<CardView>) -> Element {
    rsx! {
        section { class: "preview",
            if let Some(card) = card {
                img {
                    class: "preview-art",
                    src: images::card_url(card.design),
                    alt: "{card.name}",
                    title: card_summary(&card),
                    "onerror": "this.style.visibility='hidden'",
                }
            } else {
                img {
                    class: "preview-art idle",
                    src: images::url("cardback"),
                    alt: "",
                    "onerror": "this.style.visibility='hidden'",
                }
            }
        }
    }
}

/// Deck, discard pile and VP pool.
#[component]
fn Counters(state: Snapshot) -> Element {
    rsx! {
        section { class: "counters",
            span { class: "counter", title: "Cards left in the deck",
                Icon { glyph: Glyph::Deck }
                b { "{state.deck_size}" }
                span { "Deck" }
            }
            span { class: "counter", title: "Cards in the discard pile",
                Icon { glyph: Glyph::Discard }
                b { "{state.discard_size}" }
                span { "Discard" }
            }
            span { class: "counter", title: "VP chips left; the game ends when they run out",
                Icon { glyph: Glyph::Vp }
                // The engine lets the pool go negative on the last round.
                b { "{state.vp_pool.max(0)}" }
                span { "Pool" }
            }
        }
    }
}

/// The phases of a round, lit up when someone chose them this round.
#[component]
fn Phases(state: Snapshot) -> Element {
    // (ACT_* entry, glyph, name).  Second Develop/Settle only exist in the
    // advanced game.
    let all: [(i32, Glyph, &str); 7] = [
        (1, Glyph::Explore, "Explore"),
        (3, Glyph::Action(3), "Develop"),
        (4, Glyph::Action(4), "Second Develop"),
        (5, Glyph::Action(5), "Settle"),
        (6, Glyph::Action(6), "Second Settle"),
        (7, Glyph::Consume, "Consume"),
        (9, Glyph::Action(9), "Produce"),
    ];
    // The engine reports both Explore actions as 1 and both Consume ones as 7.
    let current = match state.current_phase {
        2 => 1,
        8 => 7,
        other => other,
    };
    let revealed = state.current_phase >= 0;

    rsx! {
        section { class: "phases", "aria-label": "Phases this round",
            span { class: "round", "Round " b { "{state.round.max(1)}" } }
            for (act, glyph, name) in all {
                if state.advanced || (act != 4 && act != 6) {
                    span {
                        key: "{act}",
                        class: match (revealed && state.phases.get(act as usize).copied().unwrap_or(false), act == current) {
                            (_, true) => "phase on now",
                            (true, false) => "phase on",
                            (false, false) => "phase",
                        },
                        title: "{name}",
                        Icon { glyph }
                    }
                }
            }
        }
    }
}

#[component]
fn Log(lines: Vec<LogLine>) -> Element {
    let skip = lines.len().saturating_sub(VISIBLE_LOG_LINES);
    // Newest first in the DOM: the list is a reversed column, which keeps it
    // scrolled to the latest line without any scripting.
    let recent = lines.iter().enumerate().skip(skip).rev();

    rsx! {
        section { class: "log", "aria-label": "Game log",
            div { class: "log-lines",
                for (i, line) in recent {
                    p { key: "{i}", class: log_class(line), "{line.text}" }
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
