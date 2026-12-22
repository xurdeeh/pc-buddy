# Windows PowerShell 5.1. Audits release EXEs and each embedded resource without starting an executable.
[CmdletBinding()]param()
$ErrorActionPreference='Stop'
$root=[IO.Path]::GetFullPath($PSScriptRoot);$repo=[IO.Directory]::GetParent($root).FullName
$dist=Join-Path $root 'dist';$files=@('PC-Buddy-Sensor-Setup.exe','PCBuddySensor.exe','PCBuddyAmdReader.exe')
$encoding=@([Text.Encoding]::ASCII,[Text.Encoding]::Unicode,[Text.Encoding]::BigEndianUnicode)
$markers=[Collections.Generic.List[string]]::new()
foreach($p in @($repo,$root,[Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile),$env:CARGO_HOME,$env:RUSTUP_HOME)){
 if($p -and [IO.Path]::IsPathRooted($p) -and $p.Length -gt 3){$markers.Add($p.Replace('/','\'));$markers.Add($p.Replace('\','/'))}
}
foreach($s in @(':\Users\',':/Users/','\.cargo\registry\','/.cargo/registry/','\.rustup\toolchains\','/.rustup/toolchains/','-----BEGIN PRIVATE KEY-----','-----BEGIN RSA PRIVATE KEY-----','github_pat_')){$markers.Add($s)}
function CheckBytes([string]$name,[byte[]]$b){
 if($b.Length -eq 0){throw "Empty object: $name"}
 foreach($enc in $encoding){
  $last=if($enc.CodePage -eq 20127){0}else{1}
  for($off=0;$off -le $last;$off++){
   $txt=$enc.GetString($b,$off,$b.Length-$off)
   foreach($term in $markers){if($txt.IndexOf($term,[StringComparison]::OrdinalIgnoreCase) -ge 0){throw "Private build path or credential marker in $name ($($enc.WebName), alignment $off)"}}
  }
 }
 "PASS $name ($($b.Length) bytes): ASCII, UTF-16LE/BE at both alignments"
}
$byName=@{}
foreach($n in $files){$b=[IO.File]::ReadAllBytes((Join-Path $dist $n));CheckBytes $n $b;$byName[$n]=$b}
$as=[Reflection.Assembly]::Load([byte[]]$byName[$files[0]])
$names=@($as.GetManifestResourceNames()|Sort-Object)
if(($names -join ',') -ne 'Admin,AmdReader,Reader'){throw 'Unexpected bootstrap resource manifest'}
$sha=[Security.Cryptography.SHA256]::Create()
try{foreach($n in $names){
 $stream=$as.GetManifestResourceStream($n);$m=[IO.MemoryStream]::new()
 try{$stream.CopyTo($m);$b=$m.ToArray()}finally{$m.Dispose();$stream.Dispose()}
 CheckBytes ("resource/"+$n) $b
 $expected=switch($n){'Reader'{,$byName['PCBuddySensor.exe']};'AmdReader'{,$byName['PCBuddyAmdReader.exe']};'Admin'{,[IO.File]::ReadAllBytes((Join-Path $root '.build\setup\Administrative.ps1'))}}
 if($b.Length -ne $expected.Length -or [BitConverter]::ToString($sha.ComputeHash($b)) -ne [BitConverter]::ToString($sha.ComputeHash([byte[]]$expected))){throw "Embedded resource differs from release input: $n"}
}}finally{$sha.Dispose()}
