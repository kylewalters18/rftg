//! Plain-data types exchanged between the engine thread and a frontend.
//!
//! Nothing in here borrows from the C `game` struct, so values can be sent
//! across threads and held by a UI for as long as it likes.

use crate::ffi;
use crate::save::SavedGame;

/// Options for a new game against the AI.  The human always sits in seat 0.
#[derive(Clone, Debug)]
pub struct GameConfig {
    /// Total number of players, including the human (2..=6, expansion permitting).
    pub num_players: u8,
    /// Expansion level (0 = base game), see `EXP_*` in `rftg.h`.
    pub expansion: u8,
    /// Two-player advanced game (two actions per round).  On by default;
    /// ignored with more than two players.
    pub advanced: bool,
    pub goals_disabled: bool,
    pub takeovers_disabled: bool,
    /// Shuffle the six promo start worlds in with the others, and deal each
    /// player a choice of two start worlds even in the base game.  Always on
    /// for new games; off only when replaying a save from before promo
    /// worlds (or from the GTK client).
    pub promo: bool,
    /// Fixed random seed; `None` seeds from the clock.
    pub seed: Option<u32>,
    pub human_name: String,
}

impl Default for GameConfig {
    fn default() -> Self {
        GameConfig {
            num_players: 2,
            expansion: 0,
            advanced: true,
            goals_disabled: false,
            takeovers_disabled: false,
            promo: true,
            seed: None,
            human_name: "Human".to_string(),
        }
    }
}

/// The kind of decision the engine is asking for (`CHOICE_*` in `rftg.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceKind {
    Action,
    Start,
    Discard,
    Save,
    DiscardPrestige,
    Place,
    Payment,
    Settle,
    Takeover,
    Defend,
    TakeoverPrevent,
    Upgrade,
    Trade,
    Consume,
    ConsumeHand,
    Good,
    Lucky,
    Ante,
    Keep,
    Windfall,
    Produce,
    DiscardProduce,
    SearchType,
    SearchKeep,
    OortKind,
    Unknown(i32),
}

impl ChoiceKind {
    pub fn from_raw(raw: i32) -> Self {
        use ChoiceKind::*;
        const TABLE: [ChoiceKind; 25] = [
            Action,
            Start,
            Discard,
            Save,
            DiscardPrestige,
            Place,
            Payment,
            Settle,
            Takeover,
            Defend,
            TakeoverPrevent,
            Upgrade,
            Trade,
            Consume,
            ConsumeHand,
            Good,
            Lucky,
            Ante,
            Keep,
            Windfall,
            Produce,
            DiscardProduce,
            SearchType,
            SearchKeep,
            OortKind,
        ];
        usize::try_from(raw)
            .ok()
            .and_then(|i| TABLE.get(i).copied())
            .unwrap_or(Unknown(raw))
    }

    /// Whether the bridge checks answers of this kind before handing them to
    /// the engine.  The engine `exit()`s on some illegal answers, so a
    /// frontend should only answer unvalidated kinds if it is sure, or else
    /// reply with [`Reply::AskAi`].
    pub fn is_validated(self) -> bool {
        use ChoiceKind::*;
        matches!(
            self,
            Action
                | Start
                | Discard
                | Place
                | Payment
                | Trade
                | Consume
                | ConsumeHand
                | Good
                | Lucky
                | Ante
                | Keep
                | Windfall
                | Produce
        )
    }
}

/// A decision the human player must make.
///
/// The meaning of `list`, `special` and `args` depends on `kind`; they are
/// the raw arguments of the engine's `make_choice` callback:
///
/// | kind          | `list`                 | `special`              | `args`                              |
/// |---------------|------------------------|------------------------|-------------------------------------|
/// | `Action`      | (unused)               |                        | `[one, _, _]` (advanced game mode)  |
/// | `Start`       | hand cards             | candidate start worlds |                                     |
/// | `Discard`     | cards to choose from   |                        | `[count, _, _]`                     |
/// | `Place`       | placeable hand cards   |                        | `[phase, power card or -1, _]`      |
/// | `Payment`     | hand cards usable      | tableau powers usable  | `[card, mil_only, mil_bonus]`       |
/// | `Trade`       | worlds holding goods   |                        | `[no_bonus, _, _]`                  |
/// | `Consume`     | power card indices     | power indices          | `[optional, _, _]`                  |
/// | `ConsumeHand` | hand cards             |                        | `[power card, power index, _]`      |
/// | `Good`        | worlds holding goods   | `[power card, power]`  | `[min, max, _]`                     |
/// | `Windfall`    | windfall worlds        |                        |                                     |
/// | `Produce`     | power card indices     | power indices          |                                     |
/// | `Ante`/`Keep` | cards to choose from   |                        |                                     |
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceRequest {
    pub kind: ChoiceKind,
    pub list: Vec<i32>,
    pub special: Vec<i32>,
    pub args: [i32; 3],
    /// For `Consume` and `Produce`: a description of each offered power,
    /// parallel to `list`/`special`.  Empty for other kinds.
    pub labels: Vec<String>,
    /// For `Payment`: the fewest cards from `list` that pay for the card
    /// when no tableau powers are used (`None` if cards alone cannot pay).
    pub min_hand_cards: Option<usize>,
    /// Which answers the engine would accept, worked out ahead of time so a
    /// frontend can refuse to submit anything else.
    pub legal: Legal,
    /// The game up to (not including) this decision.  Resuming from it
    /// brings the engine back to exactly this request.
    pub save: SavedGame,
    /// Game state at the moment of the choice, from the human's point of view.
    pub state: Snapshot,
}

