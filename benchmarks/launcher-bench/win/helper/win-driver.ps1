# Windows PowerShell 5.1 / 7+ driver for benchmarks/launcher-bench/win
# Actions: preflight | sample-processes | record-and-drive
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("preflight", "sample-processes", "record-and-drive")]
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
    [string]$OcrMode = "both"
)

$ErrorActionPreference = "Stop"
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
        Add-Type -TypeDefinition $source -Language CSharp -ReferencedAssemblies @("System.Drawing", "System.Windows.Forms")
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

function Invoke-WinRtOcrOnPpm {
    param(
        [string]$PpmPath,
        [double[]]$RoiNorm
    )
    # Minimal WinRT OCR bridge via System.Drawing BMP conversion on Windows 10/11.
    $bytes = [System.IO.File]::ReadAllBytes($PpmPath)
    if ($bytes.Length -lt 11) { return @() }
    $idx = 2
    $tokens = New-Object System.Collections.Generic.List[string]
    while ($tokens.Count -lt 3 -and $idx -lt $bytes.Length) {
        while ($idx -lt $bytes.Length -and ($bytes[$idx] -eq 32 -or $bytes[$idx] -eq 9 -or $bytes[$idx] -eq 10 -or $bytes[$idx] -eq 13)) { $idx++ }
        if ($idx -lt $bytes.Length -and $bytes[$idx] -eq 35) {
            while ($idx -lt $bytes.Length -and $bytes[$idx] -ne 10 -and $bytes[$idx] -ne 13) { $idx++ }
            continue
        }
        $start = $idx
        while ($idx -lt $bytes.Length -and $bytes[$idx] -ne 32 -and $bytes[$idx] -ne 9 -and $bytes[$idx] -ne 10 -and $bytes[$idx] -ne 13 -and $bytes[$idx] -ne 35) { $idx++ }
        if ($idx -gt $start) {
            $tokens.Add([System.Text.Encoding]::ASCII.GetString($bytes, $start, $idx - $start))
        }
    }
    if ($tokens.Count -ne 3) { return @() }
    $w = [int]$tokens[0]
    $h = [int]$tokens[1]
    if ($idx -lt $bytes.Length) { $idx++ }

    $x0 = [math]::Max(0, [math]::Min($w - 1, [int]($RoiNorm[0] * $w)))
    $y0 = [math]::Max(0, [math]::Min($h - 1, [int]($RoiNorm[1] * $h)))
    $x1 = [math]::Max($x0 + 1, [math]::Min($w, [int](($RoiNorm[0] + $RoiNorm[2]) * $w)))
    $y1 = [math]::Max($y0 + 1, [math]::Min($h, [int](($RoiNorm[1] + $RoiNorm[3]) * $h)))
    $cw = $x1 - $x0
    $ch = $y1 - $y0

    $bmp = New-Object System.Drawing.Bitmap($cw, $ch, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $tmpPng = [System.IO.Path]::Combine([System.IO.Path]::GetTempPath(), ("lumen_ocr_" + [guid]::NewGuid().ToString("N") + ".png"))
    try {
        for ($y = 0; $y -lt $ch; $y++) {
            $rowBase = $idx + (($y0 + $y) * $w + $x0) * 3
            for ($x = 0; $x -lt $cw; $x++) {
                $p = $rowBase + $x * 3
                $bmp.SetPixel($x, $y, [System.Drawing.Color]::FromArgb($bytes[$p], $bytes[$p + 1], $bytes[$p + 2]))
            }
        }
        $bmp.Save($tmpPng, [System.Drawing.Imaging.ImageFormat]::Png)

        $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
            $_.Name -eq "AsTask" -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq "IAsyncOperation`1"
        })[0]
        function Await-WinRt($op, $resultType) {
            $task = $asTaskGeneric.MakeGenericMethod($resultType).Invoke($null, @($op))
            $task.Wait() | Out-Null
            return $task.Result
        }

        $null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
        $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
        $null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
        $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]

        $file = Await-WinRt ([Windows.Storage.StorageFile]::GetFileFromPathAsync($tmpPng)) ([Windows.Storage.StorageFile])
        $stream = Await-WinRt ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
        $decoder = Await-WinRt ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $softBmp = Await-WinRt ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
        if ($null -eq $engine) { return @() }
        $ocrResult = Await-WinRt ($engine.RecognizeAsync($softBmp)) ([Windows.Media.Ocr.OcrResult])

        $lines = @()
        foreach ($ln in $ocrResult.Lines) {
            $topY = 0.5
            if ($ln.Words.Count -gt 0 -and $ch -gt 0) {
                $topY = [math]::Round(($ln.Words[0].BoundingRect.Y / $ch), 4)
            }
            $lines += [ordered]@{
                text = [string]$ln.Text
                confidence = 1.0
                bbox = @(0.0, $topY, 1.0, 0.05)
            }
        }
        return $lines
    } finally {
        $bmp.Dispose()
        if (Test-Path $tmpPng) { Remove-Item -Path $tmpPng -Force -ErrorAction SilentlyContinue }
    }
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
        1.5
    )

    $useOcr = ($OcrMode -eq "ocr" -or $OcrMode -eq "both")
    $framesMeta = @()
    $eventsOutList = @()

    foreach ($tr in $runOut.Trials) {
        $postObs = @()
        foreach ($fr in $tr.Frames) {
            $ocrLines = $null
            if ($useOcr -and $fr.Phase -eq "results") {
                try {
                    $fullPpm = Join-Path $FramesDir $fr.Filename
                    $ocrLines = Invoke-WinRtOcrOnPpm -PpmPath $fullPpm -RoiNorm $roiParts
                } catch {
                    $ocrLines = @()
                }
            }
            $metaItem = [ordered]@{
                filename = $fr.Filename
                pts_ms = $fr.PtsMs
                trial_index = $fr.TrialIndex
                phase = $fr.Phase
            }
            if ($null -ne $ocrLines) {
                $metaItem["ocr_lines"] = $ocrLines
                $postObs += [ordered]@{
                    t_ms = $fr.PtsMs
                    source = "winrt_ocr"
                    ocr_lines = $ocrLines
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
            t2_last_key_ms = $tr.T2LastKeyMs
            t_dismiss_ms = $tr.TDismissMs
            post_t2_observations = $postObs
        }
    }

    $metaOutPath = Join-Path $FramesDir "frames_meta.json"
    [ordered]@{ frames = $framesMeta } | ConvertTo-Json -Depth 8 | Set-Content -Path $metaOutPath -Encoding UTF8

    $eventsDoc = [ordered]@{
        fps = $Fps
        screen_width = $runOut.ScreenWidth
        screen_height = $runOut.ScreenHeight
        dpi_scale_percent = $runOut.DpiScalePercent
        total_frames_captured = $runOut.TotalFramesCaptured
        hotkey = $Hotkey
        prefix = $Prefix
        dismiss_mode = $DismissMode
        events = $eventsOutList
    }
    $eventsDoc | ConvertTo-Json -Depth 10 | Set-Content -Path $EventsOut -Encoding UTF8
    exit 0
}
