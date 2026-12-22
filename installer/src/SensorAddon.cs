#if SENSOR_ADDON
using System;
using System.IO;
using System.Diagnostics;
using System.Reflection;
using System.Security.Cryptography;
using System.Windows.Forms;
// Optional, opaque asInvoker bootstrap. Only its embedded, build-pinned bytes can run here.
// Nothing from INSTALLDIR is loaded or elevated; the user may have picked a shared parent.
internal static class SensorAddon{
 internal static int Run(bool remove){
   if(Safety.Elevated())throw new InvalidOperationException("Запустите мастер обычным пользователем, не от имени администратора.");
   string name="PC-Buddy-Sensor-Setup.exe",dir=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),Brand.Fixture?"PocketPCRemoteInstallerTest":"PocketPCRemoteInstaller","SensorTools",Brand.SensorHash);
   using(var pins=Safety.Reserve(dir,"")){
     string path=Path.Combine(dir,name);byte[] bytes;
     using(var s=Assembly.GetExecutingAssembly().GetManifestResourceStream("SensorSetup.exe")){
       if(s==null||s.Length<1024||s.Length>64L*1024*1024)throw new IOException("Повреждён компонент датчика.");
       using(var ms=new MemoryStream()){s.CopyTo(ms);bytes=ms.ToArray();}
     }
     if(Digest(bytes)!=Brand.SensorHash)throw new IOException("Контрольная сумма компонента датчика не совпала.");
     if(!File.Exists(path)){
       string tmp=Path.Combine(dir,Guid.NewGuid().ToString("N")+".tmp");
       try{using(var f=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None)){f.Write(bytes,0,bytes.Length);f.Flush(true);}File.Move(tmp,path);}
       finally{if(File.Exists(tmp))File.Delete(tmp);}
     }
     if((File.GetAttributes(path)&FileAttributes.ReparsePoint)!=0)throw new IOException("Недопустимый путь к компоненту датчика.");
     using(var file=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.Read)){
       if(file.Length!=bytes.Length)throw new IOException("Повреждён сохранённый компонент датчика.");
       using(var s=SHA256.Create()){if(BitConverter.ToString(s.ComputeHash(file)).Replace("-","")!=Brand.SensorHash)throw new IOException("Контрольная сумма сохранённого компонента не совпала.");}
       var psi=new ProcessStartInfo(path,remove?"--remove":""){UseShellExecute=false,WorkingDirectory=dir};
       using(var pr=Process.Start(psi)){return pr.WaitForExit(240000)?pr.ExitCode:11;}
     }
   }
 }
 static string Digest(byte[] bytes){using(var h=SHA256.Create())return BitConverter.ToString(h.ComputeHash(bytes)).Replace("-","");}
 internal static string Result(int code,bool remove){
   switch(code){
     case 0:return remove?"Дополнительный датчик удалён.":"Датчик настроен и вернул свежее показание температуры.";
     case 2:return "Модуль датчика не распознал команду.";
     case 3:return "Дополнительный датчик недоступен на этой конфигурации.";
     case 4:return "Состояние файлов, задачи или прав не позволяет безопасно настроить датчик.";
     case 5:return "Официальный компонент не удалось загрузить либо проверить.";
     case 6:return "Настройка датчика отменена.";
     case 7:return "Настройка датчика не завершилась.";
     case 8:return "Ранее настроенный датчик не изменён. Автозапуск этого дополнения отключён.";
     case 9:return "Датчик не вернул свежую температуру. Новая задача не оставлена; прежняя конфигурация не изменена.";
     case 10:return "Найдена неполная или несовместимая версия PawnIO. Драйвер не изменён. Восстановите официальный PawnIO 2.2.0, затем повторите настройку датчика.";
     case 11:return "Время ожидания компонента истекло. Процесс не остановлен. Дождитесь завершения, прежде чем повторять. Основная программа работает без датчика.";
     case 12:return "Файлы используются несколькими профилями Windows. Изменения не внесены. Согласуйте обновление датчика для всех профилей, включая неактивные.";
     case 13:return "Драйвер PawnIO зарегистрирован, но не запущен. После его установки перезагрузите Windows; если это не поможет, проверьте официальную установку драйвера.";
     case 15:return "Датчик завершился сразу после запуска. Фоновые повторы отключены, неудачные изменения отменены. Основная программа продолжает работать.";
     case 3010:return "Для завершения настройки датчика перезагрузите Windows.";
     default:return "Модуль датчика завершился с кодом "+code+".";
   }
 }
 internal static bool ConfirmRemove(IWin32Window owner){
   return MessageBox.Show(owner,"Удалить дополнительный датчик PC Buddy и его задачу запуска? Основное приложение, сопряжение и общий драйвер PawnIO останутся.","PC Buddy: датчик",MessageBoxButtons.YesNo,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)==DialogResult.Yes;
 }
}
#endif