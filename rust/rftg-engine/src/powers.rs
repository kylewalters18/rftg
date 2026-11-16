//! Short descriptions of consume and produce powers, for choices that ask
//! which power to use (same wording as the GTK client's drop-downs).

use crate::types::GOOD_NAMES;

// Consume phase power codes (`P4_*` in `rftg.h`).
const P4_TRADE_ACTION: u64 = 1 << 8;
const P4_TRADE_NO_BONUS: u64 = 1 << 9;
const P4_CONSUME_ANY: u64 = 1 << 10;
const P4_CONSUME_NOVELTY: u64 = 1 << 11;
const P4_CONSUME_RARE: u64 = 1 << 12;
const P4_CONSUME_GENE: u64 = 1 << 13;
const P4_CONSUME_ALIEN: u64 = 1 << 14;
const P4_CONSUME_TWO: u64 = 1 << 16;
const P4_CONSUME_3_DIFF: u64 = 1 << 17;
const P4_CONSUME_N_DIFF: u64 = 1 << 18;
const P4_CONSUME_ALL: u64 = 1 << 19;
const P4_CONSUME_PRESTIGE: u64 = 1 << 20;
const P4_GET_CARD: u64 = 1 << 21;
const P4_GET_2_CARD: u64 = 1 << 22;
const P4_GET_3_CARD: u64 = 1 << 23;
const P4_GET_VP: u64 = 1 << 24;
const P4_GET_PRESTIGE: u64 = 1 << 25;
const P4_DRAW: u64 = 1 << 26;
const P4_DRAW_LUCKY: u64 = 1 << 27;
const P4_DISCARD_HAND: u64 = 1 << 28;
const P4_ANTE_CARD: u64 = 1 << 29;
const P4_VP: u64 = 1 << 30;

// Produce phase power codes (`P5_*` in `rftg.h`).
const P5_PRODUCE: u64 = 1 << 0;
const P5_WINDFALL_ANY: u64 = 1 << 1;
const P5_WINDFALL_NOVELTY: u64 = 1 << 2;
const P5_WINDFALL_RARE: u64 = 1 << 3;
const P5_WINDFALL_GENE: u64 = 1 << 4;
const P5_WINDFALL_ALIEN: u64 = 1 << 5;
const P5_NOT_THIS: u64 = 1 << 6;
const P5_DISCARD: u64 = 1 << 7;
const P5_DRAW_EACH_NOVELTY: u64 = 1 << 11;
const P5_DRAW_EACH_RARE: u64 = 1 << 12;
const P5_DRAW_EACH_GENE: u64 = 1 << 13;
const P5_DRAW_EACH_ALIEN: u64 = 1 << 14;
const P5_DRAW_DIFFERENT: u64 = 1 << 17;
const P5_DRAW_EVERY_TWO: u64 = 1 << 31;

/// The Consume-Trade prestige bonus, which the engine offers as a power
/// with a negative card index.
pub(crate) const CONSUME_BONUS: (u64, i32, i32) = (P4_DISCARD_HAND | P4_GET_VP, 1, 2);

/// The Produce phase bonus, likewise offered with a negative card index.
pub(crate) const PRODUCE_BONUS: u64 = P5_WINDFALL_ANY;

fn plural(n: i32) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(crate) fn describe_consume(code: u64, value: i32, times: i32) -> String {
    if code == P4_DRAW {
        return format!("Draw {value}");
    }
    if code == P4_VP {
        return "Take VP".into();
    }
    if code == P4_DRAW_LUCKY {
        return "Draw if lucky".into();
    }
    if code == P4_ANTE_CARD {
        return "Ante card".into();
    }
    if code & P4_CONSUME_3_DIFF != 0 {
        return "Consume 3 kinds".into();
    }
    if code & P4_CONSUME_N_DIFF != 0 {
        return "Consume different kinds".into();
    }
    if code & P4_CONSUME_ALL != 0 {
        return "Consume all goods".into();
    }
    if code & P4_TRADE_ACTION != 0 {
        return if code & P4_TRADE_NO_BONUS != 0 {
            "Trade good (no bonus)".into()
        } else {
            "Trade good".into()
        };
    }

    // Good kinds this power accepts, in GOOD_* order starting at "any".
    let kinds: Vec<&str> = [
        (P4_CONSUME_ANY, 1),
        (P4_CONSUME_NOVELTY, 2),
        (P4_CONSUME_RARE, 3),
        (P4_CONSUME_GENE, 4),
        (P4_CONSUME_ALIEN, 5),
    ]
    .iter()
    .filter(|(bit, _)| code & bit != 0)
    .map(|&(_, good)| GOOD_NAMES[good])
    .collect();
    let named = [P4_CONSUME_NOVELTY, P4_CONSUME_RARE, P4_CONSUME_GENE, P4_CONSUME_ALIEN]
        .iter()
        .zip(&GOOD_NAMES[2..])
        .find(|(bit, _)| code & **bit != 0)
        .map(|(_, name)| format!("{name} "))
        .unwrap_or_default();

    let mut out = if code & P4_DISCARD_HAND != 0 {
        "Consume from hand for ".to_string()
    } else if code & P4_CONSUME_TWO != 0 {
        if kinds.len() > 1 {
            format!("Consume two goods ({} and {}) for ", kinds[0], kinds[1])
        } else {
            format!("Consume two {named}goods for ")
        }
    } else if code & P4_CONSUME_PRESTIGE != 0 {
        "Consume prestige for ".to_string()
    } else {
        format!("Consume {named}good for ")
    };

    let mut cards = 0;
    if code & P4_GET_CARD != 0 {
        cards += 1;
    }
    if code & P4_GET_2_CARD != 0 {
        cards += 2;
    }
    if code & P4_GET_3_CARD != 0 {
        cards += 3;
    }

    let mut rewards = Vec::new();
    if cards > 0 {
        rewards.push(format!("{cards} card{}", plural(cards)));
    }
    if code & P4_GET_VP != 0 {
        rewards.push(format!("{value} VP"));
    }
    if code & P4_GET_PRESTIGE != 0 {
        rewards.push(format!("{value} prestige"));
    }
    out.push_str(&rewards.join(" and "));

    if times > 1 {
        out.push_str(&format!(" (x{times})"));
    }
    out
}

