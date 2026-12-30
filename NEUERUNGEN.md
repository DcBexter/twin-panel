## Neu in 0.11.4

- **Setup für alle Benutzer (Windows):** Es fragt nicht mehr nach dem Ordner, das Programm kommt immer in den Programmordner von Windows. Bestehende Installationen bleiben, wo sie sind. Wer nur für das eigene Konto installiert, wählt den Ordner weiter selbst.
- **Updates:** Suchen und Laden enden sofort mit „Abbrechen“ oder Esc. In kleinen Fenstern bleiben alle Knöpfe sichtbar, nur der Text rollt.
- **Alles sortieren:** Bei Ordnern, Dateien, Dateitypen und Duplikaten sortiert jetzt jede Spalte. Im Terminal wechselt die Taste t die Spalte, und ein großes T dreht die Reihenfolge um.
- **Esc bricht ab:** Einlesen, Vergleichen und Löschen enden damit wie mit dem Knopf „Abbrechen“.
- **Duplikate sicherer löschen:** Kurz vor dem Löschen sieht das Programm nach, ob die Datei, die bleiben soll, noch da und unverändert ist. Sonst bleiben auch die anderen.
- **Duplikate suchen:** Das braucht weniger Speicher, und das Fenster stockt nicht mehr, wenn ein Ordner neu eingelesen wurde.
- **Bildschirmleser und Tastatur:** Fenster, Fortschritt und Spaltenköpfe haben einen Namen, Ergebnisse werden angesagt. Ein Rahmen oder eine farbige Linie zeigt, welcher Spaltenkopf oder welche Trennlinie gerade gewählt ist. Auf farbigen Knöpfen ist der Rahmen deutlicher.
- **Schmale Terminals:** Namen von Laufwerken und Ordnern bleiben lesbar, Meldungen enden nicht mehr mitten im Wort.
- **Cloud-Dateien und Verknüpfungen (Windows):** Das Programm erkennt sie jetzt auch dann immer, wenn es mit Administratorrechten ein ganzes Laufwerk einliest.
- **Kein endloses Warten:** Geht im Hintergrund etwas schief, sagt die Ansicht das und bleibt bedienbar.
- **Ungewöhnliche Namen:** Zeilenumbrüche und unsichtbare Zeichen für die Schreibrichtung erscheinen im Fenster als Ersatzzeichen.
- **Pakete installieren (Linux):** Wer die Frage nach dem Passwort schließt, bekommt keine Fehlermeldung mehr.
- **Einstellungen:** Sind sie ein Link auf eine Datei, die gerade fehlt, bleibt der Link beim Speichern erhalten.
- **Bildschirmleser:** Bei Kästchen, Knöpfen und Auswahlpunkten neben einer Beschriftung wird jetzt beides vorgelesen, die Beschriftung und der eigene Text. Ein Knopf, der ein Tastenkürzel zeigt, nennt also auch das Kürzel.

## New in 0.11.4

- **Setup for all users (Windows):** It no longer asks for the folder, the program always goes into the program folder of Windows. Existing installations stay where they are. If you install only for your own account, you still choose the folder.
- **Updates:** Searching and downloading stop at once with “Cancel” or Esc. In small windows all buttons stay visible, only the text scrolls.
- **Sort everything:** For folders, files, file types and duplicates every column can now be sorted. In the terminal the key t changes the column, and a capital T reverses the order.
- **Esc cancels:** It stops reading, comparing and deleting, just like the “Cancel” button.
- **Delete duplicates more safely:** Right before deleting, the program checks that the file you keep is still there and unchanged. If not, the others stay as well.
- **Look for duplicates:** This needs less memory, and the window no longer stalls after a folder was read again.
- **Screen readers and keyboard:** Windows, progress and column titles have a name, results are announced. A frame or a coloured line shows which column title or dividing line is chosen at the moment. On coloured buttons the frame is easier to see.
- **Narrow terminals:** Names of drives and folders stay readable, messages no longer end in the middle of a word.
- **Cloud files and links (Windows):** The program now always recognises them, also when it reads a whole drive with administrator rights.
- **No endless waiting:** If something goes wrong in the background, the view says so and still reacts.
- **Unusual names:** Line breaks and invisible characters for the writing direction appear as a substitute character in the window.
- **Installing packages (Linux):** Closing the question for the password no longer leads to an error message.
- **Settings:** If they are a link to a file that is missing at the moment, the link is kept when saving.
- **Screen readers:** For checkboxes, buttons and options beside a label, both are now read aloud: the label and their own text. So a button that shows a shortcut also says which one it is.

