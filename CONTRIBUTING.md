# Entwickeln

Rust kommt über [rustup](https://rustup.rs), die Version steht in `rust-toolchain.toml`.

```
cargo run            # starten
cargo test           # Tests
cargo fmt
cargo clippy --all-targets -- -D warnings
```

Unter Linux brauchen einige Archivtests `bsdtar` (Debian/Ubuntu: `libarchive-tools`). Unter Windows übersetzt `cargo` nur den Windows-Teil: Was allein für Linux gilt, prüft man dort oder überlässt es der CI im PR.

Für Bilder der Oberfläche: `twin-panel --screenshot bild.png`, wahlweise mit `--set schluessel=wert`, `--settings farben` (Kennung einer Seite aus `src/conf_data.rs`) oder `--run cm_PackFiles`.

## Aufbau

Fast jedes Modul in `src/` sagt in seinen ersten Zeilen, wofür es da ist. Zum Einstieg:

- `main.rs`: Fenster, Menüs und die beiden Seiten. `cmds.rs`: alle Befehle mit ihren Namen (`cm_…`).
- `fsops.rs` und `filejob.rs`: Dateien lesen, kopieren, verschieben, löschen. `work.rs`: was länger dauert und deshalb in einem Thread läuft.
- `conf_data.rs`: Seiten und Vorgaben der Einstellungen. `conf.rs`: ihr Fenster.
- `e2e*.rs`: Tests, die das ganze Programm ohne sichtbares Fenster bedienen.

## Prüfungen

- **CI** (`.github/workflows/ci.yml`): Format, Clippy und Tests auf Windows und Linux, bei jedem PR und auf `main`.
- **Gemeinsamer Ablauf**: Die Schritte von CI und Release stehen in [rust-bausteine](https://github.com/DcBexter/rust-bausteine/tree/main/ablauf), auch der gemeinsame Teil des Setups. Hier steht nur, was Twin Panel eigen ist, der Rest wird dort geändert.
- **SonarQube**: `pwsh tools/sonar.ps1`, braucht Docker und Node, läuft auf dem eigenen Rechner.
- **Tempo**: `cargo test --release large_folder_timing -- --ignored --nocapture` misst Listen mit 50.000 Dateien.
- **Renovate** sammelt Updates einmal im Monat. Sicherheitsupdates kommen sofort.

## Release

Änderungen sammeln sich auf `main`. Ein Release entsteht nur auf Zuruf, dabei vergibt der Ablauf die Nummer und den Tag:

```
gh workflow run release.yml -f veroeffentlichen=true
```

Was für die Nummer und die Neuerungen in den PR gehört, steht in [AGENTS.md](AGENTS.md) und gilt für alle.

`release.yml` testet, baut, installiert und entfernt jedes Paket (Windows, Ubuntu, Debian, Fedora, openSUSE) und veröffentlicht. Installierte Programme bieten die neue Version danach von selbst an. Ohne `veroeffentlichen` macht der Workflow dasselbe, ohne etwas zu veröffentlichen, sinnvoll nach Änderungen an `packaging/`: `gh workflow run release.yml --ref <Branch>`. Selbst gebaute Programme tragen die Nummer 0.0.0 und suchen nicht von allein nach Updates.
