//! Copy the visible parts of the C `game` struct into owned Rust data.
//!
//! Must only be called on the engine thread.

use std::ffi::CStr;
use std::os::raw::c_char;

use crate::ffi;
use crate::types::{CardType, CardView, PlayerView, Snapshot};

pub(crate) unsafe fn c_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

unsafe fn card_view(g: &ffi::game, index: i32) -> Option<CardView> {
    if index < 0 || index >= g.deck_size as i32 {
        return None;
    }
    let c = &g.deck[index as usize];
    let d = c.d_ptr.as_ref()?;
    Some(CardView {
        index,
        design: d.index as i32,
        name: c_string(d.name),
        card_type: match d.type_ as u32 {
            ffi::TYPE_WORLD => CardType::World,
            ffi::TYPE_DEVELOPMENT => CardType::Development,
            _ => CardType::Other,
        },
        cost: d.cost as i32,
        vp: d.vp as i32,
        good_type: d.good_type as i32,
        flags: d.flags,
        num_goods: c.num_goods as i32,
    })
}

/// Deck indices of the cards a player has in one location, in list order.
pub(crate) unsafe fn player_area(g: &ffi::game, who: usize, place: u32) -> Vec<i32> {
    let mut out = Vec::new();
    let mut x = g.p[who].head[place as usize] as i32;
    // Bounded so a corrupt list cannot loop forever.
    while x >= 0 && out.len() <= ffi::MAX_DECK as usize {
        out.push(x);
        x = g.deck[x as usize].next as i32;
    }
    out
}

/// Build a snapshot from the point of view of player `human`.  `referenced`
/// are deck indices a pending choice mentions; any that are not otherwise
/// visible end up in [`Snapshot::extra`].
pub(crate) unsafe fn take(g: &ffi::game, human: usize, referenced: &[i32]) -> Snapshot {
    let num_players = g.num_players as usize;

    // Scoring writes its results into the game, so do it on a scratch copy.
    let mut scored = Box::new(*g);
    scored.simulation = 1;
    ffi::score_game(&mut *scored);

    let mut players = Vec::with_capacity(num_players);
    for who in 0..num_players {
        let p = &g.p[who];
        let mut active = player_area(g, who, ffi::WHERE_ACTIVE);
        active.sort_by_key(|&x| g.deck[x as usize].order);
        players.push(PlayerView {
            name: c_string(p.name),
            is_ai: p.ai != 0,
            vp_chips: p.vp as i32,
            total_vp: scored.p[who].end_vp as i32,
            military: ffi::total_military(&mut *scored, who as i32),
            prestige: p.prestige as i32,
            hand_size: player_area(g, who, ffi::WHERE_HAND).len() as i32,
            actions: [p.action[0], p.action[1]],
            tableau: active.into_iter().filter_map(|x| card_view(g, x)).collect(),
        });
    }

    // The engine puts new cards at the head of the list and otherwise keeps
    // its order, so reversed it is the order the cards arrived in.
    let hand: Vec<CardView> = player_area(g, human, ffi::WHERE_HAND)
        .into_iter()
        .rev()
        .filter_map(|x| card_view(g, x))
        .collect();

    let count_where = |place: u32| {
        g.deck[..g.deck_size as usize]
            .iter()
            .filter(|c| c.where_ as u32 == place)
            .count() as i32
    };

    let mut snapshot = Snapshot {
        human,
        round: g.round as i32,
        expansion: g.expanded as i32,
        advanced: g.advanced != 0,
        vp_pool: g.vp_pool as i32,
        phases: g.action_selected.iter().map(|&on| on != 0).collect(),
        current_phase: g.cur_action as i32,
        deck_size: count_where(ffi::WHERE_DECK),
        discard_size: count_where(ffi::WHERE_DISCARD),
        players,
        hand,
        extra: Vec::new(),
    };

    for &index in referenced {
        if snapshot.card(index).is_none() {
            if let Some(view) = card_view(g, index) {
                snapshot.extra.push(view);
            }
        }
    }

    snapshot
}