pub(crate) fn describe_produce(code: u64, card_name: &str) -> String {
    let mut out = String::new();

    if code & P5_DRAW_EACH_NOVELTY != 0 {
        out.push_str("Draw per Novelty produced");
    } else if code & P5_DRAW_EACH_RARE != 0 {
        out.push_str("Draw per Rare produced");
    } else if code & P5_DRAW_EACH_GENE != 0 {
        out.push_str("Draw per Genes produced");
    } else if code & P5_DRAW_EACH_ALIEN != 0 {
        out.push_str("Draw per Alien produced");
    } else if code & P5_DRAW_DIFFERENT != 0 {
        out.push_str("Draw per kind produced");
    } else if code & P5_DRAW_EVERY_TWO != 0 {
        out.push_str("Draw per 2 goods produced");
    }

    if code & P5_DISCARD != 0 {
        out = "Discard to ".to_string();
    }

    if code & P5_PRODUCE != 0 {
        out.push_str("produce on ");
        out.push_str(card_name);
    } else if code & P5_WINDFALL_ANY != 0 {
        out.push_str("produce on any windfall");
    } else if code & P5_WINDFALL_NOVELTY != 0 {
        out.push_str("produce on Novelty windfall");
    } else if code & P5_WINDFALL_RARE != 0 {
        out.push_str("produce on Rare windfall");
    } else if code & P5_WINDFALL_GENE != 0 && code & P5_NOT_THIS != 0 {
        out.push_str("produce on other Genes windfall");
    } else if code & P5_WINDFALL_GENE != 0 {
        out.push_str("produce on Genes windfall");
    } else if code & P5_WINDFALL_ALIEN != 0 {
        out.push_str("produce on Alien windfall");
    }

    if out.is_empty() {
        return "Use power".into();
    }
    let mut chars = out.chars();
    let first = chars.next().unwrap().to_uppercase().collect::<String>();
    first + chars.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consume_wording() {
        assert_eq!(describe_consume(P4_DRAW, 2, 1), "Draw 2");
        assert_eq!(
            describe_consume(P4_CONSUME_ANY | P4_GET_VP, 1, 2),
            "Consume good for 1 VP (x2)"
        );
        assert_eq!(
            describe_consume(P4_CONSUME_RARE | P4_GET_CARD | P4_GET_VP, 1, 1),
            "Consume Rare good for 1 card and 1 VP"
        );
        assert_eq!(
            describe_consume(P4_CONSUME_GENE | P4_CONSUME_TWO | P4_GET_VP, 3, 1),
            "Consume two Genes goods for 3 VP"
        );
        assert_eq!(
            describe_consume(P4_CONSUME_NOVELTY | P4_CONSUME_RARE | P4_CONSUME_TWO | P4_GET_VP, 2, 1),
            "Consume two goods (Novelty and Rare) for 2 VP"
        );
        let (code, value, times) = CONSUME_BONUS;
        assert_eq!(describe_consume(code, value, times), "Consume from hand for 1 VP (x2)");
        assert_eq!(describe_consume(P4_TRADE_ACTION | P4_TRADE_NO_BONUS, 0, 1), "Trade good (no bonus)");
    }

    #[test]
    fn produce_wording() {
        assert_eq!(describe_produce(P5_PRODUCE, "Spice World"), "Produce on Spice World");
        assert_eq!(
            describe_produce(P5_DISCARD | P5_PRODUCE, "Mining World"),
            "Discard to produce on Mining World"
        );
        assert_eq!(describe_produce(PRODUCE_BONUS, ""), "Produce on any windfall");
        assert_eq!(describe_produce(P5_DRAW_DIFFERENT, ""), "Draw per kind produced");
        assert_eq!(
            describe_produce(P5_WINDFALL_GENE | P5_NOT_THIS, ""),
            "Produce on other Genes windfall"
        );
    }
}
