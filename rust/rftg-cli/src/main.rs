//! Play Race for the Galaxy against the AI in a terminal.
//!
//! This is mostly a test harness for the `rftg-engine` bridge: the engine
//! runs on its own thread and this (main) thread plays the part a GUI will
//! play later, turning `Event::Choice` requests into prompts.

use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use rftg_engine::{
    action_name, default_data_dir, start_game, Answer, CardType, CardView, ChoiceKind,
    ChoiceRequest, Event, GameConfig, Reply, Snapshot, ACTION_NAMES, GOOD_NAMES,
};

const USAGE: &str = "\
Usage: rftg-cli [options]

  -p, --players N     number of players, including you (default 2)
  -e, --expansion N   expansion level, 0 = base game (default 0)
      --basic         two-player game with one action per round
                      (the default is the two-player advanced game)
  -s, --seed N        fixed random seed
  -n, --name NAME     your name (default \"Human\")
      --auto          let the AI make all of your choices (bridge smoke test)
  -h, --help          show this help

At any prompt: 'a' lets the AI decide, 'q' quits.";

struct Options {
    config: GameConfig,
    auto: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut config = GameConfig::default();
    let mut auto = false;
    let mut args = std::env::args().skip(1);

    fn value<T: std::str::FromStr>(
        flag: &str,
        args: &mut impl Iterator<Item = String>,
    ) -> Result<T, String> {
        let raw = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        raw.parse().map_err(|_| format!("bad value for {flag}: {raw}"))
    }

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--players" => config.num_players = value(&arg, &mut args)?,
            "-e" | "--expansion" => config.expansion = value(&arg, &mut args)?,
            "--basic" => config.advanced = false,
            "-s" | "--seed" => config.seed = Some(value(&arg, &mut args)?),
            "-n" | "--name" => config.human_name = value(&arg, &mut args)?,
            "--auto" => auto = true,
            // Undocumented: cross-check the bridge's answer validation against the AI.
            "--self-check" => rftg_engine::set_self_check(true),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(Options { config, auto })
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(why) if why.is_empty() => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(why) => {
            eprintln!("{why}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let game = match start_game(options.config, default_data_dir()) {
        Ok(game) => game,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };

    let mut pending: Option<Box<ChoiceRequest>> = None;
    let mut failed = false;

    while let Ok(event) = game.events().recv() {
        match event {
            Event::Message { text, private, .. } => {
                print!("{}{text}", if private { "  (you) " } else { "  " });
            }
            Event::Choice(request) => {
                let reply = if options.auto {
                    println!("  [auto] AI answers {:?}", request.kind);
                    Reply::AskAi
                } else {
                    print_state(&request.state);
                    prompt(&request)
                };
                pending = Some(request);
                game.reply(reply);
            }
            Event::Rejected { reason } => {
                println!("Not allowed: {reason}");
                if let Some(request) = &pending {
                    game.reply(prompt(request));
                }
            }
            Event::GameOver { results, state, .. } => {
                print_state(&state);
                println!("\nFinal scores:");
                for r in &results {
                    println!(
                        "  {:<12} {:>3}{}",
                        r.name,
                        r.score,
                        if r.winner { "  <- winner" } else { "" }
                    );
                }
            }
            // The CLI prints the state when it prompts instead.
            Event::State(_) => {}
            Event::Aborted => println!("Game abandoned."),
            Event::Error(text) => {
                eprintln!("Engine error: {}", text.trim_end());
                failed = true;
            }
        }
    }

    game.quit();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

// ---------------------------------------------------------------------------
// Display
// ---------------------------------------------------------------------------

fn describe(card: &CardView) -> String {
    let mut out = card.name.clone();
    let kind = match card.card_type {
        CardType::World => "world",
        CardType::Development => "dev",
        CardType::Other => "card",
    };
    out.push_str(&format!(" [{kind} {}", card.cost));
    if card.is_military() {
        out.push_str(" military");
    }
    out.push_str(&format!(", {} VP", card.vp));
    if card.good_type > 0 {
        let good = GOOD_NAMES.get(card.good_type as usize).copied().unwrap_or("?");
        out.push_str(&format!(
            ", {good}{}",
            if card.is_windfall() { " windfall" } else { "" }
        ));
    }
    out.push(']');
    if card.num_goods > 0 {
        out.push_str(&format!(" +{} good", card.num_goods));
    }
    out
}

fn card_label(state: &Snapshot, index: i32) -> String {
    state
        .card(index)
        .map(describe)
        .unwrap_or_else(|| format!("card #{index}"))
}

fn card_name(state: &Snapshot, index: i32) -> String {
    state
        .card(index)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| format!("card #{index}"))
}

fn print_state(state: &Snapshot) {
    println!(
        "\n=== Round {} | VP pool {} | deck {} | discard {} ===",
        state.round, state.vp_pool, state.deck_size, state.discard_size
    );
    for (i, p) in state.players.iter().enumerate() {
        let actions: Vec<String> = p
            .actions
            .iter()
            .filter(|&&a| a >= 0)
            .map(|&a| action_name(a))
            .collect();
        println!(
            "{}{} - {} VP chips, {} in hand{}",
            p.name,
            if i == state.human { " (you)" } else { "" },
            p.vp_chips,
            p.hand_size,
            if actions.is_empty() {
                String::new()
            } else {
                format!(", action: {}", actions.join(" / "))
            }
        );
        for card in &p.tableau {
            println!("    {}", describe(card));
        }
    }
    println!("Your hand:");
    for card in &state.hand {
        println!("    {}", describe(card));
    }
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

enum Input {
    Numbers(Vec<usize>),
    Ai,
    Quit,
}

/// Read a line of space-separated option numbers (possibly none).
fn read_numbers(question: &str) -> Input {
    let stdin = io::stdin();
    loop {
        print!("{question} > ");
        let _ = io::stdout().flush();

        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => return Input::Quit,
            Ok(_) => {}
        }
        let line = line.trim();
        match line {
            "q" | "quit" => return Input::Quit,
            "a" | "ai" => return Input::Ai,
            _ => {}
        }
        let parsed: Result<Vec<usize>, _> = line
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::parse)
            .collect();
        match parsed {
            Ok(numbers) => return Input::Numbers(numbers),
            Err(_) => println!("Enter option numbers, 'a' for the AI's choice, or 'q' to quit."),
        }
    }
}

/// Pick any number of the given options (1-based on screen).
fn pick_many(question: &str, options: &[String]) -> Result<Vec<usize>, Reply> {
    for (i, option) in options.iter().enumerate() {
        println!("  {:>2}. {option}", i + 1);
    }
    loop {
        match read_numbers(question) {
            Input::Quit => return Err(Reply::Quit),
            Input::Ai => return Err(Reply::AskAi),
            Input::Numbers(numbers) => {
                if numbers.iter().all(|&n| (1..=options.len()).contains(&n)) {
                    return Ok(numbers.into_iter().map(|n| n - 1).collect());
                }
                println!("Choose numbers from 1 to {}.", options.len());
            }
        }
    }
}

/// Pick exactly one option, or `None` if `pass` is allowed and 0 is entered.
fn pick_one(question: &str, options: &[String], pass: Option<&str>) -> Result<Option<usize>, Reply> {
    if let Some(pass) = pass {
        println!("   0. {pass}");
    }
    loop {
        // Zero is not a valid index for `pick_many`, so read it by hand.
        for (i, option) in options.iter().enumerate() {
            println!("  {:>2}. {option}", i + 1);
        }
        match read_numbers(question) {
            Input::Quit => return Err(Reply::Quit),
            Input::Ai => return Err(Reply::AskAi),
            Input::Numbers(numbers) => match numbers.as_slice() {
                [0] if pass.is_some() => return Ok(None),
                [n] if (1..=options.len()).contains(n) => return Ok(Some(n - 1)),
                _ => println!("Choose one option."),
            },
        }
    }
}

fn power_label(state: &Snapshot, card: i32, power: i32) -> String {
    if card < 0 {
        "Phase bonus".to_string()
    } else {
        format!("{} (power {})", card_name(state, card), power + 1)
    }
}

fn prompt(req: &ChoiceRequest) -> Reply {
    println!();
    match build_answer(req) {
        Ok(answer) => Reply::Answer(answer),
        Err(reply) => reply,
    }
}

fn build_answer(req: &ChoiceRequest) -> Result<Answer, Reply> {
    let state = &req.state;
    let cards = |list: &[i32]| -> Vec<String> { list.iter().map(|&c| card_label(state, c)).collect() };
    let chosen = |list: &[i32], picks: Vec<usize>| -> Vec<i32> { picks.into_iter().map(|i| list[i]).collect() };

    match req.kind {
        ChoiceKind::Action => {
            // Actions 1..=9, minus the "second" Develop/Settle outside the advanced game.
            let actions: Vec<i32> = (1..ACTION_NAMES.len() as i32)
                .filter(|&a| state.advanced || (a != 4 && a != 6))
                .collect();
            let names: Vec<String> = actions.iter().map(|&a| action_name(a)).collect();
            if state.advanced {
                if req.args[0] != 0 {
                    println!("(letting the AI pick this action)");
                    return Err(Reply::AskAi);
                }
                let mut picks = chosen(&actions, pick_many("Choose two actions", &names)?);
                picks.sort_unstable();
                Ok(Answer::list(picks))
            } else {
                let pick = pick_one("Choose an action", &names, None)?.unwrap();
                Ok(Answer::list(vec![actions[pick], -1]))
            }
        }

        ChoiceKind::Start => {
            println!("Start worlds:");
            let world = pick_one("Choose your start world", &cards(&req.special), None)?.unwrap();
            println!("Hand:");
            let discards = pick_many("Choose two cards to discard", &cards(&req.list))?;
            Ok(Answer::list_special(
                chosen(&req.list, discards),
                vec![req.special[world]],
            ))
        }

        ChoiceKind::Discard => {
            let question = format!("Choose {} card(s) to discard", req.args[0]);
            let picks = pick_many(&question, &cards(&req.list))?;
            Ok(Answer::list(chosen(&req.list, picks)))
        }

        ChoiceKind::Place => {
            let verb = if req.args[0] == 2 { "develop" } else { "settle" };
            let question = format!("Choose a card to {verb}");
            let pick = pick_one(&question, &cards(&req.list), Some("Pass"))?;
            Ok(Answer::rv(pick.map_or(-1, |i| req.list[i])))
        }

        ChoiceKind::Payment => {
            println!("Paying for {}", card_label(state, req.args[0]));
            match req.min_hand_cards {
                Some(n) => println!("(costs {n} card(s) from hand before using any powers)"),
                None => println!("(cards from hand alone cannot pay for this)"),
            }
            let mut options = cards(&req.list);
            options.extend(
                req.special
                    .iter()
                    .map(|&c| format!("use power of {}", card_name(state, c))),
            );
            let picks = pick_many("Choose payment (empty for none)", &options)?;
            let (hand, powers): (Vec<usize>, Vec<usize>) =
                picks.into_iter().partition(|&i| i < req.list.len());
            Ok(Answer::list_special(
                chosen(&req.list, hand),
                powers.into_iter().map(|i| req.special[i - req.list.len()]).collect(),
            ))
        }

        ChoiceKind::Trade => {
            let pick = pick_one("Choose a good to trade", &cards(&req.list), None)?.unwrap();
            Ok(Answer::list(vec![req.list[pick]]))
        }

        ChoiceKind::Windfall => {
            let pick = pick_one("Choose a windfall world to produce on", &cards(&req.list), None)?.unwrap();
            Ok(Answer::list(vec![req.list[pick]]))
        }

        ChoiceKind::Consume | ChoiceKind::Produce => {
            let options = req.labels.clone();
            let optional = req.kind == ChoiceKind::Consume && req.args[0] != 0;
            let question = if req.kind == ChoiceKind::Consume {
                "Choose a consume power to use"
            } else {
                "Choose a produce power to use"
            };
            match pick_one(question, &options, optional.then_some("None (done)"))? {
                Some(i) => Ok(Answer::list_special(vec![req.list[i]], vec![req.special[i]])),
                None => Ok(Answer::default()),
            }
        }

        ChoiceKind::ConsumeHand => {
            let question = format!(
                "Choose cards to consume with {} (empty for none)",
                power_label(state, req.args[0], req.args[1])
            );
            let picks = pick_many(&question, &cards(&req.list))?;
            Ok(Answer::list(chosen(&req.list, picks)))
        }

        ChoiceKind::Good => {
            // A world holding several goods is listed once per good.
            let question = format!(
                "Choose {}-{} good(s) to consume with {}",
                req.args[0],
                req.args[1],
                power_label(state, req.special[0], req.special[1])
            );
            let picks = pick_many(&question, &cards(&req.list))?;
            Ok(Answer::list(chosen(&req.list, picks)))
        }

        ChoiceKind::Lucky => loop {
            match read_numbers("Choose a lucky number (1-7)") {
                Input::Quit => return Err(Reply::Quit),
                Input::Ai => return Err(Reply::AskAi),
                Input::Numbers(n) if n.len() == 1 => return Ok(Answer::rv(n[0] as i32)),
                Input::Numbers(_) => println!("Enter one number."),
            }
        },

        ChoiceKind::Ante => {
            let pick = pick_one("Choose a card to ante", &cards(&req.list), Some("No ante"))?;
            Ok(Answer::rv(pick.map_or(-1, |i| req.list[i])))
        }

        ChoiceKind::Keep => {
            let pick = pick_one("Choose a card to keep", &cards(&req.list), None)?.unwrap();
            Ok(Answer::rv(req.list[pick]))
        }

        other => {
            println!("({other:?} is not supported in the CLI yet; the AI decides)");
            Err(Reply::AskAi)
        }
    }
}
