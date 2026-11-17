//! Statistics: a record of every game played, and summaries over them.
//!
//! Each finished (or abandoned) game becomes a [`GameRecord`] holding as
//! much as can be seen of it: the setup, every player's final tableau and
//! score breakdown, the actions and scores round by round, how the human's
//! decisions were made, and the complete save so the game can be replayed
//! or re-analysed later.  The records are kept as JSON lines on disk (see
//! `storage.rs`), which makes them easy to load into other tools too.
//!
//! Nothing here depends on Dioxus, so it can be tested on its own.

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use rftg_engine::{action_name, CardType, CardView, PlayerView, Snapshot, EXPANSIONS, GOOD_NAMES};
use serde::{Deserialize, Serialize};

use crate::model::Table;

/// Bumped when the record layout changes in a way readers must know about.
pub const RECORD_VERSION: u32 = 1;

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn now_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Recorded data
// ---------------------------------------------------------------------------

/// How a game came to be on the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Dealt in this app.
    #[default]
    New,
    /// Loaded from a save file (its earlier history is unknown).
    Loaded,
}

/// Facts about a game that the engine does not know: when it started and
/// how the human went about it.  Survives undo and closing the window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameMeta {
    pub id: String,
    /// Unix seconds; `None` for games loaded from a file.
    pub started_at: Option<u64>,
    pub source: Source,
    /// Decisions the human made themselves, by kind of decision.
    pub decisions: BTreeMap<String, u32>,
    /// Decisions handed to the AI (the AI button or auto-play).
    pub ai_decisions: u32,
    pub undos: u32,
    pub redos: u32,
    /// Time spent on the human's own decisions, from being asked to
    /// answering.
    pub think_ms: u64,
}

impl GameMeta {
    pub fn new(source: Source) -> Self {
        GameMeta {
            id: format!("{:x}", now_millis()),
            started_at: (source == Source::New).then(now_secs),
            source,
            ..GameMeta::default()
        }
    }

    pub fn own_decisions(&self) -> u32 {
        self.decisions.values().sum()
    }

    /// Whether the human has done anything in this game yet.
    pub fn has_played(&self) -> bool {
        self.own_decisions() + self.ai_decisions > 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Won,
    Lost,
    /// Given up for a new game before it finished.
    Abandoned,
}

/// A card in a final tableau.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardRecord {
    pub name: String,
    /// Index of the card design (stable across games).
    pub design: i32,
    /// `"world"`, `"development"` or `"other"`.
    pub kind: String,
    pub cost: i32,
    pub vp: i32,
    pub military: bool,
    /// Kind of good produced (`"Novelty"`, ...), if any.
    pub good: Option<String>,
    pub windfall: bool,
    /// Goods on the card at the end.
    pub goods: i32,
}

impl CardRecord {
    fn from_view(card: &CardView) -> Self {
        CardRecord {
            name: card.name.clone(),
            design: card.design,
            kind: match card.card_type {
                CardType::World => "world",
                CardType::Development => "development",
                CardType::Other => "other",
            }
            .to_string(),
            cost: card.cost,
            vp: card.vp,
            military: card.is_military(),
            good: (card.good_type > 0)
                .then(|| GOOD_NAMES.get(card.good_type as usize).copied().unwrap_or("?").to_string()),
            windfall: card.is_windfall(),
            goods: card.num_goods,
        }
    }
}

/// One player at the end of the game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerRecord {
    pub name: String,
    pub is_you: bool,
    pub winner: bool,
    pub score: i32,
    /// Score from VP chips.
    pub vp_chips: i32,
    /// Score printed on the cards in the tableau.
    pub card_vp: i32,
    pub prestige: i32,
    /// Everything else: 6-cost development bonuses and goals.
    pub bonus_vp: i32,
    pub military: i32,
    pub hand_size: i32,
    pub worlds: usize,
    pub developments: usize,
    pub start_world: Option<String>,
    /// In the order the cards were played.
    pub tableau: Vec<CardRecord>,
}

/// One player during one round.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoundPlayer {
    /// Actions chosen this round, by name.
    pub actions: Vec<String>,
    /// The rest is as things stood at the end of the round.
    pub vp_chips: i32,
    pub score: i32,
    pub military: i32,
    pub prestige: i32,
    pub hand_size: i32,
    pub worlds: usize,
    pub developments: usize,
}

