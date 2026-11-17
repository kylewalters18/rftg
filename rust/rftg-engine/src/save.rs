//! Saved games.
//!
//! A game is fully described by its options, its random seed and the
//! decisions every player has made so far: replaying those decisions against
//! a freshly seeded game brings the engine back to the same position.  The
//! same data serves for undo (resume from an earlier decision) and for
//! saving to disk.
//!
//! The file format is the GTK client's (`loadsave.c`), so saves can be
//! exchanged with it:
//!
//! ```text
//!   RFTG Save
//!   0.9.5                      engine version
//!   1234567                    random seed
//!   2 0                        players, expansion
//!   1 0 0                      advanced, goals disabled, takeovers disabled
//!                              (then " 1" for promo start worlds: these
//!                              saves are ours only, as the GTK client
//!                              cannot set up a promo game)
//!   none                       campaign
//!   12 0 0 2 3 5 0 ...         one line per player, the human first:
//!                              log length, then the log entries
//!   Name                       human player's name (optional)
//! ```

use crate::types::{GameConfig, EXPANSIONS};

/// Version written to save files; the GTK client refuses anything newer
/// than itself or older than 0.9.4.
const SAVE_VERSION: &str = "0.9.5";
const OLDEST_VERSION: &str = "0.9.4";

/// Most entries a player's log may hold (the engine's log buffers are this big).
pub(crate) const LOG_CAPACITY: usize = 1 << 16;

/// Everything needed to bring a game back to a particular decision.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedGame {
    pub seed: u32,
    pub num_players: u8,
    pub expansion: u8,
    pub advanced: bool,
    pub goals_disabled: bool,
    pub takeovers_disabled: bool,
    pub promo: bool,
    pub human_name: String,
    /// Each player's choice log, the human's first and then the others in
    /// seating order.
    pub logs: Vec<Vec<i32>>,
}

impl SavedGame {
    /// The options this game was started with.
    pub fn config(&self) -> GameConfig {
        GameConfig {
            num_players: self.num_players,
            expansion: self.expansion,
            advanced: self.advanced,
            goals_disabled: self.goals_disabled,
            takeovers_disabled: self.takeovers_disabled,
            promo: self.promo,
            seed: Some(self.seed),
            human_name: self.human_name.clone(),
        }
    }

    /// Number of decisions the human has made.
    pub fn human_choices(&self) -> usize {
        self.logs.first().map(|log| entries(log).count()).unwrap_or(0)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("RFTG Save\n");
        out.push_str(&format!("{SAVE_VERSION}\n{}\n", self.seed));
        out.push_str(&format!("{} {}\n", self.num_players, self.expansion));
        out.push_str(&format!(
            "{} {} {}",
            self.advanced as u8, self.goals_disabled as u8, self.takeovers_disabled as u8
        ));
        out.push_str(if self.promo { " 1\n" } else { "\n" });
        out.push_str("none\n");
        for log in &self.logs {
            out.push_str(&format!("{} ", log.len()));
            for value in log {
                out.push_str(&format!("{value} "));
            }
            out.push('\n');
        }
        // The GTK client reads the name as an optional trailing line.
        let name = self.human_name.trim();
        if !name.is_empty() && !name.contains("]]>") && !name.contains('\n') {
            out.push_str(name);
            out.push('\n');
        }
        out
    }

    pub fn from_text(text: &str) -> Result<SavedGame, String> {
        let mut lines = text.lines();
        let mut line = |what: &str| lines.next().ok_or_else(|| format!("save file ends before the {what}"));

        if line("header")?.trim_end() != "RFTG Save" {
            return Err("not a Race for the Galaxy save file".into());
        }
        let version = line("version")?.trim();
        if !(OLDEST_VERSION..=SAVE_VERSION).contains(&version) {
            return Err(format!("save file version {version} is not supported"));
        }

        fn numbers<T: std::str::FromStr>(text: &str, count: usize, what: &str) -> Result<Vec<T>, String> {
            let parsed: Result<Vec<T>, _> = text.split_whitespace().map(str::parse).collect();
            match parsed {
                Ok(values) if values.len() == count => Ok(values),
                _ => Err(format!("bad {what} in save file")),
            }
        }

        let seed = numbers::<u32>(line("seed")?, 1, "seed")?[0];
        let size = numbers::<u8>(line("game size")?, 2, "game size")?;
        let options = line("game options")?;
        let count = options.split_whitespace().count().clamp(3, 4);
        let flags = numbers::<u8>(options, count, "game options")?;
        let (num_players, expansion) = (size[0], size[1]);

        let Some(info) = EXPANSIONS.get(expansion as usize) else {
            return Err(format!("unknown expansion {expansion} in save file"));
        };
        if !(2..=info.max_players).contains(&num_players) {
            return Err(format!("bad number of players ({num_players}) in save file"));
        }
        if line("campaign")?.trim() != "none" {
            return Err("campaign games are not supported".into());
        }

        let mut logs = Vec::with_capacity(num_players as usize);
        for _ in 0..num_players {
            let values: Result<Vec<i32>, _> =
                line("choice logs")?.split_whitespace().map(str::parse).collect();
            let values = values.map_err(|_| "bad choice log in save file".to_string())?;
            let (&count, log) = values.split_first().ok_or("empty choice log in save file")?;
            if count < 0 || count as usize != log.len() || log.len() > LOG_CAPACITY {
                return Err("choice log length does not match in save file".into());
            }
            if !well_formed(log) {
                return Err("damaged choice log in save file".into());
            }
            logs.push(log.to_vec());
        }

        let human_name = lines
            .next()
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != "]]>")
            .unwrap_or("Human")
            .to_string();

