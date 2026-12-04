# Vapourfly

Cross-platform Rust CLI and GPUI desktop app for Steam library playlists and metadata management.

- Run `mise run gate` before every push (`hk.pkl` enforces this on `pre-push`).
- Keep this single root `AGENTS.md`; never add `CLAUDE.md`, `GEMINI.md`, `.cursorrules`, `.windsurfrules`, or `.clinerules`.
- Standards baseline: `thedavidweng/home` (`docs/standards.md`).
- Domain vocabulary lives in [GLOSSARY.md](GLOSSARY.md); architectural decisions live in [docs/adr/](docs/adr/).
- Verify changes with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.