impl RoundPlayer {
    fn standing(&mut self, p: &PlayerView) {
        self.vp_chips = p.vp_chips;
        self.score = p.total_vp;
        self.military = p.military;
        self.prestige = p.prestige;
        self.hand_size = p.hand_size;
        self.worlds = count(p, CardType::World);
        self.developments = count(p, CardType::Development);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoundRecord {
    pub round: i32,
    /// Phases played this round, by name.
    pub phases: Vec<String>,
    /// VP chips left in the pool at the end of the round.
    pub vp_pool: i32,
    pub deck_size: i32,
    /// In seat order, as [`GameRecord::players`].
    pub players: Vec<RoundPlayer>,
}

fn count(p: &PlayerView, kind: CardType) -> usize {
    p.tableau.iter().filter(|c| c.card_type == kind).count()
}

/// The phase names of a round, from `Snapshot::phases`.
fn phase_names(state: &Snapshot) -> Vec<String> {
    const NAMES: [&str; 10] = [
        "Search", "Explore", "", "Develop", "Second Develop", "Settle", "Second Settle", "Consume", "",
        "Produce",
    ];
    state
        .phases
        .iter()
        .enumerate()
        .filter(|&(i, &on)| on && !NAMES.get(i).copied().unwrap_or("").is_empty())
        .map(|(i, _)| NAMES[i].to_string())
        .collect()
}

/// Rounds as they are played, built up from the snapshots the engine sends.
///
/// During a phase the snapshot shows the actions chosen this round; the
/// snapshot at the start of the next round shows how the round ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundTracker {
    pub rounds: Vec<RoundRecord>,
}

impl RoundTracker {
    fn round_mut(&mut self, round: i32, players: usize) -> &mut RoundRecord {
        while self.rounds.len() < round as usize {
            let n = self.rounds.len() as i32 + 1;
            self.rounds.push(RoundRecord {
                round: n,
                players: vec![RoundPlayer::default(); players],
                ..RoundRecord::default()
            });
        }
        &mut self.rounds[round as usize - 1]
    }

    fn standing(&mut self, round: i32, state: &Snapshot) {
        if round < 1 {
            return;
        }
        let record = self.round_mut(round, state.players.len());
        record.vp_pool = state.vp_pool.max(0);
        record.deck_size = state.deck_size;
        for (out, p) in record.players.iter_mut().zip(&state.players) {
            out.standing(p);
        }
    }

    /// Note a snapshot of the game.  `game_over` for the final one.
    pub fn observe(&mut self, state: &Snapshot, game_over: bool) {
        if state.round < 1 {
            return;
        }
        if game_over {
            self.standing(state.round, state);
        } else if state.current_phase >= 0 {
            // After the last phase the actions have been put away again.
            let revealed = state.players.iter().any(|p| p.actions.iter().any(|&a| a >= 0));
            if revealed {
                let record = self.round_mut(state.round, state.players.len());
                record.phases = phase_names(state);
                for (out, p) in record.players.iter_mut().zip(&state.players) {
                    out.actions = p.actions.iter().filter(|&&a| a >= 0).map(|&a| action_name(a)).collect();
                }
            }
            self.standing(state.round, state);
        } else {
            // A new round is starting: that is how the last one ended.
            self.standing(state.round - 1, state);
        }
    }
}

/// Everything recorded about one game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameRecord {
    pub version: u32,
    pub id: String,
    pub source: Source,
    pub started_at: Option<u64>,
    pub finished_at: u64,
    pub outcome: Outcome,

    pub seed: u32,
    pub num_players: u8,
    pub expansion: u8,
    pub expansion_name: String,
    pub advanced: bool,
    pub goals_disabled: bool,
    pub takeovers_disabled: bool,
    /// Promo start worlds were in the deck (absent in older records).
    #[serde(default)]
    pub promo: bool,

    pub rounds: i32,
    /// VP chips left in the pool at the end.
    pub vp_pool: i32,
    pub deck_size: i32,
    pub discard_size: i32,

