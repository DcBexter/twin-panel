# Entwickeln

Rust kommt über [rustup](https://rustup.rs), die Version steht in `rust-toolchain.toml`.

```
cargo run            # starten
cargo test           # Tests
cargo fmt
cargo clippy --all-targets -- -D warnings
```

Unter Linux brauchen einige Archivtests `bsdtar` (Debian/Ubuntu: `libarchive-tools`).

Für Bilder der Oberfläche: `twin-panel --screenshot bild.png`, wahlweise mit `--set schluessel=wert`, `--settings farben` (Kennung einer Seite aus `src/conf_data.rs`) oder `--run cm_PackFiles`.

## Prüfungen

- **CI** (`.github/workflows/ci.yml`): Format, Clippy und Tests auf Windows und Linux, bei jedem PR und auf `main`.
- **Gemeinsamer Ablauf**: Die Schritte von CI und Release stehen in [rust-bausteine](https://github.com/DcBexter/rust-bausteine/tree/main/ablauf), auch der gemeinsame Teil des Setups. Hier steht nur, was Twin Panel eigen ist, der Rest wird dort geändert.
- **SonarQube**: `pwsh tools/sonar.ps1`, braucht Docker und Node, läuft auf dem eigenen Rechner.
- **Tempo**: `cargo test --release large_folder_timing -- --ignored --nocapture` misst Listen mit 50.000 Dateien.
- **Renovate** sammelt Updates einmal im Monat. Sicherheitsupdates und neue Versionen der gemeinsamen Teile kommen sofort.

## Release

`version` in `Cargo.toml` erhöhen, `cargo check` ausführen (aktualisiert `Cargo.lock`), die Neuerungen in `packaging/neuerungen.md` unter „## Neu in X.Y.Z“ und „## New in X.Y.Z“ beschreiben und per PR nach `main` bringen. **Mit dem Merge geht die Version hinaus**, der Tag entsteht dabei von selbst.

`release.yml` testet, baut, installiert und entfernt jedes Paket und veröffentlicht. Von Hand gestartet macht der Workflow dasselbe ohne Veröffentlichung: `gh workflow run release.yml --ref <Branch>`.
