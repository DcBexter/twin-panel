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
- **PR-Titel** (`.github/workflows/pr-titel.yml`): Der Titel beginnt mit der Art der Änderung, siehe unten.
- **SonarQube**: `pwsh tools/sonar.ps1`, braucht Docker und Node, läuft auf dem eigenen Rechner.
- **Tempo**: `cargo test --release large_folder_timing -- --ignored --nocapture` misst Listen mit 50.000 Dateien.
- **Renovate** sammelt Updates einmal im Monat. Sicherheitsupdates kommen sofort und werden als neue Version veröffentlicht.

## Release

Niemand pflegt Versionsnummern oder setzt Tags. Der Titel des PRs entscheidet, sobald er auf `main` liegt:

| Titel | Neue Version |
|---|---|
| `feat: …` | 0.4.4 → 0.5.0 |
| `fix: …`, `perf: …` | 0.4.4 → 0.4.5 |
| `feat!: …` (alte Einstellungen oder Abläufe gehen nicht mehr) | 0.4.4 → 0.5.0, ab 1.0: 1.4.4 → 2.0.0 |
| `docs`, `refactor`, `test`, `build`, `ci`, `chore`, `style`, `revert` | keine, die Änderung kommt mit der nächsten Version |

Gehört eine neue Version dazu, ersetzt der PR den Text in `packaging/neuerungen.md`: Stichpunkte für die Nutzer, ohne Überschrift. Er erscheint im Release und im Update-Dialog. Bleibt die Datei unverändert, steht dort ein allgemeiner Satz.

`release.yml` testet, baut, probiert die Installation aus, setzt den Tag und veröffentlicht. Installierte Programme bieten die neue Version danach von selbst an. Von Hand gestartet baut der Workflow nur die Pakete. Selbst gebaute Programme tragen die Nummer 0.0.0 und suchen nicht von allein nach Updates.
