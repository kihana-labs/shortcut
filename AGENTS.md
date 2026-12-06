# AGENTS.md

Guidelines for working in this repository. Keep changes minimal, clean, and well-tested.

## Architecture

- **Lean core (`crates/shortcut-sdk`, `crates/shortcut-core`, `crates/shortcut-app`)**: Core owns windowing, keyboard ergonomics, leader-key/fuzzy routing, declarative view rendering, themes, and Settings UI. Keep zero plugin-specific domain logic in core.
- **Curated plugins (`plugins/`)**: All capabilities (Quicklinks, Snippets, Caffeinate, Clipboard, Screenshots, Window Management, Ports, Utilities) implement `shortcut-sdk::Plugin` and never depend on GPUI directly.
- **Self-contained UX**: All user and plugin configuration lives in-app via Settings and persists cleanly under `~/.kihana/shortcut/`.

## Commits

- Use **Conventional Commits** (`feat:`, `fix:`, `refactor:`, `docs:`, `chore:`, `test:`, `perf:`), optionally scoped (e.g. `feat(clipboard): ...`, `fix(snippets): ...`).
- Keep commit subjects concise, imperative, and lean (under 72 characters).

## Verification

Before committing or pushing, ensure the workspace builds, tests pass, and clippy is clean:

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
```
