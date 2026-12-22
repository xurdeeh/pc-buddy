# Windows x64; development build only. Standalone fixture tests never start a driver.
[CmdletBinding()]
param([string]$Rustc,[string]$MingwBin,[switch]$FetchModule,[switch]$FetchProvider,[ValidatePattern('^[A-Fa-f0-9]{64}$')][string]$ReuseWorkerHash)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
$root=$PSScriptRoot
$work=Join-Path $root '.build\reader'
$dist=Join-Path $root 'dist'
$null=[IO.Directory]::CreateDirectory($work)
$null=[IO.Directory]::CreateDirectory($dist)
$vendor=Join-Path $root 'vendor'
$module=Join-Path $vendor 'IntelMSR.bin'
$lhm=Join-Path $root '.build\lhm-v0.9.6.zip'
$moduleHash='30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12'
$lhmHash='086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001'
function Hash([byte[]]$bytes){$h=[Security.Cryptography.SHA256]::Create();try{[BitConverter]::ToString($h.ComputeHash($bytes)).Replace('-','').ToLowerInvariant()}finally{$h.Dispose()}}
function Download([string]$uri,[int]$limit,[string]$digest){
    Add-Type -AssemblyName System.Net.Http
    [System.Net.ServicePointManager]::SecurityProtocol=[System.Net.SecurityProtocolType]::Tls12
    $client=[Net.Http.HttpClient]::new()
    try {
        $client.MaxResponseContentBufferSize=$limit
        $client.Timeout=[TimeSpan]::FromSeconds(60)
        $client.DefaultRequestHeaders.UserAgent.ParseAdd('PCBuddy-source-build/1')
        [byte[]]$b=$client.GetByteArrayAsync($uri).GetAwaiter().GetResult()
        if ($b.Length -gt $limit -or (Hash $b) -ne $digest){throw 'Upstream archive SHA256 mismatch'}
        return ,$b
    } finally {$client.Dispose()}
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
function CopyEntry($zip,[string]$name,[int]$size,[string]$sha,[string]$dst,[switch]$Nested){
    $entries=@($zip.Entries|Where-Object { if($Nested){$_.Name -ceq $name}else{$_.FullName -ceq $name} })
    if ($entries.Count -ne 1 -or $entries[0].Length -ne $size){throw "Missing or unexpected archive entry: $name"}
    $s=$entries[0].Open(); $ms=[IO.MemoryStream]::new()
    try {$s.CopyTo($ms);[byte[]]$buf=$ms.ToArray();if ($buf.Length -ne $size -or (Hash $buf) -ne $sha){throw "Invalid $name"};[IO.File]::WriteAllBytes($dst,$buf)}
    finally {$ms.Dispose();$s.Dispose()}
}
if ($FetchModule -and !(Test-Path -LiteralPath $module)){
    $archive=Download 'https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip' 1048576 '09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d'
    $ms=[IO.MemoryStream]::new([byte[]]$archive,$false);$z=[IO.Compression.ZipArchive]::new($ms,[IO.Compression.ZipArchiveMode]::Read)
    try { CopyEntry $z 'IntelMSR.bin' 5452 $moduleHash $module -Nested } finally {$z.Dispose();$ms.Dispose()}
}
if (!(Test-Path -LiteralPath $module) -or (Get-Item -LiteralPath $module).Length -ne 5452 -or (Get-FileHash -LiteralPath $module).Hash -ne $moduleHash){throw 'Missing/mismatched official IntelMSR.bin. A clean checkout requires -FetchModule.'}
if ($FetchProvider -and !(Test-Path -LiteralPath $lhm)){
    [byte[]]$archive=Download 'https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip' 8388608 $lhmHash
    [IO.File]::WriteAllBytes($lhm,$archive)
}
if (!(Test-Path -LiteralPath $lhm) -or (Get-Item -LiteralPath $lhm).Length -ne 6632626 -or (Get-FileHash -LiteralPath $lhm).Hash -ne $lhmHash){throw 'Missing/mismatched LHM v0.9.6 .NET Framework ZIP: use -FetchProvider on a clean checkout.'}
$z=[IO.Compression.ZipFile]::OpenRead($lhm)
try {
    foreach ($row in [IO.File]::ReadAllLines((Join-Path $vendor 'amd-v0.9.6.tsv'))){
        $p=$row.Split([char]9)
        if ($p.Count -ne 3 -or $p[0] -notmatch '^[A-Za-z0-9._-]+\.dll$' -or $p[2] -notmatch '^[a-f0-9]{64}$'){throw 'Invalid provider manifest'}
        CopyEntry $z $p[0] ([int]$p[1]) $p[2] (Join-Path $work $p[0])
    }
} finally {$z.Dispose()}
$csc=Join-Path ([Environment]::GetFolderPath('Windows')) 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$cs=Join-Path $root 'PCBuddyAmdReader.cs'
$worker=Join-Path $dist 'PCBuddyAmdReader.exe'
$testworker=Join-Path $work 'amd-fixtures.exe'
$ref='/reference:'+(Join-Path $work 'LibreHardwareMonitorLib.dll')
if ($ReuseWorkerHash) {
    if (!(Test-Path -LiteralPath $worker) -or (Get-FileHash -LiteralPath $worker).Hash -ne $ReuseWorkerHash){throw 'Existing worker hash does not match'}
} else {
    & $csc /nologo /target:exe /platform:x64 /optimize+ /debug- $ref ('/out:'+$worker) $cs
    if ($LASTEXITCODE -ne 0){throw 'C# compile failed'}
}
& $csc /nologo /target:exe /platform:x64 /optimize+ /debug- /define:SENSOR_TESTS $ref ('/out:'+$testworker) $cs
if ($LASTEXITCODE -ne 0){throw 'C# fixtures compile failed'}
& $testworker
if ($LASTEXITCODE -ne 0){throw 'C# fixture failure'}
if (!$Rustc) {
    $projectRust=Join-Path $root '..\server\.build\rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rustc.exe'
    if (Test-Path -LiteralPath $projectRust){$Rustc=$projectRust}else{$Rustc=(Get-Command rustc.exe -CommandType Application|Select-Object -First 1).Source}
}
$Rustc=(Resolve-Path -LiteralPath $Rustc).Path
if (!$MingwBin) {
    $local=Join-Path $root '..\server\.build\llvm-mingw-20261215-ucrt-x86_64\bin'
    if(Test-Path -LiteralPath $local){$MingwBin=(Resolve-Path -LiteralPath $local).Path}
}
$oldPath=$env:Path
$oldSize=$env:PCB_AMD_SIZE
$oldHash=$env:PCB_AMD_SHA
try {
    if ($MingwBin){$env:Path=$MingwBin+';'+$env:Path}
    $env:Path=(Split-Path -Parent $Rustc)+';'+$env:Path
    $env:PCB_AMD_SIZE=[string](Get-Item -LiteralPath $worker).Length
    $env:PCB_AMD_SHA=(Get-FileHash -LiteralPath $worker).Hash.ToLowerInvariant()
    $common=@('--edition','2021','--target','x86_64-pc-windows-gnu','-C','link-self-contained=yes','-C','target-feature=+crt-static','-C','link-arg=-Wl,--no-insert-timestamp')
    # Remap host-specific source/tool paths (longer, more specific prefixes last).
    $project=[IO.Path]::GetFullPath((Join-Path $root '..'))
    $toolchain=Split-Path -Parent (Split-Path -Parent $Rustc)
    $prefixes=@(
        ,@($env:USERPROFILE,'/user')
        ,@($project,'/project')
        ,@($toolchain,'/rust')
        ,@($MingwBin,'/mingw/bin')
        ,@($root,'/source/sensors')
    )
    foreach($pair in $prefixes){
        if (![string]::IsNullOrWhiteSpace($pair[0])){
            $common+=('--remap-path-prefix='+$pair[0]+'='+$pair[1])
            $common+=('--remap-path-prefix='+($pair[0].Replace('\','/'))+'='+$pair[1])
        }
    }
    $rs=Join-Path $root 'main.rs';$test=Join-Path $work 'sensor-fixtures.exe'
    & $Rustc @common --test $rs -o $test
    if($LASTEXITCODE -ne 0){throw 'Rust fixtures compile failed'}
    & $test
    if($LASTEXITCODE -ne 0){throw 'Rust fixture failure'}
    $out=Join-Path $dist 'PCBuddySensor.exe'
    & $Rustc @common $rs -C opt-level=s -C panic=abort -C lto=fat -C codegen-units=1 -C strip=symbols -C link-arg=-Wl,--dynamicbase -C link-arg=-Wl,--nxcompat -C link-arg=-Wl,--high-entropy-va -o $out
    if($LASTEXITCODE -ne 0){throw 'Rust compile failed'}
    # Inspect the actual release files; account for unaligned wide strings as well.
    foreach($f in $out,$worker){
        [byte[]]$bytes=[IO.File]::ReadAllBytes($f)
        $views=@([Text.Encoding]::ASCII.GetString($bytes))
        foreach($enc in @([Text.Encoding]::Unicode,[Text.Encoding]::BigEndianUnicode)){
            foreach($off in 0,1){$views+=($enc.GetString($bytes,$off,(($bytes.Length-$off) -band -2)))}
        }
        foreach($v in $views){
            if($v -match '(?i)[a-z]:[\\/](?:Users[\\/]|PocketPCRemote(?:[\\/]|$))'){throw 'Local development path in release binary'}
            foreach($pair in $prefixes){
                if (![string]::IsNullOrWhiteSpace($pair[0])){
                    foreach($str in $pair[0],$pair[0].Replace('\','/')){
                        if($v.IndexOf($str,[StringComparison]::OrdinalIgnoreCase) -ge 0){throw 'Host build prefix in release binary'}
                    }
                }
            }
        }
    }
    foreach($f in $out,$worker){$i=Get-Item -LiteralPath $f;'{0} {1} {2}' -f $i.Name,$i.Length,(Get-FileHash -LiteralPath $f).Hash}
} finally {$env:Path=$oldPath;$env:PCB_AMD_SIZE=$oldSize;$env:PCB_AMD_SHA=$oldHash}
