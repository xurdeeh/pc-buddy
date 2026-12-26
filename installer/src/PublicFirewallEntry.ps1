$pins=[Collections.Generic.List[IDisposable]]::new()
try{
 Confirm-Target $Target $ExpectedSha256 $pins
 $events=@()
 foreach($suffix in @('R','Y','N')){
  $event=[Threading.EventWaitHandle]::OpenExisting($Token+$suffix)
  $pins.Add($event);$events+=@($event)
 }
 Set-VerifiedPublicRule $Target $GrantScope $GrantIp $OwnerSid {
  [void]$events[0].Set()
  return [Threading.WaitHandle]::WaitAny([Threading.WaitHandle[]]@($events[1],$events[2]),25000) -eq 0
 } -Dynamic:$GrantDynamic
 exit 0
}catch{exit 13}
finally{for($i=$pins.Count-1;$i -ge 0;$i--){$pins[$i].Dispose()}}
