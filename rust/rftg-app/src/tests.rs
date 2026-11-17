//! Tests that drive a real game through the model and render the board to
//! HTML, without opening a window.

use std::cell::RefCell;
use std::sync::Mutex;

use dioxus::prelude::*;
use rftg_engine::{
    default_data_dir, resume_game, start_game, ChoiceKind, ChoiceRequest, Event, GameConfig,
    GameHandle, Reply, SavedGame,
};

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
            others: Callback::new(|_| {}),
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
        human_name: "Player".into(),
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
    assert!(html.contains("Choose how to pay for"));
    // The payment can be made by clicking: hand cards are selectable and
    // the prompt offers to confirm or hand over to the AI.
    assert!(html.contains("card eligible selectable"));
    assert!(html.contains("Pay nothing"));
    assert!(html.contains("from hand") || html.contains("Cards from hand alone"));
    assert!(html.contains("aria-label=\"Game log\""));
    // One tableau per player, the player's own (blue) last, then the
    // action bar and the hand, in that order.
    assert_eq!(html.matches("<section class=\"seat ").count(), 3);
    let you = html.rfind("<section class=\"seat tint-0\"").expect("own seat");
    let bar = html.find("<section class=\"actionbar").expect("action bar");
    let hand = html.find("<section class=\"hand\"").expect("hand");
    assert!(html.find("<section class=\"seat tint-1\"").unwrap() < you && you < bar && bar < hand);
    // Status bars and the side column.
    assert_eq!(html.matches("title=\"VP chips / total score so far\"").count(), 3);
    assert!(html.contains("class=\"counters\"") && html.contains("class=\"phases\""));
    assert!(html.contains("class=\"btn primary done\""));
    if let Ok(path) = std::env::var("RFTG_DUMP_HTML") {
        std::fs::write(path, &html).unwrap();
    }

    // And the finished game shows the scores.
    let html = render(&last);
    assert!(html.contains("Game over"));
    assert!(html.contains("class=\"result winner\""));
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
        // Picks as many cards as there are turns mod 3; the app decides
        // whether that is allowed.
        ConsumeHand => {
            for &card in list.iter().take(turn % 3) {
                table.toggle_card(card);
            }
        }
        Ante => {}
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

            // The app only lets an answer through when the engine will
            // accept it, so nothing is ever rejected.
            for (kind, reason) in &report.rejected {
                panic!("{kind:?} answer rejected ({reason}) in {num_players}p exp {expansion} seed {seed}");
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
fn new_games_include_promo_start_worlds() {
    // Promo worlds are always in, so everyone chooses a start world even in
    // the base game; the six promo worlds must come up and play without a rejected answer.
    for (expansion, seed) in [(0, 1), (0, 2), (1, 3), (4, 4)] {
        let config = GameConfig { expansion, seed: Some(seed), ..GameConfig::default() };
        let report = bot_game(config);
        assert!(report.finished, "promo game did not finish: {report:?}");
        assert!(report.rejected.is_empty(), "answers rejected: {:?}", report.rejected);
        assert!(report.answered.get("Start").copied().unwrap_or(0) > 0, "no start world choice offered");
        assert!(GameConfig::default().promo);
    }
}

#[test]
fn rejected_answer_reopens_the_decision() {
    let _turn = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    // Without promo worlds the opening discard is the first decision.
    let config = GameConfig { seed: Some(11), advanced: false, promo: false, ..GameConfig::default() };
    let game = start_game(config, default_data_dir()).expect("start game");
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

// ---------------------------------------------------------------------------
// Undo, redo, saving
// ---------------------------------------------------------------------------

/// A game and the table following it, driven the way `main.rs` drives them.
struct Live {
    game: Option<GameHandle>,
    table: Table,
}

impl Live {
    fn start(config: GameConfig) -> Live {
        let game = start_game(config, default_data_dir()).expect("start game");
        let mut live = Live { game: Some(game), table: Table::new_game() };
        live.settle();
        live
    }

    /// Apply events until the engine wants a decision or the game ends.
    fn settle(&mut self) {
        let game = self.game.as_ref().unwrap();
        while self.table.pending.is_none() && self.table.status == Status::Playing {
            let event = game.events().recv().expect("engine hung up");
            if let Event::Error(text) = &event {
                panic!("engine error: {text}");
            }
            self.table.apply(event);
        }
    }

    fn pending(&self) -> ChoiceRequest {
        self.table.pending.clone().expect("a pending decision")
    }

    fn reply(&mut self, reply: Reply) {
        assert!(self.game.as_ref().unwrap().reply(reply));
        self.table.answered();
    }

    fn ai(&mut self) {
        self.reply(Reply::AskAi);
        self.settle();
    }

    /// What the Undo, Redo and Load buttons do.
    fn go_to(&mut self, save: Option<SavedGame>, same_game: bool) {
        let save = save.expect("somewhere to go");
        self.game.take().unwrap().quit();
        self.table = self.table.resuming(same_game);
        assert!(self.table.rewinding);
        self.game = Some(resume_game(save, default_data_dir()).expect("resume game"));
        self.settle();
        assert!(!self.table.rewinding);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(game) = self.game.take() {
            game.quit();
        }
    }
}

#[test]
fn undo_redo_and_saving() {
    let _turn = ENGINE.lock().unwrap_or_else(|e| e.into_inner());

    // The default game is the two-player advanced game.
    let config = GameConfig { seed: Some(31), ..GameConfig::default() };
    assert!(config.advanced && config.num_players == 2);
    let mut live = Live::start(config);

    // Nothing to take back at the first decision.
    assert!(live.table.undo_target().is_none());
    assert!(live.table.redo_target().is_none());
    assert!(live.table.round_target().is_none());
    assert_eq!(live.table.current_save().unwrap().human_choices(), 0);

    // Play a few decisions, remembering each.
    let mut asked = vec![live.pending()];
    for _ in 0..7 {
        live.ai();
        asked.push(live.pending());
    }
    assert!(asked[1].state.advanced);
    assert!(live.table.redo_target().is_none());

    // Undo goes back one decision at a time, and Redo forward again.
    live.go_to(live.table.undo_target(), true);
    assert_eq!(live.pending(), asked[6]);
    live.go_to(live.table.undo_target(), true);
    assert_eq!(live.pending(), asked[5]);
    live.go_to(live.table.redo_target(), true);
    assert_eq!(live.pending(), asked[6]);
    live.go_to(live.table.redo_target(), true);
    assert_eq!(live.pending(), asked[7]);
    assert!(live.table.redo_target().is_none());

    // Making the same decision again after an undo keeps Redo available.
    live.go_to(live.table.undo_target(), true);
    live.go_to(live.table.undo_target(), true);
    assert_eq!(live.pending(), asked[5]);
    live.ai();
    assert_eq!(live.pending(), asked[6]);
    assert_eq!(live.table.redo_target().unwrap(), asked[7].save);

    // Undo round returns to the last choice of actions.
    let last_action = asked[..6].iter().rposition(|r| r.kind == ChoiceKind::Action).unwrap();
    live.go_to(live.table.round_target(), true);
    assert_eq!(live.pending(), asked[last_action]);

    // Choosing different actions there starts a new line of play: the old
    // future is gone, and the earlier past is still there.
    let options = crate::model::options(&live.pending());
    let original = &asked[last_action + 1].save.logs[0];
    let own = asked[last_action].save.logs[0].len();
    let before = [original[own + 3], original[own + 4]];
    let fresh: Vec<usize> = (0..options.len())
        .filter(|&i| ![3, 5].contains(&i) && !before.contains(&(i as i32 + 1)))
        .take(2)
        .collect();
    for &i in &fresh {
        live.table.toggle_option(i);
    }
    let answer = live.table.answer().expect("two actions picked");
    assert_ne!(answer.list, before);
    live.reply(Reply::Answer(answer));

    // While the others are still deciding, Undo takes that answer back.
    assert_eq!(live.table.undo_target().unwrap(), asked[last_action].save);
    live.settle();
    assert!(live.table.error.is_none());
    assert_ne!(live.pending(), asked[last_action + 1]);
    assert!(live.table.redo_target().is_none());
    live.go_to(live.table.undo_target(), true);
    assert_eq!(live.pending(), asked[last_action]);
    live.go_to(live.table.redo_target(), true);

    // Saving and loading through the file format lands on the same decision.
    let here = live.pending();
    let text = live.table.current_save().unwrap().to_text();
    live.ai();
    live.go_to(Some(SavedGame::from_text(&text).unwrap()), false);
    assert_eq!(live.pending(), here);
    // A loaded game starts its own history.
    assert!(live.table.undo_target().is_none());

    // Play it out; the last decision can still be taken back afterwards.
    let mut last = live.pending();
    while live.table.status == Status::Playing {
        last = live.pending();
        live.ai();
    }
    assert_eq!(live.table.status, Status::Finished);
    assert_eq!(live.table.current_save(), live.table.final_save);
    assert_eq!(live.table.undo_target().unwrap(), last.save);
    live.go_to(live.table.undo_target(), true);
    assert_eq!(live.pending(), last);
    assert_eq!(live.table.status, Status::Playing);
}

#[test]
fn autosave_round_trip() {
    let path = std::env::temp_dir().join(format!("rftg-autosave-test-{}", std::process::id()));
    std::env::set_var("RFTG_AUTOSAVE", path.join("nested").join("autosave.rftg"));

    assert!(crate::storage::take_autosave().is_none());

    let save = SavedGame {
        seed: 5,
        num_players: 2,
        expansion: 0,
        advanced: true,
        goals_disabled: false,
        takeovers_disabled: false,
        promo: false,
        human_name: "Player".into(),
        logs: vec![vec![2, 0, 2, 1, 2, 0], vec![]],
    };
    let mut meta = crate::stats::GameMeta::new(crate::stats::Source::New);
    meta.undos = 3;
    crate::storage::write_autosave(&save, &meta);
    assert_eq!(crate::storage::take_autosave(), Some((save.clone(), Some(meta.clone()))));
    // Taking it removes it, until the next decision writes it again.
    assert!(crate::storage::take_autosave().is_none());

    crate::storage::write_autosave(&save, &meta);
    crate::storage::clear_autosave();
    assert!(crate::storage::take_autosave().is_none());

    // A damaged file is ignored (and removed) rather than loaded.
    std::fs::write(path.join("nested").join("autosave.rftg"), "RFTG Save\ngarbage").unwrap();
    assert!(crate::storage::take_autosave().is_none());

    std::env::remove_var("RFTG_AUTOSAVE");
    let _ = std::fs::remove_dir_all(path);
}

/// Not a test of anything: with `RFTG_DUMP_DIR` set, writes the board at a
/// few interesting moments as HTML fragments, for looking at the layout in
/// a browser.
#[test]
fn dump_boards_for_inspection() {
    let Ok(dir) = std::env::var("RFTG_DUMP_DIR") else { return };
    type Wanted = Box<dyn Fn(&ChoiceRequest) -> bool>;
    let mut wanted: Vec<(&str, Wanted)> = vec![
        ("action", Box::new(|r| r.kind == ChoiceKind::Action && r.state.round >= 2)),
        ("payment", Box::new(|r| r.kind == ChoiceKind::Payment && r.state.round >= 4)),
        ("consume", Box::new(|r| r.kind == ChoiceKind::Consume && r.labels.len() >= 3)),
        ("discard", Box::new(|r| r.kind == ChoiceKind::Discard && r.state.round >= 3)),

        ("late", Box::new(|r| r.kind == ChoiceKind::Action && r.state.players.iter().any(|p| p.tableau.len() >= 10))),
    ];
    let config = GameConfig { seed: Some(8), human_name: "Player".into(), ..GameConfig::default() };
    let last = play(config, |table| {
        let request = table.pending.as_ref().unwrap();
        if let Some(i) = wanted.iter().position(|(_, want)| want(request)) {
            let (name, _) = wanted.remove(i);
            let mut shown = table.clone();
            // Show some picks, as if part-way through deciding.
            for &card in request.list.iter().take(2) {
                shown.toggle_card(card);
            }
            shown.toggle_option(2);
            std::fs::write(format!("{dir}/{name}.html"), render(&shown)).unwrap();
        }
    });
    std::fs::write(format!("{dir}/over.html"), render(&last)).unwrap();

    // Exploring: keep looking until the player discards from a big draw
    // while holding other cards.
    let mut found = false;
    for seed in 1..40 {
        if found {
            break;
        }
        let config = GameConfig { seed: Some(seed), human_name: "Player".into(), ..GameConfig::default() };
        play(config, |table| {
            let request = table.pending.as_ref().unwrap();
            if !found
                && request.kind == ChoiceKind::Discard
                && request.list.len() >= 5
                && request.state.hand.len() >= request.list.len() + 3
            {
                found = true;
                let mut shown = table.clone();
                for &card in request.list.iter().take(3) {
                    shown.toggle_card(card);
                }
                std::fs::write(format!("{dir}/explore.html"), render(&shown)).unwrap();
            }
        });
    }

    let four = GameConfig { seed: Some(9), num_players: 4, expansion: 1, human_name: "Player".into(), ..GameConfig::default() };
    let mut done = false;
    play(four, |table| {
        let request = table.pending.as_ref().unwrap();
        if !done && request.state.round >= 5 && request.kind == ChoiceKind::Action {
            done = true;
            std::fs::write(format!("{dir}/four.html"), render(table)).unwrap();
        }
    });
}

/// A whole game ends up as a complete record: every round with everyone's
/// actions, final tableaus, and scores that add up.
#[test]
fn finished_game_is_recorded() {
    use crate::stats::{GameRecord, Outcome, Summary};

    let mut table = play(GameConfig { seed: Some(11), ..GameConfig::default() }, |_| {});
    assert_eq!(table.status, Status::Finished);
    // As main.rs counts them.
    table.meta.ai_decisions = 1;

    let record = GameRecord::build(&table, 1_700_000_000).expect("record");
    assert_ne!(record.outcome, Outcome::Abandoned);
    assert_eq!(record.players.len(), 2);
    assert_eq!(record.players.iter().filter(|p| p.is_you).count(), 1);
    assert_eq!(record.players.iter().filter(|p| p.winner).count(), 1);
    assert_eq!(record.round_log.len() as i32, record.rounds);
    for round in &record.round_log {
        for p in &round.players {
            assert_eq!(p.actions.len(), 2, "advanced game: two actions in round {}", round.round);
        }
    }
    for (seat, p) in record.players.iter().enumerate() {
        assert_eq!(p.score, p.vp_chips + p.card_vp + p.bonus_vp + p.prestige);
        assert!(p.start_world.is_some());
        assert!(!p.tableau.is_empty());
        // The last round ends with the final score.
        assert_eq!(record.round_log.last().unwrap().players[seat].score, p.score);
    }
    // The save replays the whole game.
    let save = SavedGame::from_text(&record.save).expect("save parses");
    assert_eq!(Some(save), table.final_save);

    let summary = Summary::compute(std::slice::from_ref(&record));
    assert_eq!(summary.games, 1);
    assert!(!summary.actions.is_empty());

    // The history file: recording the same game again does not add it twice.
    let path = std::env::temp_dir().join(format!("rftg-history-test-{}.jsonl", std::process::id()));
    std::env::set_var("RFTG_HISTORY", &path);
    let mut history = Vec::new();
    assert!(crate::storage::record_game(&mut history, record.clone()));
    assert!(!crate::storage::record_game(&mut history, record.clone()));
    let mut abandoned = record.clone();
    abandoned.outcome = Outcome::Abandoned;
    assert!(!crate::storage::record_game(&mut history, abandoned));
    assert_eq!(crate::storage::load_history(), vec![record.clone()]);

    // And the statistics screen renders it.
    let html = render_stats(history);
    assert!(html.contains("Score by game"), "{html}");
    assert!(html.contains(&record.players[0].start_world.clone().unwrap()));

    std::env::remove_var("RFTG_HISTORY");
    let _ = std::fs::remove_file(path);
}

fn render_stats(history: Vec<crate::stats::GameRecord>) -> String {
    thread_local! {
        static HISTORY: RefCell<Vec<crate::stats::GameRecord>> = const { RefCell::new(Vec::new()) };
    }
    fn harness() -> Element {
        let history = use_signal(|| HISTORY.with(|h| h.take()));
        rsx! {
            crate::stats_view::StatsView {
                history,
                open: Callback::new(|_| {}),
            }
        }
    }
    HISTORY.with(|h| *h.borrow_mut() = history);
    let mut dom = VirtualDom::new(harness);
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// Not a test of anything: with `RFTG_DUMP_DIR` set, plays a few games and
/// writes the statistics screen as HTML, for looking at it in a browser.
#[test]
fn dump_stats_for_inspection() {
    let Ok(dir) = std::env::var("RFTG_DUMP_DIR") else { return };
    let records: Vec<_> = (1..=6)
        .map(|seed| {
            let table = play(GameConfig { seed: Some(seed), ..GameConfig::default() }, |_| {});
            let mut record = crate::stats::GameRecord::build(&table, 1_763_000_000 + seed as u64 * 90_000).unwrap();
            record.id = format!("g{seed}");
            record
        })
        .collect();
    let html = render_stats(records);
    let css = include_str!("../assets/style.css");
    std::fs::write(
        std::path::Path::new(&dir).join("stats.html"),
        format!("<html><head><meta charset=utf-8><style>{css} body{{overflow:auto}}</style></head><body><div class=app style='height:auto'>{html}</div></body></html>"),
    )
    .unwrap();
}
