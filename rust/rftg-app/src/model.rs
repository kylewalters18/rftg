//! What the window shows, as plain data built up from engine events.
//!
//! Nothing here depends on Dioxus, so it can be tested on its own.

use rftg_engine::{
    action_name, Answer, ChoiceKind, ChoiceRequest, Event, PlayerResult, SavedGame, Snapshot,
};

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

/// A decision the player has been asked for, and the game leading up to it.
#[derive(Clone, Debug)]
struct Checkpoint {
    save: SavedGame,
    kind: ChoiceKind,
}

/// The decisions of the current game in order, for undo and redo.  Going
/// back means resuming the game from an earlier checkpoint's save.
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    points: Vec<Checkpoint>,
    /// The checkpoint of the latest decision the engine asked for.
    cursor: Option<usize>,
}

impl Timeline {
    /// The engine is asking for a decision.
    fn arrive(&mut self, request: &ChoiceRequest) {
        let own = |save: &SavedGame| save.logs.first().cloned().unwrap_or_default();
        let log = own(&request.save);

        // Arriving at a known point (after an undo, or by repeating the
        // same answer) keeps the later points, so they can be redone.
        if let Some(known) = self.points.iter().position(|p| own(&p.save) == log) {
            self.cursor = Some(known);
            return;
        }
        // A new decision: later points belonged to a line of play that has
        // now been abandoned.
        self.points.retain(|p| own(&p.save).len() < log.len());
        self.points.push(Checkpoint { save: request.save.clone(), kind: request.kind });
        self.cursor = Some(self.points.len() - 1);
    }
}

/// Everything the table view renders.
#[derive(Clone, Debug)]
pub struct Table {
    pub status: Status,
    /// Latest known game state.
    pub state: Option<Snapshot>,
    /// The decision the engine is waiting on, if any.
    pub pending: Option<ChoiceRequest>,
    /// What the player has picked so far for the pending decision.
    pub draft: Draft,
    /// The decision just answered, kept in case the engine rejects the answer.
    pub(crate) submitted: Option<ChoiceRequest>,
    /// Counts choices, so a delayed action can tell if "its" choice is still
    /// the pending one.
    pub choice_seq: u64,
    pub log: Vec<LogLine>,
    pub results: Vec<PlayerResult>,
    /// Most recent engine error.
    pub error: Option<String>,
    pub timeline: Timeline,
    /// The whole game, once it has finished.
    pub final_save: Option<SavedGame>,
    /// The engine is replaying recorded decisions (after an undo or a load)
    /// and has not caught up yet.
    pub rewinding: bool,
}

impl Default for Table {
    fn default() -> Self {
        Table {
            status: Status::Idle,
            state: None,
            pending: None,
            draft: Draft::default(),
            submitted: None,
            choice_seq: 0,
            log: Vec::new(),
            results: Vec::new(),
            error: None,
            timeline: Timeline::default(),
            final_save: None,
            rewinding: false,
        }
    }
}

impl Table {
    /// A table waiting for the first events of a new game.
    pub fn new_game() -> Self {
        Table { status: Status::Playing, ..Table::default() }
    }

    /// A table for a game that is being resumed from a save.  With
    /// `same_game` (undo and redo) the history is kept and the old position
    /// stays on screen until the engine has caught up.
    pub fn resuming(&self, same_game: bool) -> Self {
        let mut table = Table { status: Status::Playing, rewinding: true, ..Table::default() };
        if same_game {
            table.timeline = self.timeline.clone();
            table.state = self.state.clone();
            table.choice_seq = self.choice_seq;
        }
        table
    }

    /// Index of the checkpoint Undo goes back to.
    fn undo_index(&self) -> Option<usize> {
        let cursor = self.timeline.cursor?;
        if self.pending.is_some() {
            // Back to the previous decision.
            cursor.checked_sub(1)
        } else {
            // Already answered (or the game is over): take that answer back.
            Some(cursor)
        }
    }

    /// Where Undo would take the game, if anywhere.
    pub fn undo_target(&self) -> Option<SavedGame> {
        self.undo_index().map(|i| self.timeline.points[i].save.clone())
    }

    /// Where Redo would take the game: the next decision that was undone.
    pub fn redo_target(&self) -> Option<SavedGame> {
        let next = self.timeline.cursor? + 1;
        // Only from a decision; not while the other players are busy.
        self.pending.as_ref()?;
        self.timeline.points.get(next).map(|p| p.save.clone())
    }

