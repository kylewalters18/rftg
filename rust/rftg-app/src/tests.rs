//! Tests that drive a real game through the model and render the board to
//! HTML, without opening a window.

use std::cell::RefCell;
use std::sync::Mutex;

use dioxus::prelude::*;
use rftg_engine::{default_data_dir, start_game, ChoiceKind, Event, GameConfig, Reply};

use crate::model::{describe_choice, Status, Table};
use crate::view::{Board, Controls};

/// The engine runs one game per process, so these tests take turns.
static ENGINE: Mutex<()> = Mutex::new(());

thread_local! {
    static RENDERING: RefCell<Option<Table>> = const { RefCell::new(None) };
}

fn render(table: &Table) -> String {
    fn harness() -> Element {
        let table = use_signal(|| RENDERING.with(|t| t.borrow_mut().take().unwrap()));
        let controls = Controls {
            card: Callback::new(|_| {}),
            option: Callback::new(|_| {}),
            confirm: Callback::new(|_| {}),
            ai: Callback::new(|_| {}),
        };
        rsx! { Board { table, controls } }
    }
    RENDERING.with(|t| *t.borrow_mut() = Some(table.clone()));
    let mut dom = VirtualDom::new(harness);
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// Play a game with the AI answering everything, calling `inspect` with the
/// table each time a decision is pending.  Returns the final table.
fn play(config: GameConfig, mut inspect: impl FnMut(&Table)) -> Table {
    let _turn = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let game = start_game(config, default_data_dir()).expect("start game");
    let mut table = Table::new_game();

    for event in game.events().iter() {
        let is_choice = matches!(event, Event::Choice(_));
        table.apply(event);
        assert_eq!(table.error, None);
        if is_choice {
            inspect(&table);
            assert!(game.reply(Reply::AskAi));
            table.answered();
        }
    }
    game.quit();
    table
}

#[test]
fn model_follows_a_whole_game() {
    let mut choices = 0;
    let mut highlighted = 0;
    let config = GameConfig { seed: Some(3), ..GameConfig::default() };

    let table = play(config, |table| {
        let request = table.pending.as_ref().unwrap();
        let state = table.state.as_ref().unwrap();
        assert_eq!(table.status, Status::Playing);
        assert!(!describe_choice(request).is_empty());

        // Every highlighted card is one the board actually draws.
        for index in table.eligible() {
            assert!(state.card(index).is_some(), "{:?} highlights unseen card", request.kind);
            highlighted += 1;
        }
        choices += 1;
    });

    assert!(choices > 20 && highlighted > 20);
    assert_eq!(table.status, Status::Finished);
    assert!(table.pending.is_none());
    assert_eq!(table.results.len(), 2);
    assert!(table.log.iter().any(|l| l.text.contains("End of game")));
    assert!(table.log.iter().any(|l| l.private));
}

#[test]
fn board_renders_a_game_in_progress() {
    let mut rendered = None;
    let config = GameConfig {
        seed: Some(5),
        num_players: 3,
        human_name: "You".into(),
        ..GameConfig::default()
    };

    let last = play(config, |table| {
        let request = table.pending.as_ref().unwrap();
        let state = table.state.as_ref().unwrap();
        // Pick a moment with something on the table and in the hand.
        if rendered.is_none()
            && state.round >= 3
            && request.kind == ChoiceKind::Payment
            && !state.hand.is_empty()
        {
            rendered = Some((render(table), table.clone()));
        }
    });

    let (html, table) = rendered.expect("a payment choice after round 3");
    let state = table.state.as_ref().unwrap();

    for player in &state.players {
        assert!(html.contains(&player.name), "missing player {}", player.name);
        for card in &player.tableau {
            assert!(html.contains(&format!("card/{:03}", card.design)), "missing {}", card.name);
        }
    }
    for card in &state.hand {
        assert!(html.contains(&format!("card/{:03}", card.design)), "missing {}", card.name);
    }
    assert!(html.contains("rftg://localhost/cardback") || html.contains("rftg.localhost/cardback"));
    assert!(html.contains("Your decision"));
    assert!(html.contains("Choose how to pay for"));
    // The payment can be made by clicking: hand cards are selectable and
    // the prompt offers to confirm or hand over to the AI.
    assert!(html.contains("card eligible selectable"));
    assert!(html.contains("Pay nothing"));
    assert!(html.contains("Let the AI decide"));
    assert!(html.contains("from hand") || html.contains("Cards from hand alone"));
    assert!(html.contains("Game log"));
    assert_eq!(html.matches("<section class=\"seat").count(), 3);
    assert_eq!(html.matches("<section class=\"seat you\"").count(), 1);
    if let Ok(path) = std::env::var("RFTG_DUMP_HTML") {
        std::fs::write(path, &html).unwrap();
    }

    // And the finished game shows the scores.
    let html = render(&last);
    assert!(html.contains("Game over"));
    assert!(html.contains("class=\"winner\""));
}

#[test]
fn empty_board_renders() {
    let html = render(&Table::default());
    assert!(html.contains("No game in progress"));
    assert!(html.contains("No game yet"));
}

// ---------------------------------------------------------------------------
// Playing through the click model
// ---------------------------------------------------------------------------

/// What a scripted player did over one game.
#[derive(Default, Debug)]
struct BotReport {
    /// Decisions answered by "clicking", per kind.
    answered: std::collections::BTreeMap<String, usize>,
    /// Decisions handed to the AI.
    delegated: usize,
    /// Answers the engine refused: (kind, reason).
    rejected: Vec<(ChoiceKind, String)>,
    finished: bool,
}

/// Click through one pending decision the way a (not very clever) player
/// would.  Returns false if the bot has no legal-for-sure move to offer.
fn click_through(table: &mut Table, turn: usize) -> bool {
    use ChoiceKind::*;
    let request = table.pending.clone().unwrap();
    if !crate::model::is_interactive(&request) {
        return false;
    }
    let list = request.list.clone();

    match request.kind {
        Action => {
            let count = crate::model::options(&request).len();
            table.toggle_option(turn % count);
            if request.state.advanced {
                table.toggle_option((turn + 3) % count);
                // A third click replaces the oldest pick rather than adding one.
                table.toggle_option((turn + 5) % count);
                assert_eq!(table.draft.options.len(), 2);
            }
        }
        Start => {
            // Clicking a second world swaps the choice; it never selects two.
            for &world in &request.special {
                table.toggle_card(world);
            }
            for &card in list.iter().take(3) {
                table.toggle_card(card);
            }
            assert_eq!(table.draft.cards.len(), 3);
        }
        Discard => {
            // One click too many must not exceed the required count.
            for &card in &list {
                table.toggle_card(card);
            }
            assert_eq!(table.draft.cards.len(), request.args[0] as usize);
        }
        Place => {
            if !turn.is_multiple_of(3) {
                for &card in list.iter().take(2) {
                    table.toggle_card(card);
                }
                assert!(table.draft.cards.len() <= 1);
            }
        }
        Payment => {
            let Some(count) = request.min_hand_cards else { return false };
            for &card in list.iter().take(count) {
                table.toggle_card(card);
            }
        }
        Trade | Windfall | Keep => table.toggle_card(list[0]),
        Consume | Produce => table.toggle_option(turn % request.labels.len()),
        ConsumeHand | Ante => {}
        Good => {
            let mut distinct = list.clone();
            distinct.dedup();
            for &card in distinct.iter().take(request.args[0] as usize) {
                table.toggle_card(card);
            }
        }
        Lucky => table.toggle_option(turn % 7),
        _ => return false,
    }

    // Clicks on things that are not part of the decision do nothing.
    let before = table.draft.clone();
    table.toggle_card(-7);
    table.toggle_option(999);
    assert_eq!(table.draft, before);
    true
}

fn bot_game(config: GameConfig) -> BotReport {
    let _turn = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let game = start_game(config, default_data_dir()).expect("start game");
    let mut table = Table::new_game();
    let mut report = BotReport::default();
    let mut turn = 0;

    for event in game.events().iter() {
        let rejected = matches!(event, Event::Rejected { .. });
        let is_choice = matches!(event, Event::Choice(_));
        if let Event::Error(text) = &event {
            panic!("engine error: {text}");
        }
        table.apply(event);

        if rejected {
            // The decision is open again with the picks intact.
            let request = table.pending.as_ref().expect("rejected choice is pending again");
            report.rejected.push((request.kind, table.error.clone().unwrap_or_default()));
            assert!(game.reply(Reply::AskAi));
            table.answered();
            report.delegated += 1;
        } else if is_choice {
            turn += 1;
            let kind = table.pending.as_ref().unwrap().kind;
            let answer = if click_through(&mut table, turn) { table.answer().ok() } else { None };
            match answer {
                Some(answer) => {
                    *report.answered.entry(format!("{kind:?}")).or_default() += 1;
                    assert!(game.reply(Reply::Answer(answer)));
                }
                None => {
                    report.delegated += 1;
                    assert!(game.reply(Reply::AskAi));
                }
            }
            table.answered();
            assert!(table.pending.is_none());
        }
    }
    game.quit();

    report.finished = table.status == Status::Finished;
    report
}

#[test]
fn games_can_be_played_by_clicking() {
    use ChoiceKind::*;
    let mut totals = std::collections::BTreeMap::<String, usize>::new();
    let mut games = 0;

    let setups: [(u8, u8, bool); 6] =
        [(2, 0, false), (4, 0, false), (2, 0, true), (3, 1, false), (2, 2, true), (4, 4, false)];
    for (num_players, expansion, advanced) in setups {
        for seed in 1..=6 {
            let config = GameConfig {
                num_players,
                expansion,
                advanced,
                seed: Some(seed),
                ..GameConfig::default()
            };
            let report = bot_game(config);
            assert!(report.finished, "game did not finish: {report:?}");

            // Picking goods or hand cards blindly can be wrong; everything
            // else the bot does should always be accepted.
            for (kind, reason) in &report.rejected {
                assert!(
                    matches!(kind, Good | ConsumeHand),
                    "{kind:?} answer rejected ({reason}) in {num_players}p exp {expansion} seed {seed}"
                );
            }
            for (kind, count) in report.answered {
                *totals.entry(kind).or_default() += count;
            }
            games += 1;
        }
    }

    println!("{games} games, answered by clicking: {totals:?}");
    for kind in ["Action", "Discard", "Place", "Payment", "Trade", "Consume", "Good", "Windfall", "Start"] {
        assert!(totals.get(kind).copied().unwrap_or(0) > 0, "never answered a {kind} choice");
    }
}

#[test]
fn rejected_answer_reopens_the_decision() {
    let _turn = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let game = start_game(GameConfig { seed: Some(11), ..GameConfig::default() }, default_data_dir())
        .expect("start game");
    let mut table = Table::new_game();
    let next_choice = |table: &mut Table| loop {
        let event = game.events().recv().expect("engine hung up");
        let stop = matches!(event, Event::Choice(_) | Event::Rejected { .. });
        table.apply(event);
        if stop {
            break;
        }
    };

    // Opening discard: answer correctly.
    next_choice(&mut table);
    let request = table.pending.clone().unwrap();
    assert_eq!(request.kind, ChoiceKind::Discard);
    assert!(table.answer().is_err());
    table.toggle_card(request.list[0]);
    assert_eq!(table.answer().unwrap_err(), "Pick 1 more card to discard");
    table.toggle_card(request.list[1]);
    game.reply(Reply::Answer(table.answer().unwrap()));
    table.answered();

    // Action: send something illegal behind the model's back.
    next_choice(&mut table);
    assert_eq!(table.pending.as_ref().unwrap().kind, ChoiceKind::Action);
    table.toggle_option(2);
    let draft = table.draft.clone();
    game.reply(Reply::Answer(rftg_engine::Answer::list(vec![42, -1])));
    table.answered();
    assert!(table.pending.is_none());

    next_choice(&mut table);
    assert_eq!(table.pending.as_ref().unwrap().kind, ChoiceKind::Action);
    assert!(table.error.is_some());
    assert_eq!(table.draft, draft);

    // A click clears the error, and the real answer goes through.
    table.toggle_option(2);
    table.toggle_option(2);
    assert!(table.error.is_none());
    game.reply(Reply::Answer(table.answer().unwrap()));
    table.answered();
    next_choice(&mut table);
    assert!(table.error.is_none());
    assert_ne!(table.pending.as_ref().unwrap().kind, ChoiceKind::Action);

    game.quit();
}
