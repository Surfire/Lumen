# Windows PowerShell wrapper for benchmarks/launcher-bench/win/launcher_bench_win.py
# Works on both Windows PowerShell 5.1 and PowerShell 7+.
$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$EntryPy = Join-Path $ScriptDir "launcher_bench_win.py"

$PythonExe = Get-Command python -ErrorAction SilentlyContinue
if (-not $PythonExe) {
    $PythonExe = Get-Command python3 -ErrorAction SilentlyContinue
}
if (-not $PythonExe) {
    throw "Python 3.10+ was not found on PATH. Install Python 3 from python.org or winget install Python.Python.3.12."
}

& $PythonExe.Source $EntryPy @args
exit $LASTEXITCODE
