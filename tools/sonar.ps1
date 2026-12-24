# Prüft den Code mit SonarQube in Docker, lokal und kostenlos. Aufruf: pwsh tools/sonar.ps1
# Das Skript kommt aus rust-bausteine, passend zum Tag in der Cargo.toml.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$crate = (cargo metadata --format-version 1 --locked | ConvertFrom-Json -AsHashtable).packages | Where-Object name -eq 'rust-bausteine'
& "$(Split-Path $crate.manifest_path)/../../ablauf/sonar.ps1"