## Für Entwickler

- rust-bausteine v0.5.0.

## Neu in 0.11.3

- **Vorlesen unter Linux:** Fehlerhafte Nachrichten anderer Programme trennen nicht mehr die Verbindung zum Bildschirmvorleser und belegen nicht mehr übermäßig viel Speicher.
- Kleine Verbesserungen im Hintergrund

## New in 0.11.3

- **Screen readers on Linux:** Faulty messages from other programs no longer cut the connection to the screen reader or use up large amounts of memory.
- Small improvements behind the scenes

## Für Entwickler

- rust-bausteine v0.4.19.
- `zbus` 5.19.2 und `zvariant` 5.15.2 gegen RUSTSEC-2026-0740 und RUSTSEC-2026-0741.

## Neu in 0.11.2

- **Verbindung zum Desktop unter Linux:** Eine ungewöhnliche Nachricht eines anderen Programms trennt nicht mehr die Verbindung zu Infobereich, Bildschirmvorleser und „Im Ordner anzeigen“.
- **Gesperrte Ordner in Linux:** Verrät ein Ordner nur die Namen seiner Dateien, gilt er selbst als nicht lesbar. Bisher zählte jede Datei darin als eigener Ordner.
- **Duplikate gezielter suchen:** Die Suche lässt sich auf den gewählten Ordner beschränken, und die Funde lassen sich nach jeder Spalte sortieren.
- **Duplikate schneller markieren:** Im Fenster gibt es dafür ein Menü: alle bis auf die neueste oder die älteste, oder alle in einem bestimmten Ordner. Von jeder Datei bleibt eine übrig. Darüber steht, wie viele Dateien zu viel sind.
- **Gesperrte Ordner:** Die Ansicht sagt, wie viele Ordner sich nicht lesen ließen.
- **Löschfrage im Terminal:** Ein Ja zählt erst, wenn die ganze Frage zu sehen war. Ist das Terminal dafür zu klein, steht das da.
- **Netzlaufwerke:** Antwortet eines nicht, bleibt das Programm beim Einlesen trotzdem bedienbar.
- Wird beim Löschen inzwischen bekannt, dass von weiteren Duplikaten keines übrig bliebe, kommt die Frage noch einmal.

## New in 0.11.2

- **Connection to the desktop on Linux:** An unusual message from another program no longer cuts the connection to the system tray, the screen reader and “Show in folder”.
- **Locked folders on Linux:** If a folder only tells the names of its files, the folder itself counts as not readable. So far every file in it counted as a folder of its own.
- **Look for duplicates where it matters:** The search can be limited to the chosen folder, and what it finds can be sorted by every column.
- **Mark duplicates faster:** The window has a menu for it: all but the newest or the oldest, or all in a certain folder. One of each file stays. Above the list you see how many files are superfluous.
- **Locked folders:** The view says how many folders could not be read.
- **Question before deleting in the terminal:** A yes only counts once the whole question was on the screen. If the terminal is too small for that, it says so.
- **Network drives:** If one does not answer, the program still reacts while reading it.
- If it turns out in the meantime that none would be left of further duplicates, the question comes once more.

## Für Entwickler

- `zbus` 5.19.1 gegen RUSTSEC-2026-0724.

## Neu in 0.11.1

