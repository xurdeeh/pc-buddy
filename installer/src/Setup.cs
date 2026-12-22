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
 readonly CheckBox desktop=new CheckBox(),startup=new CheckBox(),lan=new CheckBox();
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
 static bool SameManagedRun(string old,string path){return !String.IsNullOrEmpty(path)&&Eq(old,Quote(Path.Combine(path,"PocketPCRemote.exe"))+" --background");}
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
   CancelButton=cancel;FormClosing+=(o,e)=>{if(busy)e.Cancel=true;};
 }
 static bool Running(){foreach(var n in (IsFixtureBuild()?new[]{"PCBuddyIsolatedQATray"}:new[]{"PocketPCRemote","pocket-pc-remote"})){foreach(var p in Process.GetProcessesByName(n))using(p){if(p.SessionId==Process.GetCurrentProcess().SessionId)return true;}}return false;}
 internal enum InstallPlan { Back, Install, InstallWithRule, InstallWithoutRequestedRule }
 internal static InstallPlan ChooseInstall(string dir,string risk,bool requestNetwork,Func<string,bool> confirm,Func<string,DialogResult> confirmNetwork){
   if(String.IsNullOrEmpty(risk))return requestNetwork?InstallPlan.InstallWithRule:InstallPlan.Install;
   string msg="Другой пользователь этого ПК может заменить папку:\n"+risk.Replace("\n","; ")+"\n\nТогда при запуске PC Buddy, в том числе из автозагрузки, может открыться чужая программа с вашими правами. Права папок мастер не меняет.\n\nБезопаснее выбрать личную папку. Всё равно установить в "+dir+"?";
   if(!confirm(msg))return InstallPlan.Back;
   if(!requestNetwork)return InstallPlan.Install;
   string exe=Path.Combine(dir,"PocketPCRemote.exe");
   string networkWarning="Правило брандмауэра привязано к пути, а не к подписи или хешу файла:\n"+exe+"\n\nПосле завершения установки другой пользователь может заменить файл по этому пути, и другая программа получит разрешение по прежнему правилу. Исключение может остаться после удаления PC Buddy. Безопаснее выбрать личную папку.\n\nДа — разрешить правило только для этого EXE, в частной домашней сети (запрос UAC).\nНет — установить здесь без создания или изменения сетевого правила.\nОтмена — вернуться к выбору папки.";
   var choice=confirmNetwork(networkWarning);
   if(choice==DialogResult.Yes)return InstallPlan.InstallWithRule;
   if(choice==DialogResult.No)return InstallPlan.InstallWithoutRequestedRule;
   return InstallPlan.Back;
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
     var plan=ChooseInstall(dir,risk,lan.Checked,msg=>MessageBox.Show(this,msg,"PC Buddy: общая папка",MessageBoxButtons.YesNo,MessageBoxIcon.Warning,MessageBoxDefaultButton.Button2)==DialogResult.Yes,msg=>MessageBox.Show(this,msg,"PC Buddy: предупреждение о сетевом доступе",MessageBoxButtons.YesNoCancel,MessageBoxIcon.Warning,MessageBoxDefaultButton.Button2));
     if(plan==InstallPlan.Back){if(dest.Enabled)dest.Focus();return;}
     if(Running()){MessageBox.Show(this,"Пульт уже запущен. В трее откройте его меню → Выход и снова нажмите «Установить». Установщик не остановит его принудительно.",Brand.Name);return;}
     string old=ReadReg(RunKey,RunName);
     if(startup.Checked&&!String.IsNullOrEmpty(old)&&!LegacyRun(old)&&!SameManagedRun(old,prior)&&!SameManagedRun(old,dir))throw new IOException("Автозапуск уже принадлежит другой копии. Снимите флажок или отключите старую запись.");
     string shortcut=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs),Brand.Name+".lnk");
     if(String.IsNullOrEmpty(prior)&&File.Exists(shortcut))throw new IOException("В меню Пуск уже есть одноимённый ярлык. Переименуйте его перед установкой.");
     if(desktop.Checked&&String.IsNullOrEmpty(prior)&&File.Exists(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),Brand.Name+".lnk")))throw new IOException("Одноимённый ярлык рабочего стола уже существует. Снимите флажок.");
     busy=true;install.Enabled=choose.Enabled=cancel.Enabled=dest.Enabled=startup.Enabled=desktop.Enabled=lan.Enabled=false;info.Text="Идёт установка. Дождитесь завершения, прежде чем закрыть окно.";
     bool d=desktop.Checked,a=startup.Checked,network=plan==InstallPlan.InstallWithRule;
