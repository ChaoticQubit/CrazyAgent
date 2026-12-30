param([string]$file, [string]$kind)
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class Lock {
    [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr rights, uint how, uint flags, IntPtr like);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool DeviceIoControl(IntPtr file, uint code, IntPtr input, uint inputSize, IntPtr output, uint outputSize, IntPtr written, IntPtr overlapped);
    static ManualResetEvent asked = new ManualResetEvent(false);
    public static string Take(string name, string kind) {
        IntPtr file = CreateFileW(name, 0x80000000, 7, IntPtr.Zero, 3, 0x42000000, IntPtr.Zero);
        if (file == new IntPtr(-1)) return "open " + Marshal.GetLastWin32Error();
        NativeOverlapped told = new NativeOverlapped();
        told.EventHandle = asked.SafeWaitHandle.DangerousGetHandle();
        IntPtr overlapped = Marshal.AllocHGlobal(Marshal.SizeOf(told));
        Marshal.StructureToPtr(told, overlapped, false);
        IntPtr input = Marshal.AllocHGlobal(12);
        IntPtr output = Marshal.AllocHGlobal(64);
        Marshal.WriteInt16(input, 0, 1);
        Marshal.WriteInt16(input, 2, 12);
        Marshal.WriteInt32(input, 4, kind == "shared" ? 3 : 7);
        Marshal.WriteInt32(input, 8, 1);
        bool batch = kind == "batch";
        bool done = false;
        int error = 0;
        for (int tries = 0; tries < 50 && error != 997; tries++) {
            if (tries > 0) Thread.Sleep(100);
            done = DeviceIoControl(file, batch ? 0x90008u : 0x90240u, batch ? IntPtr.Zero : input, batch ? 0u : 12u,
                batch ? IntPtr.Zero : output, batch ? 0u : 24u, IntPtr.Zero, overlapped);
            error = Marshal.GetLastWin32Error();
        }
        return !done && error == 997 ? "held" : "not granted " + done + " " + error;
    }
    public static string Asked() { return asked.WaitOne(0) ? "asked" : "not asked"; }
}
'@
[Console]::Out.WriteLine([Lock]::Take($file, $kind))
[Console]::In.ReadLine() | Out-Null
[Console]::Out.WriteLine([Lock]::Asked())
