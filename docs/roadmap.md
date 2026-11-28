# Shortcut Roadmap

Concise plan for upcoming polish, distribution, and platform capabilities.

## Distribution & Signing

- **Apple Developer ID & Notarization** — Enroll in the Apple Developer Program, replace the persistent self-signed signing certificate (`Kihana Shortcut Signing`) with a `Developer ID Application` certificate, and enable `xcrun notarytool` + `xcrun stapler` in `.github/workflows/release.yml`. Removes the first-launch Gatekeeper warning while continuing to preserve macOS Accessibility & Screen Recording permissions across in-app updates.
- **Universal macOS binary (`arm64` + `x86_64`)** — Optional universal build matrix if Intel Mac support is needed.
- **Homebrew Cask** — Add `kihana-labs/homebrew-tap` so users can also install via `brew install --cask shortcut`.

## Core & UX

- **Launch at Login** — Native `SMAppService` toggle in Settings → General so Shortcut starts automatically after reboot.
- **Configurable Capture Directory** — Optional Save Folder setting in Settings → Plugins → Screenshots (default `~/.kihana/shortcut/screenshots/`).
- **Interactive Area Recording** — Native selection overlay for `rec` to pick an arbitrary screen region in addition to active display (`rec`) and frontmost window (`recw`).

## Ecosystem & Telemetry-Free Metrics

- **Kihana Update Relay (Optional)** — Lightweight Cloudflare Worker + R2 release mirror (`releases.kihana.dev`) for fast edge downloads and privacy-preserving version/download trends across future Kihana products.
