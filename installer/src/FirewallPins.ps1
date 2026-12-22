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