    /// In seat order; the human's entry has `is_you`.
    pub players: Vec<PlayerRecord>,
    pub round_log: Vec<RoundRecord>,

    /// Decisions the human made themselves, by kind.
    pub decisions: BTreeMap<String, u32>,
    pub ai_decisions: u32,
    pub undos: u32,
    pub redos: u32,
    pub think_ms: u64,

    /// The whole game in the save-file format: load it to replay.
    pub save: String,
}

impl GameRecord {
    /// Record the game on `table`: finished if the engine has declared a
    /// result, abandoned otherwise.  `None` if there is no game to record.
    pub fn build(table: &Table, finished_at: u64) -> Option<GameRecord> {
        let state = table.state.as_ref()?;
        let save = table.final_save.clone().or_else(|| table.current_save())?;
        let finished = !table.results.is_empty();

        let players: Vec<PlayerRecord> = state
            .players
            .iter()
            .enumerate()
            .map(|(seat, p)| {
                let result = table.results.get(seat);
                let score = result.map_or(p.total_vp, |r| r.score);
                let card_vp: i32 = p.tableau.iter().map(|c| c.vp).sum();
                PlayerRecord {
                    name: p.name.clone(),
                    is_you: seat == state.human,
                    winner: result.is_some_and(|r| r.winner),
                    score,
                    vp_chips: p.vp_chips,
                    card_vp,
                    prestige: p.prestige,
                    bonus_vp: score - p.vp_chips - card_vp - p.prestige,
                    military: p.military,
                    hand_size: p.hand_size,
                    worlds: count(p, CardType::World),
                    developments: count(p, CardType::Development),
                    start_world: p.tableau.first().map(|c| c.name.clone()),
                    tableau: p.tableau.iter().map(CardRecord::from_view).collect(),
                }
            })
            .collect();

        let you_won = players.iter().any(|p| p.is_you && p.winner);
        let meta = &table.meta;
        Some(GameRecord {
            version: RECORD_VERSION,
            id: meta.id.clone(),
            source: meta.source,
            started_at: meta.started_at,
            finished_at,
            outcome: match (finished, you_won) {
                (false, _) => Outcome::Abandoned,
                (true, true) => Outcome::Won,
                (true, false) => Outcome::Lost,
            },
            seed: save.seed,
            num_players: save.num_players,
            expansion: save.expansion,
            expansion_name: EXPANSIONS
                .get(save.expansion as usize)
                .map_or("?", |e| e.name)
                .to_string(),
            advanced: save.advanced,
            goals_disabled: save.goals_disabled,
            takeovers_disabled: save.takeovers_disabled,
            promo: save.promo,
            rounds: state.round.max(0),
            vp_pool: state.vp_pool.max(0),
            deck_size: state.deck_size,
            discard_size: state.discard_size,
            players,
            round_log: table.rounds.rounds.clone(),
            decisions: meta.decisions.clone(),
            ai_decisions: meta.ai_decisions,
            undos: meta.undos,
            redos: meta.redos,
            think_ms: meta.think_ms,
            save: save.to_text(),
        })
    }

    pub fn you(&self) -> Option<&PlayerRecord> {
        self.players.iter().find(|p| p.is_you)
    }

    /// The highest-scoring opponent.
    pub fn best_opponent(&self) -> Option<&PlayerRecord> {
        self.players.iter().filter(|p| !p.is_you).max_by_key(|p| p.score)
    }

    pub fn finished(&self) -> bool {
        self.outcome != Outcome::Abandoned
    }

    pub fn won(&self) -> bool {
        self.outcome == Outcome::Won
    }

    /// The AI made some of the human's decisions.
    pub fn assisted(&self) -> bool {
        self.ai_decisions > 0
    }

    /// Your score minus the best opponent's.
    pub fn margin(&self) -> Option<i32> {
        Some(self.you()?.score - self.best_opponent()?.score)
    }

    pub fn setup(&self) -> Setup {
        Setup { num_players: self.num_players, expansion: self.expansion, advanced: self.advanced }
    }

    pub fn own_decisions(&self) -> u32 {
        self.decisions.values().sum()
    }
}

