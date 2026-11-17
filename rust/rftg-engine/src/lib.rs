//! Race for the Galaxy rules engine and AI (the original C code), driven
//! from Rust.
//!
//! The C engine is synchronous: it runs the whole game and calls back into a
//! table of `decisions` function pointers whenever a player has to choose
//! something, expecting the answer before the callback returns.  This crate
//! runs the engine on its own thread and turns those callbacks into messages:
//!
//! ```text
//!   engine thread                               frontend (any thread)
//!   -------------                               ---------------------
//!   game_round()
//!     -> make_choice()  -- Event::Choice ---->  show the prompt
//!        (blocks)       <---- Reply::Answer --  user picks something
//!     <- returns
//! ```
//!
//! The engine and AI keep a lot of global state, so only one game can run
//! per process at a time and nothing but the engine thread ever touches the
//! C code.  Frontends only see the owned data in [`Event`].

mod ffi;
mod powers;
mod save;
mod snapshot;
mod types;
mod validate;

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::ptr::addr_of_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

pub use save::SavedGame;
pub use types::*;

use save::LOG_CAPACITY;

/// The AI copies the game struct on the stack as it searches, so the engine
/// thread needs far more than Rust's 2 MB default.
const ENGINE_STACK_BYTES: usize = 256 << 20;

/// Set while an engine thread is alive.
static ENGINE_BUSY: AtomicBool = AtomicBool::new(false);

/// Set once the card library has been read; `read_cards` must not run twice.
static CARDS_LOADED: AtomicBool = AtomicBool::new(false);

/// See [`set_self_check`].
static SELF_CHECK: AtomicBool = AtomicBool::new(false);

/// Testing aid: whenever the AI answers for the human ([`Reply::AskAi`]),
/// also run its answer through the same validation and logging path as a
/// [`Reply::Answer`], and report any disagreement as an [`Event::Error`].
#[doc(hidden)]
pub fn set_self_check(on: bool) {
    SELF_CHECK.store(on, Ordering::Relaxed);
}

