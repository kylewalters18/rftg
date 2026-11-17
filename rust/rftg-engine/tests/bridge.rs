//! End-to-end tests of the engine thread bridge.
//!
//! Only one game can run per process, so everything lives in one test.

use rftg_engine::{
    default_data_dir, set_self_check, start_game, Answer, ChoiceKind, Event, GameConfig, Reply,
    StartError,
};

fn config(seed: u32) -> GameConfig {
    GameConfig { seed: Some(seed), advanced: false, ..GameConfig::default() }
}

#[test]
fn games_run_through_the_bridge() {
    set_self_check(true);

    // --- A full game: we answer the simple choices, the AI the rest. -------
    let game = start_game(config(7), default_data_dir()).expect("start game");

    // A second game cannot start while the first is running.
    assert!(matches!(
        start_game(config(8), default_data_dir()),
        Err(StartError::Busy)
    ));

    let mut answered = 0;
    let mut delegated = 0;
    let mut messages = 0;
    let mut states = 0;
    let mut results = None;

    for event in game.events().iter() {
        match event {
            Event::Message { .. } => messages += 1,
            Event::State(state) => {
                assert_eq!(state.players.len(), 2);
                states += 1;
            }
            Event::Choice(req) => {
                let me = &req.state.players[req.state.human];
                assert_eq!(me.name, "Human");
                assert_eq!(me.hand_size as usize, req.state.hand.len());

                let reply = match req.kind {
                    ChoiceKind::Discard => {
                        let count = req.args[0] as usize;
                        for card in &req.list {
                            assert!(req.state.card(*card).is_some(), "discard option not visible");
                        }
                        answered += 1;
                        Reply::Answer(Answer::list(req.list[..count].to_vec()))
                    }
                    // Always pass on placing a card.
                    ChoiceKind::Place => {
                        answered += 1;
                        Reply::Answer(Answer::rv(-1))
                    }
                    _ => {
                        delegated += 1;
                        Reply::AskAi
                    }
                };
                assert!(game.reply(reply));
            }
            Event::Rejected { reason } => panic!("legal answer rejected: {reason}"),
            Event::GameOver { results: r, .. } => results = Some(r),
            Event::Aborted => panic!("game aborted"),
            Event::Error(text) => panic!("engine error: {text}"),
        }
    }
    game.quit();

    let results = results.expect("game over event");
    assert_eq!(results.len(), 2);
    assert!(results.iter().any(|r| r.winner));
    assert!(answered > 0 && delegated > 0 && messages > 0 && states > 0);

    // --- A second game in the same process: rejection, then quitting. ------
    // Without promo worlds the game opens with the discard, not a start world choice.
    let game = start_game(GameConfig { promo: false, ..config(9) }, default_data_dir())
        .expect("start second game");

    let request = loop {
        match game.events().recv().expect("engine hung up") {
            Event::Choice(req) => break req,
            Event::Error(text) => panic!("engine error: {text}"),
            _ => {}
        }
    };
    // The base game opens by discarding two of six cards.
    assert_eq!(request.kind, ChoiceKind::Discard);
    assert_eq!(request.args[0], 2);
    assert_eq!(request.list.len(), 6);

    // Too few cards, a card that was not offered, and a duplicate.
    for bad in [
        vec![request.list[0]],
        vec![request.list[0], -5],
        vec![request.list[0], request.list[0]],
    ] {
        game.reply(Reply::Answer(Answer::list(bad)));
        match game.events().recv().expect("engine hung up") {
            Event::Rejected { .. } => {}
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    // The choice is still pending and a legal answer moves the game along.
    game.reply(Reply::Answer(Answer::list(request.list[..2].to_vec())));
    let next = loop {
        match game.events().recv().expect("engine hung up") {
            Event::Choice(req) => break req,
            Event::Rejected { reason } => panic!("legal answer rejected: {reason}"),
            Event::Error(text) => panic!("engine error: {text}"),
            _ => {}
        }
    };
    assert_eq!(next.kind, ChoiceKind::Action);
    assert_eq!(next.state.hand.len(), 4);

    // An illegal action is refused as well.
    game.reply(Reply::Answer(Answer::list(vec![4, -1])));
    assert!(matches!(game.events().recv(), Ok(Event::Rejected { .. })));

    game.reply(Reply::Quit);
    let mut aborted = false;
    for event in game.events().iter() {
        aborted |= matches!(event, Event::Aborted);
    }
    assert!(aborted);
    game.quit();

    // --- And the engine is free again afterwards. -------------------------
    start_game(config(10), default_data_dir())
        .expect("start third game")
        .quit();
}
