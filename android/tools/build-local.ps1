param([switch]$Tests,[switch]$UnsignedRelease,[switch]$Offline)
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$t=Join-Path $root '.tools'
if(!$env:JAVA_HOME -and (Test-Path "$t\unpack-jdk")){$env:JAVA_HOME=(Get-ChildItem "$t\unpack-jdk" -Directory | Select-Object -First 1).FullName}
if(!$env:ANDROID_HOME -and (Test-Path "$t\sdk")){$env:ANDROID_HOME="$t\sdk"}
if(!$env:GRADLE_USER_HOME){$env:GRADLE_USER_HOME="$t\gradle-home"}
if(!$env:ANDROID_USER_HOME){$env:ANDROID_USER_HOME="$t\android-home"}
Push-Location $root
try {
 $argsList=@('--no-daemon','--console=plain','-PpcBuddyReleaseBase=disabled')
 if($Offline){$argsList+='--offline'}
 $argsList+=if($UnsignedRelease){':app:assembleRelease'}else{':app:assembleDebug'}
 if($Tests){$argsList+=@(':app:testDebugUnitTest',':app:lintRelease')}
 & (Join-Path $root 'gradlew.bat') @argsList
 if($LASTEXITCODE){throw "Gradle failed ($LASTEXITCODE)"}
} finally {Pop-Location}
