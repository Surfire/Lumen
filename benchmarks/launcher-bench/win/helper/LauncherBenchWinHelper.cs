// Classic C# 5.0 black-box GUI benchmark helper for Windows.
// Compiles cleanly via PowerShell `Add-Type` on both Windows PowerShell 5.1 (.NET 4.8)
// and PowerShell 7 (.NET 8) without Visual Studio or any external NuGet packages.

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

namespace LumenBenchWin
{
    public static class DpiHelper
    {
        private static readonly IntPtr DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = new IntPtr(-4);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool SetProcessDPIAware();

        [DllImport("user32.dll")]
        private static extern uint GetDpiForSystem();

        [DllImport("user32.dll")]
        private static extern int GetSystemMetrics(int nIndex);

        private const int SM_CXSCREEN = 0;
        private const int SM_CYSCREEN = 1;

        public static void EnsurePerMonitorDpiAware()
        {
            try
            {
                if (SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2))
                {
                    return;
                }
            }
            catch (DllNotFoundException) { }
            catch (EntryPointNotFoundException) { }

            try
            {
                SetProcessDPIAware();
            }
            catch (DllNotFoundException) { }
            catch (EntryPointNotFoundException) { }
        }

        public static int GetPrimaryDpi()
        {
            try
            {
                uint dpi = GetDpiForSystem();
                if (dpi > 0)
                {
                    return (int)dpi;
                }
            }
            catch (DllNotFoundException) { }
            catch (EntryPointNotFoundException) { }

            using (Graphics g = Graphics.FromHwnd(IntPtr.Zero))
            {
                return (int)Math.Round(g.DpiX);
            }
        }

        public static int GetDpiScalePercent()
        {
            return (int)Math.Round((GetPrimaryDpi() / 96.0) * 100.0);
        }

        public static int GetPrimaryScreenWidth()
        {
            return GetSystemMetrics(SM_CXSCREEN);
        }

