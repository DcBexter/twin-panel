# Twin Panel

[![Build](https://github.com/DcBexter/twin-panel/actions/workflows/ci.yml/badge.svg?branch=main)](../../actions/workflows/ci.yml)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-unterst%C3%BCtzen-FF5E5B?logo=kofi&logoColor=white)](https://ko-fi.com/DcBexter)

Dateimanager mit zwei Fenstern für Windows und Linux. Läuft auf Deutsch und Englisch.

## Installieren

Die Dateien liegen unter [Releases](https://github.com/DcBexter/twin-panel/releases).

| System | Datei |
|---|---|
| Windows 10/11 (x64) | `Twin-Panel-…-Windows-x64-Setup.exe`, braucht keine Administratorrechte. Nicht signiert, SmartScreen kann beim ersten Start warnen. |
| Ubuntu ab 24.04, Debian ab 13 | `sudo apt install ./Twin-Panel-…-Linux-amd64.deb` |
| Andere Linux-Systeme (glibc ab 2.39) | `Twin-Panel-…-Linux-x86_64.tar.gz` entpacken, `bin/twin-panel` starten. Für 7z-Archive wird `bsdtar` gebraucht. |

`SHA256SUMS.txt` enthält die Prüfsummen.

## Bedienen

| Taste | Wirkung |
|---|---|
| Tab | Seite wechseln |
| Einfg | Datei markieren |
| F3 / F4 | Anzeigen / Bearbeiten |
| F5 / F6 | Auf die andere Seite kopieren / verschieben |
| F7 | Ordner anlegen |
| F8 / Umschalt+F8 | In den Papierkorb / endgültig löschen |
| Strg+F | FTP-Verbindungen |
| F1 | Alle Tastenkürzel |

**Prüfsummen:** Dateien markieren, dann **Dateien → Erzeuge Prüfsummen**. Zum Vergleichen die erzeugte Liste markieren und **Dateien → Verifiziere Prüfsummen** wählen.

**FTPS:** In der Verbindung **FTPS (TLS)** wählen. Port 21 verwendet explizites, Port 990 implizites TLS. Normales FTP überträgt das Passwort unverschlüsselt.

**Passwörter:** Twin Panel fragt bei jeder Verbindung. Wer speichern will, entfernt das Häkchen bei **Bei jeder Verbindung fragen**. Das Passwort schützt dann das Windows-Konto oder ein eigenes Hauptpasswort ab zwölf Zeichen. Ein vergessenes Hauptpasswort lässt sich nicht wiederherstellen.

## Bekannte Grenzen

- Inhaltsvergleich bis 4 MB, Textsuche bis 64 MB, Kodieren bis 256 MB, Zweigansicht bis 50.000 Einträge
- Keine Plugins, keine Clientzertifikate und keine eigenen Zertifizierungsstellen bei FTPS
- NTFS-Rechte werden beim Synchronisieren nicht übernommen

Entwickeln und Releases: [CONTRIBUTING.md](CONTRIBUTING.md) · Sicherheitslücken melden: [SECURITY.md](SECURITY.md)

## Lizenz

[MIT](LICENSE). Die Lizenzen der enthaltenen Bibliotheken und Schriften liegen jeder Installation als `LIZENZEN.txt` bei.