/// Game options that change the game enough to compare separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Setup {
    pub num_players: u8,
    pub expansion: u8,
    pub advanced: bool,
}

impl Setup {
    pub fn label(&self) -> String {
        let name = EXPANSIONS.get(self.expansion as usize).map_or("?", |e| e.name);
        let adv = if self.advanced { " advanced" } else { "" };
        format!("{}p{adv} · {name}", self.num_players)
    }

    /// For a `<select>` value.
    pub fn key(&self) -> String {
        format!("{}-{}-{}", self.num_players, self.expansion, self.advanced as u8)
    }
}

// ---------------------------------------------------------------------------
// Summaries
// ---------------------------------------------------------------------------

/// Which games a summary covers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub setup: Option<Setup>,
    /// Count games where the AI made some of the human's decisions.
    pub include_assisted: bool,
    pub include_abandoned: bool,
}

impl Filter {
    pub fn admits(&self, record: &GameRecord) -> bool {
        self.setup.is_none_or(|s| s == record.setup())
            && (self.include_assisted || !record.assisted())
            && (self.include_abandoned || record.finished())
    }
}

/// How a card (or start world) fared in the human's games.
#[derive(Clone, Debug, PartialEq)]
pub struct CardStat {
    pub name: String,
    pub design: i32,
    pub games: u32,
    pub wins: u32,
    pub score_sum: i64,
}

impl CardStat {
    pub fn win_rate(&self) -> f64 {
        ratio(self.wins as f64, self.games as f64)
    }

    pub fn avg_score(&self) -> f64 {
        ratio(self.score_sum as f64, self.games as f64)
    }
}

/// How often an action was chosen, as a share of rounds played.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionStat {
    pub name: String,
    pub you: f64,
    pub opponents: f64,
}

/// Average score by where it came from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VpSources {
    pub chips: f64,
    pub cards: f64,
    pub bonus: f64,
    pub prestige: f64,
}

impl VpSources {
    pub fn total(&self) -> f64 {
        self.chips + self.cards + self.bonus + self.prestige
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Finished games.
    pub games: u32,
    pub wins: u32,
    pub abandoned: u32,
    pub avg_score: f64,
    pub avg_opponent: f64,
    pub avg_margin: f64,
    pub best_score: Option<i32>,
    pub avg_rounds: f64,
    /// Positive for a run of wins, negative for losses (latest games).
    pub streak: i32,
    pub longest_win_streak: u32,
    pub avg_think_secs: f64,
    pub undos_per_game: f64,
    pub you_sources: VpSources,
    pub opponent_sources: VpSources,
    pub actions: Vec<ActionStat>,
    pub start_worlds: Vec<CardStat>,
    pub cards: Vec<CardStat>,
}

fn ratio(a: f64, b: f64) -> f64 {
    if b == 0.0 { 0.0 } else { a / b }
}

/// The order actions are listed in.
const ACTION_ORDER: [&str; 10] = [
    "Explore +5",
    "Explore +1,+1",
    "Develop",
    "Second Develop",
    "Settle",
    "Second Settle",
    "Consume-Trade",
    "Consume-x2",
    "Produce",
    "Search",
];

impl Summary {
    /// Summarise `records` (oldest first).
    pub fn compute(records: &[GameRecord]) -> Summary {
        let mut s = Summary::default();
        let finished: Vec<&GameRecord> = records.iter().filter(|r| r.finished()).collect();
        s.abandoned = (records.len() - finished.len()) as u32;
        s.games = finished.len() as u32;
        s.wins = finished.iter().filter(|r| r.won()).count() as u32;

        let n = finished.len() as f64;
        let mut opp_count = 0.0;
        let mut run = 0u32;
        for r in &finished {
            let (Some(you), Some(opp)) = (r.you(), r.best_opponent()) else { continue };
            s.avg_score += you.score as f64;
            s.avg_opponent += opp.score as f64;
            s.avg_margin += (you.score - opp.score) as f64;
            s.best_score = Some(s.best_score.map_or(you.score, |b| b.max(you.score)));
            s.avg_rounds += r.rounds as f64;

            add_sources(&mut s.you_sources, you);
            for p in r.players.iter().filter(|p| !p.is_you) {
                add_sources(&mut s.opponent_sources, p);
                opp_count += 1.0;
            }

            run = if r.won() { run + 1 } else { 0 };
            s.longest_win_streak = s.longest_win_streak.max(run);
        }
        s.avg_score = ratio(s.avg_score, n);
        s.avg_opponent = ratio(s.avg_opponent, n);
        s.avg_margin = ratio(s.avg_margin, n);
        s.avg_rounds = ratio(s.avg_rounds, n);
        scale(&mut s.you_sources, n);
        scale(&mut s.opponent_sources, opp_count);

        // Current streak, from the latest game back.
        if let Some(last) = finished.last() {
            let won = last.won();
            let len = finished.iter().rev().take_while(|r| r.won() == won).count() as i32;
            s.streak = if won { len } else { -len };
        }

        let decisions: u32 = records.iter().map(|r| r.own_decisions()).sum();
        let think: u64 = records.iter().map(|r| r.think_ms).sum();
        s.avg_think_secs = ratio(think as f64 / 1000.0, decisions as f64);
        s.undos_per_game =
            ratio(records.iter().map(|r| r.undos).sum::<u32>() as f64, records.len() as f64);

        s.actions = action_shares(&finished);
        s.start_worlds = card_stats(&finished, |you| you.start_world.iter().cloned().map(|n| (n, -1)).collect());
        // Start worlds are counted above; here everything played after them.
        s.cards = card_stats(&finished, |you| {
            you.tableau.iter().skip(1).map(|c| (c.name.clone(), c.design)).collect()
        });
        // Look up start world designs for their images.
        for stat in &mut s.start_worlds {
            stat.design = finished
                .iter()
                .filter_map(|r| r.you()?.tableau.first())
                .find(|c| c.name == stat.name)
                .map_or(-1, |c| c.design);
        }
        s
    }

