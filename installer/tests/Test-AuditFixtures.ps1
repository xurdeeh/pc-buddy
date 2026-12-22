# Run only against the private QA family emitted by Build-Installer -TestFixture.
[CmdletBinding()]param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$Stage=(Resolve-Path -LiteralPath $Stage).Path
$qa=@(Get-ChildItem -LiteralPath $Stage -Filter '*-QA.exe');if($qa.Count -ne 1){throw 'Expected one QA setup'}
$private=@([Reflection.BindingFlags]'Static,NonPublic,Public')
$asm=[Reflection.Assembly]::Load([IO.File]::ReadAllBytes($qa[0].FullName))
$brand=$asm.GetType('Brand');if(!$brand.GetField('Fixture',$private[0]).GetRawConstantValue()){throw 'Refusing a non-fixture setup'}
$wizard=$asm.GetType('Wizard');$version=$brand.GetField('Version',$private[0]).GetRawConstantValue()
$tmp=Join-Path $Stage ('regression-'+[guid]::NewGuid().ToString('N'));[void][IO.Directory]::CreateDirectory($tmp)
function Test($ok,[string]$name){if(!$ok){throw ("FAIL: "+$name)};Write-Output ("PASS: "+$name)}
function Call([string]$method,[object[]]$argv){for($i=0;$i -lt $argv.Length;$i++){$argv[$i]=$argv[$i].PSObject.BaseObject};return $wizard.GetMethod($method,$private[0]).Invoke($null,$argv)}
# Exercise the exact runtime-selection decision used by the Install button. No firewall or registry writes.
$folder='D:\SharedApps\PC Buddy';$risk='D:\SharedApps'
$runtime=Call 'ProtectedRuntimePath' @()
Test ((Call 'SelectRuntimeDirectory' @($folder,'','')) -eq $folder) 'personal path runs in selected folder'
Test ((Call 'SelectRuntimeDirectory' @($folder,$risk,'')) -eq $runtime) 'shared path uses protected runtime instead of a shared firewall target'
Test ((Call 'SelectRuntimeDirectory' @($folder,'',$runtime)) -eq $runtime) 'previous runtime stays fixed after folder ACL improves'
Test ((Call 'SelectRuntimeDirectory' @($folder,$risk,'D:\Other')) -eq $runtime) 'untrusted runtime hint cannot redirect to an arbitrary executable'
$blocked=$false;try{$null=Call 'SelectRuntimeDirectory' @($runtime,'','')}catch{$blocked=$true};Test $blocked 'cannot select runtime itself as installation folder'
$blocked=$false;try{$null=Call 'Firewall' @($folder)}catch{$blocked=$_.Exception.ToString().Contains('QA setup cannot change firewall rules')};Test $blocked 'test fixture cannot invoke elevated firewall operation'
$dirs=Get-Content (Join-Path $Stage 'Directory.idt') -Raw
$components=Get-Content (Join-Path $Stage 'Component.idt') -Raw
$fc=Get-Content (Join-Path $Stage 'FeatureComponents.idt') -Raw
$registry=Get-Content (Join-Path $Stage 'Registry.idt') -Raw
$links=Get-Content (Join-Path $Stage 'Shortcut.idt') -Raw
Test ($dirs.Contains("RUNTIMEDIR") -and $components -match 'CRuntimeExe\s+\{[^}]+\}\s+RUNTIMEDIR' -and $components -match 'CRuntimeUpdate\s+\{[^}]+\}\s+RUNTIMEDIR') 'runtime components have separate MSI directory'
Test ($fc -match 'ProtectedRuntime\s+CRuntimeExe' -and $fc -match 'ProtectedRuntime\s+CRuntimeUpdate') 'protected executable and helper are managed by optional MSI feature'
Test ($registry.Contains('[RUNTIMEDIR]PocketPCRemote.exe') -and $registry.Contains('[RUNTIMEDIR]') -and $links.Contains('[RUNTIMEDIR]PocketPCRemote.exe')) 'start menu, desktop and Run target the protected runtime, not the shared copy'
Test ((Call 'MsiResult' @(0)) -eq 0) 'MSI success classified'
Test ((Call 'MsiResult' @(3010)) -eq 3010) 'MSI reboot classified separately'
$rejected=$false;try{$null=Call 'MsiResult' @(1603)}catch{$rejected=$_.Exception.ToString().Contains('1603')};Test $rejected 'MSI failure remains failure'
$null=Call 'VerifyInstalled' @($Stage);Test $true 'installed-file versions agree with build'
$rejected=$false;try{$null=Call 'VerifyInstalled' @($tmp)}catch{$rejected=$true};Test $rejected 'missing installed files fail the post-MSI check'
Test ((Call 'ReconcilePrior' @($tmp,'')) -eq $tmp) 'missing HKCU hint: authoritative MSI component directory retained'
$bad=$false;try{$null=Call 'ReconcilePrior' @($tmp,$stage)}catch{$bad=$true};Test $bad 'conflicting registered paths fail closed'
Test ((Call 'RepairFlags' @(5)).Contains('REINSTALL=ALL REINSTALLMODE=vamus')) 'same MSI ProductCode forces recache and reinstall of selected installed features'
Test ((Call 'RepairFlags' @(-1)) -eq '') 'new MSI ProductCode does not force reinstall'
foreach($n in @('PocketPCRemote.exe','PocketPCRemoteUpdate.exe')){[IO.File]::Copy((Join-Path $Stage $n),(Join-Path $tmp $n))}
$changed=Join-Path $tmp 'PocketPCRemote.exe';$stream=[IO.File]::Open($changed,'Append','Write','None');try{$stream.WriteByte(42)}finally{$stream.Dispose()}
Test (([Diagnostics.FileVersionInfo]::GetVersionInfo($changed)).FileVersion.StartsWith($version)) 'fixture changed bytes retain PE version'
$rejected=$false;try{$null=Call 'VerifyInstalled' @($tmp)}catch{$rejected=$true};Test $rejected 'same PE version, wrong SHA rejected before rollback receipt cleanup'
$higher=Join-Path $tmp 'newer';[void][IO.Directory]::CreateDirectory($higher);$v=[version]$version;$newver=('{0}.{1}.{2}.0' -f $v.Major,$v.Minor,($v.Build+1))
$source=Join-Path $higher 'version-fixture.cs';[IO.File]::WriteAllText($source,('[assembly:System.Reflection.AssemblyFileVersion("'+$newver+'")]public class Dummy{static void Main(){}}'))
$csc=Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe';& $csc /nologo /target:winexe ('/out:'+(Join-Path $higher 'PocketPCRemote.exe')) $source
if($LASTEXITCODE){throw 'Cannot compile newer version fixture'}
$blocked=$false;try{$null=Call 'RejectDowngrade' @($higher)}catch{$blocked=$_.Exception.ToString().Contains($newver.Substring(0,$newver.LastIndexOf('.')))};Test $blocked 'registered MSI N with current PE N+1 blocks full setup N before MSI'
$null=Call 'RejectDowngrade' @($stage);Test $true 'same-version repair remains eligible'
$keep=Join-Path $tmp 'PocketPCRemote.previous-custom.exe';[IO.File]::WriteAllText($keep,'custom')
$nonce=[guid]::NewGuid().ToString('N');$backup=Join-Path $tmp ('.pcbuddy-backup-'+$nonce+'.exe');[IO.File]::WriteAllText($backup,'previous')
$sha=(Get-FileHash $backup).Hash.ToLowerInvariant();$note=Join-Path $tmp '.pcbuddy-update-pending-v1'
[IO.File]::WriteAllLines($note,@('PCBuddy transaction 1',$nonce,'1.2.2',$sha,$version,('0'*64)))
$null=Call 'RecoverReceipt' @($tmp)
Test (!(Test-Path $backup) -and !(Test-Path $note) -and [IO.File]::ReadAllText($keep) -ceq 'custom') 'only exact receipt-owned backup removed; custom lookalike intact'
if($asm.GetType('SensorAddon')){
 foreach($n in @(10,11,12,13,15,3010)){$msg=$asm.GetType('SensorAddon').GetMethod('Result',$private[0]).Invoke($null,@($n,$false));Test ($msg.Length -gt 40) ("distinct sensor result "+$n)}
}
$msi=Join-Path $tmp 'extracted.msi';$p=Start-Process -FilePath $qa[0].FullName -ArgumentList ('--extract-msi "'+$msi+'"') -WindowStyle Hidden -PassThru
try{Test ($p.WaitForExit(15000) -and $p.ExitCode -eq 0 -and (Get-FileHash $msi).Hash -eq (Get-FileHash (Join-Path $Stage 'Payload.msi')).Hash) 'real wizard --extract-msi, hash matches builder without MSI execution'}finally{$p.Dispose()}
Test (([Diagnostics.FileVersionInfo]::GetVersionInfo($qa[0].FullName)).FileVersion -eq ($version+'.0')) 'PE version matches build'
[xml]$xml=Get-Content (Join-Path $Stage 'app.manifest') -Raw
Test ($xml.assembly.assemblyIdentity.version -eq ($version+'.0')) 'embedded manifest source matches PE version'
Test ((Get-Content (Join-Path $Stage 'Property.idt') -Raw).Contains("ProductVersion"+[char]9+$version)) 'MSI package version matches build'
Test (!(Test-Path (Join-Path $Stage 'RemoveFile.idt'))) 'no wildcard MSI RemoveFile records'
. (Join-Path $PSScriptRoot '..\src\FirewallPins.ps1')
$fw=Join-Path $PSScriptRoot '..\src\Firewall.ps1';$target=Join-Path $Stage 'PocketPCRemote.exe'
$ExpectedSha256=(Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
# Mock every networking command and prevent fallback to automatic module imports.
$PSModuleAutoLoadingPreference='None';$VerbosePreference='Continue'
$allowed=@('Get-NetAdapter','Get-NetIPConfiguration','Get-NetConnectionProfile','Get-NetFirewallRule','Get-NetFirewallApplicationFilter','Get-NetFirewallAddressFilter','Get-NetFirewallPortFilter','Get-NetFirewallInterfaceFilter','Set-NetFirewallAddressFilter','New-NetFirewallRule')
$ast=[System.Management.Automation.Language.Parser]::ParseFile($fw,[ref]$null,[ref]$null)
foreach($node in $ast.FindAll({param($n)$n -is [System.Management.Automation.Language.CommandAst]},$true)){$c=$node.GetCommandName();if($c -match '^[^-]+-Net' -and $c -notin $allowed){throw ('Unmocked network operation '+$c)}}
function Get-NetAdapter {param([switch]$Physical) [pscustomobject]@{Status='Up';Name='FixtureNIC';ifIndex=99}}
function Get-NetIPConfiguration {param($InterfaceIndex) [pscustomobject]@{IPv4DefaultGateway='fixture';IPv4Address=@([pscustomobject]@{AddressState='Preferred';IPAddress='192.168.10.22';PrefixLength=$global:qafw_bits})}}
function Get-NetConnectionProfile {param($InterfaceIndex) [pscustomobject]@{NetworkCategory=$global:qafw_profile}}
function Get-NetFirewallRule {param($PolicyStore,$Name,$ErrorAction) $global:qafw_lookups++;if($global:qafw_legacyOnly -and $Name -ne 'PocketPCRemote-LAN-47823'){return};[pscustomobject]@{Name=$Name;Group=$global:qafw_group;Enabled='True';Direction='Inbound';Action='Allow';Profile=$global:qafw_profile;EdgeTraversalPolicy='Block'}}
function Get-NetFirewallApplicationFilter { process{[pscustomobject]@{Program=$target}}}
function Get-NetFirewallAddressFilter { process{[pscustomobject]@{LocalAddress=$global:qafw_localIp;RemoteAddress=$global:qafw_remote}}}
function Get-NetFirewallPortFilter { process{[pscustomobject]@{LocalPort='47823';RemotePort=$global:qafw_remotePort;Protocol='TCP'}}}
function Get-NetFirewallInterfaceFilter { process{[pscustomobject]@{InterfaceAlias='FixtureNIC'}}}
function Set-NetFirewallAddressFilter {param($LocalAddress,$RemoteAddress,$ErrorAction) process{$global:qafw_changes++;$global:qafw_localIp=$LocalAddress;$global:qafw_remote=$RemoteAddress}}
function New-NetFirewallRule { $global:qafw_creates++;throw 'Unexpected create in repair fixture' }
$global:qafw_group='PC Buddy LAN';$global:qafw_bits=24;$global:qafw_remotePort='Any';$global:qafw_profile='Private';$global:qafw_changes=$global:qafw_creates=0;$global:qafw_localIp='192.168.1.15';$global:qafw_remote='192.168.1.0/24'
& $fw;Test ($LASTEXITCODE -eq 0 -and $global:qafw_changes -eq 1 -and $global:qafw_creates -eq 0 -and $global:qafw_localIp -eq '192.168.10.22' -and $global:qafw_remote -eq '192.168.10.0/24') 'DHCP repair changes only a private owned rule, mock A to B'
& $fw;Test ($LASTEXITCODE -eq 0 -and $global:qafw_changes -eq 1) 'exact rule left unchanged'
$global:qafw_bits=20;$global:qafw_remote='192.168.0.0/255.255.240.0';& $fw;Test ($LASTEXITCODE -eq 0 -and $global:qafw_changes -eq 1) 'exact dotted /20 mask recognized without mutation'
$global:qafw_remotePort='80';& $fw;Test ($LASTEXITCODE -eq 1 -and $global:qafw_changes -eq 1) 'narrow foreign remote port is not broadened'
$global:qafw_remotePort='Any';$global:qafw_bits=24;
$global:qafw_group='Another App';& $fw;Test ($LASTEXITCODE -eq 1 -and $global:qafw_changes -eq 1 -and $global:qafw_creates -eq 0) 'foreign rule untouched'
$global:qafw_group='PC Buddy LAN';$global:qafw_localIp='192.168.1.15';$global:qafw_remote='Any';& $fw;Test ($LASTEXITCODE -eq 1 -and $global:qafw_changes -eq 1) 'broad rule untouched'
$global:qafw_profile='Public';$global:qafw_remote='192.168.1.0/24';$global:qafw_lookups=0;$global:qafw_legacyOnly=$true;& $fw;Test ($LASTEXITCODE -eq 12 -and $global:qafw_lookups -eq 0 -and $global:qafw_changes -eq 1 -and $global:qafw_creates -eq 0) 'Public + exact legacy rule makes zero rule reads/creates/changes'
# Fresh private-network rule: mock captures the exact requested parameters, never altering Windows.
function New-NetFirewallRule {param($PolicyStore,$Name,$DisplayName,$Group,$Direction,$Action,$Enabled,$Profile,$Program,$Protocol,$LocalPort,$LocalAddress,$RemoteAddress,$InterfaceAlias,$EdgeTraversalPolicy)
 $global:qafw_creates++;$global:qafw_created=@{};foreach($k in $PSBoundParameters.Keys){$global:qafw_created[$k]=$PSBoundParameters[$k]}
}
$global:qafw_profile='Private';$global:qafw_legacyOnly=$true;$global:qafw_created=@{};& $fw;$created=$global:qafw_created
Test ($LASTEXITCODE -eq 0 -and $global:qafw_creates -eq 1 -and $created.PolicyStore -ceq 'PersistentStore' -and $created.Group -ceq 'PC Buddy LAN' -and $created.Direction -ceq 'Inbound' -and $created.Action -ceq 'Allow' -and $created.Enabled -ceq 'True' -and $created.Profile -ceq 'Private' -and $created.Program -eq $target -and $created.Protocol -ceq 'TCP' -and $created.LocalPort -eq 47823 -and $created.LocalAddress -ceq '192.168.10.22' -and $created.RemoteAddress -ceq '192.168.10.0/24' -and $created.InterfaceAlias -ceq 'FixtureNIC' -and $created.EdgeTraversalPolicy -ceq 'Block') 'fresh rule remains limited to private local IPv4, subnet, NIC, exact executable and TCP 47823 (mock)'
