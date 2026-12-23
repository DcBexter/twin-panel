<h1><img src="packaging/icon.png" alt="" width="44" align="top"> Twin Panel</h1>

[![Version](https://img.shields.io/github/v/release/DcBexter/twin-panel?include_prereleases&label=Version)](../../releases)
[![Build](https://img.shields.io/github/actions/workflow/status/DcBexter/twin-panel/ci.yml?branch=main&label=Build)](../../actions/workflows/ci.yml)
[![Downloads](https://img.shields.io/github/downloads/DcBexter/twin-panel/total?label=Downloads)](../../releases)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-unterst%C3%BCtzen-FF5E5B?logo=kofi&logoColor=white)](https://ko-fi.com/DcBexter)

**Dateimanager mit zwei Fenstern für Windows und Linux**

Kopieren, vergleichen, packen, umbenennen und FTP, alles auch über die Tastatur. Deutsch und Englisch, kostenlos und ohne Anmeldung.

## Herunterladen

Alle Dateien liegen unter [Releases](../../releases).

- **Windows 10/11:** `…-Windows-x64-Setup.exe` starten. Warnt Windows vorher: „Weitere Informationen“ → „Trotzdem ausführen“.
- **Ubuntu ab 24.04, Debian ab 13:** `…-Linux-amd64.deb` herunterladen und mit `sudo apt install ./Twin-Panel-*.deb` installieren.
- **Anderes Linux:** `…-Linux-x86_64.tar.gz` entpacken und `bin/twin-panel` starten. Für 7z-Archive wird zusätzlich `bsdtar` gebraucht.

## So geht’s

| Taste | Wirkung |
|---|---|
| Tab | Seite wechseln |
| Einfg | Datei markieren |
| F3 / F4 | Anzeigen / Bearbeiten |
| F5 / F6 | Auf die andere Seite kopieren / verschieben |
| F7 | Ordner anlegen |
| F8 / Umschalt+F8 | In den Papierkorb / endgültig löschen |
| Strg+F | Mit FTP-Server verbinden |
| F1 | Alle Tastenkürzel |

## Gut zu wissen

- **FTP:** Für eine verschlüsselte Verbindung **FTPS (TLS)** wählen, normales FTP überträgt das Passwort offen. Ein vergessenes Hauptpasswort lässt sich nicht wiederherstellen.
- **Datenschutz:** Das Programm sendet keine Daten und sucht nicht nach Updates. Ins Netz geht es nur für FTP-Verbindungen.
- **Entfernen:** in Windows unter **Einstellungen → Apps**, in Ubuntu und Debian mit `sudo apt remove twin-panel`. Die eigenen Einstellungen bleiben erhalten.

---

[MIT-Lizenz](LICENSE) · [Fehler melden](../../issues) · [Sicherheitslücke melden](SECURITY.md) · [Mitentwickeln](CONTRIBUTING.md)