/// The answers to a [`ChoiceRequest`] that the engine accepts, for the kinds
/// where that depends on more than counting picks.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Legal {
    /// Not worked out; the engine checks the answer when it arrives.
    #[default]
    Unknown,
    /// `Payment`: entry `mask` lists the numbers of hand cards that pay when
    /// the powers `special[i]` with bit `i` of `mask` set are used.
    /// `ConsumeHand`: a single entry with the numbers of cards allowed.
    /// (Hand cards are interchangeable for both.)
    Counts(Vec<Vec<usize>>),
    /// `Good`: every acceptable set of worlds, each listed in `list` order
    /// without repeats.
    Sets(Vec<Vec<i32>>),
}

impl Legal {
    /// Whether `count` hand cards together with the powers in `mask` are
    /// accepted (`true` when unknown).
    pub fn count_ok(&self, mask: usize, count: usize) -> bool {
        match self {
            Legal::Counts(by_mask) => by_mask.get(mask).is_some_and(|c| c.contains(&count)),
            _ => true,
        }
    }

    /// The accepted card counts for the powers in `mask`, if known.
    pub fn counts(&self, mask: usize) -> Option<&[usize]> {
        match self {
            Legal::Counts(by_mask) => by_mask.get(mask).map(Vec::as_slice),
            _ => None,
        }
    }
}

/// A frontend's answer to a [`ChoiceRequest`].
///
/// What goes where, for the validated kinds:
///
/// * `Action`: `list = [action, -1]` (or `[first, second]` in the advanced game)
/// * `Start`: `special = [start world]`, `list = two hand cards to discard`
/// * `Discard`, `ConsumeHand`, `Good`: `list = chosen cards`
/// * `Place`, `Ante`: `rv = chosen card`, or `-1` to pass
/// * `Keep`: `rv = chosen card`
/// * `Payment`: `list = hand cards discarded`, `special = tableau powers used`
/// * `Trade`, `Windfall`: `list = [chosen world]`
/// * `Consume`, `Produce`: `list = [power card]`, `special = [power index]`
///   (both empty to decline an optional `Consume`)
/// * `Lucky`: `rv = 1..=7`
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub rv: i32,
    pub list: Vec<i32>,
    pub special: Vec<i32>,
}

impl Answer {
    pub fn rv(rv: i32) -> Self {
        Answer { rv, ..Default::default() }
    }

    pub fn list(list: Vec<i32>) -> Self {
        Answer { list, ..Default::default() }
    }

    pub fn list_special(list: Vec<i32>, special: Vec<i32>) -> Self {
        Answer { rv: 0, list, special }
    }
}

/// Sent by the frontend in response to [`Event::Choice`].
#[derive(Clone, Debug)]
pub enum Reply {
    /// Answer the pending choice.  If it is illegal the engine sends
    /// [`Event::Rejected`] and keeps waiting.
    Answer(Answer),
    /// Let the AI make the pending choice on the human's behalf.
    AskAi,
    /// Abandon the game.
    Quit,
}

