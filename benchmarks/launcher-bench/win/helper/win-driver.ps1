# Windows PowerShell 5.1 / 7+ driver for benchmarks/launcher-bench/win
# Actions: preflight | sample-processes | record-and-drive
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("preflight", "sample-processes", "record-and-drive", "reocr")]
    [string]$Action,

    [string]$QueriesPath = "",
    [string]$FramesDir = "",
    [string]$EventsOut = "",
    [string]$Hotkey = "alt+space",
    [string]$Prefix = "",
    [string]$DismissMode = "escape",
    [string]$Roi = "0.20,0.14,0.60,0.58",
    [int]$Fps = 60,
    [int]$SettleMs = 450,
    [int]$CaptureMs = 900,
    [int]$CooldownMs = 400,
    [int]$CharDelayMs = 25,
    [ValidateSet("ocr", "uia", "both", "none")]
    [string]$OcrMode = "both",
    [string]$ProcessNames = "",
    [switch]$AutoRoi
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8
$HelperCs = Join-Path $PSScriptRoot "LauncherBenchWinHelper.cs"

function Get-ProcessSnapshot {
    $perfByPid = @{}
    try {
        $perfRows = Get-CimInstance -ClassName Win32_PerfFormattedData_PerfProc_Process -ErrorAction SilentlyContinue
        foreach ($pr in $perfRows) {
            if ($null -ne $pr.IDProcess -and $pr.IDProcess -gt 0) {
                $perfByPid[[int]$pr.IDProcess] = @{
                    private_ws = [int64]$pr.WorkingSetPrivate
                    cpu_pct = [double]$pr.PercentProcessorTime
                }
            }
        }
    } catch {
        # Fallback to Win32_Process WorkingSetSize if perf counters are unavailable.
    }

    $procs = Get-CimInstance -ClassName Win32_Process
    $result = @()
    foreach ($p in $procs) {
        $pidInt = [int]$p.ProcessId
        $perf = $perfByPid[$pidInt]
        $privBytes = if ($null -ne $perf) { $perf.private_ws } else { $null }
        $cpuPct = if ($null -ne $perf) { [math]::Round($perf.cpu_pct, 3) } else { 0.0 }
        $result += [ordered]@{
            pid = $pidInt
            ppid = [int]$p.ParentProcessId
            name = [string]$p.Name
            executable_path = if ($null -ne $p.ExecutablePath) { [string]$p.ExecutablePath } else { "" }
            command_line = if ($null -ne $p.CommandLine) { [string]$p.CommandLine } else { "" }
            session_id = [int]$p.SessionId
            private_working_set_bytes = $privBytes
            working_set_bytes = [int64]$p.WorkingSetSize
            cpu_pct = $cpuPct
        }
    }
    return $result
}

function Load-WinHelper {
    if (-not ([System.Management.Automation.PSTypeName]"LumenBenchWin.TrialDriver").Type) {
        $source = Get-Content -Path $HelperCs -Raw -Encoding UTF8
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            $hashBytes = $sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($source))
        } finally {
            $sha.Dispose()
        }
        $hashHex = ([System.BitConverter]::ToString($hashBytes)).Replace("-", "").Substring(0, 16).ToLowerInvariant()
        $dllPath = Join-Path ([System.IO.Path]::GetTempPath()) ("lumen_bench_helper_" + $hashHex + ".dll")
        if (-not (Test-Path $dllPath)) {
            try {
                Add-Type -TypeDefinition $source -Language CSharp -ReferencedAssemblies @("System.Drawing", "System.Windows.Forms") -OutputAssembly $dllPath
            } catch {
                if (-not (Test-Path $dllPath)) {
                    $dllPath = Join-Path ([System.IO.Path]::GetTempPath()) ("lumen_bench_helper_" + [guid]::NewGuid().ToString("N") + ".dll")
                    Add-Type -TypeDefinition $source -Language CSharp -ReferencedAssemblies @("System.Drawing", "System.Windows.Forms") -OutputAssembly $dllPath
                }
            }
        }
        Add-Type -Path $dllPath
    }
}

