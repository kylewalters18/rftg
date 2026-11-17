//! Legality checks for answers coming from a frontend.
//!
//! The engine trusts whatever a `make_choice` callback writes to the choice
//! log and calls `exit()` on some illegal answers, so answers are checked
//! here first.  Must only be called on the engine thread.

use std::os::raw::c_int;
use std::ptr::addr_of_mut;

use crate::ffi;
use crate::types::{Answer, ChoiceKind, ChoiceRequest, Legal};

fn all_from(chosen: &[i32], offered: &[i32], what: &str) -> Result<(), String> {
    for (i, c) in chosen.iter().enumerate() {
        if !offered.contains(c) {
            return Err(format!("{what} {c} is not one of the options"));
        }
        if chosen[..i].contains(c) {
            return Err(format!("{what} {c} was chosen twice"));
        }
    }
    Ok(())
}

fn exactly_one(chosen: &[i32], offered: &[i32], what: &str) -> Result<(), String> {
    if chosen.len() != 1 {
        return Err(format!("choose exactly one {what}"));
    }
    all_from(chosen, offered, what)
}

fn pair_index(req: &ChoiceRequest, card: i32, power: i32) -> Option<usize> {
    req.list
        .iter()
        .zip(req.special.iter())
        .position(|(&c, &o)| c == card && o == power)
}

/// A scratch copy of the game in which every seat is played by the AI, so
/// that a callback can be tried out without touching the real game.
unsafe fn simulation(g: *mut ffi::game) -> Box<ffi::game> {
    let mut sim = Box::new(*g);
    sim.simulation = 1;
    for i in 0..sim.num_players as usize {
        sim.p[i].control = addr_of_mut!(ffi::ai_func);
        sim.p[i].choice_pos = sim.p[i].choice_size;
    }
    sim
}

/// The fewest cards from the offered hand cards that pay for the card being
/// placed without using any tableau powers, found by trying each count on a
/// scratch copy of the game.
pub(crate) unsafe fn min_hand_cards(g: *mut ffi::game, who: c_int, req: &ChoiceRequest) -> Option<usize> {
    (0..=req.list.len()).find(|&count| {
        let mut list: Vec<c_int> = req.list[..count].to_vec();
        let mut sim = simulation(g);
        ffi::payment_callback(
            &mut *sim,
            who,
            req.args[0],
            list.as_mut_ptr(),
            count as c_int,
            std::ptr::null_mut(),
            0,
            req.args[1],
            req.args[2],
        ) != 0
    })
}

/// Most tableau powers a payment can be tried with; past that the answer is
/// only checked when it arrives.
const MAX_PAYMENT_POWERS: usize = 6;

/// Most distinct worlds a goods choice is tried with.
const MAX_GOOD_WORLDS: usize = 12;