    /// Where "Undo round" would take the game: the most recent choice of
    /// actions before the current decision.
    pub fn round_target(&self) -> Option<SavedGame> {
        let last = self.undo_index()?;
        self.timeline.points[..=last]
            .iter()
            .rev()
            .find(|p| p.kind == ChoiceKind::Action)
            .map(|p| p.save.clone())
    }

    /// The game as it stands, for saving.
    pub fn current_save(&self) -> Option<SavedGame> {
        if let Some(request) = &self.pending {
            return Some(request.save.clone());
        }
        if let Some(save) = &self.final_save {
            return Some(save.clone());
        }
        // Waiting on the other players: the decision just made is not in
        // any save yet, so this is the position before it.
        self.timeline.cursor.map(|i| self.timeline.points[i].save.clone())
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
            // While replaying after an undo, keep showing the old position
            // rather than flickering through the whole game again.
            Event::State(state) => {
                if !self.rewinding {
                    self.state = Some(*state);
                }
            }
            Event::Choice(request) => {
                self.state = Some(request.state.clone());
                self.timeline.arrive(&request);
                self.rewinding = false;
                self.pending = Some(*request);
                self.submitted = None;
                self.draft = Draft::default();
                self.error = None;
                self.choice_seq += 1;
            }
            Event::Rejected { reason } => {
                // The same decision is still open; keep the picks so the
                // player can adjust them.
                if self.pending.is_none() {
                    self.pending = self.submitted.take();
                }
                self.error = Some(reason);
            }
            Event::GameOver { results, state, save } => {
                self.final_save = Some(*save);
                self.rewinding = false;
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
        self.submitted = self.pending.take();
        self.error = None;
    }

    /// Click on a card: select or deselect it for the pending decision.
    pub fn toggle_card(&mut self, index: i32) {
        if let Some(request) = &self.pending {
            self.draft.toggle_card(request, index);
            self.error = None;
        }
    }

    /// Click on one of the listed options (an action, a power, a number).
    pub fn toggle_option(&mut self, option: usize) {
        if let Some(request) = &self.pending {
            self.draft.toggle_option(request, option);
            self.error = None;
        }
    }

    /// The answer the current picks amount to, or what is still missing.
    pub fn answer(&self) -> Result<Answer, String> {
        match &self.pending {
            Some(request) => build_answer(request, &self.draft),
            None => Err("Nothing to decide right now".into()),
        }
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

// ---------------------------------------------------------------------------
// Making a decision
// ---------------------------------------------------------------------------

/// Whether the UI can answer this choice itself.  For anything else the
/// only way forward is to let the AI decide.
pub fn is_interactive(req: &ChoiceRequest) -> bool {
    // Choosing one action at a time (Psi-Crystal World) is not handled yet.
    let partial_actions = req.kind == ChoiceKind::Action && req.state.advanced && req.args[0] != 0;
    req.kind.is_validated() && !partial_actions
}

/// Something to pick that is not a card on the table.
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceOption {
    pub label: String,
    /// The card this option belongs to, if any (for the hover preview).
    pub card: Option<i32>,
}

/// Actions offered by an `Action` choice, as `ACT_*` numbers.
fn offered_actions(req: &ChoiceRequest) -> Vec<i32> {
    // Second Develop/Settle (4 and 6) exist only in the advanced game.
    // Search (0) and prestige actions are not offered yet.
    (1..=9)
        .filter(|&a| req.state.advanced || (a != 4 && a != 6))
        .collect()
}

/// The non-card options a choice offers (empty for card-picking choices).
pub fn options(req: &ChoiceRequest) -> Vec<ChoiceOption> {
    use ChoiceKind::*;
    match req.kind {
        Action => offered_actions(req)
            .into_iter()
            .map(|a| ChoiceOption { label: action_name(a), card: None })
            .collect(),
        Consume | Produce => req
            .labels
            .iter()
            .zip(&req.list)
            .map(|(label, &card)| ChoiceOption {
                label: label.clone(),
                card: (card >= 0).then_some(card),
            })
            .collect(),
        Lucky => (1..=7)
            .map(|n| ChoiceOption { label: n.to_string(), card: None })
            .collect(),
        _ => Vec::new(),
    }
}

/// Cards that can be clicked for a choice.
pub fn selectable_cards(req: &ChoiceRequest) -> Vec<i32> {
    use ChoiceKind::*;
    if !is_interactive(req) {
        return Vec::new();
    }
    match req.kind {
        Start | Payment => req.list.iter().chain(&req.special).copied().collect(),
        Discard | Place | Trade | Windfall | ConsumeHand | Good | Ante | Keep => req.list.clone(),
        _ => Vec::new(),
    }
}

/// The player's picks for the pending decision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Selected cards (deck indices), oldest pick first.
    pub cards: Vec<i32>,
    /// Selected entries of [`options`], oldest pick first.
    pub options: Vec<usize>,
}

/// Toggle `item` in `picks`.  When adding would exceed `limit`, the oldest
/// pick among those matching `same_group` makes room.
fn toggle<T: PartialEq + Copy>(picks: &mut Vec<T>, item: T, limit: usize, same_group: impl Fn(T) -> bool) {
    if let Some(pos) = picks.iter().position(|&p| p == item) {
        picks.remove(pos);
        return;
    }
    if limit == 0 {
        return;
    }
    while picks.iter().filter(|&&p| same_group(p)).count() >= limit {
        let oldest = picks.iter().position(|&p| same_group(p)).unwrap();
        picks.remove(oldest);
    }
    picks.push(item);
}

impl Draft {
    pub fn toggle_card(&mut self, req: &ChoiceRequest, index: i32) {
        use ChoiceKind::*;
        if !selectable_cards(req).contains(&index) {
            return;
        }
        let is_world = |c: i32| req.special.contains(&c);
        match req.kind {
            Place | Trade | Windfall | Ante | Keep => toggle(&mut self.cards, index, 1, |_| true),
            // One start world, two discards.
            Start if is_world(index) => toggle(&mut self.cards, index, 1, is_world),
            Start => toggle(&mut self.cards, index, 2, |c| !is_world(c)),
            Discard => toggle(&mut self.cards, index, req.args[0].max(0) as usize, |_| true),
            Good => toggle(&mut self.cards, index, req.args[1].max(0) as usize, |_| true),
            _ => toggle(&mut self.cards, index, usize::MAX, |_| true),
        }
    }

    pub fn toggle_option(&mut self, req: &ChoiceRequest, option: usize) {
        if !is_interactive(req) || option >= options(req).len() {
            return;
        }
        let limit = if req.kind == ChoiceKind::Action && req.state.advanced { 2 } else { 1 };
        toggle(&mut self.options, option, limit, |_| true);
    }
}

/// Turn the picks into an answer for the engine, or say what is missing.
pub fn build_answer(req: &ChoiceRequest, draft: &Draft) -> Result<Answer, String> {
    use ChoiceKind::*;
    if !is_interactive(req) {
        return Err("This decision cannot be made here yet".into());
    }

    let picked = |from: &[i32]| -> Vec<i32> {
        draft.cards.iter().copied().filter(|c| from.contains(c)).collect()
    };
    let cards = picked(&req.list);
    let need = |n: usize, what: &str| format!("Pick {n} more {what}{}", if n == 1 { "" } else { "s" });

    match req.kind {
        Action => {
            let actions = offered_actions(req);
            let mut chosen: Vec<i32> = draft.options.iter().filter_map(|&i| actions.get(i).copied()).collect();
            if req.state.advanced {
                if chosen.len() < 2 {
                    return Err(need(2 - chosen.len(), "action"));
                }
                chosen.sort_unstable();
                // A "second" Develop/Settle without the first is just that
                // action once (the GTK client does the same).
                for (first, second) in [(3, 4), (5, 6)] {
                    if chosen[0] == second {
                        chosen[0] = first;
                    }
                    if chosen[1] == second && chosen[0] != first {
                        chosen[1] = first;
                    }
                }
                Ok(Answer::list(chosen))
            } else {
                match chosen.first() {
                    Some(&action) => Ok(Answer::list(vec![action, -1])),
                    None => Err("Pick an action".into()),
                }
            }
        }
        Start => {
            let world = picked(&req.special);
            match (world.len(), cards.len()) {
                (1, 2) => Ok(Answer::list_special(cards, world)),
                (0, 2) => Err("Pick a start world".into()),
                (0, _) => Err(format!("Pick a start world and {}", need(2 - cards.len(), "card").to_lowercase())),
                (_, n) => Err(format!("{} to discard", need(2 - n, "card"))),
            }
        }
        Discard => {
            let count = req.args[0].max(0) as usize;
            if cards.len() == count {
                Ok(Answer::list(cards))
            } else {
                Err(format!("{} to discard", need(count - cards.len(), "card")))
            }
        }
        // No pick means passing.
        Place | Ante => Ok(Answer::rv(cards.first().copied().unwrap_or(-1))),
        Keep => match cards.first() {
            Some(&card) => Ok(Answer::rv(card)),
            None => Err("Pick a card to keep".into()),
        },
        // The engine works out whether the payment is right.
        Payment => Ok(Answer::list_special(cards, picked(&req.special))),
        ConsumeHand => Ok(Answer::list(cards)),
        Trade => match cards.len() {
            1 => Ok(Answer::list(cards)),
            _ => Err("Pick a good to trade".into()),
        },
        Windfall => match cards.len() {
            1 => Ok(Answer::list(cards)),
            _ => Err("Pick a windfall world".into()),
        },
        Good => {
            let (min, max) = (req.args[0].max(0) as usize, req.args[1].max(0) as usize);
            if cards.len() < min {
                Err(need(min - cards.len(), "good"))
            } else if cards.len() > max {
                Err(format!("Pick at most {max}"))
            } else {
                Ok(Answer::list(cards))
            }
        }
        Consume | Produce => match draft.options.first() {
            Some(&i) if i < req.list.len() && i < req.special.len() => {
                Ok(Answer::list_special(vec![req.list[i]], vec![req.special[i]]))
            }
            // Declining is allowed when the remaining powers are optional.
            _ if req.kind == Consume && req.args[0] != 0 => Ok(Answer::default()),
            _ => Err("Pick a power to use".into()),
        },
        Lucky => match draft.options.first() {
            Some(&i) => Ok(Answer::rv(i as i32 + 1)),
            None => Err("Pick a number".into()),
        },
        _ => Err("This decision cannot be made here yet".into()),
    }
}

/// Text for the confirm button, given the current picks.
pub fn confirm_label(req: &ChoiceRequest, draft: &Draft) -> String {
    use ChoiceKind::*;
    let cards: Vec<i32> = draft.cards.iter().copied().filter(|c| req.list.contains(c)).collect();
    let name = |index: i32| req.state.card(index).map(|c| c.name.clone()).unwrap_or_default();
    let count = |n: usize| format!("{n} card{}", if n == 1 { "" } else { "s" });

    match req.kind {
        Place => match cards.first() {
            Some(&card) if req.args[0] == 2 => format!("Develop {}", name(card)),
            Some(&card) => format!("Settle {}", name(card)),
            None => "Pass".into(),
        },
        Payment => {
            let powers = draft.cards.iter().filter(|c| req.special.contains(c)).count();
            match (cards.len(), powers) {
                (0, 0) => "Pay nothing".into(),
                (n, 0) => format!("Pay {}", count(n)),
                (0, _) => "Pay with powers".into(),
                (n, _) => format!("Pay {} and powers", count(n)),
            }
        }
        Discard => format!("Discard {}", count(cards.len())),
        ConsumeHand if cards.is_empty() => "Consume nothing".into(),
        ConsumeHand => format!("Consume {}", count(cards.len())),
        Consume if draft.options.is_empty() && req.args[0] != 0 => "Done consuming".into(),
        Consume | Produce => "Use power".into(),
        Ante if cards.is_empty() => "Don't gamble".into(),
        Ante => format!("Ante {}", name(cards[0])),
        Trade => "Trade".into(),
        Keep => "Keep".into(),
        _ => "Confirm".into(),
    }
}

/// A short note shown under the prompt, where there is something useful to
/// say beyond what is missing.
pub fn hint(req: &ChoiceRequest) -> Option<String> {
    match req.kind {
        ChoiceKind::Payment => Some(match req.min_hand_cards {
            Some(0) => "No cards from hand are needed.".to_string(),
            Some(n) => format!(
                "Costs {n} card{} from hand, less if you use a highlighted power.",
                if n == 1 { "" } else { "s" }
            ),
            None => "Cards from hand alone cannot pay; use a highlighted power.".to_string(),
        }),
        ChoiceKind::Start => Some("Start worlds are listed below your hand.".to_string()),
        _ => None,
    }
}
