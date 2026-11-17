//! What the app keeps on disk: the automatically saved game, written at
//! every decision so that closing the window does not lose the game in
//! progress, and the history of games played for the statistics.

use std::path::{Path, PathBuf};

use rftg_engine::SavedGame;

use crate::stats::{GameMeta, GameRecord};

/// The user's application data directory for this app.
fn data_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".local/share")))?
    };
    Some(dir.join("rftg-app"))
}

/// Where the game in progress is kept: `$RFTG_AUTOSAVE` if set, otherwise
/// a file in the user's application data directory.
fn autosave_path() -> Option<PathBuf> {
    match std::env::var_os("RFTG_AUTOSAVE") {
        Some(path) => Some(PathBuf::from(path)),
        None => Some(data_dir()?.join("autosave.rftg")),
    }
}

/// Statistics kept with the autosave, beside it.
fn meta_path() -> Option<PathBuf> {
    let mut path = autosave_path()?.into_os_string();
    path.push(".meta.json");
    Some(PathBuf::from(path))
}

/// Where the record of every game is kept: `$RFTG_HISTORY` if set,
/// otherwise `history.jsonl` in the application data directory.  One JSON
/// object ([`GameRecord`]) per line, oldest first.
pub fn history_path() -> Option<PathBuf> {
    match std::env::var_os("RFTG_HISTORY") {
        Some(path) => Some(PathBuf::from(path)),
        None => Some(data_dir()?.join("history.jsonl")),
    }
}

/// Write a file whole, so a crash never leaves half of it behind.
fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// Record the game in progress.  Failing to is not worth interrupting the
/// game for, so errors are only logged.
pub fn write_autosave(save: &SavedGame, meta: &GameMeta) {
    let Some(path) = autosave_path() else { return };
    if let Err(err) = write_atomically(&path, &save.to_text()) {
        eprintln!("rftg: could not autosave to {}: {err}", path.display());
    }
    if let (Some(path), Ok(json)) = (meta_path(), serde_json::to_string(meta)) {
        if let Err(err) = write_atomically(&path, &json) {
            eprintln!("rftg: could not write {}: {err}", path.display());
        }
    }
}

pub fn clear_autosave() {
    for path in [autosave_path(), meta_path()].into_iter().flatten() {
        let _ = std::fs::remove_file(path);
    }
}

/// The game that was in progress when the app last closed, if any.
///
/// The file is removed as it is read and written again at the next
/// decision: should a save ever make the engine fall over, the app must not
/// trip on it at every launch.
pub fn take_autosave() -> Option<(SavedGame, Option<GameMeta>)> {
    let path = autosave_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let meta = meta_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|json| serde_json::from_str(&json).ok());
    match SavedGame::from_text(&text) {
        Ok(save) => Some((save, meta)),
        Err(err) => {
            eprintln!("rftg: ignoring autosave {}: {err}", path.display());
            None
        }
    }
}

/// Every recorded game, oldest first.  Lines that cannot be read (from a
/// newer version, or damaged) are skipped.
pub fn load_history() -> Vec<GameRecord> {
    let Some(path) = history_path() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| match serde_json::from_str(line) {
            Ok(record) => Some(record),
            Err(err) => {
                eprintln!("rftg: skipping a game in {}: {err}", path.display());
                None
            }
        })
        .collect()
}

/// Add a game to `history` and write it out.  A game already recorded
/// (by id, or the very same finished game loaded again) is replaced rather
/// than counted twice, except that a finished game is never replaced by an
/// abandoned one.  Returns whether anything changed.
pub fn record_game(history: &mut Vec<GameRecord>, record: GameRecord) -> bool {
    let same = |r: &GameRecord| r.id == record.id || (r.finished() && r.save == record.save);
    if let Some(old) = history.iter_mut().find(|r| same(r)) {
        if (old.finished() && !record.finished()) || old.save == record.save {
            return false;
        }
        *old = record;
    } else {
        history.push(record);
    }
    save_history(history);
    true
}

fn save_history(history: &[GameRecord]) {
    let Some(path) = history_path() else { return };
    let mut text = String::new();
    for record in history {
        match serde_json::to_string(record) {
            Ok(line) => {
                text.push_str(&line);
                text.push('\n');
            }
            Err(err) => eprintln!("rftg: could not record a game: {err}"),
        }
    }
    if let Err(err) = write_atomically(&path, &text) {
        eprintln!("rftg: could not write {}: {err}", path.display());
    }
}