/// Work out ahead of time which answers [`check`] would accept, for the
/// kinds where a frontend cannot tell by counting.
pub(crate) unsafe fn legal(g: *mut ffi::game, who: c_int, req: &ChoiceRequest) -> Legal {
    match req.kind {
        ChoiceKind::Payment if req.special.len() <= MAX_PAYMENT_POWERS => {
            let by_mask = (0..1usize << req.special.len())
                .map(|mask| {
                    let powers: Vec<c_int> = (0..req.special.len())
                        .filter(|i| mask & (1 << i) != 0)
                        .map(|i| req.special[i])
                        .collect();
                    (0..=req.list.len())
                        .filter(|&count| {
                            let mut list: Vec<c_int> = req.list[..count].to_vec();
                            let mut special = powers.clone();
                            let mut sim = simulation(g);
                            ffi::payment_callback(
                                &mut *sim,
                                who,
                                req.args[0],
                                list.as_mut_ptr(),
                                count as c_int,
                                special.as_mut_ptr(),
                                special.len() as c_int,
                                req.args[1],
                                req.args[2],
                            ) != 0
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            Legal::Counts(by_mask)
        }

        ChoiceKind::ConsumeHand => {
            let counts = (0..=req.list.len())
                .filter(|&count| {
                    let mut list: Vec<c_int> = req.list[..count].to_vec();
                    let mut sim = simulation(g);
                    ffi::consume_hand_chosen(
                        &mut *sim,
                        who,
                        req.args[0],
                        req.args[1],
                        list.as_mut_ptr(),
                        count as c_int,
                    ) != 0
                })
                .collect();
            Legal::Counts(vec![counts])
        }

        ChoiceKind::Good if req.special.len() >= 2 => {
            let mut worlds: Vec<i32> = Vec::new();
            for &c in &req.list {
                if !worlds.contains(&c) {
                    worlds.push(c);
                }
            }
            if worlds.len() > MAX_GOOD_WORLDS {
                return Legal::Unknown;
            }
            let sets = (0..1usize << worlds.len())
                .map(|mask| {
                    (0..worlds.len())
                        .filter(|i| mask & (1 << i) != 0)
                        .map(|i| worlds[i])
                        .collect::<Vec<i32>>()
                })
                .filter(|set| {
                    // `goods_legal` may append repeats of a world with
                    // several goods, so leave room.
                    let mut list: Vec<c_int> = set.clone();
                    list.resize(set.len() + req.args[0].max(0) as usize + 8, 0);
                    let mut num = set.len() as c_int;
                    ffi::goods_legal(
                        g,
                        who,
                        req.special[0],
                        req.special[1],
                        req.args[0],
                        req.args[1],
                        list.as_mut_ptr(),
                        &mut num,
                    ) != 0
                })
                .collect();
            Legal::Sets(sets)
        }

        _ => Legal::Unknown,
    }
}

pub(crate) unsafe fn check(
    g: *mut ffi::game,
    who: c_int,
    req: &ChoiceRequest,
    ans: &Answer,
) -> Result<(), String> {
    let mut list: Vec<c_int> = ans.list.clone();
    let mut special: Vec<c_int> = ans.special.clone();

    match req.kind {
        ChoiceKind::Action => {
            if list.len() != 2 {
                return Err("an action answer needs two entries".into());
            }
            if (*g).advanced != 0 {
                if req.args[0] != 0 {
                    return Err("partial action choices in the advanced game are not \
                                supported yet; let the AI choose"
                        .into());
                }
                if ffi::action_legal_adv(g, who, list[0], list[1]) == 0 {
                    return Err("illegal pair of actions".into());
                }
            } else if list[1] != -1 || ffi::action_legal(g, who, list[0]) == 0 {
                return Err("illegal action".into());
            }
            Ok(())
        }

        ChoiceKind::Start => {
            exactly_one(&special, &req.special, "start world")?;
            if list.len() != 2 {
                return Err("choose exactly two cards to discard".into());
            }
            all_from(&list, &req.list, "card")
        }

        ChoiceKind::Discard => {
            if list.len() as i32 != req.args[0] {
                return Err(format!("choose exactly {} card(s) to discard", req.args[0]));
            }
            all_from(&list, &req.list, "card")
        }

        ChoiceKind::Place | ChoiceKind::Ante => {
            if ans.rv == -1 || req.list.contains(&ans.rv) {
                Ok(())
            } else {
                Err(format!("card {} is not one of the options", ans.rv))
            }
        }

        ChoiceKind::Keep => {
            if req.list.contains(&ans.rv) {
                Ok(())
            } else {
                Err(format!("card {} is not one of the options", ans.rv))
            }
        }

        ChoiceKind::Lucky => {
            if (1..=7).contains(&ans.rv) {
                Ok(())
            } else {
                Err("choose a number from 1 to 7".into())
            }
        }

        ChoiceKind::Payment => {
            all_from(&list, &req.list, "card")?;
            all_from(&special, &req.special, "power card")?;
            let mut sim = simulation(g);
            let paid = ffi::payment_callback(
                &mut *sim,
                who,
                req.args[0],
                list.as_mut_ptr(),
                list.len() as c_int,
                special.as_mut_ptr(),
                special.len() as c_int,
                req.args[1],
                req.args[2],
            );
            if paid != 0 {
                Ok(())
            } else {
                Err("that does not pay for the card".into())
            }
        }

        ChoiceKind::Trade => exactly_one(&list, &req.list, "good"),

        ChoiceKind::Windfall => exactly_one(&list, &req.list, "world"),

        ChoiceKind::Consume => {
            if list.is_empty() && special.is_empty() {
                return if req.args[0] != 0 {
                    Ok(())
                } else {
                    Err("a consume power must be used".into())
                };
            }
            if list.len() == 1 && special.len() == 1 && pair_index(req, list[0], special[0]).is_some() {
                Ok(())
            } else {
                Err("choose one of the offered powers".into())
            }
        }

        ChoiceKind::Produce => {
            if list.len() == 1 && special.len() == 1 && pair_index(req, list[0], special[0]).is_some() {
                Ok(())
            } else {
                Err("choose one of the offered powers".into())
            }
        }

        ChoiceKind::ConsumeHand => {
            all_from(&list, &req.list, "card")?;
            let mut sim = simulation(g);
            let ok = ffi::consume_hand_chosen(
                &mut *sim,
                who,
                req.args[0],
                req.args[1],
                list.as_mut_ptr(),
                list.len() as c_int,
            );
            if ok != 0 {
                Ok(())
            } else {
                Err("wrong number of cards for that power".into())
            }
        }

        ChoiceKind::Good => {
            if req.special.len() < 2 {
                return Err("malformed request".into());
            }
            // A world holding several goods is offered once per good.
            for c in &list {
                if !req.list.contains(c) {
                    return Err(format!("good {c} is not one of the options"));
                }
            }
            let mut num = list.len() as c_int;
            // `goods_legal` may append repeats of a world with several goods.
            list.resize(list.len() + req.args[0].max(0) as usize + 8, 0);
            let ok = ffi::goods_legal(
                g,
                who,
                req.special[0],
                req.special[1],
                req.args[0],
                req.args[1],
                list.as_mut_ptr(),
                &mut num,
            );
            if ok != 0 {
                Ok(())
            } else {
                Err("those goods cannot be consumed by that power".into())
            }
        }

        // Not checked; see `ChoiceKind::is_validated`.
        _ => Ok(()),
    }
}

/// Turn a validated answer into exactly what gets written to the choice log
/// (mirrors what `gui_make_choice` logs for each kind).
pub(crate) fn finalize(req: &ChoiceRequest, ans: Answer) -> Answer {
    match req.kind {
        // The GUI logs the "one" argument so undo/redo can replay it.
        ChoiceKind::Action => Answer { rv: req.args[0], ..ans },

        // Only the return value matters; the offered lists are logged as-is.
        ChoiceKind::Place | ChoiceKind::Ante | ChoiceKind::Keep => Answer {
            rv: ans.rv,
            list: req.list.clone(),
            special: req.special.clone(),
        },

        // The power location in `special` is passed through unchanged.
        ChoiceKind::Good => Answer {
            rv: 0,
            list: ans.list,
            special: req.special.clone(),
        },

        // The engine uses entry 0 of the full lists.
        ChoiceKind::Produce => {
            let mut list = req.list.clone();
            let mut special = req.special.clone();
            if let Some(i) = pair_index(req, ans.list[0], ans.special[0]) {
                list.swap(0, i);
                special.swap(0, i);
            }
            Answer { rv: 0, list, special }
        }

        _ => ans,
    }
}
