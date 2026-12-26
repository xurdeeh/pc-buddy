using System;
using System.IO;
using System.Text;
using System.Drawing;
using System.Windows.Forms;
using System.Diagnostics;
using System.Reflection;
using System.Security.Cryptography;
using System.Linq;
using System.Threading.Tasks;
using System.Collections.Generic;
using Microsoft.Win32;

[assembly: AssemblyTitle(Brand.Name+" — установка")]
[assembly: AssemblyProduct(Brand.Name)]
[assembly: AssemblyVersion(Brand.FileVersion)]
[assembly: AssemblyFileVersion(Brand.FileVersion)]
internal sealed class Wizard:Form{
 readonly string prior;
 readonly TextBox dest=new TextBox();
 readonly CheckBox desktop=new CheckBox(),startup=new CheckBox(),lan=new CheckBox(),dhcp=new CheckBox();
 readonly Button choose=new Button(),install=new Button(),cancel=new Button();
 readonly Label info=new Label();bool busy;
#if SENSOR_ADDON
 readonly CheckBox sensor=new CheckBox(); readonly LinkLabel removeSensor=new LinkLabel();
#endif
 static Color violet=Color.FromArgb(191,155,255),ink=Color.FromArgb(18,18,24),fg=Color.FromArgb(243,240,250),sub=Color.FromArgb(190,186,202);
 static string EqPath(string s){return Path.GetFullPath(s).TrimEnd('\\');}
 static bool Eq(string a,string b){return String.Equals(a,b,StringComparison.OrdinalIgnoreCase);}
 static string Quote(string s){if(s.Contains("\"")||s.Contains("\0"))throw new ArgumentException("Некорректный путь.");return "\""+s+"\"";}
 static byte[] Embedded(string name){using(var s=Assembly.GetExecutingAssembly().GetManifestResourceStream(name)){if(s==null)throw new FileNotFoundException(name);using(var ms=new MemoryStream()){s.CopyTo(ms);return ms.ToArray();}}}
 static string Hash(byte[] b){using(var s=SHA256.Create()){return BitConverter.ToString(s.ComputeHash(b)).Replace("-","");}}
 static void NoReparse(string p){for(var d=new DirectoryInfo(p);d!=null;d=d.Parent)if(d.Exists&&(d.Attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("Выберите папку без символических ссылок и точек подключения.");}
 internal static string SelectedTarget(string raw,string installed){
   if(String.IsNullOrWhiteSpace(raw)||raw.IndexOfAny(new char[]{'"','\r','\n','\0','*','?','<','>','|'})>=0||raw.StartsWith(@"\\")||raw.Length>196||raw.Length<3||raw[1]!=':'||raw[2]!='\\'||raw.IndexOf(':',2)!=-1)throw new IOException("Выберите диск или папку, например D:\\ или D:\\Apps.");
   foreach(string s in raw.Substring(3).Split('\\')){if(s=="."||s==".."||s.EndsWith(" ")||s.EndsWith(".")||System.Text.RegularExpressions.Regex.IsMatch(s,@"^(CON|AUX|NUL|PRN|COM[1-9]|LPT[1-9])(\.|$)",System.Text.RegularExpressions.RegexOptions.IgnoreCase))throw new IOException("Некорректный компонент пути.");}
   string parent=Path.GetFullPath(raw);
   string root=Path.GetPathRoot(parent);
   if(parent.Length>root.Length)parent=parent.TrimEnd('\\');
   if(!String.IsNullOrEmpty(installed)&&Eq(EqPath(parent),EqPath(installed)))return EqPath(installed);
   string dest=Eq(Path.GetFileName(parent),Brand.Folder)?parent:Path.Combine(parent,Brand.Folder);
   if(dest.Length>210)throw new IOException("Слишком длинный путь.");
   return dest;
 }
 internal static string CheckedDir(string raw,string installed){
   string full=SelectedTarget(raw,installed);
   if(new DriveInfo(Path.GetPathRoot(full)).DriveType!=DriveType.Fixed)throw new IOException("Выберите папку на локальном диске.");
   NoReparse(full);
   if(File.Exists(full))throw new IOException("В месте установки уже есть одноимённый файл. Выберите другую родительскую папку.");
   if(Directory.Exists(full)&&Directory.EnumerateFileSystemEntries(full).Any()&&(String.IsNullOrEmpty(installed)||!Eq(full,EqPath(installed))))throw new IOException("Папка "+full+" уже содержит другие файлы. Ничего не перезаписано. Выберите другую родительскую папку.");
   return full;
 }
 internal static string CachePayload(){
   byte[] data=Embedded("Payload.msi");if(!Eq(Hash(data),Brand.Sha256))throw new InvalidDataException("Проверка контрольной суммы установочного пакета не прошла.");
   string p=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),(Brand.Fixture?"PocketPCRemoteInstallerTest":"PocketPCRemoteInstaller"),"Cache",Brand.Version,Brand.Sha256.Substring(0,20));NoReparse(p);Safety.PrepareFolder(p);string path=Path.Combine(p,"Payload.msi");
   if(File.Exists(path)){if((File.GetAttributes(path)&FileAttributes.ReparsePoint)!=0||!Eq(Hash(File.ReadAllBytes(path)),Brand.Sha256))throw new IOException("Повреждён локальный кэш установщика.");return path;}
   string tmp=Path.Combine(p,Guid.NewGuid().ToString("N")+".tmp");
   try{using(var f=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(data,0,data.Length);f.Flush(true);}File.Move(tmp,path);}finally{if(File.Exists(tmp))File.Delete(tmp);}
   return path;
 }
 static string ReadReg(string key,string name){using(var k=Registry.CurrentUser.OpenSubKey(key)){return k==null?null:k.GetValue(name) as string;}}
 static string RunKey{get{return Brand.Fixture?Brand.RegKey:@"Software\Microsoft\Windows\CurrentVersion\Run";}} static string RunName{get{return Brand.Fixture?"TestRun":"PocketPCRemote_HomeTray";}}
 static bool SameManagedRun(string old,string path){if(!String.IsNullOrEmpty(path)&&Eq(EqPath(path),EqPath(ReadReg(Brand.RegKey,"Path")??path))){var r=ReadReg(Brand.RegKey,"RuntimePath");if(!String.IsNullOrEmpty(r)&&Eq(EqPath(r),EqPath(ProtectedRuntimePath())))path=r;}return !String.IsNullOrEmpty(path)&&Eq(old,Quote(Path.Combine(path,"PocketPCRemote.exe"))+" --background");}
 static bool LegacyRun(string old){if(String.IsNullOrEmpty(old)||!old.StartsWith("\"")||!old.EndsWith("\" --background",StringComparison.OrdinalIgnoreCase))return false;string path=old.Substring(1,old.Length-1-("\" --background").Length);try{return !path.StartsWith(@"\\")&&Path.IsPathRooted(path)&&Eq(Path.GetFileName(path),"PocketPCRemote.exe")&&File.Exists(path);}catch{return false;}}
 static Label L(string text,int x,int y,int w,int h,Font font,Color color){var l=new Label{Text=text,Left=x,Top=y,Width=w,Height=h,Font=font,ForeColor=color,BackColor=Color.Transparent};return l;}
 static void Style(Button b,string txt,int x,int y,int w,bool primary){b.Cursor=Cursors.Hand;b.Text=txt;b.SetBounds(x,y,w,34);b.ForeColor=primary?ink:fg;b.BackColor=primary?violet:Color.FromArgb(38,37,48);b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderSize=0;}
 public Wizard(){
   Text=Brand.Name+" — установка";AutoScaleMode=AutoScaleMode.Dpi;AutoScaleDimensions=new SizeF(96f,96f);ClientSize=new Size(604,465);BackColor=ink;ForeColor=fg;
   Font=new Font("Segoe UI",10);FormBorderStyle=FormBorderStyle.FixedDialog;MaximizeBox=false;StartPosition=FormStartPosition.CenterScreen;
   int extra=0;
#if SENSOR_ADDON
   extra=74;ClientSize=new Size(604,465+extra);
#endif
   Icon=Icon.ExtractAssociatedIcon(Application.ExecutablePath);prior=RegisteredInstall(ReadReg(Brand.RegKey,"Path"));
   Controls.Add(L(Brand.Name,24,16,550,48,new Font("Segoe UI Semibold",24),violet));
   Controls.Add(L("Управляйте ПК с телефона   ·   "+Brand.Version,26,70,540,28,Font,sub));
   bool upgrade=!String.IsNullOrEmpty(prior);
   Controls.Add(L(upgrade?"Установленная версия":"Диск или родительская папка",26,111,545,24,new Font("Segoe UI Semibold",11),fg));
   dest.SetBounds(26,140,444,30);dest.Text=upgrade?EqPath(prior):Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Programs");dest.ReadOnly=upgrade;Controls.Add(dest);
   var preview=L("",26,176,550,48,Font,violet);preview.AutoEllipsis=true;Controls.Add(preview);
   var tip=new ToolTip();Action refresh=()=>{try{string end=SelectedTarget(dest.Text.Trim(),prior);preview.Text="Будет установлено в: "+end;tip.SetToolTip(preview,end);}catch{preview.Text="Выберите локальный диск или родительскую папку.";tip.SetToolTip(preview,"");}};dest.TextChanged+=(o,e)=>refresh();refresh();
   Style(choose,"Обзор…",480,137,96,false);choose.Enabled=!upgrade;choose.Click+=(o,e)=>{using(var f=new FolderBrowserDialog{Description="Выберите диск или родительскую папку. Подпапка PC Buddy будет создана автоматически.",ShowNewFolderButton=false}){if(Directory.Exists(dest.Text))f.SelectedPath=dest.Text;if(f.ShowDialog(this)==DialogResult.OK)dest.Text=f.SelectedPath;}};Controls.Add(choose);
   dhcp.Visible=false;dhcp.Enabled=false;dhcp.Checked=false;dhcp.AutoEllipsis=true;dhcp.ForeColor=fg;dhcp.BackColor=ink;
   lan.CheckedChanged+=(o,e)=>{dhcp.Enabled=lan.Checked&&visiblePublic!=null;if(!dhcp.Enabled)dhcp.Checked=false;};
   string run=ReadReg(RunKey,RunName);
   int top=224;
   foreach(var ch in new[]{desktop,startup,lan}){ch.SetBounds(26,top,550,26);ch.ForeColor=fg;ch.BackColor=ink;ch.FlatStyle=FlatStyle.Standard;Controls.Add(ch);top+=32;}
   desktop.Text="Добавить ярлык на рабочий стол";desktop.Checked=upgrade&&ReadReg(Brand.RegKey,"Desktop")=="1";startup.Text="Запускать в трее при входе в Windows";startup.Checked=SameManagedRun(run,prior)||LegacyRun(run);lan.Text="Настроить доступ телефона в домашней сети (запрос UAC)";
   if(!String.IsNullOrEmpty(run)&&!SameManagedRun(run,prior)&&!LegacyRun(run)){startup.Enabled=false;startup.Checked=false;}
#if SENSOR_ADDON
   sensor.SetBounds(26,320,550,26);sensor.ForeColor=fg;sensor.BackColor=ink;sensor.Text="Отображать температуру процессора (необязательно, UAC)";Controls.Add(sensor);
   Controls.Add(L("Без галочки уже настроенный датчик не изменится.",26,354,383,44,Font,sub));
   removeSensor.SetBounds(415,354,160,40);removeSensor.Text="Удалить датчик…";removeSensor.LinkColor=violet;removeSensor.ActiveLinkColor=fg;removeSensor.VisitedLinkColor=violet;removeSensor.LinkClicked+=async (o,e)=>await RemoveSensor();Controls.Add(removeSensor);
#endif
   info.SetBounds(26,330+extra,550,68);info.ForeColor=sub;info.Text="Настройки и сопряжение сохранятся. Если прежний пульт открыт, закройте его через значок в трее → Выход.";Controls.Add(info);
   Style(cancel,"Отмена",340,412+extra,96,false);cancel.CausesValidation=false;cancel.Click+=(o,e)=>{if(!busy)Close();};Controls.Add(cancel);
   Style(install,"Установить",446,412+extra,130,true);install.Click+=async (o,e)=>await Go();Controls.Add(install);
   Shown+=async (o,e)=>await ShowNetwork();
   CancelButton=cancel;FormClosing+=(o,e)=>{if(busy)e.Cancel=true;};
 }
 static bool Running(){foreach(var n in (IsFixtureBuild()?new[]{"PCBuddyIsolatedQATray"}:new[]{"PocketPCRemote","pocket-pc-remote"})){foreach(var p in Process.GetProcessesByName(n))using(p){if(p.SessionId==Process.GetCurrentProcess().SessionId)return true;}}return false;}
 // A shared installation remains selected by the user; no firewall rule or startup entry points there.
 internal static string ProtectedRuntimePath(){
   string local=Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
   if(String.IsNullOrEmpty(local))throw new IOException("LocalAppData is unavailable.");
   return Path.Combine(local,IsFixtureBuild()?"PCBuddyRuntimeQA-"+Brand.UpgradeCode.Trim('{','}'): "PCBuddyRuntime");
 }
 internal static string SelectRuntimeDirectory(string dir,string risk,string priorRuntime){
   string protectedPath=ProtectedRuntimePath();
   if(Eq(EqPath(dir),EqPath(protectedPath)))throw new IOException("Choose a separate installation folder.");
   // Keep an existing protected runtime stable even if the selected folder's ACL changes.
   return !String.IsNullOrEmpty(risk)||(!String.IsNullOrEmpty(priorRuntime)&&Eq(EqPath(priorRuntime),EqPath(protectedPath)))?protectedPath:dir;
 }
 internal static void CheckRuntimeDestination(string dir,string runtime,string priorRuntime){
   if(Eq(dir,runtime))return;
   Safety.CheckAncestors(runtime);
   // A previous MSI-owned location can be repaired. Reject unrelated pre-existing content.
   if(Directory.Exists(runtime)&&Directory.EnumerateFileSystemEntries(runtime).Any()&&(String.IsNullOrEmpty(priorRuntime)||!Eq(EqPath(priorRuntime),EqPath(runtime))))throw new IOException("Защищённая папка уже содержит чужие файлы.");
 }
#if SENSOR_ADDON
 async Task RemoveSensor(){
   if(busy||!SensorAddon.ConfirmRemove(this))return;
   busy=true;Enabled=false;
   try{int ec=await Task.Run(()=>SensorAddon.Run(true));MessageBox.Show(this,SensorAddon.Result(ec,true),Brand.Name,MessageBoxButtons.OK,ec==0?MessageBoxIcon.Information:MessageBoxIcon.Warning);}
   catch(Exception e){MessageBox.Show(this,e.Message,Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Warning);}
   finally{Enabled=true;busy=false;}
 }
#endif
 async Task Go(){
   if(busy)return;
   bool committed=false;
   try{
     string dir=CheckedDir(dest.Text.Trim(),prior);if(!String.IsNullOrEmpty(prior)&&!Eq(dir,EqPath(prior)))throw new IOException("Для смены папки уже установленной версии сначала удалите приложение в параметрах Windows. Сопряжение останется.");
     string risk=Safety.ParentRisk(dir);
     string priorRuntime=ReadReg(Brand.RegKey,"RuntimePath");
     string runtime=SelectRuntimeDirectory(dir,risk,priorRuntime);
     CheckRuntimeDestination(dir,runtime,priorRuntime);
     PublicHome approvedPublic=lan.Checked?visiblePublic:null;
     bool allowDhcp=approvedPublic!=null&&dhcp.Enabled&&dhcp.Checked;
     if(Running()){MessageBox.Show(this,"Пульт уже запущен. В трее откройте его меню → Выход и снова нажмите «Установить». Установщик не остановит его принудительно.",Brand.Name);return;}
     string old=ReadReg(RunKey,RunName);
     if(startup.Checked&&!String.IsNullOrEmpty(old)&&!LegacyRun(old)&&!SameManagedRun(old,prior)&&!SameManagedRun(old,dir))throw new IOException("Автозапуск уже принадлежит другой копии. Снимите флажок или отключите старую запись.");
     string shortcut=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs),Brand.Name+".lnk");
     if(String.IsNullOrEmpty(prior)&&File.Exists(shortcut))throw new IOException("В меню Пуск уже есть одноимённый ярлык. Переименуйте его перед установкой.");
     if(desktop.Checked&&String.IsNullOrEmpty(prior)&&File.Exists(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),Brand.Name+".lnk")))throw new IOException("Одноимённый ярлык рабочего стола уже существует. Снимите флажок.");
     busy=true;install.Enabled=choose.Enabled=cancel.Enabled=dest.Enabled=startup.Enabled=desktop.Enabled=lan.Enabled=dhcp.Enabled=false;info.Text="Идёт установка. Дождитесь завершения, прежде чем закрыть окно.";
     bool d=desktop.Checked,a=startup.Checked,network=lan.Checked;
