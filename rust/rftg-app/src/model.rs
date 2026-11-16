//! What the window shows, as plain data built up from engine events.
//!
//! Nothing here depends on Dioxus, so it can be tested on its own.

use rftg_engine::{ChoiceKind, ChoiceRequest, Event, PlayerResult, Snapshot};

/// Keep the log from growing without bound over many games.
const MAX_LOG_LINES: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub text: String,
    /// `FORMAT_*` tag from the engine (`"em"`, `"phase"`, `"draw"`, ...).
    pub tag: Option<String>,
    /// Only the human player can see this line.
    pub private: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// No game has been started yet.
    Idle,
    Playing,
    Finished,
    Aborted,
}

/// Everything the table view renders.
#[derive(Clone, Debug)]
pub struct Table {
    pub status: Status,
    /// Latest known game state.
    pub state: Option<Snapshot>,
    /// The decision the engine is waiting on, if any.
    pub pending: Option<ChoiceRequest>,
    /// Counts choices, so a delayed action can tell if "its" choice is still
    /// the pending one.
    pub choice_seq: u64,
    pub log: Vec<LogLine>,
    pub results: Vec<PlayerResult>,
    /// Most recent engine error.
    pub error: Option<String>,
}

impl Default for Table {
    fn default() -> Self {
        Table {
            status: Status::Idle,
            state: None,
            pending: None,
            choice_seq: 0,
            log: Vec::new(),
            results: Vec::new(),
            error: None,
        }
    }
}

impl Table {
    /// A table waiting for the first events of a new game.
    pub fn new_game() -> Self {
        Table { status: Status::Playing, ..Table::default() }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Message { text, tag, private } => {
                let text = text.trim_end().to_string();
                if !text.is_empty() {
                    self.log.push(LogLine { text, tag, private });
                    if self.log.len() > MAX_LOG_LINES {
                        self.log.drain(..self.log.len() - MAX_LOG_LINES);
                    }
                }
            }
            Event::State(state) => self.state = Some(*state),
            Event::Choice(request) => {
                self.state = Some(request.state.clone());
                self.pending = Some(*request);
                self.choice_seq += 1;
            }
            Event::Rejected { reason } => self.error = Some(reason),
            Event::GameOver { results, state } => {
                self.state = Some(*state);
                self.pending = None;
                self.results = results;
                self.status = Status::Finished;
            }
            Event::Aborted => {
                self.pending = None;
                self.status = Status::Aborted;
            }
            Event::Error(text) => self.error = Some(text.trim_end().to_string()),
        }
    }

    /// The pending choice has been answered; the engine is running again.
    pub fn answered(&mut self) {
        self.pending = None;
    }

    /// Deck indices of the cards the pending choice is about.
    pub fn eligible(&self) -> Vec<i32> {
        self.pending.as_ref().map(eligible_cards).unwrap_or_default()
    }
}

/// Cards a choice lets the player pick from (or pick powers of).
pub fn eligible_cards(req: &ChoiceRequest) -> Vec<i32> {
    use ChoiceKind::*;
    match req.kind {
        Action | Lucky | SearchType | SearchKeep | OortKind | Unknown(_) => Vec::new(),
        // `special` holds power indices (or a power location), not cards.
        Consume | Produce | Settle | Good => req.list.iter().copied().filter(|&c| c >= 0).collect(),
        _ => req.list.iter().chain(&req.special).copied().collect(),
    }
}

/// One-line description of what a choice asks for.
pub fn describe_choice(req: &ChoiceRequest) -> String {
    use ChoiceKind::*;
    let name = |index: i32| -> String {
        req.state
            .card(index)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "a card".to_string())
    };
    let power = |card: i32| -> String {
        if card < 0 { "the phase bonus".to_string() } else { name(card) }
    };
    let plural = |n: i32| if n == 1 { "" } else { "s" };

    match req.kind {
        Action if req.state.advanced && req.args[0] == 0 => "Choose two actions".to_string(),
        Action => "Choose an action".to_string(),
        Start => "Choose a start world and two cards to discard".to_string(),
        Discard => format!("Choose {} card{} to discard", req.args[0], plural(req.args[0])),
        Save => "Choose a card to save for later".to_string(),
        DiscardPrestige => "Choose a card to discard for prestige".to_string(),
        Place if req.args[0] == 2 => "Choose a development to build, or pass".to_string(),
        Place if req.args[1] >= 0 => {
            format!("Choose a world to settle using {}, or pass", name(req.args[1]))
        }
        Place => "Choose a world to settle, or pass".to_string(),
        Payment => format!("Choose how to pay for {}", name(req.args[0])),
        Settle => "Choose a settle power to use".to_string(),
        Takeover => "Choose a world to take over".to_string(),
        Defend => format!("Choose how to defend {}", name(req.args[0])),
        TakeoverPrevent => "Choose a takeover to prevent".to_string(),
        Upgrade => "Choose a world to upgrade".to_string(),
        Trade => "Choose a good to trade".to_string(),
        Consume if req.args[0] != 0 => "Choose a consume power to use, or stop".to_string(),
        Consume => "Choose a consume power to use".to_string(),
        ConsumeHand => format!("Choose cards from hand to consume with {}", power(req.args[0])),
        Good => format!(
            "Choose good{} to consume with {}",
            plural(req.args[1]),
            power(req.special.first().copied().unwrap_or(-1))
        ),
        Lucky => "Choose a lucky number from 1 to 7".to_string(),
        Ante => "Choose a card to ante, or decline".to_string(),
        Keep => "Choose a card to keep".to_string(),
        Windfall => "Choose a windfall world to produce on".to_string(),
        Produce => "Choose a produce power to use".to_string(),
        DiscardProduce => "Choose a card to discard to produce".to_string(),
        SearchType => "Choose what to search for".to_string(),
        SearchKeep => "Keep the card you found?".to_string(),
        OortKind => "Choose a kind for Alien Oort Cloud Refinery".to_string(),
        Unknown(raw) => format!("Unknown choice ({raw})"),
    }
}
