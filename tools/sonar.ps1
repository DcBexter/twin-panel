# Prüft den Code mit SonarQube in Docker, lokal und kostenlos. Aufruf: pwsh tools/sonar.ps1
# Community Build 26.10 ist die letzte Ausgabe, die Rust ohne Zusatzmodul kennt.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$url = 'http://127.0.0.1:9010'
$name = 'twin-panel-sonar'
$dir = Join-Path $HOME '.sonar/twin-panel' # Passwort (Konto admin) und Token, nur auf diesem Rechner

docker info *> $null
if ($LASTEXITCODE) { throw 'Docker läuft nicht.' }
if (docker ps -aq --filter "name=^$name$") { docker start $name > $null }
else {
    docker run -d --name $name -p 127.0.0.1:9010:9000 -v "${name}-data:/opt/sonarqube/data" `
        -e SONAR_TELEMETRY_ENABLE=false sonarqube:26.10.0.133078-community > $null
}
do {
    Start-Sleep 3
    $status = try { (Invoke-RestMethod "$url/api/system/status").status } catch { 'startet' }
} until ($status -eq 'UP')

function Send-Sonar([string]$Path, [hashtable]$Body, [string]$Password) {
    $basic = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("admin:$Password"))
    Invoke-RestMethod "$url/api/$Path" -Method Post -Body $Body -Headers @{ Authorization = "Basic $basic" }
}
if (!(Test-Path "$dir/token")) {
    $null = New-Item -ItemType Directory -Force $dir
    $pw = 'Tp1!' + [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(12))
    $null = Send-Sonar 'users/change_password' @{ login = 'admin'; previousPassword = 'admin'; password = $pw } 'admin'
    Set-Content "$dir/password" $pw
    $null = Send-Sonar 'qualityprofiles/set_default' @{ language = 'rust'; qualityProfile = 'Sonar way comprehensive' } $pw
    Set-Content "$dir/token" (Send-Sonar 'user_tokens/generate' @{ name = 'scan'; type = 'USER_TOKEN' } $pw).token
}

(Get-Item src/main.rs).LastWriteTime = Get-Date # sonst meldet Clippy aus dem Zwischenspeicher nichts Neues
cargo clippy --locked --all-targets --message-format=json > clippy-report.json
if ($LASTEXITCODE) { throw 'Clippy ist fehlgeschlagen.' }
$env:SONAR_TOKEN = Get-Content "$dir/token"
npx -y '@sonar/scan' "-Dsonar.host.url=$url" '-Dsonar.qualitygate.wait=true'
if ($LASTEXITCODE) { throw 'Scan oder Quality Gate ist fehlgeschlagen.' }
"Ergebnis: $url/dashboard?id=DcBexter_twin-panel (admin, Passwort in $dir/password). Beenden: docker stop $name"
