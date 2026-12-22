using System;
using System.IO;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using System.Security.AccessControl;
using System.Security.Principal;
internal static class Safety{
 static SecurityIdentifier Me{get{using(var id=WindowsIdentity.GetCurrent()){return id.User;}}}
 static bool Trusted(SecurityIdentifier id){
   return id==Me||id.IsWellKnown(WellKnownSidType.LocalSystemSid)||id.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid)||id.IsWellKnown(WellKnownSidType.CreatorOwnerSid)||id.Value=="S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
 }
 static bool Grants(DirectoryInfo dir,int risky,bool root){
   var sec=dir.GetAccessControl(AccessControlSections.Access|AccessControlSections.Owner);
   if(!root&&!Trusted((SecurityIdentifier)sec.GetOwner(typeof(SecurityIdentifier))))return true;
   foreach(FileSystemAccessRule rule in sec.GetAccessRules(true,true,typeof(SecurityIdentifier))){
      if(rule.AccessControlType!=AccessControlType.Allow||(rule.PropagationFlags&PropagationFlags.InheritOnly)!=0||Trusted((SecurityIdentifier)rule.IdentityReference))continue;
      int bits=unchecked((int)rule.FileSystemRights);
      if((bits&risky)!=0||(bits&0x10000000)!=0)return true;
   }
   return false;
 }
 static DirectorySecurity OwnerOnly(){
   var sec=new DirectorySecurity();sec.SetAccessRuleProtection(true,false);
   var me=Me;sec.SetOwner(me);
   foreach(var sid in new[]{me,new SecurityIdentifier(WellKnownSidType.LocalSystemSid,null),new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid,null)})
    sec.AddAccessRule(new FileSystemAccessRule(sid,FileSystemRights.FullControl,InheritanceFlags.ContainerInherit|InheritanceFlags.ObjectInherit,PropagationFlags.None,AccessControlType.Allow));
   return sec;
 }
 internal static string ParentRisk(string full){
   var chosen=new DirectoryInfo(full);var drive=new DriveInfo(chosen.Root.FullName);
   if(chosen.Parent==null||drive.DriveType!=DriveType.Fixed||!String.Equals(drive.DriveFormat,"NTFS",StringComparison.OrdinalIgnoreCase))throw new IOException("Выберите локальный диск NTFS.");
   var risk=new List<string>();
   for(var d=chosen;d!=null;d=d.Parent){
     FileAttributes at;
     try{at=File.GetAttributes(d.FullName);}catch(FileNotFoundException){continue;}catch(DirectoryNotFoundException){continue;}
     if((at&FileAttributes.ReparsePoint)!=0||(at&FileAttributes.Directory)==0)throw new IOException("В пути есть ссылка, точка подключения или файл. Выберите обычную локальную папку.");
     if(d.FullName==chosen.FullName){CheckTarget(d);continue;}
     // An unsafe owner or general control is never made overridable. Consent covers rename/delete only.
     if(Grants(d,(int)(FileSystemRights.ChangePermissions|FileSystemRights.TakeOwnership),false))
       throw new IOException("Владельцем папки "+d.FullName+" или её правами может распоряжаться другая учётная запись. Выберите личную папку.");
     int mask=(int)FileSystemRights.DeleteSubdirectoriesAndFiles;
     if(d.Parent!=null)mask|=(int)FileSystemRights.Delete;
     if(Grants(d,mask,d.Parent==null))risk.Add(d.FullName);
   }
   return String.Join("\n",risk);
 }
 internal static void CheckAncestors(string full){if(ParentRisk(full).Length!=0)throw new IOException("Для этого пути нужна личная родительская папка.");}
 static void CheckTarget(DirectoryInfo chosen){
   int mask=(int)(FileSystemRights.Write|FileSystemRights.Delete|FileSystemRights.DeleteSubdirectoriesAndFiles|FileSystemRights.ChangePermissions|FileSystemRights.TakeOwnership)|unchecked((int)0x40000000);
   if((chosen.Attributes&FileAttributes.ReparsePoint)!=0||Grants(chosen,mask,false))throw new IOException("Конечная папка "+chosen.FullName+" не защищена от изменений другими пользователями. Укажите новую личную папку. Разрешения не изменены.");
 }
 // Hold every component while MSI, the optional fixed firewall operation, and first launch resolve this path.
 // No FILE_SHARE_DELETE: paths cannot be renamed on us. Open the link object itself and check its attributes.
 [DllImport("kernel32",CharSet=CharSet.Unicode,SetLastError=true)]static extern SafeFileHandle CreateFile(string path,uint access,uint share,IntPtr security,uint disposition,uint flags,IntPtr template);
 [StructLayout(LayoutKind.Sequential)]struct FileInfoNative{public uint Attributes;public System.Runtime.InteropServices.ComTypes.FILETIME Creation,LastAccess,LastWrite;public uint Volume,SizeHigh,SizeLow,Links,IndexHigh,IndexLow;}
 [DllImport("kernel32",SetLastError=true)]static extern bool GetFileInformationByHandle(SafeFileHandle h,out FileInfoNative info);
 sealed class Pins:IDisposable{
   readonly List<SafeFileHandle> held=new List<SafeFileHandle>();
   public void Pin(DirectoryInfo dir){var handle=CreateFile(dir.FullName,0x80,3,IntPtr.Zero,3,0x02200000,IntPtr.Zero);
     if(handle.IsInvalid){var e=new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());handle.Dispose();throw new IOException("Не удалось защитить путь на время установки: "+dir.FullName+" ("+e.Message+")");}
     held.Add(handle);FileInfoNative stat;
     if(!GetFileInformationByHandle(handle,out stat)||(stat.Attributes&0x410)!=0x10)throw new IOException("В пути есть ссылка или недоступный каталог: "+dir.FullName);
   }
   public void Dispose(){for(int i=held.Count-1;i>=0;i--)held[i].Dispose();held.Clear();}
 }
 internal static IDisposable Reserve(string full,string consent){
   var chosen=new DirectoryInfo(full);var dirs=new Stack<DirectoryInfo>();for(var d=chosen;d!=null;d=d.Parent)dirs.Push(d);
   string risk=ParentRisk(full);if(!String.Equals(risk,consent,StringComparison.OrdinalIgnoreCase))throw new IOException("Условия в выбранной папке изменились. Проверьте путь ещё раз.");
   var pins=new Pins();try{
     while(dirs.Count>0){var d=dirs.Pop();bool create=!d.Exists;
       if(create){d.Create(OwnerOnly());}
       pins.Pin(d);d.Refresh();
       if(create||d.Parent!=null&&String.Equals(d.FullName,chosen.FullName,StringComparison.OrdinalIgnoreCase))CheckTarget(d);
     }
     if(!String.Equals(ParentRisk(full),consent,StringComparison.OrdinalIgnoreCase))throw new IOException("Права выбранного пути изменились. Начните выбор папки заново.");
     return pins;
   }catch{pins.Dispose();throw;}
 }
 internal static void PrepareFolder(string full){using(var reservation=Reserve(full,"")){}}
 internal static bool Elevated(){using(var id=WindowsIdentity.GetCurrent())return new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator);}
}