function Get-WinRtOcrInfo {
    $available = $false
    $languages = @()
    try {
        Add-Type -AssemblyName System.Runtime.WindowsRuntime -ErrorAction Stop
        $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
        $langs = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
        foreach ($lang in $langs) {
            $languages += [string]$lang.LanguageTag
        }
        $available = ($languages.Count -gt 0)
    } catch {
        $available = $false
    }
    return [ordered]@{
        available = $available
        languages = $languages
    }
}

function Get-UiaAvailability {
    try {
        Add-Type -AssemblyName UIAutomationClient -ErrorAction Stop
        Add-Type -AssemblyName UIAutomationTypes -ErrorAction Stop
        return $true
    } catch {
        return $false
    }
}

function Initialize-WinRtOcrEngines {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime -ErrorAction Stop
    $null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
    $null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
    $null = [Windows.Globalization.Language, Windows.Globalization, ContentType = WindowsRuntime]

    $engines = @()
    foreach ($tag in @("en-US", "zh-Hans-CN", "zh-Hans")) {
        try {
            $lang = New-Object Windows.Globalization.Language($tag)
            $eng = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang)
            if ($null -ne $eng) {
                $existingTags = @($engines | ForEach-Object { $_.Tag })
                if ($existingTags -notcontains $eng.RecognizerLanguage.LanguageTag) {
                    $engines += [pscustomobject]@{
                        Tag = [string]$eng.RecognizerLanguage.LanguageTag
                        Engine = $eng
                    }
                }
            }
        } catch { }
    }
    if ($engines.Count -eq 0) {
        $fallback = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
        if ($null -ne $fallback) {
            $engines += [pscustomobject]@{
                Tag = [string]$fallback.RecognizerLanguage.LanguageTag
                Engine = $fallback
            }
        }
    }
    return $engines
}

