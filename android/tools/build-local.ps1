param([switch]$Tests)
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$t=Join-Path $root '.tools'
if(Test-Path "$t\unpack-jdk"){$env:JAVA_HOME=(Get-ChildItem "$t\unpack-jdk" -Directory | Select-Object -First 1).FullName}
if(Test-Path "$t\sdk"){$env:ANDROID_HOME="$t\sdk"}
$env:GRADLE_USER_HOME="$t\gradle-home";$env:ANDROID_USER_HOME="$t\android-home"
$local=Get-ChildItem "$t\unpack-gradle\*\bin\gradle.bat" -ErrorAction SilentlyContinue|Select-Object -First 1
$gradle=if($local){$local.FullName}else{'gradle'}
Push-Location $root
try {
 $argsList=@('--no-daemon','--console=plain',':app:assembleDebug')
 if($Tests){$argsList+=':app:testDebugUnitTest'}
 & $gradle @argsList
 if($LASTEXITCODE){throw "Gradle failed ($LASTEXITCODE)"}
} finally {Pop-Location}
