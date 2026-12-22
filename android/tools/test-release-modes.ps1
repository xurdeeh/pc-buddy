param()
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '..')).Path
# Independent configuration-only fixture containing no signing material, APK, or installation data.
$fixture=Join-Path $root '.qa-local/channel-guard'
$raw=Join-Path $fixture 'app/src/main/res/raw'
New-Item -ItemType Directory -Force $raw,(Join-Path $fixture 'gradle') | Out-Null
foreach($file in 'build.gradle','settings.gradle','gradle.properties','app/build.gradle','gradle/verification-metadata.xml'){
    Copy-Item -LiteralPath (Join-Path $root $file) -Destination (Join-Path $fixture $file) -Force
}
$public=(Get-Content -Raw (Join-Path $root 'app/src/main/res/raw/release_public_key.txt')).Trim()
# Deliberately wrong public fixture value. Never read or generate a private key.
[IO.File]::WriteAllText((Join-Path $raw 'release_public_key.txt'),('04'+('0'*128)))
function Reject([string]$Base,[string]$Key,[string]$Expected) {
    $out=& (Join-Path $root 'gradlew.bat') -p $fixture --offline --console plain '-q' "-PpcBuddyReleaseBase=$Base" "-PpcBuddyReleasePublicKey=$Key" help 2>&1
    if($LASTEXITCODE -eq 0 -or ($out -join [Environment]::NewLine) -notlike "*$Expected*"){throw "Channel guard not enforced: $Expected"}
    Write-Output "PASS: $Expected"
}
Reject 'https://github.com/xurdeeh/pc-buddy/releases/latest/download/' '' 'Official channel key fingerprint mismatch'
Reject 'https://example.org/releases/' $public 'A custom release channel requires its own P-256 public key'
exit 0