/// Sent by the engine thread to the frontend.
#[derive(Clone, Debug)]
pub enum Event {
    /// A line for the game log.  `tag` is one of the `FORMAT_*` strings
    /// (`"em"`, `"phase"`, `"draw"`, ...).  `private` messages are only
    /// visible to the human player.
    Message { text: String, tag: Option<String>, private: bool },
    /// The visible game state changed (sent at the start of each round and
    /// phase, so a frontend can redraw while the AI players are busy).
    State(Box<Snapshot>),
    /// The engine is blocked until a [`Reply`] arrives.
    Choice(Box<ChoiceRequest>),
    /// The last answer was illegal; the same choice is still pending.
    Rejected { reason: String },
    /// The game finished normally.
    GameOver { results: Vec<PlayerResult>, state: Box<Snapshot>, save: Box<SavedGame> },
    /// The game was abandoned via [`Reply::Quit`] or a dropped handle.
    Aborted,
    /// The engine reported an error (`display_error`).
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerResult {
    pub name: String,
    pub score: i32,
    pub winner: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardType {
    World,
    Development,
    Other,
}

/// A card instance as seen by the human player.
#[derive(Clone, Debug, PartialEq)]
pub struct CardView {
    /// Index into the game's deck; this is what choices refer to.
    pub index: i32,
    /// Index of the card design in the card library (stable across games).
    pub design: i32,
    pub name: String,
    pub card_type: CardType,
    pub cost: i32,
    pub vp: i32,
    /// `GOOD_*` kind produced, 0 for none.
    pub good_type: i32,
    /// `FLAG_*` bits of the design.
    pub flags: u32,
    /// Goods currently on this card.
    pub num_goods: i32,
}

impl CardView {
    pub fn is_military(&self) -> bool {
        self.flags & ffi::FLAG_MILITARY != 0
    }

    pub fn is_windfall(&self) -> bool {
        self.flags & ffi::FLAG_WINDFALL != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerView {
    pub name: String,
    pub is_ai: bool,
    /// VP chips collected so far.
    pub vp_chips: i32,
    /// Score if the game ended now: chips, cards and bonuses.
    pub total_vp: i32,
    /// Military strength that applies to every world.
    pub military: i32,
    pub prestige: i32,
    pub hand_size: i32,
    /// Actions chosen this round (`ACT_*`), `-1` when not chosen/known.
    pub actions: [i32; 2],
    /// Cards in play, in the order they were placed.
    pub tableau: Vec<CardView>,
}

/// The visible game state, from the human player's point of view.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Seat of the human player.
    pub human: usize,
    pub round: i32,
    pub expansion: i32,
    pub advanced: bool,
    pub vp_pool: i32,
    /// Which phases happen this round, indexed by `ACT_*` (10 entries).
    /// Both Explore actions count as entry 1 and both Consume ones as 7.
    pub phases: Vec<bool>,
    /// The `ACT_*` phase being played, or negative between phases.
    pub current_phase: i32,
    pub deck_size: i32,
    pub discard_size: i32,
    pub players: Vec<PlayerView>,
    /// The human player's hand.
    pub hand: Vec<CardView>,
    /// Other cards a pending choice refers to that are in neither the hand
    /// nor a tableau (for example start world candidates).
    pub extra: Vec<CardView>,
}

impl Snapshot {
    /// Look up a card by deck index among everything visible in the snapshot.
    pub fn card(&self, index: i32) -> Option<&CardView> {
        self.hand
            .iter()
            .chain(self.extra.iter())
            .chain(self.players.iter().flat_map(|p| p.tableau.iter()))
            .find(|c| c.index == index)
    }
}

/// Printable names of the `ACT_*` actions, indexed by action number.
pub const ACTION_NAMES: [&str; 10] = [
    "Search",
    "Explore +5",
    "Explore +1,+1",
    "Develop",
    "Second Develop",
    "Settle",
    "Second Settle",
    "Consume-Trade",
    "Consume-x2",
    "Produce",
];

/// Printable name of an action as stored in a player's `actions`.
pub fn action_name(action: i32) -> String {
    if action < 0 {
        return "-".to_string();
    }
    let raw = (action & ffi::ACT_MASK as i32) as usize;
    let name = ACTION_NAMES.get(raw).copied().unwrap_or("?");
    if action & ffi::ACT_PRESTIGE as i32 != 0 {
        format!("Prestige {name}")
    } else {
        name.to_string()
    }
}

/// Printable names of the `GOOD_*` kinds, indexed by kind.
pub const GOOD_NAMES: [&str; 6] = ["", "Any", "Novelty", "Rare", "Genes", "Alien"];

/// An expansion level a game can be played at.
#[derive(Clone, Copy, Debug)]
pub struct ExpansionInfo {
    pub name: &'static str,
    pub max_players: u8,
}

/// The expansion levels, indexed by [`GameConfig::expansion`] (mirrors
/// `exp_info` in `engine.c`).
pub const EXPANSIONS: [ExpansionInfo; 7] = [
    ExpansionInfo { name: "Base game only", max_players: 4 },
    ExpansionInfo { name: "The Gathering Storm", max_players: 5 },
    ExpansionInfo { name: "Rebel vs Imperium", max_players: 6 },
    ExpansionInfo { name: "The Brink of War", max_players: 6 },
    ExpansionInfo { name: "Alien Artifacts", max_players: 5 },
    ExpansionInfo { name: "Xeno Invasion", max_players: 5 },
    ExpansionInfo { name: "Rebel vs Imperium only", max_players: 5 },
];
