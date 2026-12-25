## Neu in 0.8.0

- Kleine Verbesserungen im Hintergrund

## New in 0.8.0

- Small improvements behind the scenes

## Für Entwickler

- Der Menüpunkt „Was ist neu?“ öffnet das Fenster aus `rust_bausteine::update` statt der Seite auf GitHub. `cm_VisitHomepage` öffnet dasselbe Fenster.

## Neu in 0.7.2

- **Kleine Fenster:** Passt ein Menü nicht ins Fenster, verdeckt es die Menüleiste nicht mehr. Mausrad und Pfeiltasten rollen bis zum letzten Eintrag.
- Kleine Verbesserungen im Hintergrund

## New in 0.7.2

- **Small windows:** A menu that does not fit into the window no longer covers the menu bar. The mouse wheel and the arrow keys scroll to its last entry.
- Small improvements behind the scenes

## Neu in 0.7.1

- **Titelleiste:** Sie behält unter Windows ihre Farbe, auch wenn sich in Windows eine Einstellung ändert.
- **Updates:** Reißt die Verbindung ab, meldet das Programm es nach 15 Sekunden, statt bis zu einer halben Stunde zu warten.
- **Kleine Fenster:** Die Knöpfe im Über-Fenster werden nicht mehr abgeschnitten.
- **Ränder:** Leere Kästchen, Felder und Knöpfe heben sich deutlicher vom Hintergrund ab.
- **Schneller da, weniger Arbeitsspeicher:** Das Fenster öffnet sich schneller, und das Programm braucht deutlich weniger Arbeitsspeicher.
- **Zwei Fenster:** Schließt du eines, bleibt erhalten, was du im anderen eingestellt hast, zum Beispiel ein neuer FTP-Server. Nur wenn beide dasselbe ändern, gilt das zuletzt Gespeicherte.
- **Packen:** Lässt sich ein Ordner nicht lesen, bricht das Packen ab und nennt ihn. Bisher fehlte sein Inhalt ohne Meldung im Archiv.
- **Dateien aus Archiven:** Hast du nach „Ganzes Archiv entpacken und öffnen“ die geöffnete Datei geändert und nicht ins Archiv zurückgeschrieben, löscht das Beenden sie nicht mehr.
- **Mehrere umbenennen:** Bricht es mittendrin ab, gehen keine Dateien mehr verloren, und „Rückgängig“ holt die alten Namen zurück. Das Fenster friert dabei nicht mehr ein.
- **Vom FTP-Server verschieben:** Unterscheiden sich zwei Namen nur in Groß- und Kleinschreibung, fragt das Programm nach, statt die eine Datei durch die andere zu ersetzen.
- **Dateikommentare:** Sie gehen nicht mehr verloren, wenn ihre Datei gerade gesperrt ist. Klappt das Mitnehmen beim Kopieren oder Verschieben nicht, steht es am Ende dabei.
- **Nach einem Absturz:** Von entpackten und heruntergeladenen Dateien bleibt weniger im Ordner für Temporäres liegen. Ein späterer Start räumt sie weg.
- **Weniger Hänger:** Beim Löschen und Entpacken vieler kleiner Dateien und in der Zweigansicht auf langsamen Laufwerken hakt das Fenster weniger.
- **Schneller bei vielen Dateien:** Das gilt für die Textsuche in Archiven, den Beginn des Kopierens in „Ordner abgleichen“ und das Tippen in „Mehrere umbenennen“.
- **Große Schrift:** Mehrere Fenster, in denen Text abgeschnitten war oder Knöpfe fehlten, lassen sich jetzt auch mit großer Schrift benutzen. Im Hauptfenster wachsen Menüzeile und Spalten mit.
- **Mehr Platz beim Umbenennen:** Die Dateiliste nutzt die Höhe des Fensters, statt immer nur fünf Zeilen zu zeigen.
- **Klarere Rückmeldung:** Kopieren, Löschen und andere Befehle sagen, wenn nichts markiert ist. Beim endgültigen Löschen von Ordnern bleibt der Fortschritt nicht mehr bei 0 % stehen.
- Kleine Verbesserungen im Hintergrund
- **Neuerungen:** Die Stichworte im Update-Fenster sind fett und so schneller zu finden.
- **Vorlesen:** Wird das Fenster mit allen Versionen vorgelesen, nennt jeder Knopf seine Version.
- **Kleine Fenster:** Die Knöpfe im Über-Fenster werden nicht mehr abgeschnitten, und die Tabulatortaste rollt dort zu allem, was sie erreicht.
- **Fedora, openSUSE und Arch:** Dateinamen in weiteren Schriften, etwa Georgisch, erscheinen auch dort, wenn DejaVu installiert ist.

