// PC Buddy: normal-user, fixed-function optional sensor installer. No network service.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Reflection;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Windows.Forms;
[assembly: AssemblyTitle("PC Buddy Sensor Setup")]
[assembly: AssemblyProduct("PC Buddy")]
[assembly: AssemblyDescription("Optional local CPU temperature reader setup")]
[assembly: AssemblyVersion("1.2.3.0")]
[assembly: AssemblyFileVersion("1.2.3.0")]
internal static class Bootstrap {
 const string DriverUrl="https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe", DriverSha="1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032";
 const string LibreUrl="https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip", LibreSha="086D9F1B5A99E643EDC2CFAAAC16051685B551E4C5AC0B32A57C58C0E529C001";
 static string Hex(byte[] b){using(var h=SHA256.Create()) return BitConverter.ToString(h.ComputeHash(b)).Replace("-","");}
 static byte[] Read(Stream s,int limit) {using(var m=new MemoryStream()){byte[] buf=new byte[32768]; int n; while((n=s.Read(buf,0,buf.Length))>0){if(m.Length+n>limit)throw new IOException("size");m.Write(buf,0,n);}return m.ToArray();}}
 static byte[] Resource(string n,int cap){using(var s=typeof(Bootstrap).Assembly.GetManifestResourceStream(n)){if(s==null)throw new IOException("resource");return Read(s,cap);}}
 static void Put(string p,byte[] b){using(var f=new FileStream(p,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(b,0,b.Length);f.Flush(true);}}
 static byte[] Get(string url,string hash,int len){
  ServicePointManager.SecurityProtocol=SecurityProtocolType.Tls12;
  Uri u=new Uri(url);
  for(int i=0;i<5;i++){
   if(u.Scheme!="https" || u.Port!=443 || u.UserInfo.Length!=0 || !(u.IdnHost=="github.com"||u.IdnHost=="release-assets.githubusercontent.com"||u.IdnHost=="objects.githubusercontent.com"||u.IdnHost=="github-releases.githubusercontent.com"))throw new WebException("download origin");
   var r=(HttpWebRequest)WebRequest.Create(u);r.AllowAutoRedirect=false;r.Credentials=null;r.UserAgent="PC-Buddy-Sensor-Setup";r.Timeout=30000;r.ReadWriteTimeout=30000;
   using(var resp=(HttpWebResponse)r.GetResponse()){
    int status=(int)resp.StatusCode;
    if(status==302||status==301||status==303||status==307||status==308){u=new Uri(u,resp.Headers["Location"]);continue;}
    if(status!=200 || (resp.ContentLength>=0&&resp.ContentLength!=len))throw new WebException("release length");
    using(var s=resp.GetResponseStream()){var b=Read(s,len);if(b.Length!=len || Hex(b)!=hash)throw new WebException("release hash");return b;}
   }
  }throw new WebException("redirects");
 }
 // 0=running, 1=unregistered, 10=malformed, 13=not running, 14=status restricted.
 internal static int ServiceState(){
  try{
   using(var k=Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Services\PawnIO",false)){
    if(k==null)return 1;
    if(!Object.Equals(k.GetValue("Type"),1) || Object.Equals(k.GetValue("Start"),4))return 10;
   }
   using(var sc=new System.ServiceProcess.ServiceController("PawnIO")){
    return sc.Status==System.ServiceProcess.ServiceControllerStatus.Running?0:13;
   }
  }catch{return 14;}
 }
 internal static int ClassifyDriver(bool folder,bool dll,int svc){
  if(!folder)return svc==1?1:10;
  if(!dll || svc==1 || svc==10)return 10;
  return svc;
 }
 internal static int DriverState(string pawn){return DriverStateWithService(pawn,ServiceState);}
 internal static int DriverStateWithService(string pawn,Func<int> service){
  bool folder=false,ok=false;
  try{
   FileAttributes a;try{a=File.GetAttributes(pawn);}catch(DirectoryNotFoundException){return ClassifyDriver(false,false,service());}catch(FileNotFoundException){return ClassifyDriver(false,false,service());}
   if((a&FileAttributes.Directory)==0 || (a&FileAttributes.ReparsePoint)!=0)return 10;
   folder=true;string dll=Path.Combine(pawn,"PawnIOLib.dll");
   if(!Link(dll)){using(var f=new FileStream(dll,FileMode.Open,FileAccess.Read,FileShare.Read)){
    ok=f.Length==39248 && Hex(Read(f,39248))=="D71F62627D66983BB9F5B1C269F27BCD8C1B8A46E794377A6330F84C198F4443";
   }}
  }catch{return 10;}
  return ClassifyDriver(folder,ok,service());
 }
 static string Txt(string s){return Convert.ToBase64String(Encoding.UTF8.GetBytes(s));}
 static string U(string s){return "[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('"+Txt(s)+"'))";}
 static bool Link(string p){return (File.GetAttributes(p)&FileAttributes.ReparsePoint)!=0;}
 static int Probe(string f,string op,byte[] expected){
  using(var lockFile=new FileStream(f,FileMode.Open,FileAccess.Read,FileShare.Read)){
   if(Hex(Read(lockFile,8*1024*1024))!=Hex(expected))return 14;
   using(var p=Process.Start(new ProcessStartInfo(f,op){WorkingDirectory=Environment.SystemDirectory,UseShellExecute=false,CreateNoWindow=true})){if(!p.WaitForExit(6000)){p.Kill();return 13;}return p.ExitCode;}
  }
 }
 static int Admin(string text,string stage,string sid,string mode,bool amd,out bool stillRunning){
  stillRunning=false;
  byte[] script=Encoding.UTF8.GetBytes(text);string z;using(var m=new MemoryStream()){using(var d=new DeflateStream(m,CompressionMode.Compress,true)){d.Write(script,0,script.Length);}z=Convert.ToBase64String(m.ToArray());}
  // The elevated interpreter runs only bytes embedded in THIS verified release. It never loads an on-disk script from the source directory.
  var system=Environment.GetFolderPath(Environment.SpecialFolder.System);
  var ps=Path.Combine(system,@"WindowsPowerShell\v1.0\powershell.exe");
  string head="$ErrorActionPreference='Stop';$PSModuleAutoLoadingPreference='None';$env:PSModulePath=$PSHOME+'\\Modules';$stage="+U(stage)+";$expectedSid='"+sid+"';$mode='"+mode+"';$amd=$"+(amd?"true":"false")+";";
  string body="$m=[IO.MemoryStream]::new([Convert]::FromBase64String('"+z+"'));$z=[IO.Compression.DeflateStream]::new($m,[IO.Compression.CompressionMode]::Decompress);$r=[IO.StreamReader]::new($z,[Text.Encoding]::UTF8);$a=$r.ReadToEnd();$r.Dispose();. ([ScriptBlock]::Create($a));";
  // No cmd.exe or expansion: pass one quoted -Command argument directly to the system executable.
  // The only variable text is base64, the token SID, and closed mode/boolean enums.
  var command=head+body;if(command.IndexOf('"')>=0 || command.IndexOf('\0')>=0)return 4;
  string arg="-NoLogo -NoProfile -NonInteractive -Command \""+command+"\"";
  if(arg.Length>30000)return 4;
  using(var p=Process.Start(new ProcessStartInfo(ps,arg){WorkingDirectory=system,UseShellExecute=true,Verb="runas",WindowStyle=ProcessWindowStyle.Hidden})){if(!p.WaitForExit(360000)){stillRunning=true;return 11;}return p.ExitCode;}
 }
 [STAThread] static int Main(string[] a){
  string mode=a.Length==0?"install":a.Length==1&&a[0]=="--remove"?"remove":a.Length==1&&a[0]=="--check"?"check":null;
  if(mode==null)return 2;
  bool running=false;string folder=null;var files=new List<string>();
  try{
   if(!Environment.Is64BitOperatingSystem||!Environment.Is64BitProcess || Environment.OSVersion.Platform!=PlatformID.Win32NT)return 3;
   var who=WindowsIdentity.GetCurrent();string sid=who.User.Value;
   if(new WindowsPrincipal(who).IsInRole(WindowsBuiltInRole.Administrator))return 4;
   if(mode=="remove")return Admin(Encoding.UTF8.GetString(Resource("Admin",250000)),"",sid,mode,false,out running);
   var local=Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
   var parent=Path.Combine(local,"PCBuddySensorStaging");
   if(Link(local))return 4;
   Directory.CreateDirectory(parent);if(Link(parent))return 4;
   folder=Path.Combine(parent,Guid.NewGuid().ToString("N"));
   var acl=new DirectorySecurity();acl.SetSecurityDescriptorSddlForm("D:P(A;OICI;FA;;;"+sid+")(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
   Directory.CreateDirectory(folder,acl);if(Link(folder))return 4;
   Action<string,byte[]> save=(n,b)=>{string f=Path.Combine(folder,n);Put(f,b);files.Add(f);};
   byte[] reader=Resource("Reader",8*1024*1024);save("PCBuddySensor.exe",reader);
   string exe=Path.Combine(folder,"PCBuddySensor.exe");
   int target=Probe(exe,"--check-cpu",reader);if(target!=0)return target==13?3:4;
   int provider=Probe(exe,"--provider",reader);if(provider!=0&&provider!=1)return 4;bool amd=provider==1;
   string pf=Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), pawn=Path.Combine(pf,"PawnIO");
   int driver=DriverState(pawn);if(driver==10 || driver==13)return driver; // 14 is rechecked by the privileged phase, never auto-start a service.
   if(mode=="check")return 0;
   bool needDriver=driver==1;
   // Explain the driver even if this standalone helper is launched outside the normal wizard.
   var msg="Настроить датчик температуры CPU? Только отдельный локальный измеритель получит права администратора при входе в эту учётную запись Windows. Сам PC Buddy останется без повышения прав.";
   if(needDriver)msg+="\n\nПонадобится официальный подписанный драйвер PawnIO 2.2.0. Он общий для системы и не удаляется вместе с датчиком.";
   if(amd)msg+="\n\nДля AMD будут загружены библиотеки LibreHardwareMonitor 0.9.6 с GitHub. Доступность датчика зависит от модели.";
   if(MessageBox.Show(msg,"PC Buddy: датчик температуры",MessageBoxButtons.OKCancel,MessageBoxIcon.Information,MessageBoxDefaultButton.Button2)!=DialogResult.OK)return 6;
   if(amd){
    save("PCBuddyAmdReader.exe",Resource("AmdReader",1024*1024));
    save("LibreHardwareMonitor.zip",Get(LibreUrl,LibreSha,6632626));
   }
   if(needDriver)save("PawnIO_setup.exe",Get(DriverUrl,DriverSha,3410960));
   return Admin(Encoding.UTF8.GetString(Resource("Admin",250000)),folder,sid,mode,amd,out running);
  }catch(Win32Exception e){return e.NativeErrorCode==1223?6:7;}catch(WebException){return 5;}catch(UnauthorizedAccessException){return 4;}catch(Exception){return 7;}
  finally{if(folder!=null&&!running){try{if(!Link(folder)){foreach(var f in files)try{File.Delete(f);}catch{}Directory.Delete(folder,false);}}catch{}}}
 }
}