// Windows Installer authoring using only msi.dll; no native/custom MSI actions.
using System;
using System.IO;
using System.Text;
using System.Linq;
using System.Security.Cryptography;
using System.Runtime.InteropServices;
using System.Collections.Generic;

internal static class MsiBuilder {
 const string dll="msi.dll";
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiOpenDatabaseW(string file,IntPtr mode,out uint db);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiDatabaseImportW(uint db,string folder,string file);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiDatabaseOpenViewW(uint db,string sql,out uint view);
 [DllImport(dll)] static extern uint MsiCreateRecord(uint fields);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiRecordSetStringW(uint rec,uint field,string val);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiRecordSetStreamW(uint rec,uint field,string path);
 [DllImport(dll)] static extern uint MsiViewExecute(uint view,uint rec);
 [DllImport(dll)] static extern uint MsiDatabaseCommit(uint db);
 [DllImport(dll)] static extern uint MsiCloseHandle(uint handle);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiGetSummaryInformationW(uint db,string path,uint num,out uint sum);
 [DllImport(dll,CharSet=CharSet.Unicode)] static extern uint MsiSummaryInfoSetPropertyW(uint sum,uint prop,uint type,int n,IntPtr date,string val);
 [DllImport(dll)] static extern uint MsiSummaryInfoPersist(uint sum);
 static string working;
 static uint db;
 static void Ok(uint e,string what){if(e!=0)throw new Exception(what+" (MSI "+e+")");}
 static string Clean(string x){if((x??"").IndexOfAny(new[]{'\t','\r','\n'})>=0)throw new Exception("Invalid tabular value");return x??"";}
 static string Row(params string[] x){return String.Join("\t",x.Select(Clean).ToArray());}
 static void Table(string n,string names,string types,string keys,params string[] rows){
   string file=n+".idt";var text=new List<string>{names.Replace('|','\t'),types.Replace('|','\t'),n+"\t"+keys.Replace('|','\t')};text.AddRange(rows);
   File.WriteAllText(Path.Combine(working,file),String.Join("\r\n",text)+"\r\n",Encoding.GetEncoding(1251,EncoderFallback.ExceptionFallback,DecoderFallback.ExceptionFallback));
   Ok(MsiDatabaseImportW(db,working,file),"import "+n);
 }
 static void Stream(string table,string key,string filepath){
   string sql=table=="_Streams"?"INSERT INTO \u0060_Streams\u0060 (\u0060Name\u0060,\u0060Data\u0060) VALUES (?,?)":"INSERT INTO \u0060Icon\u0060 (\u0060Name\u0060,\u0060Data\u0060) VALUES (?,?)";
   uint v=0,r=0;try{Ok(MsiDatabaseOpenViewW(db,sql,out v),"stream query");r=MsiCreateRecord(2);Ok(MsiRecordSetStringW(r,1,key),"stream name");Ok(MsiRecordSetStreamW(r,2,filepath),"stream data");Ok(MsiViewExecute(v,r),"stream commit");}finally{MsiCloseHandle(r);MsiCloseHandle(v);}
 }
 static string G(string id){using(var h=SHA256.Create()){byte[] b=h.ComputeHash(Encoding.UTF8.GetBytes("private-pocket-pc-remote-installer-v1:"+id));byte[] g=new byte[16];Array.Copy(b,g,16);return new Guid(g).ToString("B").ToUpperInvariant();}}
 static string productScope;
 static string Id(string n){return G(productScope+n);}
 static string Field(string action,int n){return Row(action,"",n.ToString());}
 static void Build(string dir,string name,string version,string mode){
   if(mode!="test"&&mode!="release")throw new Exception("Mode");working=Path.GetFullPath(dir);string msi=Path.Combine(working,"Payload.msi");
   productScope=mode=="test"?"fixture/":"production/";string product=Id("product/"+version),upgrade=Id("family");
   string reg=mode=="test"?@"Software\PocketPCRemoteInstallerTest":@"Software\PocketPCRemote\Setup";
   string productName=mode=="test"?name+" QA":name;
   if(File.Exists(msi))throw new IOException("Nonempty MSI stage");
   Ok(MsiOpenDatabaseW(msi,(IntPtr)3,out db),"create MSI");
   try{
   File.WriteAllText(Path.Combine(working,"_ForceCodepage.idt"),"\r\n\r\n1251\t_ForceCodepage\r\n",Encoding.ASCII);Ok(MsiDatabaseImportW(db,working,"_ForceCodepage.idt"),"code page");
   uint s;Ok(MsiGetSummaryInformationW(db,null,20,out s),"summary");try{
     Ok(MsiSummaryInfoSetPropertyW(s,1,2,1251,IntPtr.Zero,null),"summary codepage");
     foreach(var p in new Dictionary<uint,string>{{2,"Installation Database"},{3,productName},{4,productName},{7,"x64;1049"},{9,Guid.NewGuid().ToString("B").ToUpperInvariant()},{18,"Windows Installer native authoring"}})
        Ok(MsiSummaryInfoSetPropertyW(s,p.Key,30,0,IntPtr.Zero,p.Value),"summary");
     foreach(var p in new Dictionary<uint,int>{{14,500},{15,10},{19,2}})Ok(MsiSummaryInfoSetPropertyW(s,p.Key,3,p.Value,IntPtr.Zero,null),"summary flags");
     Ok(MsiSummaryInfoPersist(s),"summary persist");
   }finally{MsiCloseHandle(s);}
   Table("Property","Property|Value","s72|l0","Property",Row("ProductCode",product),Row("ProductVersion",version),Row("ProductLanguage","1049"),Row("ProductName",productName),Row("Manufacturer",productName),Row("UpgradeCode",upgrade),Row("ARPPRODUCTICON","AppIcon"),Row("ARPNOMODIFY","1"),Row("ARPNOREPAIR","1"),Row("MSIRESTARTMANAGERCONTROL","Disable"),Row("REBOOT","ReallySuppress"),Row("SecureCustomProperties","OLDPRODUCTS;NEWERPRODUCTS;INSTALLDIR;RUNTIMEDIR"),Row("INSTALLLEVEL","1"));
   Table("Directory","Directory|Directory_Parent|DefaultDir","s72|S72|l255","Directory",Row("TARGETDIR","","SourceDir"),Row("LocalAppDataFolder","TARGETDIR","."),Row("AppPrograms","LocalAppDataFolder","Programs"),Row("INSTALLDIR","AppPrograms","POCKETPC|PocketPCRemote"),Row("RUNTIMEDIR","INSTALLDIR","."),Row("ProgramMenuFolder","TARGETDIR","."),Row("DesktopFolder","TARGETDIR","."));
   Table("Feature","Feature|Feature_Parent|Title|Description|Display|Level|Directory_|Attributes","s38|S38|L64|L255|I2|i2|S72|i2","Feature",Row("Core","",productName,"","1","1","INSTALLDIR","0"),Row("ProtectedRuntime","","Protected runtime","","0","200","RUNTIMEDIR","0"),Row("Desktop","","Ярлык на рабочем столе","","2","200","DesktopFolder","0"),Row("Startup","","Запускать с Windows","","3","200","INSTALLDIR","0"));
   List<string> components=new List<string>(),files=new List<string>(),fcs=new List<string>();
   string[][] entries={new[]{"AppExe","PocketPCRemote.exe","POCKETPC.EXE"},new[]{"UpdateExe","PocketPCRemoteUpdate.exe","PCUPDATE.EXE"},new[]{"Notices","ThirdParty-Licenses.zip","LICENSES.ZIP"},new[]{"Guide","Readme.txt","README.TXT"},new[]{"RuntimeExe","PocketPCRemote.exe","POCKETPC.EXE"},new[]{"RuntimeUpdate","PocketPCRemoteUpdate.exe","PCUPDATE.EXE"}};
   for(int i=0;i<entries.Length;i++){
     var e=entries[i];string cmp="C"+e[0];bool runtime=e[0].StartsWith("Runtime",StringComparison.Ordinal);components.Add(Row(cmp,Id(cmp),runtime?"RUNTIMEDIR":"INSTALLDIR","256","",e[0]));
     string filePath=Path.Combine(working,e[1]),fileVersion="";
     if(e[1].EndsWith(".exe",StringComparison.OrdinalIgnoreCase)){
       var v=System.Diagnostics.FileVersionInfo.GetVersionInfo(filePath);
       if(String.IsNullOrEmpty(v.FileVersion))throw new InvalidDataException("A versioned MSI executable is required: "+e[1]);
       fileVersion=String.Format("{0}.{1}.{2}.{3}",v.FileMajorPart,v.FileMinorPart,v.FileBuildPart,v.FilePrivatePart);
     }
     files.Add(Row(e[0],cmp,e[2]+"|"+e[1],new FileInfo(filePath).Length.ToString(),fileVersion,"","512",(i+1).ToString()));
     fcs.Add(Row(runtime?"ProtectedRuntime":"Core",cmp));
   }
   components.Add(Row("CSetup",Id("CSetup"),"INSTALLDIR","260","","InstallPath"));
   components.Add(Row("CDesktop",Id("CDesktop"),"DesktopFolder","260","","DesktopMarker"));
   components.Add(Row("CRun",Id("CRun"),"INSTALLDIR","260","","RunValue"));
   fcs.Add(Row("Core","CSetup"));fcs.Add(Row("Desktop","CDesktop"));fcs.Add(Row("Startup","CRun"));
   Table("Component","Component|ComponentId|Directory_|Attributes|Condition|KeyPath","s72|S38|s72|i2|S255|S72","Component",components.ToArray());
   Table("FeatureComponents","Feature_|Component_","s38|s72","Feature_|Component_",fcs.ToArray());
   Table("File","File|Component_|FileName|FileSize|Version|Language|Attributes|Sequence","s72|s72|l255|i4|S72|S20|I2|i4","File",files.ToArray());
   Table("Registry","Registry|Root|Key|Name|Value|Component_","s72|i2|l255|L255|L0|s72","Registry",Row("InstallPath","1",reg,"Path","[INSTALLDIR]","CSetup"),Row("RuntimePath","1",reg,"RuntimePath","[RUNTIMEDIR]","CSetup"),Row("DesktopMarker","1",reg,"Desktop","1","CDesktop"),Row("RunValue","1",mode=="test"?reg:@"Software\Microsoft\Windows\CurrentVersion\Run",mode=="test"?"TestRun":"PocketPCRemote_HomeTray","\"[RUNTIMEDIR]PocketPCRemote.exe\" --background","CRun"));
   Table("Shortcut","Shortcut|Directory_|Name|Component_|Target|Arguments|Description|Hotkey|Icon_|IconIndex|ShowCmd|WkDir","s72|s72|l128|s72|s72|S255|L255|I2|S72|I2|I2|S72","Shortcut",Row("StartLink","ProgramMenuFolder","POCKETPC|"+productName,"CSetup","[RUNTIMEDIR]PocketPCRemote.exe","","Управление компьютером с телефона","","AppIcon","0","1","RUNTIMEDIR"),Row("DesktopLink","DesktopFolder","POCKETPC|"+productName,"CDesktop","[RUNTIMEDIR]PocketPCRemote.exe","","Управление компьютером с телефона","","AppIcon","0","1","RUNTIMEDIR"));
   // Never glob user files on uninstall. The updater removes only its own receipted backup.
   Table("Media","DiskId|LastSequence|DiskPrompt|Cabinet|VolumeLabel|Source","i2|i4|L64|S255|S32|S72","DiskId",Row("1",entries.Length.ToString(),"","#payload.cab","",""));
   Table("Icon","Name|Data","s72|v0","Name"); Stream("Icon","AppIcon",Path.Combine(working,"App.ico"));
   Stream("_Streams","payload.cab",Path.Combine(working,"payload.cab"));
   Table("Upgrade","UpgradeCode|VersionMin|VersionMax|Language|Attributes|Remove|ActionProperty","s38|S20|S20|S255|i4|S255|s72","UpgradeCode|VersionMin|VersionMax|Language|Attributes",Row(upgrade,"0.0.0",version,"","257","","OLDPRODUCTS"),Row(upgrade,version,"","","2","","NEWERPRODUCTS"));
   Table("LaunchCondition","Condition|Description","s255|l255","Condition",Row("Installed OR (VersionNT64 AND NOT NEWERPRODUCTS)","Уже установлена более новая версия или Windows не поддерживается."));
   Table("InstallExecuteSequence","Action|Condition|Sequence","s72|S255|I2","Action",Field("FindRelatedProducts",25),Field("LaunchConditions",100),Field("CostInitialize",800),Field("FileCost",900),Field("CostFinalize",1000),Field("MigrateFeatureStates",1200),Field("InstallValidate",1400),Field("InstallInitialize",1500),Row("RemoveExistingProducts","OLDPRODUCTS","1501"),Field("ProcessComponents",1600),Field("UnpublishFeatures",1800),Field("RemoveShortcuts",3200),Field("RemoveRegistryValues",3300),Field("RemoveFiles",3500),Field("RemoveFolders",3600),Field("CreateFolders",3700),Field("InstallFiles",4000),Field("CreateShortcuts",4500),Field("WriteRegistryValues",5000),Field("RegisterUser",6000),Field("RegisterProduct",6100),Field("PublishFeatures",6300),Field("PublishProduct",6400),Field("InstallFinalize",6600));
   Table("AdminExecuteSequence","Action|Condition|Sequence","s72|S255|I2","Action",Field("CostInitialize",800),Field("FileCost",900),Field("CostFinalize",1000),Field("InstallValidate",1400),Field("InstallInitialize",1500),Field("InstallAdminPackage",3900),Field("InstallFiles",4000),Field("InstallFinalize",6600));
   Ok(MsiDatabaseCommit(db),"database commit");
   }finally{MsiCloseHandle(db);}
   File.WriteAllText(Path.Combine(working,"product-code.txt"),product);Console.WriteLine(product);
 }
 public static int Main(string[] a){try{Build(a[0],a[1],a[2],a[3]);return 0;}catch(Exception e){Console.Error.WriteLine(e.Message);return 1;}}
}