    pub fn win_rate(&self) -> f64 {
        ratio(self.wins as f64, self.games as f64)
    }
}

fn add_sources(out: &mut VpSources, p: &PlayerRecord) {
    out.chips += p.vp_chips as f64;
    out.cards += p.card_vp as f64;
    out.bonus += p.bonus_vp as f64;
    out.prestige += p.prestige as f64;
}

fn scale(out: &mut VpSources, n: f64) {
    out.chips = ratio(out.chips, n);
    out.cards = ratio(out.cards, n);
    out.bonus = ratio(out.bonus, n);
    out.prestige = ratio(out.prestige, n);
}

/// Share of rounds in which each action was chosen, for the human and
/// (on average) the AI players.
fn action_shares(records: &[&GameRecord]) -> Vec<ActionStat> {
    let mut you: HashMap<String, f64> = HashMap::new();
    let mut opp: HashMap<String, f64> = HashMap::new();
    let (mut you_rounds, mut opp_rounds) = (0.0, 0.0);
    for r in records {
        for round in &r.round_log {
            for (seat, p) in round.players.iter().enumerate() {
                if p.actions.is_empty() {
                    continue;
                }
                let is_you = r.players.get(seat).is_some_and(|p| p.is_you);
                let (tally, rounds) = if is_you { (&mut you, &mut you_rounds) } else { (&mut opp, &mut opp_rounds) };
                *rounds += 1.0;
                for action in &p.actions {
                    *tally.entry(action.clone()).or_default() += 1.0;
                }
            }
        }
    }
    let mut names: Vec<String> = you.keys().chain(opp.keys()).cloned().collect();
    names.sort_by_key(|n| {
        let base = n.trim_start_matches("Prestige ");
        (ACTION_ORDER.iter().position(|a| *a == base).unwrap_or(99), n.clone())
    });
    names.dedup();
    names
        .into_iter()
        .map(|name| ActionStat {
            you: ratio(you.get(&name).copied().unwrap_or(0.0), you_rounds),
            opponents: ratio(opp.get(&name).copied().unwrap_or(0.0), opp_rounds),
            name,
        })
        .collect()
}

/// Games, wins and score with each card the human ended up with, most
/// played first.
fn card_stats(records: &[&GameRecord], cards: impl Fn(&PlayerRecord) -> Vec<(String, i32)>) -> Vec<CardStat> {
    let mut stats: HashMap<String, CardStat> = HashMap::new();
    for r in records {
        let Some(you) = r.you() else { continue };
        let mut seen: Vec<(String, i32)> = cards(you);
        // A card counts once per game even if played twice.
        seen.sort();
        seen.dedup_by(|a, b| a.0 == b.0);
        for (name, design) in seen {
            let stat = stats.entry(name.clone()).or_insert(CardStat {
                name,
                design,
                games: 0,
                wins: 0,
                score_sum: 0,
            });
            stat.games += 1;
            stat.wins += r.won() as u32;
            stat.score_sum += you.score as i64;
        }
    }
    let mut out: Vec<CardStat> = stats.into_values().collect();
    out.sort_by(|a, b| b.games.cmp(&a.games).then(b.wins.cmp(&a.wins)).then(a.name.cmp(&b.name)));
    out
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// One row per player per game, for spreadsheets.
pub fn to_csv(records: &[GameRecord]) -> String {
    let header = [
        "game_id", "started_at", "finished_at", "source", "outcome", "seed", "players", "expansion",
        "advanced", "rounds", "assisted", "own_decisions", "ai_decisions", "undos", "think_secs",
        "seat", "name", "is_you", "winner", "score", "margin_vs_best_other", "vp_chips", "card_vp",
        "bonus_vp", "prestige", "military", "hand_size", "worlds", "developments", "start_world",
        "actions", "tableau",
    ];
    let mut out = header.join(",");
    out.push('\n');
    for r in records {
        for (seat, p) in r.players.iter().enumerate() {
            let best_other = r
                .players
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != seat)
                .map(|(_, q)| q.score)
                .max()
                .unwrap_or(0);
            let actions: Vec<String> = r
                .round_log
                .iter()
                .map(|round| round.players.get(seat).map(|rp| rp.actions.join("+")).unwrap_or_default())
                .collect();
            let tableau: Vec<&str> = p.tableau.iter().map(|c| c.name.as_str()).collect();
            let row = [
                r.id.clone(),
                r.started_at.map(|t| t.to_string()).unwrap_or_default(),
                r.finished_at.to_string(),
                format!("{:?}", r.source).to_lowercase(),
                format!("{:?}", r.outcome).to_lowercase(),
                r.seed.to_string(),
                r.num_players.to_string(),
                r.expansion_name.clone(),
                r.advanced.to_string(),
                r.rounds.to_string(),
                r.assisted().to_string(),
                r.own_decisions().to_string(),
                r.ai_decisions.to_string(),
                r.undos.to_string(),
                format!("{:.1}", r.think_ms as f64 / 1000.0),
                seat.to_string(),
                p.name.clone(),
                p.is_you.to_string(),
                p.winner.to_string(),
                p.score.to_string(),
                (p.score - best_other).to_string(),
                p.vp_chips.to_string(),
                p.card_vp.to_string(),
                p.bonus_vp.to_string(),
                p.prestige.to_string(),
                p.military.to_string(),
                p.hand_size.to_string(),
                p.worlds.to_string(),
                p.developments.to_string(),
                p.start_world.clone().unwrap_or_default(),
                actions.join(" | "),
                tableau.join(" | "),
            ];
            let row: Vec<String> = row.iter().map(|f| csv_field(f)).collect();
            out.push_str(&row.join(","));
            out.push('\n');
        }
    }
    out
}

/// `YYYY-MM-DD` (UTC) for unix seconds.
pub fn format_date(secs: u64) -> String {
    // Howard Hinnant's civil-from-days.
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str, is_you: bool, winner: bool, score: i32, start: &str) -> PlayerRecord {
        PlayerRecord {
            name: name.into(),
            is_you,
            winner,
            score,
            vp_chips: 10,
            card_vp: score - 12,
            prestige: 0,
            bonus_vp: 2,
            military: 0,
            hand_size: 3,
            worlds: 1,
            developments: 1,
            start_world: Some(start.into()),
            tableau: vec![
                CardRecord {
                    name: start.into(),
                    design: 1,
                    kind: "world".into(),
                    cost: 0,
                    vp: 1,
                    military: false,
                    good: None,
                    windfall: false,
                    goods: 0,
                },
                CardRecord {
                    name: "Space Marines".into(),
                    design: 7,
                    kind: "development".into(),
                    cost: 2,
                    vp: 1,
                    military: false,
                    good: None,
                    windfall: false,
                    goods: 0,
                },
            ],
        }
    }

