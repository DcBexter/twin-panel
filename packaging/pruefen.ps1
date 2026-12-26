# Was nur Twin Panel zu prüfen hat. Ruft rust-pakete.yml aus DcBexter/rust-bausteine nach dem Installieren und nach dem Entfernen auf.
param([ValidateSet('installiert', 'entfernt')] $step, $dir)
if ($step -eq 'installiert') {
  # Startet es auch neben kaputten Bibliotheken? Sonst nähme es sie aus dem eigenen Ordner statt aus System32,
  # oder es bräuchte die Laufzeit von Visual C++, die auf einem frischen Windows fehlt.
  $probe = (New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) "twin-panel-$PID")).FullName
  Copy-Item "$dir\Twin Panel.exe" "$probe\twin-panel.exe"
  foreach ($name in (Get-ChildItem "$env:SystemRoot\System32\*.dll").Name + 'vcruntime140.dll') { Set-Content "$probe\$name" 'kaputt' }
  $app = Start-Process "$probe\twin-panel.exe" '--version' -PassThru -WindowStyle Hidden
  $null = $app.Handle # sonst bleibt ExitCode leer
  if (!$app.WaitForExit(30000)) { $app.Kill(); throw 'Hängt neben kaputten Bibliotheken' }
  if ($app.ExitCode) { throw "Lädt Bibliotheken aus dem eigenen Ordner: $($app.ExitCode)" }
  Remove-Item $probe -Recurse
  exit
}
# alles, was das Programm behält, liegt in einem Ordner
$else = Get-ChildItem $env:APPDATA, $env:LOCALAPPDATA, $HOME -Filter 'twin*panel*' | Where-Object FullName -ne "$env:APPDATA\TwinPanel"
if ($else) { throw "Außerhalb des Ordners abgelegt: $($else.FullName)" }