#[derive(Debug)]
pub enum StartError {
    /// Another game is still running in this process.
    Busy,
    InvalidConfig(String),
    Spawn(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Busy => write!(f, "a game is already running"),
            StartError::InvalidConfig(why) => write!(f, "invalid game options: {why}"),
            StartError::Spawn(err) => write!(f, "could not start engine thread: {err}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Directory holding `cards.txt` and `network/`: `$RFTG_DATA_DIR` if set,
/// otherwise the `src/` directory of the checkout this crate was built from.
pub fn default_data_dir() -> PathBuf {
    std::env::var_os("RFTG_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("RFTG_DEFAULT_DATA_DIR")))
}

/// A running game.  Read [`Event`]s from it and answer each
/// [`Event::Choice`] with [`GameHandle::reply`].
pub struct GameHandle {
    events: Option<Receiver<Event>>,
    replies: Sender<Reply>,
    thread: Option<JoinHandle<()>>,
}

impl GameHandle {
    /// Events from the engine.  The channel closes when the game is over.
    ///
    /// Panics if the receiver was moved out with [`GameHandle::take_events`].
    pub fn events(&self) -> &Receiver<Event> {
        self.events.as_ref().expect("events were taken")
    }

    /// Move the event receiver out, for example to read it on another
    /// thread while this handle stays with the code that sends replies.
    pub fn take_events(&mut self) -> Option<Receiver<Event>> {
        self.events.take()
    }

    /// Answer the pending choice.  Returns `false` if the game has ended.
    pub fn reply(&self, reply: Reply) -> bool {
        self.replies.send(reply).is_ok()
    }

    /// Abandon the game (if still running) and wait for the engine thread to
    /// finish, after which a new game can be started.
    pub fn quit(mut self) {
        let _ = self.replies.send(Reply::Quit);
        if let Some(events) = self.events.take() {
            // The engine may be mid-AI-turn; drain until it hangs up.
            while events.recv().is_ok() {}
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start a game against the AI on a new engine thread.
///
/// Note that the engine changes the process's working directory to
/// `data_dir`, because the C code looks up its data files relative to it.
pub fn start_game(config: GameConfig, data_dir: PathBuf) -> Result<GameHandle, StartError> {
    launch(config, Vec::new(), data_dir)
}

/// Continue a saved game: the engine replays the recorded decisions and
/// then asks for the next one.  Used for loading, and for undo by resuming
/// from the [`ChoiceRequest::save`] of an earlier decision.
pub fn resume_game(saved: SavedGame, data_dir: PathBuf) -> Result<GameHandle, StartError> {
    if saved.logs.len() != saved.num_players as usize {
        return Err(StartError::InvalidConfig("saved game has the wrong number of logs".into()));
    }
    if saved.logs.iter().any(|log| log.len() > LOG_CAPACITY) {
        return Err(StartError::InvalidConfig("saved game is too long".into()));
    }
    launch(saved.config(), saved.logs, data_dir)
}

fn launch(config: GameConfig, logs: Vec<Vec<i32>>, data_dir: PathBuf) -> Result<GameHandle, StartError> {
    if !(2..=ffi::MAX_PLAYER as u8).contains(&config.num_players) {
        return Err(StartError::InvalidConfig(format!(
            "{} players (must be 2 to {})",
            config.num_players,
            ffi::MAX_PLAYER
        )));
    }
    if config.expansion as u32 >= ffi::MAX_EXPANSION {
        return Err(StartError::InvalidConfig(format!(
            "expansion {} (must be below {})",
            config.expansion,
            ffi::MAX_EXPANSION
        )));
    }
    if config.human_name.contains('\0') {
        return Err(StartError::InvalidConfig("player name contains NUL".into()));
    }

    if ENGINE_BUSY.swap(true, Ordering::SeqCst) {
        return Err(StartError::Busy);
    }

    let (event_tx, event_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();

    let spawned = thread::Builder::new()
        .name("rftg-engine".into())
        .stack_size(ENGINE_STACK_BYTES)
        .spawn(move || {
            let _busy = BusyGuard;
            CTX.with(|ctx| {
                *ctx.borrow_mut() = Some(Ctx {
                    events: event_tx,
                    replies: reply_rx,
                    human: 0,
                    aborted: false,
                    base: None,
                });
            });
            unsafe { run_game(&config, logs, &data_dir) };
            // Dropping the context closes the event channel.
            CTX.with(|ctx| *ctx.borrow_mut() = None);
        });

    match spawned {
        Ok(thread) => Ok(GameHandle {
            events: Some(event_rx),
            replies: reply_tx,
            thread: Some(thread),
        }),
        Err(err) => {
            ENGINE_BUSY.store(false, Ordering::SeqCst);
            Err(StartError::Spawn(err))
        }
    }
}

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        ENGINE_BUSY.store(false, Ordering::SeqCst);
    }
}

/// Per-game state of the engine thread, reachable from the C callbacks
/// (which carry no user-data pointer).
struct Ctx {
    events: Sender<Event>,
    replies: Receiver<Reply>,
    human: c_int,
    aborted: bool,
    /// The running game's options and seed, with empty logs.
    base: Option<SavedGame>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

/// Run `f` with the engine context.  `f` must not call into C: the engine
/// can call back into [`message_add`] and friends, which borrow it again.
fn with_ctx<R>(f: impl FnOnce(&mut Ctx) -> R) -> Option<R> {
    CTX.with(|ctx| ctx.borrow_mut().as_mut().map(f))
}

fn emit(event: Event) {
    with_ctx(|ctx| {
        let _ = ctx.events.send(event);
    });
}

fn aborted() -> bool {
    with_ctx(|ctx| ctx.aborted).unwrap_or(true)
}

unsafe fn run_game(config: &GameConfig, replay: Vec<Vec<i32>>, data_dir: &PathBuf) {
    if let Err(err) = std::env::set_current_dir(data_dir) {
        emit(Event::Error(format!(
            "cannot enter data directory {}: {err}",
            data_dir.display()
        )));
        return;
    }

    if !CARDS_LOADED.load(Ordering::SeqCst) {
        if ffi::read_cards(std::ptr::null_mut()) < 0 {
            emit(Event::Error(format!(
                "cannot read cards.txt in {}",
                data_dir.display()
            )));
            return;
        }
        CARDS_LOADED.store(true, Ordering::SeqCst);
    }

    let info = &ffi::exp_info[config.expansion as usize];
    if config.num_players as c_int > info.max_players {
        emit(Event::Error(format!(
            "expansion {} supports at most {} players",
            config.expansion, info.max_players
        )));
        return;
    }

    let mut game: Box<ffi::game> = Box::new(std::mem::zeroed());
    let g: *mut ffi::game = &mut *game;
    let num_players = config.num_players as usize;
    let human = with_ctx(|ctx| ctx.human).unwrap_or(0) as usize;

    (*g).random_seed = config.seed.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as u32)
            .unwrap_or(1)
    });
    (*g).num_players = num_players as i8;
    (*g).expanded = config.expansion as i8;
    (*g).advanced = (config.advanced && num_players == 2) as i8;
    (*g).goal_disabled = config.goals_disabled as i8;
    (*g).takeover_disabled = config.takeovers_disabled as i8;
    (*g).promo = config.promo as i8;
    (*g).camp = std::ptr::null_mut();

    // Player names must outlive the game; the engine keeps the pointers.
    let mut names: Vec<CString> = Vec::with_capacity(num_players);
    let mut logs: Vec<Vec<c_int>> = Vec::with_capacity(num_players);
    for i in 0..num_players {
        let name = if i == human {
            config.human_name.clone()
        } else {
            format!("AI {i}")
        };
        names.push(CString::new(name).unwrap_or_default());
        logs.push(vec![0; LOG_CAPACITY]);

        // Decisions recorded in a saved game are replayed from the log
        // before anyone is asked anything new.
        let recorded = replay.get(i).map(Vec::as_slice).unwrap_or(&[]);
        logs[i][..recorded.len()].copy_from_slice(recorded);

        let p = &mut (*g).p[i];
        p.name = names[i].as_ptr() as *mut c_char;
        p.choice_log = logs[i].as_mut_ptr();
        p.choice_size = recorded.len() as c_int;
        p.choice_pos = 0;
        if i == human {
            p.ai = 0;
            p.control = addr_of_mut!(HUMAN_FUNC);
        } else {
            p.ai = 1;
            p.control = addr_of_mut!(ffi::ai_func);
        }
    }
    (*g).human_name = names[human].as_ptr() as *mut c_char;

    // Load the neural nets for this game size.  A factor of zero disables
    // learning, as in the GTK client.
    if let Some(init) = ffi::ai_func.init {
        for i in (0..num_players).filter(|&i| i != human) {
            init(g, i as c_int, 0.0);
        }
    }

    ffi::init_game(g);

    let base = SavedGame {
        seed: (*g).start_seed,
        num_players: config.num_players,
        expansion: config.expansion,
        advanced: (*g).advanced != 0,
        goals_disabled: config.goals_disabled,
        takeovers_disabled: config.takeovers_disabled,
        promo: config.promo,
        human_name: config.human_name.clone(),
        logs: Vec::new(),
    };
    with_ctx(|ctx| ctx.base = Some(base));

    // Marks the game as a local (non-server) game, as the GTK client does.
    (*g).session_id = -1;

    ffi::begin_game(g);
    while !aborted() && ffi::game_round(g) != 0 {}

    if aborted() {
        emit(Event::Aborted);
        return;
    }

    ffi::score_game(g);
    ffi::declare_winner(g);

    let results = (0..num_players)
        .map(|i| {
            let p = &(*g).p[i];
            PlayerResult {
                name: snapshot::c_string(p.name),
                score: p.end_vp as i32,
                winner: p.winner != 0,
            }
        })
        .collect();
    // Seats are rotated when the game begins, so ask where the human ended up.
    let human = with_ctx(|ctx| ctx.human).unwrap_or(0) as usize;
    let state = Box::new(snapshot::take(&*g, human, &[]));
    let save = Box::new(saved_game(&*g, human));
    emit(Event::GameOver { results, state, save });

    // `names` and `logs` are dropped here, after the engine is done with them.
    // The AI's shutdown hook is deliberately not called: it would write the
    // (unchanged) network weights back to disk.
}

/// The game so far, as seen at a moment when the human is to decide (or
/// the game has ended).
unsafe fn saved_game(g: &ffi::game, human: usize) -> SavedGame {
    let mut save = with_ctx(|ctx| ctx.base.clone()).flatten().expect("game is running");
    let n = g.num_players as usize;
    save.logs = (0..n)
        .map(|i| {
            let seat = (human + i) % n;
            let p = &g.p[seat];
            // Other players may have answered ahead of the human; only what
            // the engine has acted on (or asked alongside this decision)
            // belongs to this position.
            let len = if seat == human { p.choice_size } else { p.choice_unread_pos };
            std::slice::from_raw_parts(p.choice_log, len.max(0) as usize).to_vec()
        })
        .collect();
    save
}

/// The human has just made a new decision.  Anything the other players had
/// recorded beyond this point belonged to a different future (an undone
/// line of play), so forget it and let them decide afresh.
unsafe fn drop_stale_choices(g: *mut ffi::game, human: c_int) {
    for seat in 0..(*g).num_players as usize {
        if seat as c_int != human {
            let p = &mut (*g).p[seat];
            p.choice_size = p.choice_unread_pos;
        }
    }
}

/// Decision callbacks for the human seat.
static mut HUMAN_FUNC: ffi::decisions = ffi::decisions {
    init: None,
    notify_rotation: Some(human_notify_rotation),
    prepare_phase: None,
    make_choice: Some(human_make_choice),
    wait_answer: None,
    explore_sample: None,
    game_over: None,
    shutdown: None,
    private_message: Some(human_private_message),
};

unsafe extern "C" fn human_notify_rotation(_g: *mut ffi::game, who: c_int) {
    // Seats rotate once the first player is known; `who` is our new seat.
    with_ctx(|ctx| ctx.human = who);
}

unsafe extern "C" fn human_private_message(
    g: *mut ffi::game,
    _who: c_int,
    msg: *mut c_char,
    tag: *mut c_char,
) {
    forward_message(g, msg, tag, true);
}

/// Which of a request's raw arguments are deck indices worth describing.
fn referenced_cards(kind: ChoiceKind, list: &[i32], special: &[i32], args: [i32; 3]) -> Vec<i32> {
    use ChoiceKind::*;
    let mut out = Vec::new();
    match kind {
        Action | Lucky | SearchType | OortKind | Unknown(_) => {}
        Good => out.extend_from_slice(list),
        Consume | Produce | Settle => out.extend(list.iter().copied().filter(|&c| c >= 0)),
        SearchKeep => out.push(args[0]),
        _ => {
            out.extend_from_slice(list);
            out.extend_from_slice(special);
        }
    }
    match kind {
        Payment => out.push(args[0]),
        Place => out.push(args[1]),
        ConsumeHand | DiscardProduce | Windfall => out.push(args[0]),
        Good => out.extend(special.first()),
        _ => {}
    }
    out
}

/// Describe each power offered by a `Consume` or `Produce` choice.
unsafe fn power_labels(g: &ffi::game, req: &ChoiceRequest) -> Vec<String> {
    let consume = req.kind == ChoiceKind::Consume;
    req.list
        .iter()
        .zip(&req.special)
        .map(|(&card, &index)| {
            let design = usize::try_from(card)
                .ok()
                .filter(|&c| c < g.deck_size as usize)
                .and_then(|c| g.deck[c].d_ptr.as_ref());
            let Some(design) = design else {
                // The phase bonus is offered as a power on "card -1".
                return if consume {
                    let (code, value, times) = powers::CONSUME_BONUS;
                    format!("Bonus: {}", powers::describe_consume(code, value, times))
                } else {
                    format!("Bonus: {}", powers::describe_produce(powers::PRODUCE_BONUS, ""))
                };
            };
            let name = snapshot::c_string(design.name);
            let Some(power) = usize::try_from(index).ok().and_then(|i| design.powers.get(i)) else {
                return name;
            };
            let text = if consume {
                powers::describe_consume(power.code, power.value as i32, power.times as i32)
            } else {
                powers::describe_produce(power.code, &name)
            };
            format!("{name}: {text}")
        })
        .collect()
}

unsafe fn copy_in(ptr: *const c_int, len: *const c_int) -> Vec<i32> {
    if ptr.is_null() || len.is_null() || *len <= 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(ptr, *len as usize).to_vec()
    }
}

/// Encode an answer as a choice log entry (same layout as `gui_make_choice`
/// and `ai_make_choice` write).
fn encode_entry(kind: c_int, ans: &Answer, has_list: bool, has_special: bool) -> Vec<c_int> {
    let list: &[i32] = if has_list { &ans.list } else { &[] };
    let special: &[i32] = if has_special { &ans.special } else { &[] };

    let mut entry = Vec::with_capacity(4 + list.len() + special.len());
    entry.push(kind);
    entry.push(ans.rv);
    entry.push(list.len() as c_int);
    entry.extend_from_slice(list);
    entry.push(special.len() as c_int);
    entry.extend_from_slice(special);
    entry
}

/// Append an entry to a player's choice log, where the engine picks it up.
unsafe fn log_entry(g: *mut ffi::game, who: c_int, entry: &[c_int]) -> Result<(), String> {
    let p = &mut (*g).p[who as usize];
    let size = p.choice_size as usize;
    if size + entry.len() > LOG_CAPACITY {
        return Err("choice log is full".into());
    }
    std::ptr::copy_nonoverlapping(entry.as_ptr(), p.choice_log.add(size), entry.len());
    p.choice_size = (size + entry.len()) as c_int;
    Ok(())
}

/// Check that an answer the AI just logged would also have been accepted,
/// and logged identically, had a frontend sent it as a [`Reply::Answer`].
/// Returns a description of the first discrepancy.
unsafe fn self_check(
    g: *mut ffi::game,
    who: c_int,
    request: &ChoiceRequest,
    logged: &[c_int],
    has_list: bool,
    has_special: bool,
) -> Result<(), String> {
    use ChoiceKind::*;

    // Decode the AI's entry: kind, rv, list, special.
    let malformed = || format!("{:?}: malformed AI log entry {logged:?}", request.kind);
    let rv = *logged.get(1).ok_or_else(malformed)?;
    let nl = *logged.get(2).ok_or_else(malformed)? as usize;
    let ai_list = logged.get(3..3 + nl).ok_or_else(malformed)?;
    let ns = *logged.get(3 + nl).ok_or_else(malformed)? as usize;
    let ai_special = logged.get(4 + nl..4 + nl + ns).ok_or_else(malformed)?;

    // What a frontend would have sent to express the same decision.
    let answer = match request.kind {
        Action if (*g).advanced != 0 && request.args[0] != 0 => return Ok(()),
        Place | Ante | Keep | Lucky => Answer::rv(rv),
        Good => Answer::list(ai_list.to_vec()),
        // The AI moves its chosen power to the front of the full lists.
        Consume if nl == 0 => Answer::default(),
        Consume | Produce => Answer::list_special(vec![ai_list[0]], vec![ai_special[0]]),
        kind if kind.is_validated() => Answer::list_special(ai_list.to_vec(), ai_special.to_vec()),
        _ => return Ok(()),
    };

    validate::check(g, who, request, &answer)
        .map_err(|why| format!("{:?}: AI answer {answer:?} rejected: {why}", request.kind))?;

    let ours = encode_entry(logged[0], &validate::finalize(request, answer), has_list, has_special);
    let same = match request.kind {
        // The AI logs 0 as the return value; the GUI (and we) log `one`.
        Action => ours[2..] == logged[2..],
        // Only the first power matters to the engine; the AI logs the whole
        // list where the GUI (and we, for Consume) log just the chosen one.
        Consume if nl == 0 => ours == logged,
        Consume | Produce => ours[3] == logged[3] && ours[4 + ours[2] as usize] == logged[4 + nl],
        _ => ours == logged,
    };
    if same {
        Ok(())
    } else {
        Err(format!("{:?}: we would log {ours:?}, the AI logged {logged:?}", request.kind))
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn human_make_choice(
    g: *mut ffi::game,
    who: c_int,
    kind_raw: c_int,
    list: *mut c_int,
    nl: *mut c_int,
    special: *mut c_int,
    ns: *mut c_int,
    arg1: c_int,
    arg2: c_int,
    arg3: c_int,
) {
    let kind = ChoiceKind::from_raw(kind_raw);
    let args = [arg1, arg2, arg3];
    // For an action choice the list is only an output buffer; what is in
    // it beforehand is leftover memory.
    let req_list = if kind == ChoiceKind::Action { Vec::new() } else { copy_in(list, nl) };
    let req_special = copy_in(special, ns);
    let referenced = referenced_cards(kind, &req_list, &req_special, args);

    let mut request = ChoiceRequest {
        kind,
        list: req_list,
        special: req_special,
        args,
        labels: Vec::new(),
        min_hand_cards: None,
        legal: Legal::Unknown,
        save: saved_game(&*g, who as usize),
        state: snapshot::take(&*g, who as usize, &referenced),
    };
    match kind {
        ChoiceKind::Consume | ChoiceKind::Produce => request.labels = power_labels(&*g, &request),
        ChoiceKind::Payment => request.min_hand_cards = validate::min_hand_cards(g, who, &request),
        _ => {}
    }
    request.legal = validate::legal(g, who, &request);

    let abort = |g: *mut ffi::game| {
        with_ctx(|ctx| ctx.aborted = true);
        // The engine unwinds out of the current round when it sees this.
        (*g).game_over = 1;
    };

    let sent = with_ctx(|ctx| ctx.events.send(Event::Choice(Box::new(request.clone()))).is_ok());
    if sent != Some(true) {
        return abort(g);
    }

    loop {
        // Blocks until the frontend answers.  No C code runs meanwhile.
        let reply = with_ctx(|ctx| ctx.replies.recv().ok()).flatten();

        match reply {
            None | Some(Reply::Quit) => return abort(g),

            Some(Reply::AskAi) => {
                // The AI writes its answer to this player's choice log itself.
                let before = (*g).p[who as usize].choice_size as usize;
                if let Some(ai_choice) = ffi::ai_func.make_choice {
                    ai_choice(g, who, kind_raw, list, nl, special, ns, arg1, arg2, arg3);
                }
                if SELF_CHECK.load(Ordering::Relaxed) {
                    let p = &(*g).p[who as usize];
                    let logged = std::slice::from_raw_parts(
                        p.choice_log.add(before),
                        (p.choice_size as usize).saturating_sub(before),
                    )
                    .to_vec();
                    if let Err(why) =
                        self_check(g, who, &request, &logged, !nl.is_null(), !ns.is_null())
                    {
                        emit(Event::Error(format!("self-check failed: {why}\n")));
                    }
                }
                drop_stale_choices(g, who);
                return;
            }

            Some(Reply::Answer(answer)) => {
                let outcome = validate::check(g, who, &request, &answer).and_then(|()| {
                    let answer = validate::finalize(&request, answer);
                    let entry = encode_entry(kind_raw, &answer, !nl.is_null(), !ns.is_null());
                    log_entry(g, who, &entry)
                });
                match outcome {
                    Ok(()) => {
                        drop_stale_choices(g, who);
                        return;
                    }
                    Err(reason) => emit(Event::Rejected { reason }),
                }
            }
        }
    }
}

unsafe fn forward_message(g: *mut ffi::game, msg: *const c_char, tag: *const c_char, private: bool) {
    // The AI plays out simulated games; their chatter is not for the log.
    if msg.is_null() || (!g.is_null() && (*g).simulation != 0) {
        return;
    }
    let text = CStr::from_ptr(msg).to_string_lossy().into_owned();
    let tag = if tag.is_null() {
        None
    } else {
        Some(CStr::from_ptr(tag).to_string_lossy().into_owned()).filter(|t| !t.is_empty())
    };

    // Round and phase headings ("em"/"phase") are good moments to let the
    // frontend redraw: everything before them has been resolved.
    if !g.is_null() && (*g).deck_size > 0 && matches!(tag.as_deref(), Some("em" | "phase")) {
        if let Some(human) = with_ctx(|ctx| ctx.human) {
            emit(Event::State(Box::new(snapshot::take(&*g, human as usize, &[]))));
        }
    }

    emit(Event::Message { text, tag, private });
}

// ---------------------------------------------------------------------------
// Symbols the C engine expects its frontend to provide (see `rftg.h`).
// ---------------------------------------------------------------------------

#[no_mangle]
unsafe extern "C" fn display_error(msg: *mut c_char) {
    if msg.is_null() {
        return;
    }
    let text = CStr::from_ptr(msg).to_string_lossy().into_owned();
    eprint!("rftg engine: {text}");
    emit(Event::Error(text));
}

#[no_mangle]
unsafe extern "C" fn message_add(g: *mut ffi::game, msg: *mut c_char) {
    forward_message(g, msg, std::ptr::null(), false);
}

#[no_mangle]
unsafe extern "C" fn message_add_formatted(g: *mut ffi::game, msg: *mut c_char, tag: *mut c_char) {
    forward_message(g, msg, tag, false);
}

#[no_mangle]
unsafe extern "C" fn game_rand(g: *mut ffi::game) -> c_int {
    ffi::simple_rand(&mut (*g).random_seed)
}
