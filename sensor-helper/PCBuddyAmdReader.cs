// Optional AMD worker. Only the CPU group of the unmodified pinned LHM library is
// used, with its built-in in-memory default settings. No Web/WMI server or logging.
using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Threading;
using LibreHardwareMonitor.Hardware;

internal static class PCBuddyAmdReader {
    private const int NoValue = Int32.MinValue;
    [DllImport("kernel32.dll")] private static extern bool SetDefaultDllDirectories(uint flags);
    internal static int Rank(string name) {
        if (name == "Core (Tdie)") return 2;
        if (name == "Core (Tctl/Tdie)") return 1;
        return 0;
    }
    internal static int Valid(float? value) {
        if (!value.HasValue || !(value.Value > 0) || !(value.Value <= 125)) return NoValue;
        return (int)Math.Round(value.Value * 1000.0, MidpointRounding.AwayFromZero);
    }
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static int Sample() {
        Computer computer = new Computer { IsCpuEnabled = true };
        try {
            computer.Open();
            IHardware cpu = null;
            foreach (IHardware part in computer.Hardware) {
                if (part.HardwareType != HardwareType.Cpu || cpu != null) return 23;
                cpu = part;
            }
            if (cpu == null || !cpu.Identifier.ToString().StartsWith("/amdcpu/", StringComparison.Ordinal)) return 23;
            using (BinaryWriter pipe = new BinaryWriter(Console.OpenStandardOutput())) {
                for (int failures = 0; failures < 5; Thread.Sleep(2000)) {
                    // LHM may skip an update on bus contention and keep its last Value.
                    // Reset only the private in-memory minimum so an actual new sample
                    // is required; this changes neither settings nor hardware.
                    foreach (ISensor s in cpu.Sensors) if (s.SensorType == SensorType.Temperature && Rank(s.Name)>0) s.ResetMin();
                    cpu.Update();
                    int best = 0, temp = NoValue;
                    foreach (ISensor s in cpu.Sensors) {
                        if (s.SensorType != SensorType.Temperature || !s.Min.HasValue) continue;
                        int rank = Rank(s.Name), n = Valid(s.Value);
                        if (rank > best && n != NoValue) { best = rank; temp = n; }
                    }
                    pipe.Write(temp); pipe.Flush();
                    failures = temp == NoValue ? failures + 1 : 0;
                    if (failures >= 5) break;
                }
            }
        } finally { computer.Close(); }
        return 20;
    }
#if SENSOR_TESTS
    private static int Main() {
        if (Valid(48.125f)!=48125 || Valid(0f)!=NoValue || Valid(-20f)!=NoValue ||
            Valid(float.NaN)!=NoValue || Valid(126f)!=NoValue || Valid(null)!=NoValue ||
            Valid(float.PositiveInfinity)!=NoValue || Rank("Core (Tctl)")!=0 || Rank("CCD1 (Tdie)")!=0 ||
            Rank("Core (Tdie)")<=Rank("Core (Tctl/Tdie)") || Rank("Core (Tctl/Tdie)")<=0) return 50;
        Console.WriteLine("AMD synthetic selection/validation: OK"); return 0;
    }
#else
    private static int Main(string[] args) {
        try {
            if (args.Length != 1 || args[0] != "--sample" || !Environment.Is64BitProcess || !Console.IsOutputRedirected) return 2;
            if (!SetDefaultDllDirectories(0x800)) return 21;
            string expected = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"PC Buddy Sensors","AMD");
            if (!String.Equals(Path.GetFullPath(AppDomain.CurrentDomain.BaseDirectory).TrimEnd('\\'),expected,StringComparison.OrdinalIgnoreCase)) return 21;
            using (WindowsIdentity id = WindowsIdentity.GetCurrent()) {
                if (!new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator)) return 12;
            }
            // Parent attaches this process to its private kill-on-close job first.
            if (!Console.IsInputRedirected || Console.OpenStandardInput().ReadByte()!=1) return 22;
            return Sample();
        } catch { return 22; }
    }
#endif
}
