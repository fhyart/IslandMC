# Сборка: .\build.ps1  ->  dist\IslandMC.exe
$ErrorActionPreference = 'Stop'
node "$PSScriptRoot\ui\build.js"; if ($LASTEXITCODE) { exit $LASTEXITCODE }
& "$PSScriptRoot\cargo.ps1" build --release; if ($LASTEXITCODE) { exit $LASTEXITCODE }
$dist = "$PSScriptRoot\dist"; New-Item -ItemType Directory -Force $dist | Out-Null
$exe = "$dist\IslandMC.exe"
Copy-Item "$PSScriptRoot\target\release\sunlauncher.exe" $exe -Force
$dll = Get-ChildItem "$PSScriptRoot\target\release\build\webview2-com-sys*" -Recurse -Filter WebView2Loader.dll | Where-Object { $_.DirectoryName -like '*x64' } | Select-Object -First 1
Copy-Item $dll.FullName "$dist\WebView2Loader.dll" -Force
# Значок: домик в снегу, вшивается после сборки
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Drawing2D; using System.Drawing.Imaging; using System.IO; using System.Runtime.InteropServices;
public static class SunIcon {
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr BeginUpdateResource(string f, bool del);
  [DllImport("kernel32", SetLastError=true)] static extern bool UpdateResource(IntPtr h, IntPtr t, IntPtr n, ushort l, byte[] d, int c);
  [DllImport("kernel32", SetLastError=true)] static extern bool EndUpdateResource(IntPtr h, bool discard);
  static byte[] Png(Image src, int n) {
    using (var b = new Bitmap(n, n, PixelFormat.Format32bppArgb)) using (var g = Graphics.FromImage(b)) {
      g.SmoothingMode = SmoothingMode.AntiAlias; g.InterpolationMode = InterpolationMode.HighQualityBicubic; g.PixelOffsetMode = PixelOffsetMode.HighQuality;
      float r = n * .46f; using (var p = new GraphicsPath()) { p.AddArc(0,0,r,r,180,90); p.AddArc(n-r,0,r,r,270,90); p.AddArc(n-r,n-r,r,r,0,90); p.AddArc(0,n-r,r,r,90,90); p.CloseFigure(); using (var f = new SolidBrush(Color.FromArgb(24,24,27))) g.FillPath(f, p); }
      float m = n * .06f; g.DrawImage(src, m, m, n - 2*m, n - 2*m);
      using (var s = new MemoryStream()) { b.Save(s, ImageFormat.Png); return s.ToArray(); }
    }
  }
  public static void Embed(string exe, string png) {
    int[] z = {16,24,32,48,64,256}; var h = BeginUpdateResource(exe, false); if (h == IntPtr.Zero) throw new Exception("BeginUpdateResource " + Marshal.GetLastWin32Error());
    var g = new MemoryStream(); var w = new BinaryWriter(g); w.Write((short)0); w.Write((short)1); w.Write((short)z.Length);
    using (var src = Image.FromFile(png)) for (int i = 0; i < z.Length; i++) { var p = Png(src, z[i]); UpdateResource(h, (IntPtr)3, (IntPtr)(i+1), 0, p, p.Length); byte s = (byte)(z[i] == 256 ? 0 : z[i]); w.Write(s); w.Write(s); w.Write((short)0); w.Write((short)1); w.Write((short)32); w.Write(p.Length); w.Write((short)(i+1)); }
    UpdateResource(h, (IntPtr)14, (IntPtr)1, 0, g.ToArray(), (int)g.Length); if (!EndUpdateResource(h, false)) throw new Exception("EndUpdateResource " + Marshal.GetLastWin32Error());
  }
}
"@
[SunIcon]::Embed($exe, "$PSScriptRoot\ui\img\i_snow.png")
Get-ChildItem $dist -File | ForEach-Object { '{0}  {1:N0} КБ' -f $_.Name, ($_.Length / 1KB) }