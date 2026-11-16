//! Saved games and undo: resuming from the save attached to a decision must
//! bring the engine back to exactly that decision.
//!
//! Only one game can run per process, so everything lives in one test.

use rftg_engine::{
    default_data_dir, resume_game, start_game, Answer, ChoiceKind, ChoiceRequest, Event,
    GameConfig, GameHandle, PlayerResult, Reply, SavedGame,
};

struct Outcome {
    /// Every decision the human was asked for, in order.
    requests: Vec<ChoiceRequest>,
    results: Vec<PlayerResult>,
    final_save: SavedGame,
}

/// Run a game to the end.  `decide` may answer a request itself; otherwise
/// the AI does.
fn finish(game: GameHandle, mut decide: impl FnMut(usize, &ChoiceRequest) -> Option<Answer>) -> Outcome {
    let mut requests = Vec::new();
    let mut end = None;

    for event in game.events().iter() {
        match event {
            Event::Choice(request) => {
                let reply = match decide(requests.len(), &request) {
                    Some(answer) => Reply::Answer(answer),
                    None => Reply::AskAi,
                };
                requests.push(*request);
                assert!(game.reply(reply));
            }
            Event::GameOver { results, save, .. } => end = Some((results, *save)),
            Event::Rejected { reason } => panic!("answer rejected: {reason}"),
            Event::Aborted => panic!("game aborted"),
            Event::Error(text) => panic!("engine error: {text}"),
            Event::Message { .. } | Event::State(_) => {}
        }
    }
    game.quit();

    let (results, final_save) = end.expect("game over event");
    Outcome { requests, results, final_save }
}

fn check(config: GameConfig) {
    let label = format!("{}p expansion {} seed {:?}", config.num_players, config.expansion, config.seed);
    let dir = default_data_dir;

    let original = finish(start_game(config.clone(), dir()).unwrap(), |_, _| None);
    let count = original.requests.len();
    assert!(count > 15, "{label}: only {count} decisions");

    // The save attached to a decision records the options and the seed.
    let first = &original.requests[0].save;
    assert_eq!(first.seed, config.seed.unwrap());
    assert_eq!(first.num_players, config.num_players);
    assert_eq!(first.logs.len(), config.num_players as usize);
    assert!(first.logs[0].is_empty());
    assert_eq!(first.advanced, config.advanced && config.num_players == 2);

    // Resuming from any decision asks that same decision again, with the
    // same table in front of the player, and the game then plays out the
    // same way.
    for k in [0, 1, count / 3, count / 2, count - 2, count - 1] {
        let save = original.requests[k].save.clone();
        assert_eq!(save.human_choices(), k, "{label}: decision {k}");

        let replayed = finish(resume_game(save, dir()).unwrap(), |_, _| None);
        assert_eq!(replayed.requests.len(), count - k, "{label}: resumed at {k}");
        assert_eq!(replayed.requests[0], original.requests[k], "{label}: resumed at {k}");
        assert_eq!(replayed.results, original.results, "{label}: resumed at {k}");
    }

    // The same through the text format used on disk.
    let k = count / 2;
    let text = original.requests[k].save.to_text();
    let loaded = SavedGame::from_text(&text).expect("parse save");
    assert_eq!(loaded, original.requests[k].save);
    let replayed = finish(resume_game(loaded, dir()).unwrap(), |_, _| None);
    assert_eq!(replayed.requests[0], original.requests[k]);

    // A finished game resumes straight to its result.
    let replayed = finish(resume_game(original.final_save.clone(), dir()).unwrap(), |_, _| None);
    assert!(replayed.requests.is_empty(), "{label}: finished game asked for a decision");
    assert_eq!(replayed.results, original.results);
    assert_eq!(replayed.final_save, original.final_save);

    // Undo and then play differently: go back to a decision where the
    // original game placed a card, and pass instead.  The other players'
    // recorded decisions from the old future must not be replayed.
    let placed = (0..count - 1).find(|&k| {
        let request = &original.requests[k];
        let next_log = &original.requests[k + 1].save.logs[0];
        let own_len = request.save.logs[0].len();
        // The entry this decision added: type, return value, ...
        request.kind == ChoiceKind::Place && next_log[own_len + 1] != -1
    });
    let k = placed.unwrap_or_else(|| panic!("{label}: the AI never placed a card"));
    let diverged = finish(
        resume_game(original.requests[k].save.clone(), dir()).unwrap(),
        |i, request| (i == 0).then(|| {
            assert_eq!(request, &original.requests[k]);
            Answer::rv(-1)
        }),
    );
    assert!(diverged.requests.len() > 1);
    assert_ne!(diverged.final_save, original.final_save, "{label}: passing changed nothing");
    assert_eq!(diverged.results.len(), config.num_players as usize);
}

#[test]
fn saved_games_resume_where_they_left_off() {
    // The default game: two players, advanced.
    let default = GameConfig { seed: Some(21), ..GameConfig::default() };
    assert!(default.advanced && default.num_players == 2);
    check(default);

    check(GameConfig { seed: Some(22), advanced: false, ..GameConfig::default() });
    check(GameConfig { seed: Some(23), num_players: 4, expansion: 2, ..GameConfig::default() });
    check(GameConfig { seed: Some(24), expansion: 3, ..GameConfig::default() });
}