- **Frisches Windows:** Das Programm startet jetzt auch dort, wo die Laufzeit von Visual C++ fehlt.
- **Sicherheit in Windows:** Bibliotheken (DLLs), die im selben Ordner wie das Programm liegen, etwa unter „Downloads“, werden nicht mehr geladen.
- **Sehr tiefe Ordner:** Zählen, Kopieren, Löschen, Packen und Abgleichen stürzen bei Hunderten ineinanderliegenden Ordnern nicht mehr ab.
- **Alte Dateien:** In Windows stimmt die Uhrzeit von Dateien aus Sommern vor 1996 jetzt auch dann, wenn die Sommerzeit damals anders geregelt war.
- **Lange Pfade in Windows:** Dateien, deren Pfad länger als 260 Zeichen ist, lassen sich jetzt kopieren, auch samt Attributen, Rechten und zusätzlichen Datenströmen. Größe auf dem Datenträger, Version und DOS-Name werden für sie ebenfalls angezeigt.

## New in 0.11.1

- **Fresh Windows:** The program now also starts where the Visual C++ runtime is missing.
- **Security on Windows:** Libraries (DLLs) in the same folder as the program, for example in “Downloads”, are no longer loaded.
- **Very deep folders:** Counting, copying, deleting, packing and synchronizing no longer crash with hundreds of nested folders.
- **Old files:** On Windows, the time of files from summers before 1996 is now right even where daylight saving time had other rules back then.
- **Long paths on Windows:** Files with a path longer than 260 characters can now be copied, including their attributes, permissions and additional data streams. Their size on disk, version and DOS name are shown as well.

## Für Entwickler

- `jiff` statt `chrono`, das nicht mehr gepflegt wird (RUSTSEC-2026-0543).
- In `[T:…]` beim Umbenennen gelten die Formatzeichen von `jiff`: `%v` und `%+` gibt es nicht mehr, sie bleiben stehen.

## Neu in 0.11.0

- Kleine Verbesserungen im Hintergrund
- **Updates über das Setup:** Wurde das Programm in Windows mit dem Setup installiert, bringt ein Update jetzt alles mit, auch neue Menüpunkte und Verknüpfungen, und in den Windows-Einstellungen steht die richtige Version. Ihre Antworten von der ersten Installation gelten weiter. Gefragt wird nur, wenn eine Option neu dazukommt.
- **Für alle Benutzer:** Das Setup fragt beim ersten Mal, ob es nur für Sie oder für alle Benutzer dieses Computers installiert. Für alle braucht es Administratorrechte, auch bei jedem Update.

## New in 0.11.0

- Small improvements behind the scenes
- **Updates through the setup:** If the program was installed with the setup on Windows, an update now brings everything along, including new menu items and shortcuts, and the Windows settings show the right version. Your answers from the first installation still apply. You are only asked when there is a new option.
- **For all users:** The first time, the setup asks whether to install just for you or for all users of this computer. For all users it needs administrator rights, also for every update.

## Für Entwickler

- rust-bausteine v0.4.15.

## Neu in 0.10.0

- **Linux:** Das Programm läuft jetzt auch auf Red Hat Enterprise Linux, AlmaLinux und Rocky Linux ab Version 9.
- Kleine Verbesserungen im Hintergrund

## New in 0.10.0

- **Linux:** The program now also runs on Red Hat Enterprise Linux, AlmaLinux and Rocky Linux from version 9 on.
- Small improvements behind the scenes

## Neu in 0.9.1

