# Was nur Twin Panel zu prüfen hat. Ruft rust-pakete.yml aus DcBexter/rust-bausteine nach dem Installieren und nach dem Entfernen auf.
param([ValidateSet('installiert', 'entfernt')] $step, $dir)
if ($step -eq 'installiert') { exit }
# alles, was das Programm behält, liegt in einem Ordner
$else = Get-ChildItem $env:APPDATA, $env:LOCALAPPDATA, $HOME -Filter 'twin*panel*' | Where-Object FullName -ne "$env:APPDATA\TwinPanel"
if ($else) { throw "Außerhalb des Ordners abgelegt: $($else.FullName)" }
