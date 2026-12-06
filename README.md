# shortcut

A minimalist, GPU-accelerated macOS command launcher built with [gpui-ce](https://github.com/gpui-ce/gpui-ce) — combining instant two-keystroke leader keys and inline argument chips with a lean, declarative plugin architecture.

## Install

Download the latest Apple Silicon release from [GitHub Releases](https://github.com/kihana-labs/shortcut/releases):

1. Open `Shortcut-<version>-arm64.dmg` (or unzip `Shortcut-<version>-arm64.zip`) and drag **Shortcut.app** into `/Applications`.
2. Because releases are currently ad-hoc signed (no Apple Developer notarization yet), clear macOS Gatekeeper quarantine once before first launch:
   ```bash
   xattr -cr /Applications/Shortcut.app
   ```
3. Launch **Shortcut** — it runs quietly in the macOS menu bar and opens with `⌘⇧K`.

### macOS Permissions

Shortcut only requests permissions for the plugins that need them:

- **Accessibility** (*System Settings → Privacy & Security → Accessibility*) — required by **Window Management** (`wl`, `wr`, `wm`, `win`, etc.) to move and resize other apps' windows. You can trigger the macOS prompt directly from **Settings → Plugins → Window Management**.
- **Screen Recording** (*System Settings → Privacy & Security → Screen & System Audio Recording*) — required by **Screenshots** (`ss`, `ssf`, `rec`) to capture windows, areas, and screen recordings.

## Philosophy

- **Super-lean core**: Owns only native macOS windowing (`NSPanel` + Menu Bar Tray), keyboard ergonomics, fuzzy/leader-key routing, inline argument chips, and declarative view rendering. Zero built-in domain logic.
- **Everything is a plugin**: URL shortcuts, developer utilities, app launchers, and custom workflows all implement the exact same zero-UI `shortcut-sdk` contract.
- **Curated & secure**: All plugins live in-repo under MIT license and are reviewed via pull requests.
- **Minimalist by default**: Runs quietly in your macOS menu bar (`⌘`), opens as a compact frosted floating bar (`⌘⇧K`) over any window or full-screen Space, and expands cleanly downward without jumping.

## Architecture

```text
crates/
├── shortcut-sdk/     # Zero-UI plugin trait, declarative Views, Effects, and JSON wire protocol
├── shortcut-core/    # PluginRegistry, leader-key/fuzzy matcher, LauncherSession, Settings, ScriptPlugin
└── shortcut-app/     # Thin GPUI-CE shell: floating NSPanel, macOS Menu Bar Tray, floating HUD

plugins/
├── quicklinks/       # Native Rust plugin: instant leader-key URL shortcuts + {} placeholders
├── snippets/         # Native Rust plugin: multiline text & AI prompt templates ({}, {name}, {clipboard})
├── caffeinate/       # Native Rust plugin: keep Mac awake (caffeinate -d/-i) with quick timer presets
├── clipboard/        # Native Rust plugin: minimal text & image clipboard history with thumbnails & pins
├── screenshots/      # Native Rust plugin: screenshots & ≤60s screen recordings with auto-compression
├── window-manager/   # Native Rust plugin: window snapping, cycling, gaps, multi-display & restore
├── ports/            # Native Rust plugin: listening dev servers with project, branch & stop/open actions
└── utilities/        # Curated script plugin (Python): UUID, Base64, URL encode/decode, SHA-256 & timestamps

scripts/
└── bundle-macos.sh   # Builds a production Shortcut.app bundle (LSUIElement = true)
```

## Keyboard Ergonomics

| Key | Behavior |
| --- | --- |
| `⌘⇧K` *(configurable)* | Toggle floating launcher on active display |
| Type leader key + `↵` | Execute immediately (e.g. `g` → Google, `uuid` → copy UUID) |
| `Space` / `Tab` | Enter inline argument chips or advance to the next placeholder |
| `Backspace` (empty) / `⇧Tab` | Step back to the previous argument chip or root search |
| `↓` (on empty bar) | Peek at all registered commands |
| `↑` / `↓` or `Ctrl+P` / `Ctrl+N` | Navigate commands, list items, or actions (with auto-scroll) |
| `⌘K` | Open the minimalist Action Panel for the focused item |
| `⌘I`, `⌘C`, `⌘E` | Directly trigger matching view action shortcuts |
| `Esc` | Close Action Panel → pop view → exit args → clear query → hide |

## Configuration

All user files live in `~/.kihana/shortcut/` (override with `SHORTCUT_CONFIG_DIR`):

- **`~/.kihana/shortcut/settings.json`** — Core settings (auto-created on first launch):
  ```json
  {
    "hotkey": "Cmd+Shift+K",
    "max_visible_results": 7,
    "script_timeout_ms": 5000,
    "hide_on_blur": true
  }
  ```
- **`~/.kihana/shortcut/quicklinks.json`** — Quicklinks config (seeded with starter shortcuts and editable directly in Settings).
- **`~/.kihana/shortcut/snippets.json`** — Reusable multiline text & AI prompt snippets (seeded with starter prompts and editable directly in Settings).
- **`~/.kihana/shortcut/caffeinate.json`**, **`window-manager.json`**, **`ports.json`**, **`clipboard/`**, **`screenshots/`** — Plugin settings and local capture history.

*(Existing `~/.shortcut/` directories are automatically migrated to `~/.kihana/shortcut/` on first launch.)*

Use the native macOS menu bar icon (`⌘`) to **Toggle Shortcut**, **Reload Plugins**, **Open Config Folder**, **Edit Settings**, or **Quit**.

## Build & Run

```bash
# Run unit & integration tests
cargo test --workspace

# Run in development
cargo run -p shortcut-app

# Build a standalone macOS Shortcut.app bundle (dist/Shortcut.app)
./scripts/bundle-macos.sh
open dist/Shortcut.app

# Build & package release artifacts (.dmg, .zip, SHA256SUMS.txt)
./scripts/bundle-macos.sh --package
```

## Contributing a Plugin (PR Workflow)

1. **Native Rust plugin** (`plugins/<name>/`):
   - Depend only on `shortcut-sdk` (no GPUI dependency).
   - Implement `shortcut_sdk::Plugin`.
   - Register it in `crates/shortcut-app/src/plugins.rs`.
2. **Protocol script plugin** (`plugins/<name>/`):
   - Add a `plugin.json` manifest (`ScriptPluginManifest`) and executable script.
   - Read one `PluginRequest` JSON object from `stdin` and write one `PluginResponse` JSON object to `stdout` (see `plugins/utilities/`).
   - Register it in `crates/shortcut-app/src/plugins.rs`.

## License

MIT