function Initialize-UiaSnapshotProvider {
    try {
        Add-Type -AssemblyName UIAutomationClient -ErrorAction Stop
        Add-Type -AssemblyName UIAutomationTypes -ErrorAction Stop
        Add-Type -AssemblyName WindowsBase -ErrorAction Stop
        if (-not ([System.Management.Automation.PSTypeName]"LumenBenchWin.ForegroundUiaProvider").Type) {
            $uiaSource = @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using System.Windows.Automation;

namespace LumenBenchWin
{
    public sealed class ForegroundUiaProvider : IUiaSnapshotProvider
    {
        [DllImport("user32.dll")]
        private static extern IntPtr GetForegroundWindow();

        private readonly HashSet<IntPtr> _slowHwnds = new HashSet<IntPtr>();
        private readonly object _slowLock = new object();

        public List<UiaLine> CaptureForegroundRoi(int rx0, int ry0, int roiW, int roiH, int maxNodes, int budgetMs)
        {
            List<UiaLine> results = new List<UiaLine>();
            if (roiW <= 0 || roiH <= 0 || maxNodes <= 0 || budgetMs <= 0)
            {
                return results;
            }
            IntPtr hwnd = GetForegroundWindow();
            if (hwnd == IntPtr.Zero)
            {
                return results;
            }
            lock (_slowLock)
            {
                if (_slowHwnds.Contains(hwnd))
                {
                    return results;
                }
            }

            List<UiaLine> workerResults = new List<UiaLine>();
            int joinMs = Math.Max(40, budgetMs + 60);
            Thread worker = new Thread(new ThreadStart(delegate
            {
                AutomationElement root;
                try
                {
                    root = AutomationElement.FromHandle(hwnd);
                }
                catch
                {
                    return;
                }
                if (root == null || root == AutomationElement.RootElement)
                {
                    return;
                }

                double roiRight = (double)(rx0 + roiW);
                double roiBottom = (double)(ry0 + roiH);
                CacheRequest cacheReq = new CacheRequest();
                cacheReq.Add(AutomationElement.NameProperty);
                cacheReq.Add(AutomationElement.BoundingRectangleProperty);
                cacheReq.Add(AutomationElement.IsOffscreenProperty);
                cacheReq.TreeScope = TreeScope.Element;
                Stopwatch sw = Stopwatch.StartNew();

                try
                {
                    using (cacheReq.Activate())
                    {
                        Condition onScreen = new PropertyCondition(AutomationElement.IsOffscreenProperty, false);
                        AutomationElementCollection items = root.FindAll(TreeScope.Descendants, onScreen);
                        if (items == null)
                        {
                            return;
                        }
                        int count = items.Count;
                        for (int i = 0; i < count && i < maxNodes && sw.ElapsedMilliseconds < budgetMs; i++)
                        {
                            try
                            {
                                AutomationElement el = items[i];
                                Rect rect = el.Cached.BoundingRectangle;
                                if (rect.IsEmpty ||
                                    double.IsNaN(rect.Left) || double.IsNaN(rect.Top) ||
                                    double.IsInfinity(rect.Left) || double.IsInfinity(rect.Top) ||
                                    rect.Width <= 0 || rect.Height <= 0)
                                {
                                    continue;
                                }
                                double ix0 = rect.Left > rx0 ? rect.Left : rx0;
                                double iy0 = rect.Top > ry0 ? rect.Top : ry0;
                                double ix1 = rect.Right < roiRight ? rect.Right : roiRight;
                                double iy1 = rect.Bottom < roiBottom ? rect.Bottom : roiBottom;
                                if (ix1 <= ix0 || iy1 <= iy0)
                                {
                                    continue;
                                }
                                string name = el.Cached.Name;
                                if (string.IsNullOrEmpty(name))
                                {
                                    continue;
                                }
                                string trimmed = name.Trim();
                                if (trimmed.Length == 0)
                                {
                                    continue;
                                }
                                UiaLine line = new UiaLine();
                                line.Text = trimmed;
                                line.X = Math.Round((ix0 - rx0) / (double)roiW, 4);
                                line.Y = Math.Round((iy0 - ry0) / (double)roiH, 4);
                                line.W = Math.Round(Math.Max(0.01, (ix1 - ix0) / (double)roiW), 4);
                                line.H = Math.Round(Math.Max(0.01, (iy1 - iy0) / (double)roiH), 4);
                                workerResults.Add(line);
                            }
                            catch (ElementNotAvailableException)
                            {
                            }
                            catch
                            {
                            }
                        }
                    }
                }
                catch
                {
                    // Best-effort UIA snapshot; WinRT OCR frames remain unaffected.
                }
            }));
            worker.IsBackground = true;
            worker.Start();
            if (!worker.Join(joinMs))
            {
                lock (_slowLock)
                {
                    _slowHwnds.Add(hwnd);
                }
                return results;
            }
            return workerResults;
        }
    }
}
"@
            $refs = @("UIAutomationClient", "UIAutomationTypes", "WindowsBase")
            $helperAsm = [LumenBenchWin.IUiaSnapshotProvider].Assembly.Location
            if ($helperAsm) {
                $refs += $helperAsm
            }
            Add-Type -TypeDefinition $uiaSource -Language CSharp -ReferencedAssemblies $refs -ErrorAction Stop
        }
        return New-Object LumenBenchWin.ForegroundUiaProvider
    } catch {
        return $null
    }
}

