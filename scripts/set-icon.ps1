# Вшивает значок .ico в exe: ресурсы RT_ICON и RT_GROUP_ICON через функции Windows.
# Нужен, чтобы Проводник показывал значок у Ключница.exe. Использование:
#   .\scripts\set-icon.ps1 -Exe путь\к\программе.exe -Ico assets\app.ico
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$Ico = (Join-Path (Split-Path -Parent $PSScriptRoot) 'assets\app.ico')
)
$ErrorActionPreference = 'Stop'
if (-not ('KluchIconResource' -as [type])) {
    Add-Type @'
using System;
using System.IO;
using System.Runtime.InteropServices;

public static class KluchIconResource {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr BeginUpdateResource(string file, bool deleteExisting);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] data, uint size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool EndUpdateResource(IntPtr h, bool discard);

    const int RT_ICON = 3;
    const int RT_GROUP_ICON = 14;

    public static void Set(string exe, string ico) {
        byte[] d = File.ReadAllBytes(ico);
        int count = BitConverter.ToUInt16(d, 4);
        IntPtr h = BeginUpdateResource(exe, false);
        if (h == IntPtr.Zero) throw new Exception("BeginUpdateResource: " + Marshal.GetLastWin32Error());
        var group = new MemoryStream();
        var w = new BinaryWriter(group);
        w.Write((ushort)0); w.Write((ushort)1); w.Write((ushort)count);
        for (int i = 0; i < count; i++) {
            int e = 6 + i * 16;
            int size = BitConverter.ToInt32(d, e + 8);
            int offset = BitConverter.ToInt32(d, e + 12);
            byte[] img = new byte[size];
            Array.Copy(d, offset, img, 0, size);
            if (!UpdateResource(h, (IntPtr)RT_ICON, (IntPtr)(i + 1), 0, img, (uint)size)) {
                EndUpdateResource(h, true);
                throw new Exception("UpdateResource: " + Marshal.GetLastWin32Error());
            }
            w.Write(d, e, 12);
            w.Write((ushort)(i + 1));
        }
        byte[] g = group.ToArray();
        if (!UpdateResource(h, (IntPtr)RT_GROUP_ICON, (IntPtr)1, 0, g, (uint)g.Length)) {
            EndUpdateResource(h, true);
            throw new Exception("UpdateResource (группа): " + Marshal.GetLastWin32Error());
        }
        if (!EndUpdateResource(h, false)) throw new Exception("EndUpdateResource: " + Marshal.GetLastWin32Error());
    }
}
'@
}
[KluchIconResource]::Set((Resolve-Path $Exe).Path, (Resolve-Path $Ico).Path)
Write-Output "значок вшит: $Exe"
