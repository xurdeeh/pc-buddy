# Read-only negative regression checks: a public release cannot omit the CPU sensor bootstrap.
$ErrorActionPreference='Stop'
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$blocked=$false
try { & (Join-Path $root 'installer\Build-Installer.ps1') -Version 1.2.6 -PublicRelease -WithoutSensor }
catch { if($_.Exception.Message -like 'Public releases must include*'){$blocked=$true}else{throw} }
if(!$blocked){throw 'Public base-only build was accepted'}
Write-Output 'PASS: public base-only build refused'
$publisher=Join-Path $root 'server\release\Publish-Release.ps1'
$argsForGate=@{Version='1.2.6';AndroidVersionCode=9;WindowsExe='unused';AndroidApk='unused';Feed='unused';Setup='unused';Updater='unused';AndroidBuildTools='unused';ValidateOnly=$true}
foreach($withSensor in $false,$true){
 $blocked=$false
 try { if($withSensor){& $publisher @argsForGate -Sensor 'unused'}else{& $publisher @argsForGate -RequireFullInstaller} }
 catch { if($_.Exception.Message -like 'Sensor-capable releases require*'){$blocked=$true}else{throw} }
 if(!$blocked){throw 'Incomplete public distribution was accepted'}
}
Write-Output 'PASS: signing preflight requires sensor and full installer migration'