        Ok(SavedGame {
            seed,
            num_players,
            expansion,
            advanced: flags[0] != 0,
            goals_disabled: flags[1] != 0,
            takeovers_disabled: flags[2] != 0,
            promo: flags.get(3).is_some_and(|&f| f != 0),
            human_name,
            logs,
        })
    }
}

/// Split a choice log into its entries.  Each entry is
/// `type, return value, n, n list items, m, m special items`; the debug
/// entries the GTK client can write (negative types) use the same layout.
/// Iteration stops at the first entry that does not fit.
fn entries(log: &[i32]) -> impl Iterator<Item = &[i32]> {
    let mut rest = log;
    std::iter::from_fn(move || {
        let list_len = usize::try_from(*rest.get(2)?).ok()?;
        let special_len = usize::try_from(*rest.get(3 + list_len)?).ok()?;
        let len = 4 + list_len + special_len;
        if rest.len() < len {
            return None;
        }
        let (entry, tail) = rest.split_at(len);
        rest = tail;
        Some(entry)
    })
}

/// Whether a log splits cleanly into entries.  The engine aborts the whole
/// process on a log it cannot follow, so damaged files are refused up front.
fn well_formed(log: &[i32]) -> bool {
    entries(log).map(<[i32]>::len).sum::<usize>() == log.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SavedGame {
        SavedGame {
            seed: 4_000_000_123,
            num_players: 2,
            expansion: 0,
            advanced: true,
            goals_disabled: false,
            takeovers_disabled: true,
            promo: false,
            human_name: "Kim".into(),
            logs: vec![vec![2, 0, 2, 10, 11, 0, 0, 0, 2, 3, 5, 0], vec![2, 0, 2, 7, 9, 0]],
        }
    }

    #[test]
    fn text_round_trip() {
        let save = sample();
        let text = save.to_text();
        assert!(text.starts_with("RFTG Save\n0.9.5\n4000000123\n2 0\n1 0 1\nnone\n12 2 0 2 10 11 0 "));
        assert_eq!(SavedGame::from_text(&text).unwrap(), save);
        assert_eq!(save.human_choices(), 2);
        assert_eq!(save.config().seed, Some(save.seed));
    }

    #[test]
    fn promo_flag_round_trips_and_stays_off_the_gtk_line() {
        let save = SavedGame { promo: true, ..sample() };
        let text = save.to_text();
        assert!(text.contains("\n1 0 1 1\nnone\n"));
        assert_eq!(SavedGame::from_text(&text).unwrap(), save);
        assert!(sample().to_text().contains("\n1 0 1\nnone\n"));
        assert!(SavedGame::from_text(&text.replace("1 0 1 1\n", "1 0 1 1 1\n")).is_err());
    }

    #[test]
    fn reads_a_gtk_client_save() {
        // As written by loadsave.c, without a player name.
        let text = "RFTG Save\n0.9.4\n77\n3 1\n0 0 0\nnone\n0 \n6 5 0 2 12 13 0 \n0 \n";
        let save = SavedGame::from_text(text).unwrap();
        assert_eq!((save.num_players, save.expansion, save.advanced), (3, 1, false));
        assert_eq!(save.logs, vec![vec![], vec![5, 0, 2, 12, 13, 0], vec![]]);
        assert_eq!(save.human_name, "Human");
    }

    #[test]
    fn refuses_bad_files() {
        let good = sample().to_text();
        for (bad, why) in [
            ("hello".to_string(), "header"),
            (good.replace("0.9.5", "1.2.0"), "version"),
            (good.replace("\n2 0\n", "\n9 0\n"), "players"),
            (good.replace("\n2 0\n", "\n2 42\n"), "expansion"),
            (good.replace("none", "Some Campaign"), "campaign"),
            (good.replace("12 2 0 2", "11 2 0 2"), "length"),
            (good.replace("12 2 0 2 10 11", "12 2 0 9 10 11"), "structure"),
            (good.lines().take(6).collect::<Vec<_>>().join("\n"), "missing logs"),
        ] {
            assert!(SavedGame::from_text(&bad).is_err(), "accepted a file with a bad {why}");
        }
    }
}