## New in 0.7.1

- **Title bar:** On Windows it keeps its colour, even when a setting changes in Windows.
- **Updates:** When the connection breaks off, the program says so after 15 seconds instead of waiting for up to half an hour.
- **Small windows:** The buttons of the About window are no longer cut off.
- **Borders:** Empty checkboxes, fields and buttons stand out more clearly from the background.
- **Opens faster, less memory:** The window opens faster, and the program needs much less memory.
- **Two windows:** When you close one, what you set in the other is kept, for example a new FTP server. Only if both change the same thing does the last one saved count.
- **Packing:** If a folder cannot be read, packing stops and names it. Until now its contents were missing from the archive without a message.
- **Files from archives:** If you changed the opened file after “Unpack the whole archive and open” and did not write it back to the archive, closing the program no longer deletes it.
- **Renaming several files:** If it stops halfway, no files are lost any more, and “Undo” brings back the old names. The window no longer freezes meanwhile.
- **Moving from an FTP server:** If two names differ only in upper and lower case, the program asks instead of replacing one file with the other.
- **File comments:** They are no longer lost when their file is locked at that moment. If they cannot be taken along when copying or moving, you are told at the end.
- **After a crash:** Fewer unpacked and downloaded files are left in the folder for temporary files. A later start clears them away.
- **Less stalling:** The window stutters less when deleting and unpacking many small files, and in the branch view on slow drives.
- **Faster with many files:** This applies to searching for text in archives, the beginning of copying in “Match folders” and typing in “Rename several files”.
- **Large fonts:** Several windows in which text was cut off or buttons were missing can now be used with a large font too. In the main window the menu bar and the columns grow with it.
- **More room when renaming:** The file list uses the height of the window instead of always showing only five rows.
- **Clearer feedback:** Copying, deleting and other commands tell you when nothing is marked. When folders are deleted for good, the progress no longer stays at 0 %.
- Small improvements behind the scenes
- **What is new:** The key words in the update window are bold and quicker to find.
- **Screen readers:** In the window with all versions, every button says which version it installs.
- **Small windows:** The buttons of the About window are no longer cut off, and the Tab key scrolls to everything it reaches there.
- **Fedora, openSUSE and Arch:** File names in further scripts such as Georgian show there too when DejaVu is installed.

## Neu in 0.7.0

- **Einstellungen gehen nicht mehr verloren:** Ist die Datei beschädigt oder beim Start gesperrt, sagt das Programm Bescheid, statt sie mit den Standardwerten zu überschreiben.
- **Neue Einstellungsdatei:** Die Einstellungen liegen jetzt in `settings.json`. Die bisherigen kommen beim ersten Start von selbst mit, auch zurück zu einer früheren Version.
- **Kästchen in Menüs:** In der Suche („+“ bei den Eigenschaften) und beim Vergleichen („Weitere Regeln“) sind leere Kästchen wieder zu sehen.
- **Kästchen in Menüs:** Leere Kästchen und Auswahlpunkte sind in Menüs wieder zu sehen.
- Kleine Verbesserungen im Hintergrund
- **Hinweis auf neue Versionen:** Gibt es eine neue Version, öffnet sich nach dem Start einmal ein Fenster dazu. Mit „Später“ schließt es sich, der blaue Knopf bleibt.

## New in 0.7.0

- **Settings are no longer lost:** If the file is damaged or locked at the start, the program tells you instead of replacing it with the defaults.
- **New settings file:** The settings are now in `settings.json`. Yours come along at the first start, and also back to an earlier version.
- **Check boxes in menus:** Empty check boxes can be seen again in the search (“+” beside the properties) and when comparing (“More rules”).
- **Checkboxes in menus:** Empty checkboxes and option buttons can be seen in menus again.
- Small improvements behind the scenes
- **Notice about new versions:** When there is a new version, a window about it opens once after the start. “Later” closes it, and the blue button stays.