    fn record(won: bool, you: i32, them: i32, assisted: bool) -> GameRecord {
        GameRecord {
            version: RECORD_VERSION,
            id: "x".into(),
            source: Source::New,
            started_at: Some(0),
            finished_at: 0,
            outcome: if won { Outcome::Won } else { Outcome::Lost },
            seed: 1,
            num_players: 2,
            expansion: 0,
            expansion_name: "Base game only".into(),
            advanced: true,
            goals_disabled: false,
            takeovers_disabled: false,
            promo: false,
            rounds: 10,
            vp_pool: 0,
            deck_size: 40,
            discard_size: 10,
            players: vec![
                player("Player", true, won, you, "Old Earth"),
                player("AI 1", false, !won, them, "Epsilon Eridani"),
            ],
            round_log: vec![RoundRecord {
                round: 1,
                phases: vec!["Develop".into()],
                vp_pool: 24,
                deck_size: 80,
                players: vec![
                    RoundPlayer { actions: vec!["Develop".into(), "Produce".into()], ..Default::default() },
                    RoundPlayer { actions: vec!["Develop".into(), "Settle".into()], ..Default::default() },
                ],
            }],
            decisions: BTreeMap::from([("Action".into(), 4)]),
            ai_decisions: assisted as u32,
            undos: 1,
            redos: 0,
            think_ms: 8000,
            save: String::new(),
        }
    }

