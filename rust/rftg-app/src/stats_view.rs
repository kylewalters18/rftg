//! The statistics screen: summaries and charts over the recorded games,
//! the list of games, and the details of one game.

use dioxus::prelude::*;

use crate::images;
use crate::stats::{
    format_date, to_csv, CardStat, Filter, GameRecord, Outcome, Setup, Summary, VpSources,
};
use crate::storage;

/// Series colors, in fixed order: the player first, then opponents by seat.
/// Checked for color-blind separation against the dark surface.
const SERIES: [&str; 6] = ["#3d8ae0", "#bb7f22", "#9a72d8", "#3f9c4a", "#cf5f9a", "#8d8f2a"];
const YOU: &str = SERIES[0];
const THEM: &str = SERIES[1];

/// Score sources, in stacking order.
const SOURCES: [(&str, &str); 4] = [
    ("VP chips", SERIES[0]),
    ("Card VP", SERIES[1]),
    ("Bonuses & goals", SERIES[2]),
    ("Prestige", SERIES[3]),
];

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

fn signed(x: f64) -> String {
    if x > 0.0 { format!("+{x:.1}") } else { format!("{x:.1}") }
}

fn outcome_label(o: Outcome) -> &'static str {
    match o {
        Outcome::Won => "Won",
        Outcome::Lost => "Lost",
        Outcome::Abandoned => "Abandoned",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CardSort {
    Games,
    WinRate,
    Score,
}

#[component]
pub fn StatsView(history: ReadSignal<Vec<GameRecord>>, open: Callback<String>) -> Element {
    let mut setup = use_signal(|| None::<Setup>);
    let mut assisted = use_signal(|| true);
    let mut abandoned = use_signal(|| false);
    let mut selected = use_signal(|| None::<String>);
    let mut card_sort = use_signal(|| CardSort::Games);
    let mut min_games = use_signal(|| 1u32);
    let mut notice = use_signal(|| None::<String>);

    let all = history.read();
    let mut setups: Vec<Setup> = all.iter().map(GameRecord::setup).collect();
    setups.sort();
    setups.dedup();

    let filter = Filter {
        setup: setup(),
        include_assisted: assisted(),
        include_abandoned: abandoned(),
    };
    let games: Vec<GameRecord> = all.iter().filter(|r| filter.admits(r)).cloned().collect();
    let summary = Summary::compute(&games);
    let path = storage::history_path().map(|p| p.display().to_string()).unwrap_or_default();

    let export = move |json: bool| {
        let games = games_for_export(&history.peek(), &Filter {
            setup: setup(),
            include_assisted: assisted(),
            include_abandoned: abandoned(),
        });
        spawn(async move {
            let (name, text) = if json {
                ("rftg-games.json", serde_json::to_string_pretty(&games).unwrap_or_default())
            } else {
                ("rftg-games.csv", to_csv(&games))
            };
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Export games")
                .set_file_name(name)
                .save_file()
                .await;
            if let Some(file) = picked {
                notice.set(Some(match std::fs::write(file.path(), text) {
                    Ok(()) => format!("Exported {} games to {}", games.len(), file.path().display()),
                    Err(err) => format!("Could not export: {err}"),
                }));
            }
        });
    };

    let detail = selected().and_then(|id| all.iter().find(|r| r.id == id).cloned());
    let finished: Vec<&GameRecord> = games.iter().filter(|r| r.finished()).collect();

    let mut cards: Vec<CardStat> =
        summary.cards.iter().filter(|c| c.games >= min_games()).cloned().collect();
    match card_sort() {
        CardSort::Games => {}
        CardSort::WinRate => cards.sort_by(|a, b| b.win_rate().total_cmp(&a.win_rate()).then(b.games.cmp(&a.games))),
        CardSort::Score => cards.sort_by(|a, b| b.avg_score().total_cmp(&a.avg_score())),
    }
    cards.truncate(40);
    let action_max = summary.actions.iter().map(|a| a.you.max(a.opponents)).fold(0.01, f64::max);

    rsx! {
        div { class: "stats",
            div { class: "stats-toolbar",
                select {
                    class: "select",
                    "aria-label": "Game setup",
                    onchange: move |e| {
                        let key = e.value();
                        setup.set(history.peek().iter().map(GameRecord::setup).find(|s| s.key() == key));
                    },
                    option { value: "", selected: setup().is_none(), "All setups" }
                    for s in setups.iter() {
                        option { key: "{s.key()}", value: "{s.key()}", selected: setup() == Some(*s), "{s.label()}" }
                    }
                }
                label { class: "toggle", title: "Include games where the AI made some of your decisions",
                    input { r#type: "checkbox", checked: assisted(), onchange: move |e| assisted.set(e.checked()) }
                    "AI-assisted games"
                }
                label { class: "toggle", title: "Include games given up before the end",
                    input { r#type: "checkbox", checked: abandoned(), onchange: move |e| abandoned.set(e.checked()) }
                    "Abandoned games"
                }
                span { class: "grow" }
                if let Some(text) = notice() {
                    span { class: "stats-notice", "{text}" }
                }
                button { class: "btn", disabled: games.is_empty(), onclick: move |_| export(false), "Export CSV" }
                button { class: "btn", disabled: games.is_empty(), onclick: move |_| export(true), "Export JSON" }
            }

            if all.is_empty() {
                div { class: "stats-empty",
                    p { class: "big", "No games recorded yet" }
                    p { "Every game you finish is recorded here: scores, actions round by round, tableaus and more." }
                    p { class: "muted", "Kept in {path}" }
                }
            } else {
                section { class: "kpis",
                    Tile { label: "Games", value: summary.games.to_string(),
                        sub: if summary.abandoned > 0 { format!("+{} abandoned", summary.abandoned) } else { String::new() } }
                    Tile { label: "Win rate", value: pct(summary.win_rate()), sub: format!("{} won", summary.wins) }
                    Tile { label: "Avg score", value: format!("{:.1}", summary.avg_score), sub: format!("best {}", summary.best_score.unwrap_or(0)) }
                    Tile { label: "Avg margin", value: signed(summary.avg_margin), sub: format!("opponent {:.1}", summary.avg_opponent) }
                    Tile { label: "Streak",
                        value: match summary.streak { 0 => "-".to_string(), n if n > 0 => format!("{n} W"), n => format!("{} L", -n) },
                        sub: format!("longest {} W", summary.longest_win_streak) }
                    Tile { label: "Avg rounds", value: format!("{:.1}", summary.avg_rounds), sub: String::new() }
                    Tile { label: "Per decision", value: format!("{:.1}s", summary.avg_think_secs), sub: format!("{:.1} undos/game", summary.undos_per_game) }
                }

                div { class: "stats-grid",
                    Panel { title: "Score by game", wide: true,
                        if finished.is_empty() {
                            p { class: "muted", "No finished games match." }
                        } else {
                            LineChart {
                                series: vec![
                                    Series { name: "You".into(), color: YOU.into(), values: finished.iter().map(|r| r.you().map_or(0.0, |p| p.score as f64)).collect() },
                                    Series { name: "Best opponent".into(), color: THEM.into(), values: finished.iter().map(|r| r.best_opponent().map_or(0.0, |p| p.score as f64)).collect() },
                                ],
                                x_label: "Game".to_string(),
                                tips: finished.iter().enumerate().map(|(i, r)| format!(
                                    "Game {} · {} · {}\nYou {} – {} opponent",
                                    i + 1,
                                    format_date(r.finished_at),
                                    outcome_label(r.outcome),
                                    r.you().map_or(0, |p| p.score),
                                    r.best_opponent().map_or(0, |p| p.score),
                                )).collect::<Vec<_>>(),
                            }
                        }
                    }
                    Panel { title: "Where the points came from", wide: false,
                        SourceBars { you: summary.you_sources, them: summary.opponent_sources }
                    }
                    Panel { title: "Actions chosen (share of rounds)", wide: false,
                        if summary.actions.is_empty() {
                            p { class: "muted", "No rounds recorded." }
                        } else {
                            div { class: "legend",
                                span { class: "key", i { style: "background: {YOU}" } "You" }
                                span { class: "key", i { style: "background: {THEM}" } "AI" }
                            }
                            div { class: "hbars",
                                for a in summary.actions.iter() {
                                    div { key: "{a.name}", class: "hbar-row",
                                        span { class: "hbar-label", "{a.name}" }
                                        div { class: "hbar-pair",
                                            div { class: "hbar", title: "You: {pct(a.you)} of rounds",
                                                i { style: "width: {a.you / action_max * 100.0}%; background: {YOU}" }
                                                span { "{pct(a.you)}" }
                                            }
                                            div { class: "hbar", title: "AI: {pct(a.opponents)} of rounds",
                                                i { style: "width: {a.opponents / action_max * 100.0}%; background: {THEM}" }
                                                span { "{pct(a.opponents)}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Panel { title: "Start worlds", wide: false,
                        CardTable { cards: summary.start_worlds.clone() }
                    }
                    Panel { title: "Cards in your final tableau", wide: false,
                        div { class: "panel-tools",
                            select {
                                class: "select small",
                                "aria-label": "Sort cards by",
                                onchange: move |e| card_sort.set(match e.value().as_str() {
                                    "win" => CardSort::WinRate,
                                    "score" => CardSort::Score,
                                    _ => CardSort::Games,
                                }),
                                option { value: "games", selected: card_sort() == CardSort::Games, "Most played" }
                                option { value: "win", selected: card_sort() == CardSort::WinRate, "Best win rate" }
                                option { value: "score", selected: card_sort() == CardSort::Score, "Best avg score" }
                            }
                            select {
                                class: "select small",
                                "aria-label": "Minimum games",
                                onchange: move |e| min_games.set(e.value().parse().unwrap_or(1)),
                                for n in [1u32, 3, 5, 10] {
                                    option { key: "{n}", value: "{n}", selected: min_games() == n, {if n == 1 { "In any game".to_string() } else { format!("In ≥ {n} games") }} }
                                }
                            }
                        }
                        CardTable { cards }
                    }
                }

                Panel { title: "Games", wide: true,
                    div { class: "table-wrap",
                        table { class: "data games",
                            thead {
                                tr {
                                    th { "Date" } th { "Setup" } th { "Result" }
                                    th { class: "num", "You" } th { class: "num", "Opp" } th { class: "num", "Margin" }
                                    th { class: "num", "Rounds" } th { "Start world" } th { class: "num", "Cards" }
                                    th { class: "num", "Undos" } th { "Notes" }
                                }
                            }
                            tbody {
                                for r in games.iter().rev() {
                                    GameRow {
                                        key: "{r.id}",
                                        record: r.clone(),
                                        selected: selected() == Some(r.id.clone()),
                                        pick: move |id: String| {
                                            if selected.peek().as_deref() == Some(id.as_str()) {
                                                selected.set(None)
                                            } else {
                                                selected.set(Some(id))
                                            }
                                        },
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(record) = detail {
                    GameDetail { record, open, close: move |_| selected.set(None) }
                }

                p { class: "muted footnote", "Every game is kept in full in {path} (one JSON record per line), including the save to replay it." }
            }
        }
    }
}

fn games_for_export(all: &[GameRecord], filter: &Filter) -> Vec<GameRecord> {
    all.iter().filter(|r| filter.admits(r)).cloned().collect()
}

#[component]
fn Tile(label: &'static str, value: String, sub: String) -> Element {
    rsx! {
        div { class: "kpi",
            span { class: "kpi-label", "{label}" }
            b { class: "kpi-value", "{value}" }
            span { class: "kpi-sub", "{sub}" }
        }
    }
}

#[component]
fn Panel(title: &'static str, wide: bool, children: Element) -> Element {
    rsx! {
        section { class: if wide { "panel wide" } else { "panel" },
            h2 { "{title}" }
            {children}
        }
    }
}

#[component]
fn CardTable(cards: Vec<CardStat>) -> Element {
    rsx! {
        if cards.is_empty() {
            p { class: "muted", "Nothing yet." }
        } else {
            div { class: "table-wrap short",
                table { class: "data",
                    thead {
                        tr { th { "Card" } th { class: "num", "Games" } th { class: "num", "Win %" } th { class: "num", "Avg score" } }
                    }
                    tbody {
                        for c in cards.iter() {
                            tr { key: "{c.name}",
                                td {
                                    span { class: "card-chip", title: "{c.name}",
                                        if c.design >= 0 {
                                            img { src: images::card_url(c.design), alt: "", "onerror": "this.style.display='none'" }
                                        }
                                        "{c.name}"
                                    }
                                }
                                td { class: "num", "{c.games}" }
                                td { class: "num", "{pct(c.win_rate())}" }
                                td { class: "num", "{c.avg_score():.1}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Average score by source, you against the AI players, as stacked bars.
#[component]
fn SourceBars(you: VpSources, them: VpSources) -> Element {
    let max = you.total().max(them.total()).max(1.0);
    let parts = |s: VpSources| [s.chips, s.cards, s.bonus, s.prestige];
    let rows = [("You", parts(you), you.total()), ("AI", parts(them), them.total())];
    rsx! {
        div { class: "legend",
            for (name, color) in SOURCES {
                span { key: "{name}", class: "key", i { style: "background: {color}" } "{name}" }
            }
        }
        div { class: "stack-rows",
            for (who, values, total) in rows {
                div { key: "{who}", class: "stack-row",
                    span { class: "hbar-label", "{who}" }
                    div { class: "stack",
                        for (i, v) in values.iter().enumerate() {
                            if *v > 0.0 {
                                i {
                                    key: "{i}",
                                    style: "width: {v / max * 100.0}%; background: {SOURCES[i].1}",
                                    title: "{SOURCES[i].0}: {v:.1}",
                                }
                            }
                        }
                    }
                    b { class: "stack-total", "{total:.1}" }
                }
            }
        }
        table { class: "data compact",
            thead { tr { th {} for (name, _) in SOURCES { th { key: "{name}", class: "num", "{name}" } } } }
            tbody {
                for (who, values, _) in rows {
                    tr { key: "{who}", td { "{who}" } for (i, v) in values.iter().enumerate() { td { key: "{i}", class: "num", "{v:.1}" } } }
                }
            }
        }
    }
}

#[component]
fn GameRow(record: GameRecord, selected: bool, pick: Callback<String>) -> Element {
    let you = record.you().cloned();
    let opp = record.best_opponent().cloned();
    let date = format_date(record.finished_at);
    let margin = record.margin().map(|m| if m > 0 { format!("+{m}") } else { m.to_string() }).unwrap_or_default();
    let mut notes = Vec::new();
    if record.assisted() {
        notes.push(format!("AI made {} decisions", record.ai_decisions));
    }
    if record.source == crate::stats::Source::Loaded {
        notes.push("loaded".to_string());
    }
    let id = record.id.clone();
    let result_class = match record.outcome {
        Outcome::Won => "pill won",
        Outcome::Lost => "pill lost",
        Outcome::Abandoned => "pill",
    };

    rsx! {
        tr {
            class: if selected { "row selected" } else { "row" },
            tabindex: "0",
            onclick: move |_| pick.call(id.clone()),
            td { "{date}" }
            td { "{record.setup().label()}" }
            td { span { class: "{result_class}", {outcome_label(record.outcome)} } }
            td { class: "num", {you.as_ref().map(|p| p.score.to_string())} }
            td { class: "num", {opp.as_ref().map(|p| p.score.to_string())} }
            td { class: "num", "{margin}" }
            td { class: "num", "{record.rounds}" }
            td { {you.as_ref().and_then(|p| p.start_world.clone())} }
            td { class: "num", {you.as_ref().map(|p| p.tableau.len().to_string())} }
            td { class: "num", "{record.undos}" }
            td { class: "muted", {notes.join(", ")} }
        }
    }
}

/// Everything about one game.
#[component]
fn GameDetail(record: GameRecord, open: Callback<String>, close: Callback<()>) -> Element {
    let colors: Vec<&str> = {
        let mut next = 1;
        record
            .players
            .iter()
            .map(|p| {
                if p.is_you {
                    YOU
                } else {
                    next += 1;
                    SERIES[(next - 1).min(SERIES.len() - 1)]
                }
            })
            .collect()
    };
    let series: Vec<Series> = record
        .players
        .iter()
        .enumerate()
        .map(|(seat, p)| Series {
            name: p.name.clone(),
            color: colors[seat].to_string(),
            values: record
                .round_log
                .iter()
                .map(|r| r.players.get(seat).map_or(0.0, |rp| rp.score as f64))
                .collect(),
        })
        .collect();
    let tips: Vec<String> = record
        .round_log
        .iter()
        .map(|r| {
            let lines: Vec<String> = record
                .players
                .iter()
                .zip(&r.players)
                .map(|(p, rp)| format!("{}: {} VP ({})", p.name, rp.score, rp.actions.join(", ")))
                .collect();
            format!("Round {}\n{}", r.round, lines.join("\n"))
        })
        .collect();
    let save = record.save.clone();
    let think = record.think_ms as f64 / 1000.0;
    let decisions: Vec<(String, u32)> = record.decisions.iter().map(|(k, v)| (k.clone(), *v)).collect();

    rsx! {
        section { class: "panel wide detail",
            div { class: "detail-head",
                h2 { "Game of {format_date(record.finished_at)} · {record.setup().label()} · {outcome_label(record.outcome)}" }
                span { class: "grow" }
                button {
                    class: "btn",
                    disabled: save.is_empty(),
                    title: "Load this game to look at the final position (or undo into it)",
                    onclick: move |_| open.call(save.clone()),
                    "Open game"
                }
                button { class: "btn ghost", onclick: move |_| close.call(()), "Close" }
            }
            p { class: "muted",
                "Seed {record.seed} · {record.rounds} rounds · {record.own_decisions()} decisions by you, {record.ai_decisions} by the AI · "
                "{record.undos} undos, {record.redos} redos · {think:.0}s thinking"
            }

            div { class: "detail-grid",
                div {
                    h3 { "Score by round" }
                    if record.round_log.is_empty() {
                        p { class: "muted", "No rounds recorded." }
                    } else {
                        LineChart { series, x_label: "Round".to_string(), tips }
                    }
                }
                div {
                    h3 { "Final scores" }
                    table { class: "data compact",
                        thead {
                            tr {
                                th { "Player" } th { class: "num", "Total" } th { class: "num", "Chips" } th { class: "num", "Cards" }
                                th { class: "num", "Bonus" } th { class: "num", "Prestige" } th { class: "num", "Military" }
                                th { class: "num", "Worlds" } th { class: "num", "Devs" }
                            }
                        }
                        tbody {
                            for (seat, p) in record.players.iter().enumerate() {
                                tr { key: "{seat}",
                                    td {
                                        span { class: "key", i { style: "background: {colors[seat]}" } "{p.name}" }
                                        if p.winner { span { class: "pill won", "winner" } }
                                    }
                                    td { class: "num", b { "{p.score}" } }
                                    td { class: "num", "{p.vp_chips}" }
                                    td { class: "num", "{p.card_vp}" }
                                    td { class: "num", "{p.bonus_vp}" }
                                    td { class: "num", "{p.prestige}" }
                                    td { class: "num", "{p.military}" }
                                    td { class: "num", "{p.worlds}" }
                                    td { class: "num", "{p.developments}" }
                                }
                            }
                        }
                    }
                    if !decisions.is_empty() {
                        h3 { "Your decisions" }
                        p { class: "muted",
                            {decisions.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(" · ")}
                        }
                    }
                }
            }

            h3 { "Round by round" }
            div { class: "table-wrap short",
                table { class: "data compact",
                    thead {
                        tr {
                            th { class: "num", "Round" }
                            th { "Phases" }
                            for p in record.players.iter() {
                                th { key: "{p.name}", "{p.name}" }
                            }
                            th { class: "num", "Pool" }
                        }
                    }
                    tbody {
                        for r in record.round_log.iter() {
                            tr { key: "{r.round}",
                                td { class: "num", "{r.round}" }
                                td { class: "muted", {r.phases.join(", ")} }
                                for (seat, rp) in r.players.iter().enumerate() {
                                    td { key: "{seat}",
                                        {rp.actions.join(" + ")}
                                        span { class: "muted", " · {rp.score} VP, {rp.worlds}w/{rp.developments}d, {rp.hand_size} in hand" }
                                    }
                                }
                                td { class: "num", "{r.vp_pool}" }
                            }
                        }
                    }
                }
            }

            h3 { "Final tableaus" }
            for (seat, p) in record.players.iter().enumerate() {
                div { key: "{seat}", class: "tableau-row",
                    span { class: "key", i { style: "background: {colors[seat]}" } "{p.name}" }
                    div { class: "chips",
                        for (i, c) in p.tableau.iter().enumerate() {
                            span {
                                key: "{i}",
                                class: if c.kind == "world" { "card-chip world" } else { "card-chip" },
                                title: "{c.name} · cost {c.cost}, {c.vp} VP",
                                img { src: images::card_url(c.design), alt: "", "onerror": "this.style.display='none'" }
                                "{c.name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Line chart
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub color: String,
    pub values: Vec<f64>,
}

/// A step size giving about five gridlines up to `max`.
fn nice_step(max: f64) -> f64 {
    let raw = (max / 5.0).max(1.0);
    let mag = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag)
}

/// Lines over a shared x axis (games or rounds), with a tooltip and
/// crosshair for each x.
#[component]
fn LineChart(series: Vec<Series>, x_label: String, tips: Vec<String>) -> Element {
    const W: f64 = 640.0;
    const H: f64 = 220.0;
    const LEFT: f64 = 34.0;
    const RIGHT: f64 = 10.0;
    const TOP: f64 = 10.0;
    const BOTTOM: f64 = 24.0;

    let n = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    let max = series.iter().flat_map(|s| s.values.iter().copied()).fold(0.0, f64::max);
    let step = nice_step(max);
    let top = (max / step).ceil().max(1.0) * step;
    let plot_w = W - LEFT - RIGHT;
    let plot_h = H - TOP - BOTTOM;
    let x = move |i: usize| if n <= 1 { LEFT + plot_w / 2.0 } else { LEFT + plot_w * i as f64 / (n - 1) as f64 };
    let y = move |v: f64| TOP + plot_h * (1.0 - v / top);
    let ticks: Vec<f64> = (0..=((top / step) as usize)).map(|k| k as f64 * step).collect();
    let label_every = (n / 12).max(1);
    let band = if n <= 1 { plot_w } else { plot_w / (n - 1) as f64 };
    let markers = n <= 40;

    rsx! {
        div { class: "legend",
            for s in series.iter() {
                span { key: "{s.name}", class: "key", i { style: "background: {s.color}" } "{s.name}" }
            }
        }
        svg { class: "chart", view_box: "0 0 {W} {H}", role: "img", "aria-label": "{x_label} chart",
            for t in ticks.iter() {
                g { key: "{t}",
                    line { class: "grid", x1: "{LEFT}", x2: "{W - RIGHT}", y1: "{y(*t)}", y2: "{y(*t)}" }
                    text { class: "axis", x: "{LEFT - 6.0}", y: "{y(*t) + 3.5}", text_anchor: "end", "{t}" }
                }
            }
            for i in (0..n).filter(|i| i % label_every == 0 || *i == n - 1) {
                text { key: "{i}", class: "axis", x: "{x(i)}", y: "{H - 8.0}", text_anchor: "middle", "{i + 1}" }
            }
            for s in series.iter() {
                polyline {
                    key: "{s.name}",
                    class: "line",
                    stroke: "{s.color}",
                    points: s.values.iter().enumerate().map(|(i, v)| format!("{:.1},{:.1}", x(i), y(*v))).collect::<Vec<_>>().join(" "),
                }
            }
            if markers {
                for s in series.iter() {
                    for (i, v) in s.values.iter().enumerate() {
                        circle { key: "{s.name}-{i}", class: "dot", cx: "{x(i)}", cy: "{y(*v)}", r: "3.5", fill: "{s.color}" }
                    }
                }
            }
            // Hover targets: one band per x, wider than the marks.
            for i in 0..n {
                g { key: "hit-{i}", class: "hit",
                    line { class: "crosshair", x1: "{x(i)}", x2: "{x(i)}", y1: "{TOP}", y2: "{TOP + plot_h}" }
                    rect { x: "{(x(i) - band / 2.0).max(LEFT)}", y: "{TOP}", width: "{(x(i) + band / 2.0).min(W - RIGHT) - (x(i) - band / 2.0).max(LEFT)}", height: "{plot_h}", fill: "transparent",
                        title { {tips.get(i).cloned().unwrap_or_default()} }
                    }
                }
            }
        }
    }
}
