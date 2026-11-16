# Data files (cards.txt, images.data, network/) are found via the
# current-directory fallback, so the game is launched from src/.

# Build (if needed) and launch the game
run:
    make -C src rftg
    cd src && ./rftg

# Play against the AI in the terminal via the Rust engine bridge
# (e.g. `just cli --players 3`, `just cli --auto --seed 42`)
cli *args:
    cargo run --release --manifest-path rust/Cargo.toml -p rftg-cli -- {{args}}

# Launch the new desktop app (currently a read-only viewer)
app:
    cargo run --release --manifest-path rust/Cargo.toml -p rftg-app

# Run the Rust tests
test-rust:
    cargo test --manifest-path rust/Cargo.toml