    #[test]
    fn summary_counts_games_scores_and_streaks() {
        let records = vec![
            record(true, 40, 30, false),
            record(true, 35, 33, false),
            record(false, 20, 30, false),
            record(true, 50, 20, false),
        ];
        let s = Summary::compute(&records);
        assert_eq!(s.games, 4);
        assert_eq!(s.wins, 3);
        assert_eq!(s.best_score, Some(50));
        assert_eq!(s.avg_score, 36.25);
        assert_eq!(s.avg_margin, (10.0 + 2.0 - 10.0 + 30.0) / 4.0);
        assert_eq!(s.streak, 1);
        assert_eq!(s.longest_win_streak, 2);
        assert_eq!(s.avg_think_secs, 2.0);

        let develop = s.actions.iter().find(|a| a.name == "Develop").unwrap();
        assert_eq!((develop.you, develop.opponents), (1.0, 1.0));
        let produce = s.actions.iter().find(|a| a.name == "Produce").unwrap();
        assert_eq!((produce.you, produce.opponents), (1.0, 0.0));

        assert_eq!(s.start_worlds[0].name, "Old Earth");
        assert_eq!(s.start_worlds[0].games, 4);
        assert_eq!(s.cards[0].name, "Space Marines");
        assert_eq!(s.cards[0].wins, 3);
    }

    #[test]
    fn filter_leaves_out_assisted_and_abandoned_games() {
        let mut abandoned = record(false, 10, 12, false);
        abandoned.outcome = Outcome::Abandoned;
        let records = [record(true, 40, 30, true), abandoned, record(false, 20, 30, false)];

        let strict = Filter::default();
        assert_eq!(records.iter().filter(|r| strict.admits(r)).count(), 1);
        let all = Filter { setup: None, include_assisted: true, include_abandoned: true };
        assert_eq!(records.iter().filter(|r| all.admits(r)).count(), 3);
        let other = Filter { setup: Some(Setup { num_players: 3, expansion: 0, advanced: false }), ..all };
        assert_eq!(records.iter().filter(|r| other.admits(r)).count(), 0);
    }

    #[test]
    fn records_round_trip_through_json_and_csv() {
        let r = record(true, 40, 30, false);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<GameRecord>(&json).unwrap(), r);

        let csv = to_csv(&[r]);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("Develop+Produce"));
        assert!(lines[1].contains(",true,true,40,10,"));
    }

    #[test]
    fn dates_are_formatted() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(1_700_000_000), "2023-11-14");
    }
}