#if SENSOR_ADDON
     bool wantSensor=sensor.Checked;sensor.Enabled=removeSensor.Enabled=false;
#endif
     using(var pathLock=Safety.Reserve(dir,risk))
     using(var runtimeLock=Eq(dir,runtime)?null:Safety.Reserve(runtime,"")){
     // Recheck target contents while ancestor and private destination handles are held.
     CheckedDir(dest.Text.Trim(),prior);
     if(!String.IsNullOrEmpty(prior)&&Directory.EnumerateFiles(dir).Any(p=>{string x=Path.GetFileName(p);return (x.StartsWith("PocketPCRemote.previous-",StringComparison.OrdinalIgnoreCase)&&x.EndsWith(".exe",StringComparison.OrdinalIgnoreCase))||(x.StartsWith("update-rejected-",StringComparison.OrdinalIgnoreCase)&&x.EndsWith(".txt",StringComparison.OrdinalIgnoreCase));}))
       throw new IOException("Старый MSI может удалить файлы PocketPCRemote.previous-*.exe или update-rejected-*.txt. Сохраните их вне папки установки и повторите. Мастер ничего не удалял.");
     if(!Eq(prior,RegisteredInstall(ReadReg(Brand.RegKey,"Path"))))throw new IOException("Регистрация предыдущей установки изменилась. Откройте мастер заново.");
     int msi=await Task.Run(()=>InstallAt(dir,runtime,d,a));committed=true;
     if(msi==3010){MessageBox.Show(this,"Windows Installer принял обновление. Для завершения перезагрузите Windows. Программа, правило сети и дополнительные компоненты сейчас не запускались.",Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Information);busy=false;Close();return;}
     VerifyInstalled(dir);RecoverReceipt(dir);if(!Eq(dir,runtime)){VerifyInstalled(runtime);RecoverReceipt(runtime);}
     // An explicitly unchecked legacy startup preference should not start a second copy.
     if(!a&&LegacyRun(old)&&Eq(old,ReadReg(RunKey,RunName)))using(var rk=Registry.CurrentUser.OpenSubKey(RunKey,true)){if(rk!=null)rk.DeleteValue(RunName,false);}
     string net="";
     if(network){try{int ec=await Task.Run(()=>approvedPublic==null?Firewall(runtime):PublicFirewall(runtime,approvedPublic,allowDhcp));net=ec==13?"\nДоступ в общедоступной сети не подтверждён: проверьте сеть и повторите настройку. Профиль Windows не менялся.":ec==0?"\nДоступ телефона в домашней сети настроен.":ec==12?"\nWindows относит сеть к общедоступным. Правила не изменены. Подключитесь к доверенной частной домашней сети и повторите настройку.":ec==11?"\nНастройка сети ещё выполняется. Дождитесь её завершения, прежде чем повторять.":"\nДоступ не подтверждён. См. Readme.txt в папке установки.";}catch{net="\nНастройка сети отменена или недоступна. См. Readme.txt.";}}
#if SENSOR_ADDON
     if(wantSensor){info.Text="Настройка дополнительного датчика…";try{int ec=await Task.Run(()=>SensorAddon.Run(false));net+="\n"+SensorAddon.Result(ec,false);}catch(Exception e){net+="\nДополнительный датчик не настроен: "+e.Message;}}
#endif
     bool startNow=MessageBox.Show(this,"Установлено в:\n"+dir+net+"\n\nЗапустить приложение сейчас?",Brand.Name,MessageBoxButtons.YesNo,MessageBoxIcon.Information)==DialogResult.Yes;
     if(startNow)Process.Start(new ProcessStartInfo(Path.Combine(runtime,"PocketPCRemote.exe")){UseShellExecute=false,WorkingDirectory=runtime});}busy=false;Close();
   }catch(Exception e){busy=false;if(committed){MessageBox.Show(this,"Основная установка завершилась, но проверка файлов или один из следующих шагов не выполнен:\n"+e.Message+"\nПрограмма не запускалась автоматически. При необходимости повторно откройте полный мастер.",Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Warning);Close();return;}install.Enabled=choose.Enabled=cancel.Enabled=dest.Enabled=desktop.Enabled=lan.Enabled=true;
#if SENSOR_ADDON
     sensor.Enabled=removeSensor.Enabled=true;
#endif
     choose.Enabled=String.IsNullOrEmpty(prior);startup.Enabled=true;dhcp.Enabled=lan.Checked&&visiblePublic!=null;info.Text="Установка не завершена. Исправьте причину и попробуйте снова.";MessageBox.Show(this,e.Message,Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Warning);}
 }
 static void Install(string dir,bool desktop,bool startup){
   using(var held=Safety.Reserve(dir,""))InstallAt(dir,dir,desktop,startup);
 }
 [System.Runtime.InteropServices.DllImport("msi.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode,ExactSpelling=true)]
 static extern int MsiQueryProductStateW(string productCode);
 internal static string RepairFlags(int state){return state==5?" REINSTALL=ALL REINSTALLMODE=vamus":"";}
 [System.Runtime.InteropServices.DllImport("msi.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode,ExactSpelling=true)]
 static extern uint MsiEnumRelatedProductsW(string family,uint reserved,uint index,StringBuilder code);
 [System.Runtime.InteropServices.DllImport("msi.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode,ExactSpelling=true)]
 static extern int MsiGetComponentPathW(string product,string component,StringBuilder path,ref uint length);
 internal static string ReconcilePrior(string registered,string hint){
   if(String.IsNullOrEmpty(registered)&&String.IsNullOrEmpty(hint))return null;
   if(String.IsNullOrEmpty(registered)||(!String.IsNullOrEmpty(hint)&&!Eq(EqPath(registered),EqPath(hint))))throw new IOException("Регистрация MSI не совпадает с сохранённой папкой PC Buddy. Установка остановлена; старые файлы не изменены.");
   return EqPath(registered);
 }
 static string RegisteredInstall(string hint){
   string registered=null;for(uint i=0;;i++){var code=new StringBuilder(39);uint rc=MsiEnumRelatedProductsW(Brand.UpgradeCode,0,i,code);
     if(rc==259)break;if(rc!=0||i!=0)throw new IOException("Не удалось однозначно определить предыдущую установку PC Buddy.");
     uint n=32768;var path=new StringBuilder((int)n);int state=MsiGetComponentPathW(code.ToString(),Brand.AppComponent,path,ref n);
     if(state!=3||n==0||!Eq(Path.GetFileName(path.ToString()),"PocketPCRemote.exe"))throw new IOException("Не удалось определить путь зарегистрированной версии PC Buddy. Установка остановлена без изменений.");
     registered=Path.GetDirectoryName(path.ToString());
   }return ReconcilePrior(registered,hint);
 }
 internal static void RejectDowngrade(string dir){
   string path=Path.Combine(dir,"PocketPCRemote.exe");if(!File.Exists(path))return;
   if((File.GetAttributes(path)&FileAttributes.ReparsePoint)!=0)throw new IOException("Недопустимый путь к установленной программе.");
   var v=FileVersionInfo.GetVersionInfo(path);var actual=new Version(v.FileMajorPart,v.FileMinorPart,v.FileBuildPart);
   if(actual.CompareTo(new Version(Brand.Version))>0)throw new IOException("На ПК уже работает более новая версия PC Buddy ("+actual+"). Этот мастер "+Brand.Version+" её не заменит. Скачайте полный установщик версии "+actual+" или новее.");
 }
 static int InstallAt(string dir,string runtime,bool desktop,bool startup){
   string msi=CachePayload();string app=Path.Combine(Environment.SystemDirectory,"msiexec.exe");bool separated=!Eq(dir,runtime);string features="Core"+(separated?",ProtectedRuntime":"")+(desktop?",Desktop":"")+(startup?",Startup":"");
   // REMOVE optional features explicitly during maintenance only after checking product installation state.
   string args="/i "+Quote(msi)+(Brand.Fixture?" /qn":" /passive")+" /norestart INSTALLDIR="+Quote(dir)+" RUNTIMEDIR="+Quote(runtime)+" ADDLOCAL="+features+RepairFlags(MsiQueryProductStateW(Brand.ProductCode));
   if(!String.IsNullOrEmpty(RegisteredInstall(ReadReg(Brand.RegKey,"Path")))){RejectDowngrade(dir);if(separated)RejectDowngrade(runtime);string rem=(!desktop?"Desktop":"")+(!desktop&&!startup?",":"")+(!startup?"Startup":"");if(!separated)rem+=(rem.Length>0?",":"")+"ProtectedRuntime";if(rem.Length>0)args+=" REMOVE="+rem;}var p=Process.Start(new ProcessStartInfo(app,args){UseShellExecute=false});p.WaitForExit();int n=p.ExitCode;p.Dispose();
   return MsiResult(n);
 }
 internal static int MsiResult(int n){
   if(n!=0&&n!=3010)throw new IOException("Windows Installer вернул код "+n+". Рабочая версия не удалялась вручную.");
   return n;
 }
 internal static void VerifyInstalled(string dir){
   foreach(string name in new[]{"PocketPCRemote.exe","PocketPCRemoteUpdate.exe"}){
     string p=Path.Combine(dir,name);if(!File.Exists(p)||(File.GetAttributes(p)&FileAttributes.ReparsePoint)!=0)throw new IOException("Не найден установленный файл: "+name);
     using(var f=new FileStream(p,FileMode.Open,FileAccess.Read,FileShare.Read))using(var sha=SHA256.Create()){
       string expected=name=="PocketPCRemote.exe"?Brand.MainSha256:Brand.HelperSha256;
       if(f.Length<1||f.Length>64L*1024*1024||!Eq(BitConverter.ToString(sha.ComputeHash(f)).Replace("-",""),expected))throw new IOException("Содержимое файла "+name+" отличается от полного установщика. Резервная копия сохранена.");
       var v=FileVersionInfo.GetVersionInfo(p);if(String.Format("{0}.{1}.{2}",v.FileMajorPart,v.FileMinorPart,v.FileBuildPart)!=Brand.Version)throw new IOException("Версия файла "+name+" не соответствует "+Brand.Version+".");
     }
   }
 }
 // Cleanup after a verified full MSI repair only. Never glob, run or delete an
 // unknown executable. Interrupted backups use an exact nonce and content hash.
 static void RecoverReceipt(string dir){
   string j=Path.Combine(dir,".pcbuddy-update-pending-v1");if(!File.Exists(j))return;
   var f=new FileInfo(j);if(f.Length>1024||(f.Attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("Неизвестный журнал обновления оставлен без изменений.");
   var lines=File.ReadAllLines(j);if(lines.Length!=6||lines[0]!="PCBuddy transaction 1"||!System.Text.RegularExpressions.Regex.IsMatch(lines[1],@"\A[a-f0-9]{32}\z")||!System.Text.RegularExpressions.Regex.IsMatch(lines[3],@"\A[a-f0-9]{64}\z")||!System.Text.RegularExpressions.Regex.IsMatch(lines[5],@"\A[a-f0-9]{64}\z"))throw new IOException("Неизвестный журнал обновления оставлен без изменений.");
   string b=Path.Combine(dir,".pcbuddy-backup-"+lines[1]+".exe");
   if(File.Exists(b)){var info=new FileInfo(b);if((info.Attributes&FileAttributes.ReparsePoint)!=0||info.Length>64L*1024*1024||!Eq(Hash(File.ReadAllBytes(b)),lines[3]))throw new IOException("Резервная копия отличается от журнала. Файл сохранён.");File.Delete(b);}
   File.Delete(j);
 }
 static bool IsFixtureBuild(){return Brand.Fixture;}
 sealed class PublicHome {
  internal string Scope,Ip,Network,Cidr;
  internal static PublicHome Parse(string s){
   if(s==null||s.Length>768)return null;
   var m=System.Text.RegularExpressions.Regex.Match(s.TrimEnd('\r','\n'),@"\A([a-f0-9]{32}:[a-f0-9]{32}:([0-9.]{7,15}/(?:1[6-9]|2[0-9]|30)):[0-9.]{7,15}) ([0-9.]{7,15}) ([a-zA-Z0-9+/=]{0,512})\z");
   if(!m.Success)return null;
   string label=Encoding.UTF8.GetString(Convert.FromBase64String(m.Groups[4].Value));
   label=new string(label.Where(c=>Char.IsLetterOrDigit(c)||c==' '||c=='-'||c=='_').Take(32).ToArray()).Trim();
   return new PublicHome{Scope=m.Groups[1].Value,Ip=m.Groups[3].Value,Cidr=m.Groups[2].Value,Network=label.Length==0?"Ethernet":label};
  }
 }
 PublicHome visiblePublic;
 void ShowDhcpOption(PublicHome home){
  if(Controls.Contains(dhcp))return;
  // Insert just one row when Public Ethernet is positively identified; keep the other layouts compact.
  SuspendLayout();
  try{
   int row=startup.Top-desktop.Top;
   foreach(Control c in Controls)if(c.Top>lan.Top)c.Top+=row;
   ClientSize=new Size(ClientSize.Width,ClientSize.Height+row);
   dhcp.SetBounds(lan.Left,lan.Top+row,lan.Width,lan.Height);
   dhcp.Text="Автоподключение при смене IP ПК внутри "+home.Cidr;
   dhcp.Enabled=lan.Checked;dhcp.Checked=false;dhcp.Visible=true;Controls.Add(dhcp);
   dhcp.CheckedChanged+=(o,e)=>{info.Text=dhcp.Checked?
    "Автоподключение: и адрес ПК, и адрес телефона должны быть в "+home.Cidr+". Только этот Ethernet, PC Buddy и TCP 47823.":
    "Доступ только на текущем адресе ПК "+home.Ip+" для телефонов из "+home.Cidr+". Профиль Windows не изменится.";};
  }finally{ResumeLayout();}
 }
 async Task ShowNetwork(){
  if(IsFixtureBuild()||Environment.GetCommandLineArgs().Length!=1)return;
  string originalInfo=info.Text;bool found=false;
  // Never allow a Private opt-in to be submitted before the Public probe finishes.
  // The probe is read-only and has a bounded timeout.
  lan.Checked=false;lan.Enabled=false;install.Enabled=false;
  info.Text="Определение текущей домашней сети…";
  try{
   var home=await Task.Run(()=>DiscoverPublic());
   if(home==null||busy||IsDisposed)return;
   // An already selected Private action must never turn into Public consent.
   lan.Checked=false;visiblePublic=home;found=true;ShowDhcpOption(home);
   lan.Text="Разрешить телефон в общедоступной сети «"+home.Network+"» (UAC)";
   info.Text="Только эта домашняя сеть Ethernet: "+home.Cidr+", адрес ПК "+home.Ip+". В чужой сети не включайте. Профиль Windows не изменится.";
  }catch{/* Unknown network: original Private-only path remains fail-closed. */}
  finally{if(!busy&&!IsDisposed){if(!found)info.Text=originalInfo;lan.Enabled=true;install.Enabled=true;}}
 }
 static string Script(string name){return Encoding.UTF8.GetString(Embedded(name)).TrimStart('\uFEFF');}
 static string PowerShell{get{return Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe");}}
 // All scripts are fixed installer resources. Transport their UTF-8 bytes directly (one
 // encoding layer) to stay within CreateProcess's command-line limit for long paths.
 static string ScriptArgs(string code){
  var b=Convert.ToBase64String(Encoding.UTF8.GetBytes(code));
  var args="-NoLogo -NoProfile -NonInteractive -Command \"& ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('"+b+"'))))\"";
  if(args.Length+PowerShell.Length>32000)throw new IOException("Слишком длинная команда настройки сети.");return args;
 }
 static string SystemModules{get{return "$ErrorActionPreference='Stop'\n$env:PSModulePath=[IO.Path]::Combine([Environment]::SystemDirectory,'WindowsPowerShell\\v1.0\\Modules')\n";}}
 static string RunReadOnly(ProcessStartInfo psi){
  psi.UseShellExecute=false;psi.RedirectStandardOutput=true;psi.CreateNoWindow=true;
  using(var p=Process.Start(psi)){
   var read=p.StandardOutput.ReadToEndAsync();
   if(!p.WaitForExit(15000)){try{p.Kill();}catch{}return null;}
   return p.ExitCode==0&&read.Wait(1000)?read.Result:null;
  }
 }
 static PublicHome DiscoverPublic(){
  // Native IP Helper/NLM matches the server's discovery logic. Unlike CIM/WinRT this
  // can run successfully in a standard user process with restricted management access.
  byte[] data;
  using(var compressed=new MemoryStream(Embedded("NetworkProbe.gz")))
  using(var gzip=new System.IO.Compression.GZipStream(compressed,System.IO.Compression.CompressionMode.Decompress))
  using(var output=new MemoryStream()){gzip.CopyTo(output);data=output.ToArray();}
  if(data.Length<1||data.Length>64L*1024*1024||!Eq(Hash(data),Brand.MainSha256))return null;
  string dir=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"PocketPCRemoteInstaller","Probe",Brand.MainSha256.Substring(0,20));
  using(var held=Safety.Reserve(dir,"")){
   string probe=Path.Combine(dir,"NetworkProbe.exe");
   if(!File.Exists(probe)){using(var file=new FileStream(probe,FileMode.CreateNew,FileAccess.Write,FileShare.None)){file.Write(data,0,data.Length);file.Flush(true);}}
   if((File.GetAttributes(probe)&FileAttributes.ReparsePoint)!=0)return null;
   using(var file=new FileStream(probe,FileMode.Open,FileAccess.Read,FileShare.Read))
   using(var sha=SHA256.Create()){
    if(file.Length!=data.Length||!Eq(BitConverter.ToString(sha.ComputeHash(file)).Replace("-",""),Brand.MainSha256))return null;
    string result=RunReadOnly(new ProcessStartInfo(probe,"--inspect-public-home"){WorkingDirectory=dir});
    return result==null?null:PublicHome.Parse(result.TrimEnd('\r','\n')+" ");
   }
  }
 }
 static string TargetVars(string exe){return "$Target=[Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('"+Convert.ToBase64String(Encoding.Unicode.GetBytes(exe))+"'))\n$ExpectedSha256='"+Brand.MainSha256+"'\n";}
 static int Firewall(string dir){
  if(IsFixtureBuild())throw new InvalidOperationException("QA setup cannot change firewall rules.");
  string src=SystemModules+TargetVars(Path.Combine(dir,"PocketPCRemote.exe"))+Script("FirewallPins.ps1")+"\n"+Script("Firewall.ps1");
  using(var p=Process.Start(new ProcessStartInfo(PowerShell,ScriptArgs(src)){UseShellExecute=true,Verb="runas",WorkingDirectory=Environment.SystemDirectory,WindowStyle=ProcessWindowStyle.Hidden}))return p.WaitForExit(90000)?p.ExitCode:11;
 }
 static System.Threading.EventWaitHandle Signal(string name,System.Security.AccessControl.EventWaitHandleSecurity acl){
  bool made;var ev=new System.Threading.EventWaitHandle(false,System.Threading.EventResetMode.ManualReset,name,out made,acl);if(!made){ev.Dispose();throw new IOException("Конфликт сеанса настройки сети.");}return ev;
 }
 static int PublicFirewall(string dir,PublicHome home,bool allowDhcp){
  if(IsFixtureBuild()||Safety.Elevated())throw new InvalidOperationException("Public setup requires the ordinary user.");
  Safety.CheckAncestors(dir);
  string exe=Path.Combine(dir,"PocketPCRemote.exe");
  using(var locked=new FileStream(exe,FileMode.Open,FileAccess.Read,FileShare.Read))
  using(var hash=SHA256.Create())
  using(var identity=System.Security.Principal.WindowsIdentity.GetCurrent()){
   if(!Eq(BitConverter.ToString(hash.ComputeHash(locked)).Replace("-",""),Brand.MainSha256))return 13;
   var current=RunReadOnly(new ProcessStartInfo(exe,"--inspect-public-home"){WorkingDirectory=dir});
   if(current==null||current.TrimEnd('\r','\n')!=home.Scope+" "+home.Ip)return 13;
   string token=@"Local\PCBuddyPublic-"+Guid.NewGuid().ToString("N");var acl=new System.Security.AccessControl.EventWaitHandleSecurity();
   foreach(var who in new[]{identity.User,new System.Security.Principal.SecurityIdentifier(System.Security.Principal.WellKnownSidType.BuiltinAdministratorsSid,null),new System.Security.Principal.SecurityIdentifier(System.Security.Principal.WellKnownSidType.LocalSystemSid,null)})
    acl.AddAccessRule(new System.Security.AccessControl.EventWaitHandleAccessRule(who,System.Security.AccessControl.EventWaitHandleRights.FullControl,System.Security.AccessControl.AccessControlType.Allow));
   using(var ready=Signal(token+"R",acl))using(var yes=Signal(token+"Y",acl))using(var no=Signal(token+"N",acl)){
    string src=SystemModules+TargetVars(exe)+(allowDhcp?"$GrantDynamic=$true\n":"$GrantDynamic=$false\n")+"$GrantScope='"+home.Scope+"';$GrantIp='"+home.Ip+"';$OwnerSid='"+identity.User.Value+"';$Token='"+token+"'\n"+Script("FirewallPins.ps1")+"\n"+Script("PublicNetwork.ps1")+"\n"+Script("PublicFirewall.ps1")+"\n"+Script("PublicFirewallEntry.ps1");
    using(var p=Process.Start(new ProcessStartInfo(PowerShell,ScriptArgs(src)){UseShellExecute=true,Verb="runas",WorkingDirectory=Environment.SystemDirectory,WindowStyle=ProcessWindowStyle.Hidden})){
     bool acknowledged=false;
     try{
      var watch=Stopwatch.StartNew();
      while(!ready.WaitOne(150)){if(p.HasExited||watch.ElapsedMilliseconds>60000)return 13;}
      var result=RunReadOnly(new ProcessStartInfo(exe,(allowDhcp?"--authorize-public-home-dynamic ":"--authorize-public-home ")+home.Scope+" "+home.Ip){WorkingDirectory=dir});
      if(result==null)return 13;yes.Set();acknowledged=true;
      return p.WaitForExit(10000)&&p.ExitCode==0?0:13;
     }finally{if(!acknowledged){no.Set();p.WaitForExit(10000);}}
    }
   }
  }
 }
 // Network-only mode. No MSI install, EXE replacement, pairing reset, service, or network profile change.
 static int RepairPublicHome(){
  if(IsFixtureBuild()||Safety.Elevated())return 13;
  string installed=RegisteredInstall(ReadReg(Brand.RegKey,"Path"));
  string runtime=ReadReg(Brand.RegKey,"RuntimePath");
  if(String.IsNullOrEmpty(installed)||String.IsNullOrEmpty(runtime)||
     !(Eq(EqPath(runtime),installed)||Eq(EqPath(runtime),EqPath(ProtectedRuntimePath())))||!Directory.Exists(runtime))return 13;
  using(var held=Safety.Reserve(runtime,"")){
   VerifyInstalled(runtime);
   // Use only this setup's verified embedded build for ordinary discovery. PublicFirewall checks the installed EXE again.
   var home=DiscoverPublic();
   if(home==null){MessageBox.Show("Не удалось подтвердить ранее настроенную домашнюю сеть Ethernet. Доступ не изменён.",Brand.Name);return 13;}
   string prompt="Разрешить этому ПК менять IP внутри вашей домашней сети Ethernet "+home.Cidr+"?\n\nТекущий адрес: "+home.Ip+". Правило разрешит TCP 47823 только для PC Buddy, этого адаптера и локальных адресов указанной подсети. Выберите «Нет», если не узнаёте сеть. Windows запросит подтверждение администратора.";
   if(MessageBox.Show(prompt,Brand.Name+" — восстановление доступа",MessageBoxButtons.YesNo,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)!=DialogResult.Yes)return 6;
   int result=PublicFirewall(runtime,home,true);
   MessageBox.Show(result==0?"Доступ настроен. Вернитесь в PC Buddy.":"Доступ не подтверждён: проверьте сеть и повторите настройку.",Brand.Name);
   return result;
  }
 }
 [STAThread] public static int Main(string[] args){
   if(args.Length==1&&args[0]=="--repair-public-home"){try{return RepairPublicHome();}catch(System.ComponentModel.Win32Exception e){if(e.NativeErrorCode==1223)return 6;MessageBox.Show("Не удалось запустить настройку доступа. Изменения не подтверждены.",Brand.Name);return 13;}catch(Exception){MessageBox.Show("Этот сетевой мастер недоступен или не совпадает с установленной версией. Установка и сопряжение не изменялись.",Brand.Name);return 13;}}
#if SENSOR_ADDON
   if(args.Length==1&&args[0]=="--remove-sensor"){try{if(!SensorAddon.ConfirmRemove(null))return 6;int code=SensorAddon.Run(true);MessageBox.Show(SensorAddon.Result(code,true),Brand.Name);return code;}catch(Exception e){MessageBox.Show(e.Message,Brand.Name);return 7;}}
#endif
   if(args.Length==2&&args[0]=="--preview"&&!File.Exists(args[1])){Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);using(var w=new Wizard()){w.StartPosition=FormStartPosition.Manual;w.Location=new Point(-30000,-30000);w.ShowInTaskbar=false;w.Show();Application.DoEvents();w.PerformLayout();using(var b=new Bitmap(w.Width,w.Height)){w.DrawToBitmap(b,new Rectangle(0,0,b.Width,b.Height));b.Save(args[1],System.Drawing.Imaging.ImageFormat.Png);}}return 0;}if(args.Length>0){if(args.Length==2&&args[0]=="--extract-msi"&&!File.Exists(args[1])){byte[] data=Embedded("Payload.msi");if(!Eq(Hash(data),Brand.Sha256))return 2;using(var f=new FileStream(args[1],FileMode.CreateNew,FileAccess.Write))f.Write(data,0,data.Length);return 0;}return 2;}
   try{if(Safety.Elevated()){MessageBox.Show("Откройте установщик обычным двойным щелчком, не от имени администратора. Установка выполняется для текущего пользователя.",Brand.Name);return 1;}Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);Application.Run(new Wizard());return 0;}catch(Exception e){MessageBox.Show(e.Message,Brand.Name);return 1;}
 }
}