function Merge-VisualRowLines {
    param(
        [array]$InputLines
    )
    if ($null -eq $InputLines -or $InputLines.Count -le 1) {
        return @($InputLines)
    }
    function Merge-RowGroup([array]$Group) {
        $orderedRow = @($Group | Sort-Object { [double]$_.bbox[0] })
        $rowSeen = @{}
        $rowParts = @()
        $minX = 1.0; $maxRight = 0.0; $sumY = 0.0; $maxH = 0.01
        foreach ($gItem in $orderedRow) {
            $gt = ([string]$gItem.text).Trim()
            $gn = $gt.ToLowerInvariant()
            if ($gt -and -not $rowSeen.ContainsKey($gn)) {
                $rowSeen[$gn] = $true
                $rowParts += $gt
            }
            $bx = [double]$gItem.bbox[0]; $by = [double]$gItem.bbox[1]; $bw = [double]$gItem.bbox[2]; $bh = [double]$gItem.bbox[3]
            if ($bx -lt $minX) { $minX = $bx }
            if (($bx + $bw) -gt $maxRight) { $maxRight = ($bx + $bw) }
            $sumY += $by
            if ($bh -gt $maxH) { $maxH = $bh }
        }
        return [ordered]@{
            text = ($rowParts -join " ")
            confidence = 1.0
            bbox = @([math]::Round($minX, 4), [math]::Round($sumY / $orderedRow.Count, 4), [math]::Round([math]::Max(0.01, $maxRight - $minX), 4), [math]::Round($maxH, 4))
        }
    }

    $sorted = @($InputLines | Sort-Object { [double]$_.bbox[1] }, { [double]$_.bbox[0] })
    $merged = @()
    $curGroup = @()
    foreach ($ln in $sorted) {
        if ($curGroup.Count -eq 0) {
            $curGroup = @($ln)
            continue
        }
        if ([math]::Abs([double]$ln.bbox[1] - [double]$curGroup[0].bbox[1]) -le 0.018) {
            $curGroup += $ln
        } else {
            $merged += (Merge-RowGroup $curGroup)
            $curGroup = @($ln)
        }
    }
    if ($curGroup.Count -gt 0) {
        $merged += (Merge-RowGroup $curGroup)
    }
    return @($merged | Sort-Object { [double]$_.bbox[1] })
}

function Invoke-WinRtOcrOnPng {
    param(
        [string]$PngPath,
        [array]$Engines
    )
    if (-not (Test-Path $PngPath) -or $Engines.Count -eq 0) { return @() }
    $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    })[0]
    function Await-WinRt($op, $resultType) {
        $task = $asTaskGeneric.MakeGenericMethod($resultType).Invoke($null, @($op))
        $task.Wait() | Out-Null
        return $task.Result
    }

    function Run-OcrPass([string]$TargetPath, [hashtable]$Seen, [ref]$LinesRef) {
        $stream = $null
        try {
            $file = Await-WinRt ([Windows.Storage.StorageFile]::GetFileFromPathAsync($TargetPath)) ([Windows.Storage.StorageFile])
            $stream = Await-WinRt ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
            $decoder = Await-WinRt ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
            $softBmp = Await-WinRt ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
            $ch = [double]$softBmp.PixelHeight
            foreach ($entry in $Engines) {
                $ocrResult = Await-WinRt ($entry.Engine.RecognizeAsync($softBmp)) ([Windows.Media.Ocr.OcrResult])
                foreach ($ln in $ocrResult.Lines) {
                    $txt = [string]$ln.Text
                    $norm = $txt.Trim().ToLowerInvariant()
                    if (-not $norm -or $Seen.ContainsKey($norm)) { continue }
                    $Seen[$norm] = $true
                    $topY = 0.5
                    $leftX = 0.0
                    $rightX = 1.0
                    $boxH = 0.05
                    $words = @($ln.Words)
                    if ($words.Count -gt 0 -and $ch -gt 0) {
                        $cw = [double]$softBmp.PixelWidth
                        $firstW = $words[0]
                        $lastW = $words[$words.Count - 1]
                        $topY = [math]::Round(([double]$firstW.BoundingRect.Y / $ch), 4)
                        if ($cw -gt 0) {
                            $leftX = [math]::Round(([double]$firstW.BoundingRect.X / $cw), 4)
                            $rightX = [math]::Round((([double]$lastW.BoundingRect.X + [double]$lastW.BoundingRect.Width) / $cw), 4)
                        }
                        $boxH = [math]::Round(([double]$firstW.BoundingRect.Height / $ch), 4)
                    }
                    $LinesRef.Value += [ordered]@{
                        text = $txt
                        confidence = 1.0
                        bbox = @($leftX, $topY, [math]::Round([math]::Max(0.01, $rightX - $leftX), 4), $boxH)
                        lang = $entry.Tag
                    }
                }
            }
        } finally {
            if ($null -ne $stream) { $stream.Dispose() }
        }
    }

    $maxDim = 2600
    try {
        $winrtMax = [int][Windows.Media.Ocr.OcrEngine]::MaxImageDimension
        if ($winrtMax -gt 0) { $maxDim = $winrtMax }
    } catch { }

    $seen = @{}
    $lines = @()

    # Always run BOTH the raw crop pass and a gentle contrast-normalized 2x pass across ALL launchers.
    Run-OcrPass -TargetPath $PngPath -Seen $seen -LinesRef ([ref]$lines)

    $tmpNorm = [System.IO.Path]::Combine([System.IO.Path]::GetTempPath(), ("lumen_norm_" + [guid]::NewGuid().ToString("N") + ".png"))
    try {
        [LumenBenchWin.ScreenCapture+RoiCapturer]::SaveContrastNormalizedOcrPng($PngPath, $tmpNorm, 0, 2, $maxDim)
        Run-OcrPass -TargetPath $tmpNorm -Seen $seen -LinesRef ([ref]$lines)
    } finally {
        if (Test-Path $tmpNorm) { Remove-Item -Path $tmpNorm -Force -ErrorAction SilentlyContinue }
    }

    return (Merge-VisualRowLines -InputLines $lines)
}

