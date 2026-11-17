use std::env;
use std::path::PathBuf;

/// C sources that make up the rules engine and AI.  `gui.c` (GTK) and the
/// network client/server are deliberately left out.
const SOURCES: &[&str] = &["engine.c", "init.c", "ai.c", "net.c"];

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../src").canonicalize().expect("C source dir");

    let mut build = cc::Build::new();
    for file in SOURCES {
        let path = src.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        build.file(path);
    }
    println!("cargo:rerun-if-changed={}", src.join("rftg.h").display());
    println!("cargo:rerun-if-changed={}", src.join("net.h").display());

    // The upstream code is not warning-clean on modern compilers.
    build.include(&src).warnings(false).compile("rftgcore");

    // Default data directory (cards.txt, network/) for development builds.
    println!("cargo:rustc-env=RFTG_DEFAULT_DATA_DIR={}", src.display());

    let bindings = bindgen::Builder::default()
        .header(src.join("rftg.h").to_str().unwrap())
        .allowlist_type("game|player|card|design|power|decisions|expansion")
        .allowlist_var(
            "library|num_design|ai_func|exp_info|CHOICE_.*|ACT_.*|PHASE_.*|WHERE_.*|\
             TYPE_.*|GOOD_.*|MAX_.*|EXP_.*",
        )
        .allowlist_function(
            "read_cards|init_game|begin_game|game_round|score_game|declare_winner|\
             simple_rand|action_legal|action_legal_adv|payment_callback|goods_legal|\
             consume_hand_chosen|count_player_area|devel_cost|total_military",
        )
        .derive_copy(true)
        .layout_tests(false)
        .generate()
        .expect("generate bindings for rftg.h");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    bindings.write_to_file(out.join("bindings.rs")).expect("write bindings");
}
