//! Tests that drive a real game through the model and render the board to
//! HTML, without opening a window.

use std::cell::RefCell;
use std::sync::Mutex;

use dioxus::prelude::*;
use rftg_engine::{default_data_dir, start_game, ChoiceKind, Event, GameConfig, Reply};

use crate::model::{describe_choice, Status, Table};
use crate::view::Board;

/// The engine runs one game per process, so these tests take turns.
static ENGINE: Mutex<()> = Mutex::new(());

thread_local! {
    static RENDERING: RefCell<Option<Table>> = const { RefCell::new(None) };
}

fn render(table: &Table) -> String {
    fn harness() -> Element {
        let table = use_signal(|| RENDERING.with(|t| t.borrow_mut().take().unwrap()));
        rsx! { Board { table } }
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
    assert!(html.contains("card eligible"));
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
