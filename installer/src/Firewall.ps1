# Invoked only after an explicit opt-in and separate Windows UAC confirmation.
$ErrorActionPreference='Stop'
# Pin the exact non-reparse path from the root down, in this UAC process, too.
# Reflection.Emit binds only these Win32 methods in memory (no elevated code generation in TEMP).
function Initialize-TargetPins {
 if('PCBuddy.FirewallPin.Native' -as [type]){return}
 $name=[Reflection.AssemblyName]::new('PCBuddyFirewallPin')
 $access=[Reflection.Emit.AssemblyBuilderAccess]::Run
 $asm=if([Reflection.Emit.AssemblyBuilder].GetMethod('DefineDynamicAssembly',[type[]]@([Reflection.AssemblyName],[Reflection.Emit.AssemblyBuilderAccess]))){[Reflection.Emit.AssemblyBuilder]::DefineDynamicAssembly($name,$access)}else{[AppDomain]::CurrentDomain.DefineDynamicAssembly($name,$access)}
 $t=$asm.DefineDynamicModule('Native').DefineType('PCBuddy.FirewallPin.Native',[Reflection.TypeAttributes]'Public, Abstract, Sealed')
 function Bind($method,[type]$result,[type[]]$parameters){
  $m=$t.DefinePInvokeMethod($method,'kernel32.dll',$method,[Reflection.MethodAttributes]'Public, Static, PinvokeImpl',[Reflection.CallingConventions]::Standard,$result,$parameters,[Runtime.InteropServices.CallingConvention]::Winapi,[Runtime.InteropServices.CharSet]::Unicode)
  $m.SetImplementationFlags($m.GetMethodImplementationFlags() -bor [Reflection.MethodImplAttributes]::PreserveSig)
 }
 $h=[Microsoft.Win32.SafeHandles.SafeFileHandle]
 Bind 'CreateFileW' $h @([string],[uint32],[uint32],[IntPtr],[uint32],[uint32],[IntPtr])
 Bind 'GetFileInformationByHandleEx' ([bool]) @($h,[int],[IntPtr],[uint32])
 Bind 'GetFinalPathNameByHandleW' ([uint32]) @($h,[Text.StringBuilder],[uint32],[uint32])
 [void]$t.CreateType()
}
function Confirm-Target($path,$digest,$pins){
 if($path -isnot [string] -or $path -notmatch '\A[A-Za-z]:\\' -or $path.Substring(2) -match '[:/"*?<>|%\x00-\x1f]' -or ![string]::Equals($path,[IO.Path]::GetFullPath($path),[StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::GetFileName($path) -ine 'PocketPCRemote.exe'){throw 'Invalid target path'}
 if($digest -isnot [string] -or $digest -cnotmatch '\A[0-9A-Fa-f]{64}\z'){throw 'Invalid expected executable hash'}
 $drive=[IO.DriveInfo]::new([IO.Path]::GetPathRoot($path))
 if($drive.DriveType -ne 'Fixed' -or $drive.DriveFormat -ine 'NTFS'){throw 'Not a fixed local NTFS volume'}
 Initialize-TargetPins
 $names=[Collections.Generic.Stack[string]]::new()
 $names.Push($path)
 for($dir=[IO.Directory]::GetParent($path);$null -ne $dir;$dir=$dir.Parent){$names.Push($dir.FullName)}
 $info=[Runtime.InteropServices.Marshal]::AllocHGlobal(8)
 try{
  while($names.Count){
   $part=$names.Pop();$file=$names.Count -eq 0
   # Directories: READ_ATTRIBUTES, allow concurrent readers/writers but no rename;
   # file: GENERIC_READ, share READ only. Open the link itself, never follow it.
   $rights=if($file){[uint32]2147483648}else{[uint32]128}
   $share=if($file){1}else{3}
   $handle=[PCBuddy.FirewallPin.Native]::CreateFileW($part,$rights,$share,[IntPtr]::Zero,3,0x02200000,[IntPtr]::Zero)
   $pins.Add($handle)
   if($handle.IsInvalid -or ![PCBuddy.FirewallPin.Native]::GetFileInformationByHandleEx($handle,9,$info,8)){throw 'Cannot pin target'}
   $attrs=[Runtime.InteropServices.Marshal]::ReadInt32($info)
   if(($attrs -band 0x400) -or ([bool]($attrs -band 0x10) -eq $file)){throw 'Unexpected file type or reparse point'}
  }
  $buf=[Text.StringBuilder]::new(32768)
  $n=[PCBuddy.FirewallPin.Native]::GetFinalPathNameByHandleW($handle,$buf,$buf.Capacity,0)
  if(!$n -or $n -ge $buf.Capacity -or ![string]::Equals($buf.ToString(),('\\?\'+$path),[StringComparison]::OrdinalIgnoreCase)){throw 'Noncanonical executable location'}
  $stream=[IO.FileStream]::new($handle,[IO.FileAccess]::Read)
  # FileStream owns the SafeFileHandle. Keep it open until the caller finishes.
  $pins.Add($stream)
  $sha=[Security.Cryptography.SHA256]::Create()
  try{$actual=[BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','')}finally{$sha.Dispose()}
  if(![string]::Equals($actual,$digest,[StringComparison]::OrdinalIgnoreCase)){throw 'Unexpected executable contents'}
 }finally{[Runtime.InteropServices.Marshal]::FreeHGlobal($info)}
}
$pins=[Collections.Generic.List[IDisposable]]::new()

try {
 $env:PSModulePath=[IO.Path]::Combine([Environment]::SystemDirectory,'WindowsPowerShell\v1.0\Modules')
 $p=$Target
 Confirm-Target $p $ExpectedSha256 $pins
 $nics=@(Get-NetAdapter -Physical | Where-Object {$_.Status -eq 'Up'})
 $found=@()
 foreach($nic in $nics){
   $cfg=Get-NetIPConfiguration -InterfaceIndex $nic.ifIndex
   if($null -eq $cfg.IPv4DefaultGateway){continue}
   $a=@($cfg.IPv4Address | Where-Object {$_.AddressState -eq 'Preferred' -and $_.IPAddress -match '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)'})
   if($a.Count -ne 1){continue}
   $found+=@([pscustomobject]@{nic=$nic;addr=$a[0];profile=(Get-NetConnectionProfile -InterfaceIndex $nic.ifIndex).NetworkCategory.ToString()})
 }
 if($found.Count -ne 1 -or $found[0].nic.Name -match '[\[\]*?]'){throw 'Ambiguous LAN network'}
 $f=$found[0];$ip=$f.addr.IPAddress;$bits=[int]$f.addr.PrefixLength
 # PC Buddy listens only on a trusted Private LAN. Never create or migrate a
 # public-profile rule, even if an old exact rule exists; leave legacy state untouched.
 if($f.profile -eq 'Public'){exit 12}
 if($bits -lt 16 -or $bits -gt 30 -or $f.profile -ne 'Private'){throw 'Unsupported network'}
 $oct=[Net.IPAddress]::Parse($ip).GetAddressBytes()
 for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$mask=if($used -eq 0){0}else{(0xff -shl (8-$used)) -band 0xff};$oct[$i]=$oct[$i] -band $mask}
 $network=([Net.IPAddress]::new($oct)).ToString();$cidr=$network+'/'+$bits
 $maskBytes=[byte[]]@(0,0,0,0);for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$bits-8*$i));$maskBytes[$i]=(255 -shl (8-$used)) -band 255}
 $dotted=$network+'/'+([Net.IPAddress]::new($maskBytes)).ToString()
 $name='PocketPCRemote-Installed-LAN-'+([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($p.ToUpperInvariant()))).Replace('-','').Substring(0,16))
 function ExactRule($r,$program){
  if(!$r -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.Profile.ToString() -ne $f.profile -or $r.EdgeTraversalPolicy -ne 'Block'){return $false}
  $ap=$r|Get-NetFirewallApplicationFilter;$addr=$r|Get-NetFirewallAddressFilter;$port=$r|Get-NetFirewallPortFilter;$ifc=$r|Get-NetFirewallInterfaceFilter
  return ($ap.Program -eq $program -and (@($addr.LocalAddress) -join ',') -eq $ip -and (@($addr.RemoteAddress) -join ',') -in @($cidr,$dotted) -and (@($ifc.InterfaceAlias) -join ',') -eq $f.nic.Name -and $port.Protocol -eq 'TCP' -and (@($port.RemotePort) -join ',') -eq 'Any' -and (@($port.LocalPort) -join ',') -eq '47823')
 }
 # Repair only a private, persistent rule for THIS installation and physical interface.
 # A replaced or foreign rule must be inspected by the owner; never adopt it.
 function NarrowCidr([string]$local,[string]$range){
   if($local -notmatch '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)'){return $false}
   try{$l=[Net.IPAddress]::Parse($local);$parts=$range.Split('/');if($parts.Count -ne 2){return $false};$n=[Net.IPAddress]::Parse($parts[0]);$suffix=$parts[1]
    if($suffix.Contains('.')){$mask=([Net.IPAddress]::Parse($suffix).GetAddressBytes()|%{[Convert]::ToString($_,2).PadLeft(8,'0')}) -join '';if($mask -notmatch '^1{16,30}0+$'){return $false};$prefix=$mask.IndexOf('0')}else{$prefix=[int]$suffix}
    $ipb=$l.GetAddressBytes();$netb=$n.GetAddressBytes()
    if($prefix -lt 16 -or $prefix -gt 30 -or $ipb.Length -ne 4 -or $netb.Length -ne 4){return $false}
    for($i=0;$i -lt 4;$i++){$used=[Math]::Max(0,[Math]::Min(8,$prefix-8*$i));$m=(255 -shl (8-$used)) -band 255;if(($ipb[$i] -band $m) -ne $netb[$i]){return $false}};return $true
   }catch{return $false}
 }
 $ours=@(Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction SilentlyContinue)
 if($ours.Count){
  if($ours.Count -ne 1 -or $ours[0].Group -cne 'PC Buddy LAN'){throw 'Not a managed rule'}
  $r=$ours[0];if(ExactRule $r $p){exit 0}
  if($f.profile -ne 'Private' -or $r.Profile.ToString() -ne 'Private' -or $r.Enabled -ne 'True' -or $r.Direction -ne 'Inbound' -or $r.Action -ne 'Allow' -or $r.EdgeTraversalPolicy -ne 'Block'){throw 'Foreign shape or non-private network'}
  $ap=$r|Get-NetFirewallApplicationFilter;$addr=$r|Get-NetFirewallAddressFilter;$port=$r|Get-NetFirewallPortFilter;$ifc=$r|Get-NetFirewallInterfaceFilter
  if($ap.Program -ne $p -or (@($ifc.InterfaceAlias) -join ',') -ne $f.nic.Name -or $port.Protocol -ne 'TCP' -or (@($port.LocalPort) -join ',') -ne '47823' -or (@($port.RemotePort) -join ',') -ne 'Any' -or !(NarrowCidr (@($addr.LocalAddress) -join ',') (@($addr.RemoteAddress) -join ','))){throw 'Foreign shape or broad addresses'}
  # One atomic filter operation. Never remove a rule or broaden profile/program/port.
  $addr|Set-NetFirewallAddressFilter -LocalAddress $ip -RemoteAddress $cidr -ErrorAction Stop|Out-Null
  $after=Get-NetFirewallRule -PolicyStore PersistentStore -Name $name -ErrorAction Stop
  if(!(ExactRule $after $p)){throw 'Updated rule did not match the requested LAN'};exit 0
 }
 New-NetFirewallRule -PolicyStore PersistentStore -Name $name -DisplayName 'PC Buddy: домашняя сеть (установленная версия)' -Group 'PC Buddy LAN' -Direction Inbound -Action Allow -Enabled True -Profile $f.profile -Program $p -Protocol TCP -LocalPort 47823 -LocalAddress $ip -RemoteAddress $cidr -InterfaceAlias $f.nic.Name -EdgeTraversalPolicy Block | Out-Null
 exit 0
} catch {Write-Verbose $_.Exception.Message;exit 1}
finally {for($i=$pins.Count-1;$i -ge 0;$i--){$pins[$i].Dispose()}}