#if SENSOR_ADDON
     bool wantSensor=sensor.Checked;sensor.Enabled=removeSensor.Enabled=false;
#endif
     using(var pathLock=Safety.Reserve(dir,risk)){
     // Recheck target contents while ancestor and private destination handles are held.
     CheckedDir(dest.Text.Trim(),prior);
     if(!String.IsNullOrEmpty(prior)&&Directory.EnumerateFiles(dir).Any(p=>{string x=Path.GetFileName(p);return (x.StartsWith("PocketPCRemote.previous-",StringComparison.OrdinalIgnoreCase)&&x.EndsWith(".exe",StringComparison.OrdinalIgnoreCase))||(x.StartsWith("update-rejected-",StringComparison.OrdinalIgnoreCase)&&x.EndsWith(".txt",StringComparison.OrdinalIgnoreCase));}))
       throw new IOException("Старый MSI может удалить файлы PocketPCRemote.previous-*.exe или update-rejected-*.txt. Сохраните их вне папки установки и повторите. Мастер ничего не удалял.");
     if(!Eq(prior,RegisteredInstall(ReadReg(Brand.RegKey,"Path"))))throw new IOException("Регистрация предыдущей установки изменилась. Откройте мастер заново.");
     int msi=await Task.Run(()=>InstallReserved(dir,d,a));committed=true;
     if(msi==3010){MessageBox.Show(this,"Windows Installer принял обновление. Для завершения перезагрузите Windows. Программа, правило сети и дополнительные компоненты сейчас не запускались.",Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Information);busy=false;Close();return;}
     VerifyInstalled(dir);RecoverReceipt(dir);
     // An explicitly unchecked legacy startup preference should not start a second copy.
     if(!a&&LegacyRun(old)&&Eq(old,ReadReg(RunKey,RunName)))using(var rk=Registry.CurrentUser.OpenSubKey(RunKey,true)){if(rk!=null)rk.DeleteValue(RunName,false);}
     string net=plan==InstallPlan.InstallWithoutRequestedRule?"\nДоступ телефона: правила брандмауэра не изменены. Windows может блокировать подключение.":"";
     if(network){try{int ec=await Task.Run(()=>Firewall(dir));net=ec==0?"\nДоступ телефона в домашней сети настроен.":ec==12?"\nWindows относит сеть к общедоступным. Правила не изменены. Подключитесь к доверенной частной домашней сети и повторите настройку.":ec==11?"\nНастройка сети ещё выполняется. Дождитесь её завершения, прежде чем повторять.":"\nДоступ не подтверждён. См. Readme.txt в папке установки.";}catch{net="\nНастройка сети отменена или недоступна. См. Readme.txt.";}}
#if SENSOR_ADDON
     if(wantSensor){info.Text="Настройка дополнительного датчика…";try{int ec=await Task.Run(()=>SensorAddon.Run(false));net+="\n"+SensorAddon.Result(ec,false);}catch(Exception e){net+="\nДополнительный датчик не настроен: "+e.Message;}}
#endif
     bool startNow=MessageBox.Show(this,"Установлено в:\n"+dir+net+"\n\nЗапустить приложение сейчас?",Brand.Name,MessageBoxButtons.YesNo,MessageBoxIcon.Information)==DialogResult.Yes;
     if(startNow)Process.Start(new ProcessStartInfo(Path.Combine(dir,"PocketPCRemote.exe")){UseShellExecute=false,WorkingDirectory=dir});}busy=false;Close();
   }catch(Exception e){busy=false;if(committed){MessageBox.Show(this,"Основная установка завершилась, но проверка файлов или один из следующих шагов не выполнен:\n"+e.Message+"\nПрограмма не запускалась автоматически. При необходимости повторно откройте полный мастер.",Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Warning);Close();return;}install.Enabled=choose.Enabled=cancel.Enabled=dest.Enabled=desktop.Enabled=lan.Enabled=true;
#if SENSOR_ADDON
     sensor.Enabled=removeSensor.Enabled=true;
#endif
     choose.Enabled=String.IsNullOrEmpty(prior);startup.Enabled=true;info.Text="Установка не завершена. Исправьте причину и попробуйте снова.";MessageBox.Show(this,e.Message,Brand.Name,MessageBoxButtons.OK,MessageBoxIcon.Warning);}
 }
 static void Install(string dir,bool desktop,bool startup){
   using(var held=Safety.Reserve(dir,""))InstallReserved(dir,desktop,startup);
 }
 [System.Runtime.InteropServices.DllImport("msi.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode,ExactSpelling=true)]
 static extern int MsiQueryProductStateW(string productCode);
 internal static string RepairFlags(int state){return state==5?" REINSTALL=Core REINSTALLMODE=vamus":"";}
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
 static int InstallReserved(string dir,bool desktop,bool startup){
   string msi=CachePayload();string app=Path.Combine(Environment.SystemDirectory,"msiexec.exe");string features="Core"+(desktop?",Desktop":"")+(startup?",Startup":"");
   // REMOVE optional features explicitly during maintenance only after checking product installation state.
   string args="/i "+Quote(msi)+(Brand.Fixture?" /qn":" /passive")+" /norestart INSTALLDIR="+Quote(dir)+" ADDLOCAL="+features+RepairFlags(MsiQueryProductStateW(Brand.ProductCode));
   if(!String.IsNullOrEmpty(RegisteredInstall(ReadReg(Brand.RegKey,"Path")))){RejectDowngrade(dir);string rem=(!desktop?"Desktop":"")+(!desktop&&!startup?",":"")+(!startup?"Startup":"");if(rem.Length>0)args+=" REMOVE="+rem;}var p=Process.Start(new ProcessStartInfo(app,args){UseShellExecute=false});p.WaitForExit();int n=p.ExitCode;p.Dispose();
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
 static int Firewall(string dir){
   if(IsFixtureBuild())throw new InvalidOperationException("QA setup cannot change firewall rules.");
   // Administrative elevation is reserved for the fixed, embedded firewall operation only.
   string exe=Path.Combine(dir,"PocketPCRemote.exe"),b64=Convert.ToBase64String(Encoding.Unicode.GetBytes(exe));
   string cmd="$Target=[Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('"+b64+"'))\n$ExpectedSha256='"+Brand.MainSha256+"'\n"+Encoding.UTF8.GetString(Embedded("Firewall.ps1")).TrimStart('\uFEFF');
   string enc=Convert.ToBase64String(Encoding.Unicode.GetBytes(cmd));using(var p=Process.Start(new ProcessStartInfo(Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe"),"-NoLogo -NoProfile -NonInteractive -EncodedCommand "+enc){UseShellExecute=true,Verb="runas",WorkingDirectory=Environment.SystemDirectory,WindowStyle=ProcessWindowStyle.Hidden})){return p.WaitForExit(90000)?p.ExitCode:11;}
 }
 [STAThread] public static int Main(string[] args){
#if SENSOR_ADDON
   if(args.Length==1&&args[0]=="--remove-sensor"){try{if(!SensorAddon.ConfirmRemove(null))return 6;int code=SensorAddon.Run(true);MessageBox.Show(SensorAddon.Result(code,true),Brand.Name);return code;}catch(Exception e){MessageBox.Show(e.Message,Brand.Name);return 7;}}
#endif
   if(args.Length==2&&args[0]=="--preview"&&!File.Exists(args[1])){Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);using(var w=new Wizard()){w.StartPosition=FormStartPosition.Manual;w.Location=new Point(-30000,-30000);w.ShowInTaskbar=false;w.Show();Application.DoEvents();w.PerformLayout();using(var b=new Bitmap(w.Width,w.Height)){w.DrawToBitmap(b,new Rectangle(0,0,b.Width,b.Height));b.Save(args[1],System.Drawing.Imaging.ImageFormat.Png);}}return 0;}if(args.Length>0){if(args.Length==2&&args[0]=="--extract-msi"&&!File.Exists(args[1])){byte[] data=Embedded("Payload.msi");if(!Eq(Hash(data),Brand.Sha256))return 2;using(var f=new FileStream(args[1],FileMode.CreateNew,FileAccess.Write))f.Write(data,0,data.Length);return 0;}return 2;}
   try{if(Safety.Elevated()){MessageBox.Show("Откройте установщик обычным двойным щелчком, не от имени администратора. Установка выполняется для текущего пользователя.",Brand.Name);return 1;}Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);Application.Run(new Wizard());return 0;}catch(Exception e){MessageBox.Show(e.Message,Brand.Name);return 1;}
 }
}