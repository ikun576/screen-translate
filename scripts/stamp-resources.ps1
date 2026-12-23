# 为编译好的 exe 写入 Windows 图标与版本信息（无需 rc.exe / windres）
# 用法: pwsh scripts/stamp-resources.ps1 -ExePath target\release\screen-translate.exe
param(
    [Parameter(Mandatory = $true)]
    [string]$ExePath,
    [string]$IconPath = (Join-Path $PSScriptRoot '..\assets\icon.ico'),
    [string]$Version = '0.1.0',
    [string]$ProductName = '屏幕取词翻译',
    [string]$Description = '屏幕取词翻译：截屏 OCR 识别英文，单击查词、拖选整句翻译'
)

$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
$IconPath = (Resolve-Path -LiteralPath $IconPath).Path

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class ScreenTranslateResourceStamper
{
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode, EntryPoint = "BeginUpdateResourceW")]
    private static extern IntPtr BeginUpdateResource(string fileName, bool deleteExistingResources);

    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "UpdateResourceW")]
    private static extern bool UpdateResource(IntPtr hUpdate, IntPtr lpType, IntPtr lpName, ushort wLanguage, byte[] lpData, uint cbData);

    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "EndUpdateResourceW")]
    private static extern bool EndUpdateResource(IntPtr hUpdate, bool fDiscard);

    private const ushort Lang = 0x0409; // en-US
    private static readonly IntPtr RT_ICON = new IntPtr(3);
    private static readonly IntPtr RT_GROUP_ICON = new IntPtr(14);
    private static readonly IntPtr RT_VERSION = new IntPtr(16);

    public static void Stamp(string exePath, string iconPath, string version, string productName, string description)
    {
        byte[] ico = File.ReadAllBytes(iconPath);
        if (ico.Length < 6 || BitConverter.ToUInt16(ico, 0) != 0 || BitConverter.ToUInt16(ico, 2) != 1)
            throw new InvalidDataException("不是有效的 .ico 文件: " + iconPath);
        int count = BitConverter.ToUInt16(ico, 4);
        if (count <= 0) throw new InvalidDataException("图标文件为空");

        var group = new MemoryStream();
        var gw = new BinaryWriter(group);
        gw.Write((ushort)0);
        gw.Write((ushort)1);
        gw.Write((ushort)count);
        var icons = new List<KeyValuePair<int, byte[]>>();
        for (int i = 0; i < count; i++)
        {
            int off = 6 + i * 16;
            byte width = ico[off];
            byte height = ico[off + 1];
            byte colorCount = ico[off + 2];
            byte reserved = ico[off + 3];
            ushort planes = BitConverter.ToUInt16(ico, off + 4);
            ushort bpp = BitConverter.ToUInt16(ico, off + 6);
            uint bytes = BitConverter.ToUInt32(ico, off + 8);
            uint imgOff = BitConverter.ToUInt32(ico, off + 12);
            if ((long)imgOff + bytes > ico.Length) throw new InvalidDataException("图标数据越界");
            byte[] data = new byte[bytes];
            Array.Copy(ico, (int)imgOff, data, 0, (int)bytes);
            int id = i + 1;
            icons.Add(new KeyValuePair<int, byte[]>(id, data));
            gw.Write(width);
            gw.Write(height);
            gw.Write(colorCount);
            gw.Write(reserved);
            gw.Write(planes);
            gw.Write(bpp);
            gw.Write(bytes);
            gw.Write((ushort)id);
        }
        gw.Flush();
        byte[] groupBytes = group.ToArray();

        byte[] versionBytes = BuildVersionResource(version, productName, description);

        IntPtr h = BeginUpdateResource(exePath, false);
        if (h == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "BeginUpdateResource 失败");
        bool ok = true;
        try
        {
            foreach (var kv in icons)
            {
                ok &= UpdateResource(h, RT_ICON, new IntPtr(kv.Key), Lang, kv.Value, (uint)kv.Value.Length);
            }
            ok &= UpdateResource(h, RT_GROUP_ICON, new IntPtr(1), Lang, groupBytes, (uint)groupBytes.Length);
            ok &= UpdateResource(h, RT_VERSION, new IntPtr(1), Lang, versionBytes, (uint)versionBytes.Length);
        }
        finally
        {
            bool ended = EndUpdateResource(h, !ok);
            if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error(), "UpdateResource 失败（exe 是否正在运行？）");
            if (!ended) throw new Win32Exception(Marshal.GetLastWin32Error(), "EndUpdateResource 失败");
        }
    }

    private static byte[] BuildVersionResource(string version, string productName, string description)
    {
        string[] nums = version.Split('.');
        ushort major = nums.Length > 0 ? ushort.Parse(nums[0]) : (ushort)0;
        ushort minor = nums.Length > 1 ? ushort.Parse(nums[1]) : (ushort)0;
        ushort patch = nums.Length > 2 ? ushort.Parse(nums[2]) : (ushort)0;
        ushort build = nums.Length > 3 ? ushort.Parse(nums[3]) : (ushort)0;
        uint verMs = ((uint)major << 16) | minor;
        uint verLs = ((uint)patch << 16) | build;

        var fixedInfo = new MemoryStream();
        var fw = new BinaryWriter(fixedInfo);
        fw.Write(0xFEEF04BDu);
        fw.Write(0x00010000u);
        fw.Write(verMs);
        fw.Write(verLs);
        fw.Write(verMs);
        fw.Write(verLs);
        fw.Write(0x0000003Fu); // dwFileFlagsMask
        fw.Write(0u);          // dwFileFlags
        fw.Write(0x00040004u); // dwFileOS = VOS_NT_WINDOWS32
        fw.Write(1u);          // dwFileType = VFT_APP
        fw.Write(0u);          // dwFileSubtype
        fw.Write(0u);          // dwFileDateMS
        fw.Write(0u);          // dwFileDateLS

        string[] strKeys = { "CompanyName", "FileDescription", "FileVersion", "InternalName", "OriginalFilename", "ProductName", "ProductVersion" };
        string[] strVals = { "ScreenTranslate", description, version, "screen-translate", "screen-translate.exe", productName, version };
        var stringBlocks = new List<byte[]>();
        for (int i = 0; i < strKeys.Length; i++)
        {
            stringBlocks.Add(Block(strKeys[i], (ushort)(strVals[i].Length + 1), 1, Utf16Z(strVals[i]), null));
        }
        byte[] stringTable = Block("040904b0", 0, 1, null, stringBlocks);
        byte[] stringFileInfo = Block("StringFileInfo", 0, 1, null, new List<byte[]> { stringTable });

        byte[] translation = new byte[] { 0x09, 0x04, 0xB0, 0x04 }; // 0x0409, 0x04B0
        byte[] varBlock = Block("Translation", 4, 0, translation, null);
        byte[] varFileInfo = Block("VarFileInfo", 0, 1, null, new List<byte[]> { varBlock });

        return Block("VS_VERSION_INFO", 52, 0, fixedInfo.ToArray(), new List<byte[]> { stringFileInfo, varFileInfo });
    }

    private static byte[] Utf16Z(string s)
    {
        return Encoding.Unicode.GetBytes(s + "\0");
    }

    private static void Align4(MemoryStream ms)
    {
        while (ms.Length % 4 != 0) ms.WriteByte(0);
    }

    private static byte[] Block(string key, ushort valueLen, ushort type, byte[] value, List<byte[]> children)
    {
        var ms = new MemoryStream();
        var bw = new BinaryWriter(ms);
        bw.Write((ushort)0);
        bw.Write(valueLen);
        bw.Write(type);
        bw.Write(Utf16Z(key));
        Align4(ms);
        if (value != null)
        {
            bw.Write(value);
            Align4(ms);
        }
        if (children != null)
        {
            foreach (byte[] child in children)
            {
                bw.Write(child);
                Align4(ms);
            }
        }
        bw.Flush();
        byte[] bytes = ms.ToArray();
        ushort total = checked((ushort)bytes.Length);
        bytes[0] = (byte)(total & 0xFF);
        bytes[1] = (byte)(total >> 8);
        return bytes;
    }
}
'@

[ScreenTranslateResourceStamper]::Stamp($ExePath, $IconPath, $Version, $ProductName, $Description)
Write-Output "已写入图标与版本信息: $ExePath"