if ($Action -eq "sample-processes") {
    $snap = Get-ProcessSnapshot
    $snap | ConvertTo-Json -Depth 4 -Compress
    exit 0
}

if ($Action -eq "preflight") {
    Load-WinHelper
    [LumenBenchWin.DpiHelper]::EnsurePerMonitorDpiAware()

    $os = Get-CimInstance -ClassName Win32_OperatingSystem
    $cpu = Get-CimInstance -ClassName Win32_Processor | Select-Object -First 1
    $cs = Get-CimInstance -ClassName Win32_ComputerSystem
    $wsearch = Get-Service -Name "WSearch" -ErrorAction SilentlyContinue
    $ocr = Get-WinRtOcrInfo
    $uia = Get-UiaAvailability

    $powerSource = "unknown"
    try {
        $batt = Get-CimInstance -ClassName Win32_Battery -ErrorAction SilentlyContinue
        if ($null -eq $batt) {
            $powerSource = "AC Power (desktop)"
        } elseif ($batt.BatteryStatus -eq 2 -or $batt.BatteryStatus -eq 6 -or $batt.BatteryStatus -eq 7 -or $batt.BatteryStatus -eq 8 -or $batt.BatteryStatus -eq 9) {
            $powerSource = "AC Power"
        } else {
            $powerSource = "Battery Power"
        }
    } catch { }

    $report = [ordered]@{
        os_product = [string]$os.Caption
        os_version = [string]$os.Version
        os_build = [string]$os.BuildNumber
        cpu_brand = [string]$cpu.Name
        physical_memory_bytes = [int64]$cs.TotalPhysicalMemory
        physical_memory_gib = [math]::Round([double]$cs.TotalPhysicalMemory / 1GB, 2)
        power_source = $powerSource
        display_width = [LumenBenchWin.DpiHelper]::GetPrimaryScreenWidth()
        display_height = [LumenBenchWin.DpiHelper]::GetPrimaryScreenHeight()
        dpi_scale_percent = [LumenBenchWin.DpiHelper]::GetDpiScalePercent()
        windows_search_service_status = if ($null -ne $wsearch) { [string]$wsearch.Status } else { "missing" }
        winrt_ocr = $ocr
        uia_available = $uia
        powershell_version = $PSVersionTable.PSVersion.ToString()
        processes = (Get-ProcessSnapshot)
    }
    $report | ConvertTo-Json -Depth 6
    exit 0
}