- **Fenster „Über“:** In kleinen Programmfenstern stehen die Knöpfe zum Schließen und zum Suchen nach Updates immer unten im Blick. Nur der Text darüber wird gescrollt.
- **Menüs:** Häkchen und Punkte sind deutlich zu erkennen. Was eingeschaltet ist, ist farbig gefüllt.
- **Dialoge mit der Tastatur:** Ein Dialog öffnet im ersten Eingabefeld oder auf seinem Hauptknopf, und die Eingabetaste drückt ihn. Fragt er, ob etwas endgültig gelöscht werden soll, liegt sie auf „Abbrechen“. Danach ist man wieder bei dem Knopf, von dem man kam.
- **Menüs mit der Tastatur:** Nach Eingabetaste oder Esc geht es mit Tab beim Menü weiter statt oben im Fenster.
- **Besser zu sehen und zu hören:** Eine geöffnete Auswahl behält ihren Rand, in Menüs ist Ausgewähltes deutlich hervorgehoben, der Balken beim Herunterladen zeigt auch, wie weit es noch ist, und Bildschirmleser nennen auch Kästchen in Zeilen ohne Beschriftung.
- **Klarere Hinweise beim Update:** Ist die Seite gestört, von der die Updates kommen, steht das jetzt da, statt nach der Internetverbindung zu fragen. Bricht eine Suche oder ein Update unerwartet ab, sagt das Fenster es verständlich.
- **Fenster „Über“, „Was ist neu?“ und „Andere Version installieren“:** Sie zeigen immer einen Scrollbalken, wenn es noch mehr zu sehen gibt, und ragen in sehr kleinen Programmfenstern nicht mehr über den Rand.
- **Einstellungen:** Sie werden auch dann gespeichert, wenn mehrere Fenster zugleich speichern und der Rechner stark ausgelastet ist.
- **Update bei mehreren Fenstern:** Lässt es sich nicht einspielen, weil noch ein anderes Fenster des Programms offen ist, steht das jetzt da, mit dem nächsten Schritt. Installieren zwei Fenster gleichzeitig, kommen sie sich nicht mehr in die Quere.
- **Update und Virenscanner:** Hält ein Virenscanner die neue Version kurz fest, wartet das Update, statt abzubrechen. Klappt es am Ende nicht, kommt die bisherige Version zurück, und wenn selbst das nicht geht, sagt das Fenster, dass man das Programm neu herunterladen muss.
- **„Über“ und „Was ist neu?“:** Sie bleiben offen, wenn man sie mit gehaltener Eingabetaste aus dem Menü öffnet. Schließt man sie mit der Tastatur, geht es dort weiter, wo man vorher war.
- **Update-Fenster mit der Tastatur:** Wer „Was ist neu?“ mit der Eingabetaste schließt und sie noch einmal drückt, installiert nicht mehr versehentlich die neue Version, deren Fenster gerade erschienen ist. Geht dieses Fenster nach dem Start auf, während man noch tippt, löst das ebenfalls nichts mehr aus: Außer Esc wirkt darin erst dann eine Taste, wenn man eine Sekunde lang nichts gedrückt hat.
- **Tastatur besser zu sehen:** Knöpfe und Kästchen, die man mit Tab oder den Pfeiltasten erreicht hat, haben jetzt einen deutlichen Rand, ebenso Einträge in aufgeklappten Auswahllisten und „Lizenztext anzeigen“ im Fenster „Über“. Links werden wie bisher unterstrichen.

## New in 0.9.1

- **The window "About":** In small program windows the buttons to close it and to look for updates always stay in sight at the bottom. Only the text above them scrolls.
- **Menus:** Check marks and dots are easy to see. What is on is filled with colour.
- **Dialogs with the keyboard:** A dialog opens in its first field or on its main button, and Enter presses that button. When it asks whether to delete something for good, Enter means "Cancel". Afterwards you are back at the button you came from.
- **Menus with the keyboard:** After Enter or Esc, Tab goes on from the menu instead of from the top of the window.
- **Easier to see and hear:** An open choice keeps its border, what is selected in a menu stands out clearly, the bar of a download also shows how far it still has to go, and screen readers also name checkboxes in rows without a label.
- **Clearer messages when updating:** When the site the updates come from has a problem, the notice now says so instead of asking about the internet connection. If a search or an update breaks off unexpectedly, the window says so in plain words.
- **The windows "About", "What is new?" and "Install another version":** They always show a scroll bar when there is more to see, and in very small program windows they no longer reach beyond the edge.
- **Settings:** They are saved even when several windows save at once on a very busy computer.
- **Updating with several windows:** If an update cannot be installed because another window of the program is still open, the message now says so and names the next step. Two windows installing at the same time no longer get in each other's way.
- **Updates and virus scanners:** If a virus scanner holds the new version for a moment, the update waits instead of giving up. If it does not work out in the end, the version before comes back, and if even that fails, the window says that the program has to be downloaded again.
- **"About" and "What is new?":** They stay open when opened from the menu with Enter held down. Closed with the keyboard, they take you back to where you were.
- **Update windows with the keyboard:** Closing "What is new?" with Enter and pressing it once more no longer installs by accident the new version whose window has just appeared. If that window comes up after the start while you are still typing, this no longer sets anything off either: apart from Esc, no key works in it until you have pressed nothing for a second.
- **Keyboard easier to follow:** Buttons and checkboxes you reach with Tab or the arrow keys now have a clear border, and so do entries in open choice lists and "Show the licence text" in the window "About". Links are underlined as before.

