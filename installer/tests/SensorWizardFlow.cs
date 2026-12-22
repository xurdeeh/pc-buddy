using System;using System.IO;using System.Reflection;using System.Diagnostics;using System.Drawing;using System.Runtime.InteropServices;using System.Windows.Forms;using System.Threading;
public class SensorWizardFlow{
 [DllImport("kernel32")]static extern uint GetCurrentThreadId();
 [DllImport("user32",CharSet=CharSet.Unicode)]static extern IntPtr CreateDesktop(string name,IntPtr device,IntPtr mode,uint flags,uint access,IntPtr sa);
 [DllImport("user32")]static extern bool SetThreadDesktop(IntPtr desk);
 [DllImport("user32")]static extern bool CloseDesktop(IntPtr desk);
 delegate bool Each(IntPtr h,IntPtr arg);
 [DllImport("user32")]static extern bool EnumThreadWindows(uint tid,Each f,IntPtr p);
 [DllImport("user32")]static extern bool EnumChildWindows(IntPtr h,Each f,IntPtr p);
 [DllImport("user32",CharSet=CharSet.Unicode)]static extern int GetWindowText(IntPtr w,System.Text.StringBuilder s,int n);
 [DllImport("user32")]static extern IntPtr GetDlgItem(IntPtr h,int id);
 [DllImport("user32")]static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 static string Txt(IntPtr h){var s=new System.Text.StringBuilder(1500);GetWindowText(h,s,s.Capacity);return s.ToString();}
 const BindingFlags Flags=BindingFlags.Instance|BindingFlags.NonPublic|BindingFlags.Public;
 public static int Main(string[] args){
  if(args.Length!=3||!(args[2]=="on"||args[2]=="off"))return 2;
  bool use=args[2]=="on";string fx=Path.GetFullPath(args[0]),parent=Path.GetFullPath(args[1]);
  if(!parent.StartsWith(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"PCBuddy-ui-flow-"),StringComparison.OrdinalIgnoreCase)||!Directory.Exists(parent))return 2;
  var a=Assembly.LoadFile(fx);var w=a.GetType("Wizard");var b=a.GetType("Brand");var st=BindingFlags.Static|BindingFlags.Public|BindingFlags.NonPublic;
  if(!(bool)b.GetField("Fixture",st).GetRawConstantValue()||(string)b.GetField("Name",st).GetRawConstantValue()!="PC Buddy QA")return 2;
  string hash=(string)b.GetField("SensorHash",st).GetRawConstantValue();string cache=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"PocketPCRemoteInstallerTest","SensorTools",hash,"PC-Buddy-Sensor-Setup.exe");
  if(File.Exists(cache)){Console.Error.WriteLine("Preexisting QA cache");return 2;}
  var desk=CreateDesktop("PCBuddy-UI-"+Guid.NewGuid().ToString("N"),IntPtr.Zero,IntPtr.Zero,0,0x1ff,IntPtr.Zero);if(desk==IntPtr.Zero)return 2;
  string error=null;bool completed=false;var thread=new Thread(delegate(){try{
   if(!SetThreadDesktop(desk))throw new Exception("Test desktop unavailable");Application.EnableVisualStyles();
   using(var form=(Form)Activator.CreateInstance(w))using(var timer=new System.Windows.Forms.Timer(){Interval=100}){
    var box=(CheckBox)w.GetField("sensor",Flags).GetValue(form);if(box.Checked)throw new Exception("Default must be OFF");
    box.Checked=use;((TextBox)w.GetField("dest",Flags).GetValue(form)).Text=parent;
    bool started=false;timer.Tick+=delegate{
     if(!started){started=true;((Button)w.GetField("install",Flags).GetValue(form)).PerformClick();return;}
     EnumThreadWindows(GetCurrentThreadId(),delegate(IntPtr h,IntPtr arg){
      if(Txt(h)!="PC Buddy QA")return true;var body=new System.Text.StringBuilder();
      EnumChildWindows(h,delegate(IntPtr c,IntPtr z){body.Append(Txt(c));return true;},IntPtr.Zero);
      string msg=body.ToString();var no=GetDlgItem(h,7);
      if(no!=IntPtr.Zero&&msg.Contains("Запустить приложение сейчас?")){
       if(!msg.Contains(Path.Combine(parent,"PC Buddy"))||msg.Contains("свежее показание")!=use){error="Unexpected completion text: "+msg;}
       completed=true;PostMessage(no,0xF5,IntPtr.Zero,IntPtr.Zero);return false;
      }
      error="Unexpected fixture dialog: "+msg;var ok=GetDlgItem(h,1);if(ok!=IntPtr.Zero)PostMessage(ok,0xF5,IntPtr.Zero,IntPtr.Zero);form.BeginInvoke((Action)delegate{form.Close();});return false;
     },IntPtr.Zero);
    };timer.Start();Application.Run(form);timer.Stop();
   }
   if(!completed||File.Exists(cache)!=use)throw new Exception("Sensor opt-in result mismatch");
  }catch(Exception e){error=e.ToString();}});thread.SetApartmentState(ApartmentState.MTA);thread.IsBackground=true;thread.Start();
  if(!thread.Join(45000)){Console.Error.WriteLine("UI flow timed out");return 1;}CloseDesktop(desk);
  if(error!=null){Console.Error.WriteLine(error);return 1;}Console.WriteLine("PASS: actual wizard, sensor "+(use?"opted in and neutral bootstrap executed":"left off and no bootstrap extracted/launched")+", main MSI installed, declined app launch.");
  return 0;
 }
}