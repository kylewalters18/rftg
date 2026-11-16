//! The automatically saved game: written at every decision so that closing
//! the window does not lose the game in progress.

use std::path::PathBuf;

use rftg_engine::SavedGame;

/// Where the game in progress is kept: `$RFTG_AUTOSAVE` if set, otherwise
/// a file in the user's application data directory.
fn autosave_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RFTG_AUTOSAVE") {
        return Some(PathBuf::from(path));
    }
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
    Some(dir.join("rftg-app").join("autosave.rftg"))
}

/// Record the game in progress.  Failing to is not worth interrupting the
/// game for, so errors are only logged.
pub fn write_autosave(save: &SavedGame) {
    let Some(path) = autosave_path() else { return };
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, save.to_text()));
    if let Err(err) = written {
        eprintln!("rftg: could not autosave to {}: {err}", path.display());
    }
}

pub fn clear_autosave() {
    if let Some(path) = autosave_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// The game that was in progress when the app last closed, if any.
///
/// The file is removed as it is read and written again at the next
/// decision: should a save ever make the engine fall over, the app must not
/// trip on it at every launch.
pub fn take_autosave() -> Option<SavedGame> {
    let path = autosave_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    match SavedGame::from_text(&text) {
        Ok(save) => Some(save),
        Err(err) => {
            eprintln!("rftg: ignoring autosave {}: {err}", path.display());
            None
        }
    }
}