if ($Action -eq "record-and-drive") {
    if (-not $QueriesPath -or -not $FramesDir -or -not $EventsOut) {
        throw "record-and-drive requires -QueriesPath, -FramesDir, and -EventsOut"
    }
    Load-WinHelper

    $roiParts = $Roi.Split(",") | ForEach-Object { [double]($_.Trim()) }
    if ($roiParts.Count -ne 4) {
        throw "-Roi must be 4 comma-separated floats: x,y,w,h"
    }

    $qDoc = Get-Content -Path $QueriesPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $trialInputs = New-Object System.Collections.Generic.List[LumenBenchWin.TrialInput]
    foreach ($t in $qDoc.schedule) {
        $inp = New-Object LumenBenchWin.TrialInput
        $inp.TrialIndex = [int]$t.trial_index
        $inp.Round = [int]$t.round
        $inp.QueryId = [string]$t.query_id
        $inp.Category = [string]$t.category
        $inp.Query = [string]$t.query
        $inp.ExpectedFilename = [string]$t.expected_filename
        $inp.CapabilityCheck = [bool]$t.capability_check
        $trialInputs.Add($inp)
    }

    $useUia = ($OcrMode -eq "uia" -or $OcrMode -eq "both")
    $uiaProvider = $null
    if ($useUia) {
        $uiaProvider = Initialize-UiaSnapshotProvider
    }

    $procList = @()
    if ($ProcessNames) {
        $procList = @($ProcessNames.Split(",") | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    }
    $runOut = [LumenBenchWin.TrialDriver]::Execute(
        $trialInputs.ToArray(),
        $FramesDir,
        $Hotkey,
        $Prefix,
        $DismissMode,
        $roiParts[0],
        $roiParts[1],
        $roiParts[2],
        $roiParts[3],
        $Fps,
        $SettleMs,
        $CaptureMs,
        $CooldownMs,
        $CharDelayMs,
        6.0,
        1.5,
        $uiaProvider,
        [string[]]$procList,
        [bool]$AutoRoi.IsPresent
    )

    $useOcr = ($OcrMode -eq "ocr" -or $OcrMode -eq "both")
    $ocrEngines = @()
    if ($useOcr) {
        try {
            $ocrEngines = Initialize-WinRtOcrEngines
        } catch {
            $ocrEngines = @()
        }
    }
    $framesMeta = @()
    $eventsOutList = @()

    foreach ($tr in $runOut.Trials) {
        $postObs = @()
        foreach ($fr in $tr.Frames) {
            $ocrLines = $null
            if ($useOcr -and $fr.Phase -eq "results" -and $fr.CropPngFilename) {
                try {
                    $pngPath = Join-Path $FramesDir $fr.CropPngFilename
                    $ocrLines = Invoke-WinRtOcrOnPng -PngPath $pngPath -Engines $ocrEngines
                } catch {
                    $ocrLines = @()
                }
            }
            $uiaLines = $null
            if ($null -ne $fr.UiaLines -and $fr.UiaLines.Count -gt 0 -and $null -ne $fr.UiaCapturedMs) {
                $rawUiaLines = @()
                foreach ($ul in $fr.UiaLines) {
                    $rawUiaLines += [ordered]@{
                        text = [string]$ul.Text
                        confidence = 1.0
                        bbox = @($ul.X, $ul.Y, $ul.W, $ul.H)
                    }
                }
                $uiaLines = Merge-VisualRowLines -InputLines $rawUiaLines
            }
            $metaItem = [ordered]@{
                filename = $fr.Filename
                crop_png = $fr.CropPngFilename
                pts_ms = $fr.PtsMs
                trial_index = $fr.TrialIndex
                phase = $fr.Phase
            }
            if ($null -ne $ocrLines) {
                $metaItem["ocr_lines"] = [object[]]@($ocrLines)
                $postObs += [ordered]@{
                    t_ms = $fr.PtsMs
                    source = "winrt_ocr"
                    ocr_lines = [object[]]@($ocrLines)
                }
            }
            if ($null -ne $uiaLines) {
                $metaItem["uia_lines"] = [object[]]@($uiaLines)
                $metaItem["uia_captured_ms"] = $fr.UiaCapturedMs
                $postObs += [ordered]@{
                    t_ms = $fr.UiaCapturedMs
                    source = "uia"
                    uia_lines = [object[]]@($uiaLines)
                }
            }
            $framesMeta += $metaItem
        }

        $eventsOutList += [ordered]@{
            trial_index = $tr.TrialIndex
            round = $tr.Round
            query_id = $tr.QueryId
            category = $tr.Category
            query = $tr.Query
            expected_filename = $tr.ExpectedFilename
            capability_check = $tr.CapabilityCheck
            t0_hotkey_ms = $tr.T0HotkeyMs
            t1_wake_ms = $tr.T1WakeMs
            t2_last_key_ms = $tr.T2LastKeyMs
            t_dismiss_ms = $tr.TDismissMs
            state_desync = [bool]$tr.StateDesync
            post_t2_observations = $postObs
        }
    }

    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $metaOutPath = Join-Path $FramesDir "frames_meta.json"
    [System.IO.File]::WriteAllText($metaOutPath, ([ordered]@{ frames = $framesMeta } | ConvertTo-Json -Depth 8), $utf8NoBom)

    $eventsDoc = [ordered]@{
        fps = $Fps
        timing_source = "stopwatch_roi_bitblt"
        screen_width = $runOut.ScreenWidth
        screen_height = $runOut.ScreenHeight
        dpi_scale_percent = $runOut.DpiScalePercent
        total_frames_captured = $runOut.TotalFramesCaptured
        hotkey = $Hotkey
        prefix = $Prefix
        dismiss_mode = $DismissMode
        roi_mode = if ($AutoRoi.IsPresent) { "auto" } else { "manual" }
        detected_roi_norm = $runOut.DetectedRoiNorm
        roi_clipped = $runOut.RoiClipped
        events = $eventsOutList
    }
    [System.IO.File]::WriteAllText($EventsOut, ($eventsDoc | ConvertTo-Json -Depth 10), $utf8NoBom)
    exit 0
}

if ($Action -eq "reocr") {
    if (-not $FramesDir -or -not $EventsOut) {
        throw "reocr requires -FramesDir and -EventsOut"
    }
    Load-WinHelper
    $ocrEngines = Initialize-WinRtOcrEngines
    $eventsDoc = [System.IO.File]::ReadAllText($EventsOut, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
    $metaPath = Join-Path $FramesDir "frames_meta.json"
    $metaDoc = [System.IO.File]::ReadAllText($metaPath, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
    $framesByTrial = @{}
    foreach ($fr in $metaDoc.frames) {
        $tid = [int]$fr.trial_index
        if (-not $framesByTrial.ContainsKey($tid)) { $framesByTrial[$tid] = @() }
        $framesByTrial[$tid] += $fr
    }
    $updatedEvents = @()
    foreach ($ev in $eventsDoc.events) {
        $tid = [int]$ev.trial_index
        $postObs = @()
        if ($framesByTrial.ContainsKey($tid)) {
            foreach ($fr in $framesByTrial[$tid]) {
                if ($fr.phase -eq "results" -and $fr.crop_png) {
                    $pngPath = Join-Path $FramesDir $fr.crop_png
                    $ocrLines = Invoke-WinRtOcrOnPng -PngPath $pngPath -Engines $ocrEngines
                    $fr.ocr_lines = [object[]]@($ocrLines)
                    $postObs += [ordered]@{
                        t_ms = $fr.pts_ms
                        source = "winrt_ocr"
                        ocr_lines = [object[]]@($ocrLines)
                    }
                    if ($null -ne $fr.uia_lines -and $fr.uia_lines.Count -gt 0 -and $null -ne $fr.uia_captured_ms) {
                        $postObs += [ordered]@{
                            t_ms = $fr.uia_captured_ms
                            source = "uia"
                            uia_lines = [object[]]@($fr.uia_lines)
                        }
                    }
                }
            }
        }
        $updatedEvents += [ordered]@{
            trial_index = $ev.trial_index
            round = $ev.round
            query_id = $ev.query_id
            category = $ev.category
            query = $ev.query
            expected_filename = $ev.expected_filename
            capability_check = $ev.capability_check
            t0_hotkey_ms = $ev.t0_hotkey_ms
            t1_wake_ms = $ev.t1_wake_ms
            t2_last_key_ms = $ev.t2_last_key_ms
            t_dismiss_ms = $ev.t_dismiss_ms
            state_desync = [bool]$ev.state_desync
            post_t2_observations = $postObs
        }
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $eventsDoc.events = $updatedEvents
    [System.IO.File]::WriteAllText($metaPath, ($metaDoc | ConvertTo-Json -Depth 8), $utf8NoBom)
    [System.IO.File]::WriteAllText($EventsOut, ($eventsDoc | ConvertTo-Json -Depth 10), $utf8NoBom)
    exit 0
}
