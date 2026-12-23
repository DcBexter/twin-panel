<h1><img src="packaging/icon.png" alt="" width="44" align="top"> Twin Panel</h1>

[![Version](https://img.shields.io/github/v/release/DcBexter/twin-panel?label=Version)](../../releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/DcBexter/twin-panel/ci.yml?branch=main&label=Build)](../../actions/workflows/ci.yml)
[![Sicherheit](https://img.shields.io/github/actions/workflow/status/DcBexter/twin-panel/github-code-scanning%2Fcodeql?label=Sicherheit)](../../actions/workflows/github-code-scanning/codeql)
[![Downloads](https://img.shields.io/github/downloads/DcBexter/twin-panel/total?label=Downloads)](../../releases)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-unterst%C3%BCtzen-FF5E5B?logo=kofi&logoColor=white)](https://ko-fi.com/DcBexter)

**Dateimanager mit zwei Fenstern für Windows und Linux**

Kopieren, vergleichen, synchronisieren, packen, umbenennen und FTP, alles auch über die Tastatur. Deutsch und Englisch, kostenlos und ohne Anmeldung.

## Herunterladen

- **Windows 10/11:** [Twin-Panel-Setup.exe](../../releases/latest/download/Twin-Panel-Setup.exe) herunterladen und starten. Danach liegt das Programm auf dem Desktop und im Startmenü. Warnt Windows vorher: „Weitere Informationen“ → „Trotzdem ausführen“.
- **Windows ohne Installation:** [Twin-Panel.exe](../../releases/latest/download/Twin-Panel.exe) herunterladen und starten.
- **Ubuntu ab 24.04, Debian ab 13:** [Twin-Panel-Linux-amd64.deb](../../releases/latest/download/Twin-Panel-Linux-amd64.deb) herunterladen und mit `sudo apt install ./Twin-Panel-Linux-amd64.deb` installieren.
- **Anderes Linux:** [Twin-Panel-Linux-x86_64.tar.gz](../../releases/latest/download/Twin-Panel-Linux-x86_64.tar.gz) entpacken und `bin/twin-panel` starten. Für RAR-, CAB- und ISO-Dateien wird zusätzlich `bsdtar` gebraucht (Debian/Ubuntu: `libarchive-tools`).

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

- **Umstieg von Total Commander:** Findet Twin Panel dessen Einstellungen, bietet es beim ersten Start an, sie zu übernehmen. Später geht das unter **Konfigurieren → Aus Total Commander übernehmen**, unter Linux auch mit einer mitgebrachten `wincmd.ini`. Die Dateien von Total Commander werden nur gelesen. Plugins und FTP-Passwörter kommen nicht mit.
- **Linux:** Dateien öffnen sich in den Standardprogrammen des Systems. Welches Programm das ist, lässt sich in Twin Panel ansehen und ändern.
- **Archive:** ZIP, 7z und TAR lassen sich öffnen und ändern, RAR, ARJ, LHA, CAB und ISO nur öffnen und entpacken.
- **FTP:** Für eine verschlüsselte Verbindung **FTPS (TLS)** wählen, normales FTP überträgt das Passwort offen. Ein vergessenes Hauptpasswort lässt sich nicht wiederherstellen.
- **Updates:** Gibt es eine neue Version, erscheint oben rechts ein blauer Knopf. Macht sie Probleme, führt **Hilfe → Andere Version installieren** zu jeder früheren zurück.
- **Datenschutz:** Ins Internet geht das Programm nur für FTP-Verbindungen und um bei GitHub nach Updates zu suchen. Das lässt sich unter **Hilfe → Über Twin Panel** abschalten.
- **Entfernen:** in Windows unter **Einstellungen → Apps**, in Ubuntu und Debian mit `sudo apt remove twin-panel`. Die eigenen Einstellungen bleiben erhalten.

---

[MIT-Lizenz](LICENSE) · [Lizenzen der Bibliotheken](../../releases/latest/download/LIZENZEN.txt) · [Fehler melden](../../issues) · [Sicherheitslücke melden](SECURITY.md) · [Mitentwickeln](CONTRIBUTING.md)
