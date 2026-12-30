<h1 align="center"><img src="packaging/logo.png" alt="Twin Panel" width="720"></h1>

<p align="center">
<a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/DcBexter/twin-panel?label=Version" alt="Version"></a>
<a href="../../actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/DcBexter/twin-panel/release.yml?branch=main&amp;label=Build" alt="Build"></a>
<a href="../../actions/workflows/github-code-scanning/codeql"><img src="https://img.shields.io/github/actions/workflow/status/DcBexter/twin-panel/github-code-scanning%2Fcodeql?label=Sicherheit" alt="Sicherheit"></a>
<a href="../../releases"><img src="https://img.shields.io/github/downloads/DcBexter/twin-panel/total?label=Downloads" alt="Downloads"></a>
<a href="https://ko-fi.com/DcBexter"><img src="https://img.shields.io/badge/Ko--fi-unterst%C3%BCtzen-FF5E5B?logo=kofi&amp;logoColor=white" alt="Ko-fi"></a>
</p>

<p align="center"><b>Dateimanager mit zwei Fenstern für Windows und Linux</b><br>
Deutsch und Englisch, kostenlos und ohne Anmeldung</p>

Kopieren, vergleichen, synchronisieren, packen, umbenennen und FTP, alles auch über die Tastatur.

## Herunterladen

- **Windows 10/11:** [Twin-Panel-Setup.exe](../../releases/latest/download/Twin-Panel-Setup.exe) herunterladen, starten und auf **Installieren** klicken. Beim ersten Mal fragt das Setup, ob nur für Sie oder für alle Benutzer dieses Computers. Nur für Sie lässt sich der Ordner ändern. Danach liegt das Programm auf dem Desktop und im Startmenü. Warnt Windows vorher: „Weitere Informationen“ → „Trotzdem ausführen“.
- **Windows ohne Installation:** [Twin-Panel.exe](../../releases/latest/download/Twin-Panel.exe) herunterladen und starten.
- **Ubuntu ab 22.04, Debian ab 12:** [Twin-Panel-Linux-amd64.deb](../../releases/latest/download/Twin-Panel-Linux-amd64.deb) herunterladen und mit `sudo apt install ./Twin-Panel-Linux-amd64.deb` installieren.
- **Fedora, openSUSE, Red Hat Enterprise Linux, AlmaLinux und Rocky Linux ab 9:** [Twin-Panel-Linux-x86_64.rpm](../../releases/latest/download/Twin-Panel-Linux-x86_64.rpm) herunterladen und mit `sudo dnf install ./Twin-Panel-Linux-x86_64.rpm` installieren, in openSUSE mit `sudo zypper install --allow-unsigned-rpm ./Twin-Panel-Linux-x86_64.rpm`.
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

- **Updates:** Gibt es eine neue Version, erscheint oben rechts ein blauer Knopf. Macht sie Probleme, führt **Hilfe → Andere Version installieren** zu jeder früheren zurück.
- **Datenschutz:** Einstellungen, Listen und der Verlauf (besuchte Ordner, eingegebene Befehle und Suchen) bleiben auf dem eigenen Computer. Den Verlauf leerst du unter **Konfigurieren → Einstellungen → Verlauf**. Von selbst geht das Programm nur ins Internet, um bei GitHub nach Updates zu suchen: beim Start, höchstens alle 6 Stunden. GitHub sieht dabei die IP-Adresse sowie Name und Version des Programms. Die Suche lässt sich unter **Hilfe → Über Twin Panel** abschalten. Alle anderen Verbindungen entstehen erst auf Wunsch: FTP, Netzlaufwerke und Downloads von einer Adresse.
- **Entfernen:** in Windows unter **Einstellungen → Apps**, in Ubuntu und Debian mit `sudo apt remove twin-panel`, in Fedora mit `sudo dnf remove twin-panel`, in openSUSE mit `sudo zypper remove twin-panel`, sonst die Programmdatei löschen. Einstellungen, Listen, Verlauf und Vorschaubilder bleiben erhalten. Sie liegen alle in einem Ordner, der sich danach löschen lässt: `%APPDATA%\TwinPanel`, unter Linux `~/.config/twin-panel`. Nur Passwörter liegen unter Linux im Schlüsselbund des Systems, sofern es einen gibt. Im Temp-Ordner des Systems (`%TEMP%`, unter Linux `/tmp`) können Dateien und Ordner übrig sein, die mit `twin-panel-` beginnen: Kopien von dem, was du gedruckt oder auf einem Server oder in einem Archiv geöffnet hast, manchmal mit Änderungen, die dort noch fehlen. Wer das Mitschreiben eingeschaltet hat, findet dort auch `twinpanel.log` und `twinpanel-ftp.log`.

## Einblicke

<table>
<tr>
<td width="50%" align="center"><img src="packaging/bild-vorschau.png" alt="Zwei Ordner nebeneinander: links Fotos als Vorschaubilder, rechts die Sicherung als Liste"><br><b>Zwei Ordner nebeneinander</b><br>Du siehst Quelle und Ziel zugleich, Fotos und Texte auf Wunsch als Vorschau.</td>
<td width="50%" align="center"><img src="packaging/bild-abgleich.png" alt="Fenster „Ordner abgleichen“ mit gleichen, neuen und geänderten Dateien zweier Ordner"><br><b>Ordner abgleichen</b><br>Du siehst, was in der Sicherung fehlt oder älter ist, und bringst sie auf denselben Stand.</td>
</tr>
</table>

---

[MIT-Lizenz](LICENSE) · [Lizenzen der Bibliotheken](../../releases/latest/download/LIZENZEN.txt) · [Fehler melden](../../issues) · [Sicherheitslücke melden](SECURITY.md) · [Mitentwickeln](CONTRIBUTING.md) · [Weitere Programme](https://dcbexter.github.io)