## Für Entwickler

- Release: Der PR mit den gesammelten Neuerungen wird wieder von selbst gemergt, und jede Datei bekommt einen signierten Nachweis, aus welchem Lauf sie stammt.

## Neu in 0.9.0

- **Rückfragen:** Enter löst den Knopf aus, den du mit Tab ausgewählt hast. Bisher löschte Enter sogar dann, wenn „Nein“ ausgewählt war.
- **In Archive verschieben:** Lief das im Hintergrund, blieben die Originale manchmal ohne Meldung liegen. Das passiert nicht mehr.
- **Minimiertes Fenster:** Kopieren, Verschieben und die Warteschlange laufen weiter, statt stehen zu bleiben.
- **Beenden:** Das Programm fragt jetzt auch nach, wenn es noch packt, prüft oder überträgt oder wenn du das minimierte Fenster schließt.
- **Dateien ersetzen:** Das klappt unter Windows auch, während ein Virenscanner die alte Datei liest.
- **Netzlaufwerke:** Beim Öffnen großer Ordner auf langsamen Laufwerken und beim Zurückwechseln zum Programm friert das Fenster nicht mehr ein. Das Öffnen kannst du abbrechen. Unter Linux gilt das auch für eingehängte Netzlaufwerke.
- **Start:** Zeigt ein Knopf der Leiste auf einen abgeschalteten Server, wartet das Programm nicht mehr auf ihn.
- **Schneller:** Das gilt für „Ordner abgleichen“ und die Suche in Archiven mit vielen Ordnern und für Vorschaubilder großer Fotos.
- **Fehlermeldungen:** Viele sind verständlicher und erscheinen in der Sprache des Programms. Wer einen Vergleich von Ordnern abbricht, bekommt keine Fehlermeldung mehr.
- **Besser zu erkennen:** Markierte Dateien und Fehlertexte haben mehr Kontrast. Gekürzte Namen und Pfade zeigen „…“, und der freie Speicher ist nie mitten in der Zahl abgeschnitten.
- **Protokolle unter Linux:** Schaltest du sie ein, entstehen sie jetzt auch ohne eigenen Speicherort. Neue Protokolle kannst nur du lesen.
- **Konsole:** Mit `--help` zeigt das Programm die Angaben für den Start, mit `--version` seine Version, ohne sein Fenster zu öffnen.

## New in 0.9.0

- **Questions:** Enter presses the button you selected with Tab. Until now Enter deleted files even when “No” was selected.
- **Moving into archives:** When this ran in the background, the originals sometimes stayed where they were without a message. This no longer happens.
- **Minimized window:** Copying, moving and the queue go on instead of standing still.
- **Quitting:** The program now also asks when it is still packing, checking or transferring, or when you close the minimized window.
- **Replacing files:** On Windows this also works while a virus scanner is reading the old file.
- **Network drives:** The window no longer freezes when you open large folders on slow drives or switch back to the program. You can cancel opening. On Linux this also applies to mounted network drives.
- **Start:** If a button of the bar points to a server that is switched off, the program no longer waits for it.
- **Faster:** This applies to “Match folders” and the search in archives with many folders, and to thumbnails of large photos.
- **Error messages:** Many are clearer and appear in the language of the program. Cancelling a comparison of folders no longer shows an error.
- **Easier to see:** Marked files and error texts have more contrast. Shortened names and paths show “…”, and the free space is never cut off in the middle of a number.
- **Logs on Linux:** When you switch them on, they are now also written without a location of your own. New logs can only be read by you.
- **Console:** With `--help` the program shows its start options, with `--version` its version, without opening its window.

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