        public static int GetPrimaryScreenHeight()
        {
            return GetSystemMetrics(SM_CYSCREEN);
        }
    }

    public static class WindowInspector
    {
        [StructLayout(LayoutKind.Sequential)]
        public struct RECT
        {
            public int Left;
            public int Top;
            public int Right;
            public int Bottom;
        }

        private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr hWnd);

        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

        [DllImport("user32.dll")]
        private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

        public static bool FindVisibleWindowRect(string[] processNames, out RECT bounds)
        {
            bounds = new RECT();
            if (processNames == null || processNames.Length == 0)
            {
                return false;
            }
            HashSet<string> targets = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            for (int i = 0; i < processNames.Length; i++)
            {
                string raw = processNames[i];
                if (string.IsNullOrEmpty(raw)) continue;
                string trimmed = raw.Trim();
                if (trimmed.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                {
                    trimmed = trimmed.Substring(0, trimmed.Length - 4);
                }
                if (trimmed.Length > 0)
                {
                    targets.Add(trimmed);
                }
            }
            if (targets.Count == 0)
            {
                return false;
            }

            bool found = false;
            long bestArea = 0;
            RECT bestRect = new RECT();

            EnumWindows(delegate(IntPtr hWnd, IntPtr lParam)
            {
                if (!IsWindowVisible(hWnd))
                {
                    return true;
                }
                RECT r;
                if (!GetWindowRect(hWnd, out r))
                {
                    return true;
                }
                int w = r.Right - r.Left;
                int h = r.Bottom - r.Top;
                if (w < 240 || h < 36)
                {
                    return true;
                }
                uint pid = 0;
                GetWindowThreadProcessId(hWnd, out pid);
                if (pid == 0)
                {
                    return true;
                }
                string procName = null;
                try
                {
                    using (Process p = Process.GetProcessById((int)pid))
                    {
                        procName = p.ProcessName;
                    }
                }
                catch
                {
                    return true;
                }
                if (string.IsNullOrEmpty(procName) || !targets.Contains(procName))
                {
                    return true;
                }
                long area = (long)w * (long)h;
                if (area > bestArea)
                {
                    bestArea = area;
                    bestRect = r;
                    found = true;
                }
                return true;
            }, IntPtr.Zero);

            if (found)
            {
                bounds = bestRect;
            }
            return found;
        }

        public static double[] ComputeAutoRoiNorm(RECT winRect, int screenWidth, int screenHeight, out bool clipped)
        {
            double sw = (double)Math.Max(1, screenWidth);
            double sh = (double)Math.Max(1, screenHeight);
            clipped = winRect.Left < -2 || winRect.Top < -2 || winRect.Right > screenWidth + 2 || winRect.Bottom > screenHeight + 2;

            double winW = (double)(winRect.Right - winRect.Left);
            double winH = (double)(winRect.Bottom - winRect.Top);
            double minExpanded = Math.Min(sh * 0.56, Math.Max(440.0, sh * 0.48));
            double expandedH = Math.Max(winH, minExpanded);

            double padX = 16.0;
            double padTop = 12.0;
            double padBottom = 24.0;

            double nx = (winRect.Left - padX) / sw;
            double ny = (winRect.Top - padTop) / sh;
            double nw = (winW + padX * 2.0) / sw;
            double nh = (expandedH + padTop + padBottom) / sh;

            if (nx < 0.0) nx = 0.0;
            if (nx > 0.99) nx = 0.99;
            if (ny < 0.0) ny = 0.0;
            if (ny > 0.99) ny = 0.99;
            if (nw < 0.01) nw = 0.01;
            if (nw > 1.0 - nx) nw = 1.0 - nx;
            if (nh < 0.01) nh = 0.01;
            if (nh > 1.0 - ny) nh = 1.0 - ny;

            return new double[] {
                Math.Round(nx, 4),
                Math.Round(ny, 4),
                Math.Round(nw, 4),
                Math.Round(nh, 4)
            };
        }

        public static bool EnsureWindowClosed(string[] processNames, string dismissMode, string hotkey, int maxAttempts, int waitMs)
        {
            if (processNames == null || processNames.Length == 0)
            {
                return true;
            }
            RECT dummy;
            if (!FindVisibleWindowRect(processNames, out dummy))
            {
                return true;
            }
            int attempts = Math.Max(1, Math.Min(3, maxAttempts));
            int perWait = Math.Max(20, Math.Min(120, waitMs));
            for (int i = 0; i < attempts; i++)
            {
                if (string.Equals(dismissMode, "hotkey", StringComparison.OrdinalIgnoreCase))
                {
                    InputInjector.SendHotkey(hotkey);
                }
                else
                {
                    InputInjector.SendEscape();
                }
                Thread.Sleep(perWait);
                if (!FindVisibleWindowRect(processNames, out dummy))
                {
                    return true;
                }
            }
            Thread.Sleep(60);
            return !FindVisibleWindowRect(processNames, out dummy);
        }
    }

    public static class SyncBarSpec
    {
        public const int CellWidth = 8;
        public const int BarHeight = 16;
        public const int TotalBits = 34;
        public const int LabelWidth = 96;

        public static byte[] EncodeBits(uint timestampMs)
        {
            uint val = timestampMs & 0x00FFFFFFu;
            byte[] bits = new byte[TotalBits];
            bits[0] = 1;
            bits[1] = 0;
            bits[2] = 1;
            bits[3] = 0;

            for (int i = 0; i < 24; i++)
            {
                int shift = 23 - i;
                bits[4 + i] = (byte)((val >> shift) & 1u);
            }

            uint checksum = 0u;
            for (int nib = 0; nib < 6; nib++)
            {
                checksum ^= (val >> (nib * 4)) & 0xFu;
            }
            for (int i = 0; i < 4; i++)
            {
                int shift = 3 - i;
                bits[28 + i] = (byte)((checksum >> shift) & 1u);
            }

            bits[32] = 0;
            bits[33] = 1;
            return bits;
        }
    }

    public sealed class SyncBarOverlayForm : Form
    {
        private const int WS_EX_TOPMOST = 0x00000008;
        private const int WS_EX_TRANSPARENT = 0x00000020;
        private const int WS_EX_TOOLWINDOW = 0x00000080;
        private const int WS_EX_NOACTIVATE = 0x08000000;

        private readonly Stopwatch _clock;
        private readonly System.Windows.Forms.Timer _timer;
        private uint _currentMs;

        public SyncBarOverlayForm(Stopwatch clock)
        {
            _clock = clock;
            _currentMs = 0u;

            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            TopMost = true;
            StartPosition = FormStartPosition.Manual;
            Location = new Point(0, 0);
            Size = new Size(SyncBarSpec.TotalBits * SyncBarSpec.CellWidth + SyncBarSpec.LabelWidth, SyncBarSpec.BarHeight);
            BackColor = Color.Black;
            DoubleBuffered = true;

            _timer = new System.Windows.Forms.Timer();
            _timer.Interval = 8;
            _timer.Tick += new EventHandler(OnTick);
            _timer.Start();
        }

        protected override bool ShowWithoutActivation
        {
            get { return true; }
        }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ExStyle |= WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                return cp;
            }
        }

        private void OnTick(object sender, EventArgs e)
        {
            long elapsed = _clock.ElapsedMilliseconds;
            if (elapsed < 0)
            {
                elapsed = 0;
            }
            if (elapsed > 0x00FFFFFFL)
            {
                elapsed = 0x00FFFFFFL;
            }
            _currentMs = (uint)elapsed;
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.Clear(Color.Black);

            byte[] bits = SyncBarSpec.EncodeBits(_currentMs);
            for (int i = 0; i < bits.Length; i++)
            {
                if (bits[i] == 1)
                {
                    g.FillRectangle(Brushes.White, i * SyncBarSpec.CellWidth, 0, SyncBarSpec.CellWidth, SyncBarSpec.BarHeight);
                }
            }

            string label = _currentMs.ToString("D7") + " ms";
            using (Font font = new Font(FontFamily.GenericMonospace, 8.5f, FontStyle.Bold))
            {
                g.DrawString(label, font, Brushes.LimeGreen, new PointF(SyncBarSpec.TotalBits * SyncBarSpec.CellWidth + 4, 1));
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && _timer != null)
            {
                _timer.Stop();
                _timer.Dispose();
            }
            base.Dispose(disposing);
        }
    }

    public static class InputInjector
    {
        private const uint INPUT_KEYBOARD = 1;
        private const uint KEYEVENTF_KEYUP = 0x0002;
        private const uint KEYEVENTF_UNICODE = 0x0004;

        private const ushort VK_BACK = 0x08;
        private const ushort VK_TAB = 0x09;
        private const ushort VK_RETURN = 0x0D;
        private const ushort VK_SHIFT = 0x10;
        private const ushort VK_CONTROL = 0x11;
        private const ushort VK_MENU = 0x12;
        private const ushort VK_ESCAPE = 0x1B;
        private const ushort VK_SPACE = 0x20;
        private const ushort VK_LWIN = 0x5B;

        [StructLayout(LayoutKind.Sequential)]
        private struct MOUSEINPUT
        {
            public int dx;
            public int dy;
            public uint mouseData;
            public uint dwFlags;
            public uint time;
            public IntPtr dwExtraInfo;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct KEYBDINPUT
        {
            public ushort wVk;
            public ushort wScan;
            public uint dwFlags;
            public uint time;
            public IntPtr dwExtraInfo;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct HARDWAREINPUT
        {
            public uint uMsg;
            public ushort wParamL;
            public ushort wParamH;
        }

        [StructLayout(LayoutKind.Explicit)]
        private struct INPUTUNION
        {
            [FieldOffset(0)]
            public MOUSEINPUT mi;
            [FieldOffset(0)]
            public KEYBDINPUT ki;
            [FieldOffset(0)]
            public HARDWAREINPUT hi;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct INPUT
        {
            public uint type;
            public INPUTUNION U;
        }

        [DllImport("user32.dll", SetLastError = true)]
        private static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);

        private static INPUT MakeVkInput(ushort vk, bool keyUp)
        {
            INPUT inp = new INPUT();
            inp.type = INPUT_KEYBOARD;
            inp.U.ki.wVk = vk;
            inp.U.ki.wScan = 0;
            inp.U.ki.dwFlags = keyUp ? KEYEVENTF_KEYUP : 0u;
            inp.U.ki.time = 0;
            inp.U.ki.dwExtraInfo = IntPtr.Zero;
            return inp;
        }

        private static INPUT MakeUnicodeInput(char ch, bool keyUp)
        {
            INPUT inp = new INPUT();
            inp.type = INPUT_KEYBOARD;
            inp.U.ki.wVk = 0;
            inp.U.ki.wScan = ch;
            inp.U.ki.dwFlags = KEYEVENTF_UNICODE | (keyUp ? KEYEVENTF_KEYUP : 0u);
            inp.U.ki.time = 0;
            inp.U.ki.dwExtraInfo = IntPtr.Zero;
            return inp;
        }

        private static void Dispatch(INPUT[] inputs)
        {
            if (inputs.Length == 0)
            {
                return;
            }
            SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(INPUT)));
        }

        private static ushort ResolveKey(string token)
        {
            string k = token.Trim().ToLowerInvariant();
            if (k == "space") return VK_SPACE;
            if (k == "enter" || k == "return") return VK_RETURN;
            if (k == "escape" || k == "esc") return VK_ESCAPE;
            if (k == "tab") return VK_TAB;
            if (k == "backspace" || k == "delete") return VK_BACK;
            if (k == "alt" || k == "menu" || k == "option" || k == "opt") return VK_MENU;
            if (k == "ctrl" || k == "control") return VK_CONTROL;
            if (k == "shift") return VK_SHIFT;
            if (k == "win" || k == "lwin" || k == "super" || k == "cmd" || k == "command") return VK_LWIN;
            if (k.Length == 1)
            {
                char ch = k[0];
                if (ch >= 'a' && ch <= 'z') return (ushort)(char.ToUpperInvariant(ch));
                if (ch >= '0' && ch <= '9') return (ushort)ch;
            }
            if (k.StartsWith("f") && k.Length >= 2)
            {
                int fnum;
                if (int.TryParse(k.Substring(1), out fnum) && fnum >= 1 && fnum <= 12)
                {
                    return (ushort)(0x70 + (fnum - 1));
                }
            }
            throw new ArgumentException("Unsupported hotkey token: " + token);
        }

        public static void SendHotkey(string spec)
        {
            string[] rawParts = spec.Split(new char[] { '+' }, StringSplitOptions.RemoveEmptyEntries);
            if (rawParts.Length == 0)
            {
                throw new ArgumentException("Empty hotkey specification");
            }
            List<ushort> vks = new List<ushort>();
            for (int i = 0; i < rawParts.Length; i++)
            {
                vks.Add(ResolveKey(rawParts[i]));
            }

            List<INPUT> seq = new List<INPUT>();
            for (int i = 0; i < vks.Count; i++)
            {
                seq.Add(MakeVkInput(vks[i], false));
            }
            for (int i = vks.Count - 1; i >= 0; i--)
            {
                seq.Add(MakeVkInput(vks[i], true));
            }
            Dispatch(seq.ToArray());
        }

        public static void SendEscape()
        {
            Dispatch(new INPUT[] { MakeVkInput(VK_ESCAPE, false), MakeVkInput(VK_ESCAPE, true) });
        }

        public static void SendSelectAllAndBackspace()
        {
            Dispatch(new INPUT[] {
                MakeVkInput(VK_CONTROL, false),
                MakeVkInput((ushort)'A', false),
                MakeVkInput((ushort)'A', true),
                MakeVkInput(VK_CONTROL, true),
                MakeVkInput(VK_BACK, false),
                MakeVkInput(VK_BACK, true)
            });
        }

        public static void TypeUnicode(string text, int charDelayMs)
        {
            if (string.IsNullOrEmpty(text))
            {
                return;
            }
            for (int i = 0; i < text.Length; i++)
            {
                char ch = text[i];
                Dispatch(new INPUT[] { MakeUnicodeInput(ch, false), MakeUnicodeInput(ch, true) });
                if (charDelayMs > 0)
                {
                    Thread.Sleep(charDelayMs);
                }
            }
        }
    }

    public static class ScreenCapture
    {
        private const int SRCCOPY = 0x00CC0020;
        private const int CAPTUREBLT = 0x40000000;
        private const uint BI_RGB = 0;
        private const uint DIB_RGB_COLORS = 0;

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAPINFOHEADER
        {
            public uint biSize;
            public int biWidth;
            public int biHeight;
            public ushort biPlanes;
            public ushort biBitCount;
            public uint biCompression;
            public uint biSizeImage;
            public int biXPelsPerMeter;
            public int biYPelsPerMeter;
            public uint biClrUsed;
            public uint biClrImportant;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAPINFO
        {
            public BITMAPINFOHEADER bmiHeader;
            public uint bmiColors;
        }

        [DllImport("user32.dll")]
        private static extern IntPtr GetDC(IntPtr hWnd);

        [DllImport("user32.dll")]
        private static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);

        [DllImport("gdi32.dll")]
        private static extern IntPtr CreateCompatibleDC(IntPtr hdc);

        [DllImport("gdi32.dll")]
        private static extern bool DeleteDC(IntPtr hdc);

        [DllImport("gdi32.dll")]
        private static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int nWidth, int nHeight);

        [DllImport("gdi32.dll")]
        private static extern IntPtr SelectObject(IntPtr hdc, IntPtr hgdiobj);

        [DllImport("gdi32.dll")]
        private static extern bool DeleteObject(IntPtr hObject);

        [DllImport("gdi32.dll")]
        private static extern bool BitBlt(
            IntPtr hdcDest,
            int nXDest,
            int nYDest,
            int nWidth,
            int nHeight,
            IntPtr hdcSrc,
            int nXSrc,
            int nYSrc,
            int dwRop);

        [DllImport("gdi32.dll")]
        private static extern int GetDIBits(
            IntPtr hdc,
            IntPtr hbmp,
            uint uStartScan,
            uint cScanLines,
            byte[] lpvBits,
            ref BITMAPINFO lpbi,
            uint uUsage);

        public static byte[] CaptureScreenRgb24(int width, int height)
        {
            IntPtr screenDc = GetDC(IntPtr.Zero);
            if (screenDc == IntPtr.Zero)
            {
                throw new InvalidOperationException("GetDC(NULL) failed");
            }
            IntPtr memDc = IntPtr.Zero;
            IntPtr hBmp = IntPtr.Zero;
            IntPtr oldObj = IntPtr.Zero;
            try
            {
                memDc = CreateCompatibleDC(screenDc);
                hBmp = CreateCompatibleBitmap(screenDc, width, height);
                oldObj = SelectObject(memDc, hBmp);
                BitBlt(memDc, 0, 0, width, height, screenDc, 0, 0, SRCCOPY | CAPTUREBLT);

                BITMAPINFO bmi = new BITMAPINFO();
                bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(typeof(BITMAPINFOHEADER));
                bmi.bmiHeader.biWidth = width;
                bmi.bmiHeader.biHeight = -height; // top-down DIB
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB;

                byte[] bgra = new byte[width * height * 4];
                int lines = GetDIBits(memDc, hBmp, 0u, (uint)height, bgra, ref bmi, DIB_RGB_COLORS);
                if (lines == 0)
                {
                    throw new InvalidOperationException("GetDIBits failed");
                }

                byte[] rgb = new byte[width * height * 3];
                int totalPixels = width * height;
                for (int i = 0; i < totalPixels; i++)
                {
                    int src = i * 4;
                    int dst = i * 3;
                    rgb[dst] = bgra[src + 2];
                    rgb[dst + 1] = bgra[src + 1];
                    rgb[dst + 2] = bgra[src];
                }
                return rgb;
            }
            finally
            {
                if (oldObj != IntPtr.Zero && memDc != IntPtr.Zero)
                {
                    SelectObject(memDc, oldObj);
                }
                if (hBmp != IntPtr.Zero)
                {
                    DeleteObject(hBmp);
                }
                if (memDc != IntPtr.Zero)
                {
                    DeleteDC(memDc);
                }
                ReleaseDC(IntPtr.Zero, screenDc);
            }
        }

        public static byte[] CropRgb(byte[] rgb, int width, int height, double rx, double ry, double rw, double rh, out int cropW, out int cropH)
        {
            int x0 = Math.Max(0, Math.Min(width - 1, (int)(rx * width)));
            int y0 = Math.Max(0, Math.Min(height - 1, (int)(ry * height)));
            int x1 = Math.Max(x0 + 1, Math.Min(width, (int)((rx + rw) * width)));
            int y1 = Math.Max(y0 + 1, Math.Min(height, (int)((ry + rh) * height)));
            cropW = x1 - x0;
            cropH = y1 - y0;

            byte[] outBuf = new byte[cropW * cropH * 3];
            int srcStride = width * 3;
            int dstStride = cropW * 3;
            for (int y = 0; y < cropH; y++)
            {
                Buffer.BlockCopy(rgb, (y0 + y) * srcStride + x0 * 3, outBuf, y * dstStride, dstStride);
            }
            return outBuf;
        }

        public static double MeanAbsDiff(byte[] a, byte[] b)
        {
            if (a == null || b == null || a.Length != b.Length || a.Length == 0)
            {
                return 255.0;
            }
            long total = 0;
            for (int i = 0; i < a.Length; i++)
            {
                int diff = a[i] - b[i];
                total += diff >= 0 ? diff : -diff;
            }
            return (double)total / (double)a.Length;
        }

        public static void SavePpm(string path, int width, int height, byte[] rgb)
        {
            string header = "P6\n" + width.ToString() + " " + height.ToString() + "\n255\n";
            byte[] hdrBytes = System.Text.Encoding.ASCII.GetBytes(header);
            using (FileStream fs = new FileStream(path, FileMode.Create, FileAccess.Write, FileShare.None))
            {
                fs.Write(hdrBytes, 0, hdrBytes.Length);
                fs.Write(rgb, 0, rgb.Length);
            }
        }

        public static void SaveCroppedPng(string path, byte[] rgb, int width, int height, double rx, double ry, double rw, double rh)
        {
            int cropW;
            int cropH;
            byte[] crop = CropRgb(rgb, width, height, rx, ry, rw, rh, out cropW, out cropH);
            SaveRgbPng(path, cropW, cropH, crop);
        }

        public static void SaveRgbPng(string path, int width, int height, byte[] rgb)
        {
            using (Bitmap bmp = new Bitmap(width, height, PixelFormat.Format24bppRgb))
            {
                Rectangle rect = new Rectangle(0, 0, width, height);
                BitmapData data = bmp.LockBits(rect, ImageLockMode.WriteOnly, PixelFormat.Format24bppRgb);
                try
                {
                    int dstStride = data.Stride;
                    byte[] bgrRow = new byte[width * 3];
                    for (int y = 0; y < height; y++)
                    {
                        int srcRow = y * width * 3;
                        for (int x = 0; x < width; x++)
                        {
                            int s = srcRow + x * 3;
                            int d = x * 3;
                            bgrRow[d] = rgb[s + 2];
                            bgrRow[d + 1] = rgb[s + 1];
                            bgrRow[d + 2] = rgb[s];
                        }
                        IntPtr dstPtr = new IntPtr(data.Scan0.ToInt64() + (long)y * dstStride);
                        Marshal.Copy(bgrRow, 0, dstPtr, bgrRow.Length);
                    }
                }
                finally
                {
                    bmp.UnlockBits(data);
                }
                bmp.Save(path, ImageFormat.Png);
            }
        }

        // Fast reusable ROI BitBlt capturer — locks to DWM frame pacing (~33ms/30fps on 4K headless)
        // instead of dropping frames on full 3840x2160 readback.
        public sealed class RoiCapturer : IDisposable
        {
            private readonly int _srcX;
            private readonly int _srcY;
            public readonly int Width;
            public readonly int Height;
            private IntPtr _screenDc;
            private IntPtr _memDc;
            private IntPtr _hBmp;
            private IntPtr _oldObj;
            private BITMAPINFO _bmi;
            private byte[] _bgra;

            public RoiCapturer(int srcX, int srcY, int width, int height)
            {
                _srcX = srcX;
                _srcY = srcY;
                Width = Math.Max(1, width);
                Height = Math.Max(1, height);
                _screenDc = GetDC(IntPtr.Zero);
                if (_screenDc == IntPtr.Zero)
                {
                    throw new InvalidOperationException("GetDC(NULL) failed");
                }
                _memDc = CreateCompatibleDC(_screenDc);
                _hBmp = CreateCompatibleBitmap(_screenDc, Width, Height);
                _oldObj = SelectObject(_memDc, _hBmp);
                _bmi = new BITMAPINFO();
                _bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(typeof(BITMAPINFOHEADER));
                _bmi.bmiHeader.biWidth = Width;
                _bmi.bmiHeader.biHeight = -Height;
                _bmi.bmiHeader.biPlanes = 1;
                _bmi.bmiHeader.biBitCount = 32;
                _bmi.bmiHeader.biCompression = BI_RGB;
                _bgra = new byte[Width * Height * 4];
            }

            public byte[] CaptureBgraCopy()
            {
                BitBlt(_memDc, 0, 0, Width, Height, _screenDc, _srcX, _srcY, SRCCOPY);
                int lines = GetDIBits(_memDc, _hBmp, 0u, (uint)Height, _bgra, ref _bmi, DIB_RGB_COLORS);
                if (lines == 0)
                {
                    throw new InvalidOperationException("GetDIBits failed");
                }
                byte[] copy = new byte[_bgra.Length];
                Buffer.BlockCopy(_bgra, 0, copy, 0, _bgra.Length);
                return copy;
            }

            public static double MeanAbsDiffBgraSampled(byte[] a, byte[] b, int stridePixels)
            {
                if (a == null || b == null || a.Length != b.Length || a.Length == 0)
                {
                    return 255.0;
                }
                int step = Math.Max(4, stridePixels * 4);
                long total = 0;
                long count = 0;
                for (int i = 0; i + 2 < a.Length; i += step)
                {
                    int d0 = a[i] - b[i];
                    int d1 = a[i + 1] - b[i + 1];
                    int d2 = a[i + 2] - b[i + 2];
                    total += (d0 >= 0 ? d0 : -d0) + (d1 >= 0 ? d1 : -d1) + (d2 >= 0 ? d2 : -d2);
                    count += 3;
                }
                return count > 0 ? (double)total / (double)count : 0.0;
            }

            public static double ChangedPixelFractionBgraSampled(byte[] a, byte[] b, int stridePixels, int channelDelta)
            {
                if (a == null || b == null || a.Length != b.Length || a.Length == 0)
                {
                    return 1.0;
                }
                int step = Math.Max(4, stridePixels * 4);
                long changed = 0;
                long total = 0;
                for (int i = 0; i + 2 < a.Length; i += step)
                {
                    int d0 = a[i] - b[i];
                    int d1 = a[i + 1] - b[i + 1];
                    int d2 = a[i + 2] - b[i + 2];
                    if (d0 < 0) d0 = -d0;
                    if (d1 < 0) d1 = -d1;
                    if (d2 < 0) d2 = -d2;
                    if (d0 >= channelDelta || d1 >= channelDelta || d2 >= channelDelta)
                    {
                        changed++;
                    }
                    total++;
                }
                return total > 0 ? (double)changed / (double)total : 0.0;
            }

            public static int ComputeHistogramPercentile(int[] hist, int totalPixels, double pct)
            {
                if (totalPixels <= 0)
                {
                    return 0;
                }
                int target = (int)(totalPixels * pct);
                if (target < 1)
                {
                    target = 1;
                }
                long acc = 0;
                for (int i = 0; i < 256; i++)
                {
                    acc += hist[i];
                    if (acc >= target)
                    {
                        return i;
                    }
                }
                return 255;
            }

            public static bool IsDarkCropFile(string pngPath)
            {
                using (Bitmap rawBmp = new Bitmap(pngPath))
                using (Bitmap srcBmp = new Bitmap(rawBmp.Width, rawBmp.Height, PixelFormat.Format24bppRgb))
                {
                    using (Graphics g = Graphics.FromImage(srcBmp))
                    {
                        g.DrawImage(rawBmp, new Rectangle(0, 0, rawBmp.Width, rawBmp.Height), new Rectangle(0, 0, rawBmp.Width, rawBmp.Height), GraphicsUnit.Pixel);
                    }
                    Rectangle rect = new Rectangle(0, 0, srcBmp.Width, srcBmp.Height);
                    BitmapData data = srcBmp.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format24bppRgb);
                    try
                    {
                        int absStride = Math.Abs(data.Stride);
                        byte[] buf = new byte[absStride * srcBmp.Height];
                        Marshal.Copy(data.Scan0, buf, 0, buf.Length);
                        int[] lumHist = new int[256];
                        int w = srcBmp.Width;
                        int h = srcBmp.Height;
                        for (int y = 0; y < h; y++)
                        {
                            int row = y * absStride;
                            for (int x = 0; x < w; x++)
                            {
                                int idx = row + x * 3;
                                int lum = (buf[idx + 2] * 30 + buf[idx + 1] * 59 + buf[idx] * 11) / 100;
                                lumHist[lum]++;
                            }
                        }
                        return ComputeHistogramPercentile(lumHist, w * h, 0.50) < 128;
                    }
                    finally
                    {
                        srcBmp.UnlockBits(data);
                    }
                }
            }

            public static void SaveContrastNormalizedOcrPng(string srcPngPath, string dstPngPath, int maxSrcHeight, int targetScale, int maxOutputDim)
            {
                using (Bitmap rawBmp = new Bitmap(srcPngPath))
                {
                    int srcW = rawBmp.Width;
                    int srcH = maxSrcHeight > 0 ? Math.Min(rawBmp.Height, maxSrcHeight) : rawBmp.Height;
                    using (Bitmap srcBmp = new Bitmap(srcW, srcH, PixelFormat.Format24bppRgb))
                    {
                        using (Graphics gSrc = Graphics.FromImage(srcBmp))
                        {
                            gSrc.DrawImage(rawBmp, new Rectangle(0, 0, srcW, srcH), new Rectangle(0, 0, srcW, srcH), GraphicsUnit.Pixel);
                        }

                        Rectangle srcRect = new Rectangle(0, 0, srcW, srcH);
                        BitmapData srcData = srcBmp.LockBits(srcRect, ImageLockMode.ReadWrite, PixelFormat.Format24bppRgb);
                        try
                        {
                            int absStride = Math.Abs(srcData.Stride);
                            byte[] buf = new byte[absStride * srcH];
                            Marshal.Copy(srcData.Scan0, buf, 0, buf.Length);

                            int totalPixels = srcW * srcH;
                            int[] lumHist = new int[256];
                            for (int y = 0; y < srcH; y++)
                            {
                                int row = y * absStride;
                                for (int x = 0; x < srcW; x++)
                                {
                                    int idx = row + x * 3;
                                    int lum = (buf[idx + 2] * 30 + buf[idx + 1] * 59 + buf[idx] * 11) / 100;
                                    lumHist[lum]++;
                                }
                            }
                            bool isDark = ComputeHistogramPercentile(lumHist, totalPixels, 0.50) < 128;

                            byte[] gray = new byte[totalPixels];
                            int[] grayHist = new int[256];
                            int p = 0;
                            for (int y = 0; y < srcH; y++)
                            {
                                int row = y * absStride;
                                for (int x = 0; x < srcW; x++)
                                {
                                    int idx = row + x * 3;
                                    int b = buf[idx];
                                    int g = buf[idx + 1];
                                    int r = buf[idx + 2];
                                    int lum = (r * 30 + g * 59 + b * 11) / 100;
                                    int v;
                                    if (isDark)
                                    {
                                        int maxCh = r > g ? (r > b ? r : b) : (g > b ? g : b);
                                        int bright = (lum + maxCh) / 2;
                                        v = 255 - bright;
                                    }
                                    else
                                    {
                                        int minCh = r < g ? (r < b ? r : b) : (g < b ? g : b);
                                        v = (lum + minCh) / 2;
                                    }
                                    if (v < 0) v = 0;
                                    if (v > 255) v = 255;
                                    gray[p] = (byte)v;
                                    grayHist[v]++;
                                    p++;
                                }
                            }

                            int lowCut = ComputeHistogramPercentile(grayHist, totalPixels, 0.002);
                            int pHigh = ComputeHistogramPercentile(grayHist, totalPixels, 0.80);
                            int highCut;
                            if (pHigh - lowCut < 24)
                            {
                                int mid = (lowCut + pHigh) / 2;
                                lowCut = Math.Max(0, mid - 12);
                                highCut = Math.Min(255, lowCut + 24);
                                if (highCut - lowCut < 24)
                                {
                                    lowCut = Math.Max(0, highCut - 24);
                                }
                            }
                            else
                            {
                                highCut = Math.Max(lowCut + 24, pHigh - 12);
                            }

                            double span = (double)(highCut - lowCut);
                            byte[] lut = new byte[256];
                            for (int i = 0; i < 256; i++)
                            {
                                if (i <= lowCut)
                                {
                                    lut[i] = 0;
                                }
                                else if (i >= highCut)
                                {
                                    lut[i] = 255;
                                }
                                else
                                {
                                    double t = (i - lowCut) / span;
                                    int mapped = (int)Math.Round(t * 255.0);
                                    if (mapped < 0) mapped = 0;
                                    if (mapped > 255) mapped = 255;
                                    lut[i] = (byte)mapped;
                                }
                            }

                            p = 0;
                            for (int y = 0; y < srcH; y++)
                            {
                                int row = y * absStride;
                                for (int x = 0; x < srcW; x++)
                                {
                                    byte mv = lut[gray[p]];
                                    int idx = row + x * 3;
                                    buf[idx] = mv;
                                    buf[idx + 1] = mv;
                                    buf[idx + 2] = mv;
                                    p++;
                                }
                            }
                            Marshal.Copy(buf, 0, srcData.Scan0, buf.Length);
                        }
                        finally
                        {
                            srcBmp.UnlockBits(srcData);
                        }

                        double scale = (double)Math.Max(1, targetScale);
                        if (maxOutputDim > 0)
                        {
                            double maxScaleX = (double)maxOutputDim / (double)srcW;
                            double maxScaleY = (double)maxOutputDim / (double)srcH;
                            double maxAxisScale = maxScaleX < maxScaleY ? maxScaleX : maxScaleY;
                            if (maxAxisScale < scale)
                            {
                                scale = maxAxisScale;
                            }
                        }
                        int dstW = scale < 1.0 ? Math.Max(1, (int)(srcW * scale)) : Math.Max(1, (int)Math.Round(srcW * scale));
                        int dstH = scale < 1.0 ? Math.Max(1, (int)(srcH * scale)) : Math.Max(1, (int)Math.Round(srcH * scale));
                        if (maxOutputDim > 0)
                        {
                            if (dstW > maxOutputDim) dstW = maxOutputDim;
                            if (dstH > maxOutputDim) dstH = maxOutputDim;
                        }

                        using (Bitmap scaled = new Bitmap(dstW, dstH, PixelFormat.Format24bppRgb))
                        {
                            using (Graphics g = Graphics.FromImage(scaled))
                            {
                                g.InterpolationMode = System.Drawing.Drawing2D.InterpolationMode.HighQualityBicubic;
                                g.PixelOffsetMode = System.Drawing.Drawing2D.PixelOffsetMode.HighQuality;
                                g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.HighQuality;
                                g.DrawImage(srcBmp, new Rectangle(0, 0, dstW, dstH), new Rectangle(0, 0, srcW, srcH), GraphicsUnit.Pixel);
                            }

                            scaled.Save(dstPngPath, ImageFormat.Png);
                        }
                    }
                }
            }

            public static void SaveInvertedGray2xPng(string srcPngPath, string dstPngPath, int maxSrcHeight)
            {
                SaveContrastNormalizedOcrPng(srcPngPath, dstPngPath, maxSrcHeight, 2, 2600);
            }

            public static void SaveBgraPng(string path, int width, int height, byte[] bgra)
            {
                using (Bitmap bmp = new Bitmap(width, height, PixelFormat.Format32bppRgb))
                {
                    Rectangle rect = new Rectangle(0, 0, width, height);
                    BitmapData data = bmp.LockBits(rect, ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb);
                    try
                    {
                        int rowBytes = width * 4;
                        if (data.Stride == rowBytes)
                        {
                            Marshal.Copy(bgra, 0, data.Scan0, bgra.Length);
                        }
                        else
                        {
                            for (int y = 0; y < height; y++)
                            {
                                IntPtr dstPtr = new IntPtr(data.Scan0.ToInt64() + (long)y * data.Stride);
                                Marshal.Copy(bgra, y * rowBytes, dstPtr, rowBytes);
                            }
                        }
                    }
                    finally
                    {
                        bmp.UnlockBits(data);
                    }
                    bmp.Save(path, ImageFormat.Png);
                }
            }

            public void Dispose()
            {
                if (_oldObj != IntPtr.Zero && _memDc != IntPtr.Zero)
                {
                    SelectObject(_memDc, _oldObj);
                    _oldObj = IntPtr.Zero;
                }
                if (_hBmp != IntPtr.Zero)
                {
                    DeleteObject(_hBmp);
                    _hBmp = IntPtr.Zero;
                }
                if (_memDc != IntPtr.Zero)
                {
                    DeleteDC(_memDc);
                    _memDc = IntPtr.Zero;
                }
                if (_screenDc != IntPtr.Zero)
                {
                    ReleaseDC(IntPtr.Zero, _screenDc);
                    _screenDc = IntPtr.Zero;
                }
            }
        }
    }

    public sealed class UiaLine
    {
        public string Text { get; set; }
        public double X { get; set; }
        public double Y { get; set; }
        public double W { get; set; }
        public double H { get; set; }
    }

    public interface IUiaSnapshotProvider
    {
        List<UiaLine> CaptureForegroundRoi(int rx0, int ry0, int roiW, int roiH, int maxNodes, int budgetMs);
    }

    internal sealed class PendingFrame
    {
        public string Filename;
        public string CropPngFilename;
        public double PtsMs;
        public int TrialIndex;
        public string Phase;
        public byte[] RoiBgra;
        public List<UiaLine> UiaLines;
        public double? UiaCapturedMs;
    }

    public sealed class TrialInput
    {
        public int TrialIndex { get; set; }
        public int Round { get; set; }
        public string QueryId { get; set; }
        public string Category { get; set; }
        public string Query { get; set; }
        public string ExpectedFilename { get; set; }
        public bool CapabilityCheck { get; set; }
    }

    public sealed class FrameRecord
    {
        public string Filename { get; set; }
        public string CropPngFilename { get; set; }
        public double PtsMs { get; set; }
        public int TrialIndex { get; set; }
        public string Phase { get; set; }
        public List<UiaLine> UiaLines { get; set; }
        public double? UiaCapturedMs { get; set; }
    }

    public sealed class TrialRecord
    {
        public int TrialIndex { get; set; }
        public int Round { get; set; }
        public string QueryId { get; set; }
        public string Category { get; set; }
        public string Query { get; set; }
        public string ExpectedFilename { get; set; }
        public bool CapabilityCheck { get; set; }
        public double T0HotkeyMs { get; set; }
        public double? T1WakeMs { get; set; }
        public double T2LastKeyMs { get; set; }
        public double TDismissMs { get; set; }
        public bool StateDesync { get; set; }
        public List<FrameRecord> Frames { get; set; }
    }

    public sealed class RunOutput
    {
        public int ScreenWidth { get; set; }
        public int ScreenHeight { get; set; }
        public int DpiScalePercent { get; set; }
        public int TotalFramesCaptured { get; set; }
        public double[] DetectedRoiNorm { get; set; }
        public bool? RoiClipped { get; set; }
        public List<TrialRecord> Trials { get; set; }
    }

    public static class TrialDriver
    {
        public static RunOutput Execute(
            TrialInput[] trials,
            string framesDir,
            string hotkey,
            string prefix,
            string dismissMode,
            double roiX,
            double roiY,
            double roiW,
            double roiH,
            int fps,
            int settleMs,
            int captureMs,
            int cooldownMs,
            int charDelayMs,
            double wakeDiffThreshold,
            double resultsDiffThreshold)
        {
            return Execute(
                trials,
                framesDir,
                hotkey,
                prefix,
                dismissMode,
                roiX,
                roiY,
                roiW,
                roiH,
                fps,
                settleMs,
                captureMs,
                cooldownMs,
                charDelayMs,
                wakeDiffThreshold,
                resultsDiffThreshold,
                null);
        }

        public static RunOutput Execute(
            TrialInput[] trials,
            string framesDir,
            string hotkey,
            string prefix,
            string dismissMode,
            double roiX,
            double roiY,
            double roiW,
            double roiH,
            int fps,
            int settleMs,
            int captureMs,
            int cooldownMs,
            int charDelayMs,
            double wakeDiffThreshold,
            double resultsDiffThreshold,
            IUiaSnapshotProvider uiaProvider)
        {
            return Execute(
                trials,
                framesDir,
                hotkey,
                prefix,
                dismissMode,
                roiX,
                roiY,
                roiW,
                roiH,
                fps,
                settleMs,
                captureMs,
                cooldownMs,
                charDelayMs,
                wakeDiffThreshold,
                resultsDiffThreshold,
                uiaProvider,
                null,
                false);
        }

        public static RunOutput Execute(
            TrialInput[] trials,
            string framesDir,
            string hotkey,
            string prefix,
            string dismissMode,
            double roiX,
            double roiY,
            double roiW,
            double roiH,
            int fps,
            int settleMs,
            int captureMs,
            int cooldownMs,
            int charDelayMs,
            double wakeDiffThreshold,
            double resultsDiffThreshold,
            IUiaSnapshotProvider uiaProvider,
            string[] processNames,
            bool autoRoi)
        {
            DpiHelper.EnsurePerMonitorDpiAware();
            Directory.CreateDirectory(framesDir);

            int width = DpiHelper.GetPrimaryScreenWidth();
            int height = DpiHelper.GetPrimaryScreenHeight();
            int dpiPct = DpiHelper.GetDpiScalePercent();
            int pollIntervalMs = Math.Max(4, (int)Math.Round(1000.0 / Math.Max(1, fps)));

            Stopwatch clock = new Stopwatch();
            clock.Start();

            ManualResetEvent overlayReady = new ManualResetEvent(false);
            SyncBarOverlayForm overlayForm = null;
            Thread uiThread = new Thread(new ThreadStart(delegate
            {
                overlayForm = new SyncBarOverlayForm(clock);
                overlayForm.Load += new EventHandler(delegate
                {
                    overlayReady.Set();
                });
                Application.Run(overlayForm);
            }));
            uiThread.SetApartmentState(ApartmentState.STA);
            uiThread.IsBackground = true;
            uiThread.Start();
            overlayReady.WaitOne(5000);
            Thread.Sleep(250);

            int frameSeq = 0;
            bool uiaWarmedUp = false;
            double[] detectedRoiNorm = null;
            bool? detectedRoiClipped = null;
            List<TrialRecord> records = new List<TrialRecord>();
            int rx0 = Math.Max(0, Math.Min(width - 1, (int)(roiX * width)));
            int ry0 = Math.Max(0, Math.Min(height - 1, (int)(roiY * height)));
            int rx1 = Math.Max(rx0 + 1, Math.Min(width, (int)((roiX + roiW) * width)));
            int ry1 = Math.Max(ry0 + 1, Math.Min(height, (int)((roiY + roiH) * height)));
            int roiPixW = rx1 - rx0;
            int roiPixH = ry1 - ry0;

            try
            {
                using (ScreenCapture.RoiCapturer capturer = new ScreenCapture.RoiCapturer(rx0, ry0, roiPixW, roiPixH))
                {
                    for (int i = 0; i < trials.Length; i++)
                    {
                        TrialInput item = trials[i];
                        TrialRecord rec = new TrialRecord();
                        rec.TrialIndex = item.TrialIndex;
                        rec.Round = item.Round;
                        rec.QueryId = item.QueryId;
                        rec.Category = item.Category;
                        rec.Query = item.Query;
                        rec.ExpectedFilename = item.ExpectedFilename;
                        rec.CapabilityCheck = item.CapabilityCheck;
                        rec.StateDesync = false;
                        rec.Frames = new List<FrameRecord>();

                        if (!WindowInspector.EnsureWindowClosed(processNames, dismissMode, hotkey, 3, 80))
                        {
                            double tMark = Math.Round(clock.Elapsed.TotalMilliseconds, 2);
                            rec.T0HotkeyMs = tMark;
                            rec.T2LastKeyMs = tMark;
                            rec.TDismissMs = tMark;
                            rec.StateDesync = true;
                            records.Add(rec);
                            continue;
                        }

                        List<PendingFrame> pending = new List<PendingFrame>();

                        // 1. Capture pre-hotkey ROI baseline (warm DWM & zero disk I/O jitter).
                        double tBase = clock.Elapsed.TotalMilliseconds;
                        byte[] baseRoi = capturer.CaptureBgraCopy();
                        string baseName = string.Format("frame_{0:D6}.png", frameSeq++);
                        PendingFrame basePending = new PendingFrame();
                        basePending.Filename = baseName;
                        basePending.CropPngFilename = baseName;
                        basePending.PtsMs = Math.Round(tBase, 2);
                        basePending.TrialIndex = item.TrialIndex;
                        basePending.Phase = "baseline";
                        basePending.RoiBgra = baseRoi;
                        pending.Add(basePending);

                        // 2. Inject global hotkey (T0) and poll ROI BitBlt for visible wake frame (T1).
                        rec.T0HotkeyMs = Math.Round(clock.Elapsed.TotalMilliseconds, 2);
                        InputInjector.SendHotkey(hotkey);

                        bool wakeCaptured = false;
                        double wakeDeadline = rec.T0HotkeyMs + Math.Max(150, settleMs);
                        while (clock.Elapsed.TotalMilliseconds < wakeDeadline)
                        {
                            double tNow = clock.Elapsed.TotalMilliseconds;
                            byte[] curRoi = capturer.CaptureBgraCopy();
                            if (!wakeCaptured && ScreenCapture.RoiCapturer.ChangedPixelFractionBgraSampled(curRoi, baseRoi, 4, 14) >= 0.015)
                            {
                                wakeCaptured = true;
                                double tWake = Math.Round(tNow, 2);
                                rec.T1WakeMs = tWake;
                                string wakeName = string.Format("frame_{0:D6}.png", frameSeq++);
                                PendingFrame wakePending = new PendingFrame();
                                wakePending.Filename = wakeName;
                                wakePending.CropPngFilename = wakeName;
                                wakePending.PtsMs = tWake;
                                wakePending.TrialIndex = item.TrialIndex;
                                wakePending.Phase = "wake";
                                wakePending.RoiBgra = curRoi;
                                pending.Add(wakePending);
                                // One-time blind UIA warm-up after T1 is stamped so lazy AX trees
                                // (e.g. WebView2/WPF) are initialized during settle before T2 typing.
                                if (!uiaWarmedUp && uiaProvider != null)
                                {
                                    uiaWarmedUp = true;
                                    try
                                    {
                                        uiaProvider.CaptureForegroundRoi(rx0, ry0, roiPixW, roiPixH, 240, 80);
                                    }
                                    catch
                                    {
                                        // Best-effort warm-up only.
                                    }
                                }
                            }
                            if (pollIntervalMs > 4)
                            {
                                Thread.Sleep(1);
                            }
                        }

                        // 3. Detect dynamic ROI once after first wake when processNames is supplied.
                        if (detectedRoiNorm == null && processNames != null && processNames.Length > 0)
                        {
                            WindowInspector.RECT winRect;
                            if (WindowInspector.FindVisibleWindowRect(processNames, out winRect))
                            {
                                bool isClipped;
                                detectedRoiNorm = WindowInspector.ComputeAutoRoiNorm(winRect, width, height, out isClipped);
                                detectedRoiClipped = isClipped;
                            }
                        }

                        // Clear stale query on toggle-hotkey apps (e.g. Everything), type prefix + query; mark T2.
                        if (string.Equals(dismissMode, "hotkey", StringComparison.OrdinalIgnoreCase))
                        {
                            InputInjector.SendSelectAllAndBackspace();
                            Thread.Sleep(25);
                        }
                        if (!string.IsNullOrEmpty(prefix))
                        {
                            InputInjector.TypeUnicode(prefix, charDelayMs);
                            Thread.Sleep(40);
                        }
                        InputInjector.TypeUnicode(item.Query, charDelayMs);
                        rec.T2LastKeyMs = Math.Round(clock.Elapsed.TotalMilliseconds, 2);

                        // 4. Poll post-keystroke ROI frames for result list updates up to captureMs (buffered in RAM).
                        byte[] lastSavedRoi = null;
                        double lastSavedMs = 0.0;
                        double lastUiaMs = -1.0;
                        double capDeadline = rec.T2LastKeyMs + Math.Max(200, captureMs);
                        while (clock.Elapsed.TotalMilliseconds < capDeadline)
                        {
                            double tNow = clock.Elapsed.TotalMilliseconds;
                            byte[] curRoi = capturer.CaptureBgraCopy();
                            bool isChanged = (lastSavedRoi == null) ||
                                (ScreenCapture.RoiCapturer.ChangedPixelFractionBgraSampled(curRoi, lastSavedRoi, 4, 14) >= 0.0012);
                            bool forceLate = (lastSavedRoi != null) && (tNow >= capDeadline - 80.0) && (tNow - lastSavedMs >= 150.0);
                            if (isChanged || forceLate)
                            {
                                lastSavedRoi = curRoi;
                                lastSavedMs = tNow;
                                string resName = string.Format("frame_{0:D6}.png", frameSeq++);
                                PendingFrame resPending = new PendingFrame();
                                resPending.Filename = resName;
                                resPending.CropPngFilename = resName;
                                resPending.PtsMs = Math.Round(tNow, 2);
                                resPending.TrialIndex = item.TrialIndex;
                                resPending.Phase = "results";
                                resPending.RoiBgra = curRoi;
                                if (uiaProvider != null && (lastUiaMs < 0.0 || tNow - lastUiaMs >= 120.0))
                                {
                                    lastUiaMs = tNow;
                                    try
                                    {
                                        List<UiaLine> uiaRows = uiaProvider.CaptureForegroundRoi(rx0, ry0, roiPixW, roiPixH, 240, 45);
                                        if (uiaRows != null && uiaRows.Count > 0)
                                        {
                                            // Stamp honestly AFTER UIA traversal returns (never backdated to tNow).
                                            resPending.UiaCapturedMs = Math.Round(clock.Elapsed.TotalMilliseconds, 2);
                                            resPending.UiaLines = uiaRows;
                                        }
                                    }
                                    catch
                                    {
                                        // Best-effort UIA fallback; OCR frames remain unaffected.
                                    }
                                }
                                pending.Add(resPending);
                            }
                            if (pollIntervalMs > 4)
                            {
                                Thread.Sleep(1);
                            }
                        }

                        // 5. Dismiss launcher window cleanly (Escape x2 or toggle hotkey).
                        rec.TDismissMs = Math.Round(clock.Elapsed.TotalMilliseconds, 2);
                        if (string.Equals(dismissMode, "hotkey", StringComparison.OrdinalIgnoreCase))
                        {
                            InputInjector.SendHotkey(hotkey);
                        }
                        else
                        {
                            InputInjector.SendEscape();
                            Thread.Sleep(80);
                            InputInjector.SendEscape();
                        }

                        // 6. Flush buffered cropped ROI PNGs to disk AFTER dismiss so zero disk I/O disturbs timing.
                        double flushStart = clock.Elapsed.TotalMilliseconds;
                        for (int p = 0; p < pending.Count; p++)
                        {
                            PendingFrame pf = pending[p];
                            ScreenCapture.RoiCapturer.SaveBgraPng(
                                Path.Combine(framesDir, pf.CropPngFilename),
                                roiPixW,
                                roiPixH,
                                pf.RoiBgra);
                            FrameRecord fr = new FrameRecord();
                            fr.Filename = pf.Filename;
                            fr.CropPngFilename = pf.CropPngFilename;
                            fr.PtsMs = pf.PtsMs;
                            fr.TrialIndex = pf.TrialIndex;
                            fr.Phase = pf.Phase;
                            fr.UiaLines = pf.UiaLines;
                            fr.UiaCapturedMs = pf.UiaCapturedMs;
                            rec.Frames.Add(fr);
                            pf.RoiBgra = null;
                        }
                        pending.Clear();

                        int flushedMs = (int)(clock.Elapsed.TotalMilliseconds - flushStart);
                        int remainingCooldown = Math.Max(100, cooldownMs - flushedMs);
                        Thread.Sleep(remainingCooldown);
                        records.Add(rec);
                    }
                }
            }
            finally
            {
                if (overlayForm != null && !overlayForm.IsDisposed)
                {
                    try
                    {
                        overlayForm.BeginInvoke(new MethodInvoker(delegate
                        {
                            overlayForm.Close();
                        }));
                    }
                    catch (InvalidOperationException) { }
                }
                uiThread.Join(2000);
            }

            RunOutput output = new RunOutput();
            output.ScreenWidth = width;
            output.ScreenHeight = height;
            output.DpiScalePercent = dpiPct;
            output.TotalFramesCaptured = frameSeq;
            output.DetectedRoiNorm = detectedRoiNorm;
            output.RoiClipped = detectedRoiClipped;
            output.Trials = records;
            return output;
        }
    }
}
