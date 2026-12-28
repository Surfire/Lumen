[CmdletBinding()]
param(
    [string]$Version = "0.17.0-rc.3",
    [string]$BuildNumber = "",
    [switch]$SkipBuild,
    [switch]$SkipInstaller,
    [string]$WingetInstallerManifest = "",
    [switch]$UpdateWingetSha,
    [switch]$RequireAuthenticode
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($Version) -or $Version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') {
    throw "Invalid -Version '$Version'. Expected semantic version such as '1.0.0' or '1.0.0-rc.1'."
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$RootCargoToml = Join-Path $RepoRoot "Cargo.toml"
$WindowsDir = Join-Path $RepoRoot "windows"
$CargoToml = Join-Path $WindowsDir "Cargo.toml"
$SourceExe = Join-Path $WindowsDir "target\release\lumen-win.exe"
$CliExe = Join-Path $RepoRoot "target\release\lumen.exe"
$GemmaAssetsManifest = Join-Path $RepoRoot "scripts\gemma-assets.json"
$LicenseFile = Join-Path $RepoRoot "LICENSE"
$ThirdPartyFile = Join-Path $RepoRoot "THIRD_PARTY.md"
$InstallerScript = Join-Path $WindowsDir "installer\lumen.iss"
$DistDir = Join-Path $WindowsDir "dist"
$Utf8NoBom = [System.Text.UTF8Encoding]::new($false)

function Write-Utf8NoBom {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Content
    )
    [System.IO.File]::WriteAllText($Path, $Content, $Utf8NoBom)
}

function Invoke-ExternalCommand {
    param(
        [Parameter(Mandatory = $true)][string]$Executable,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )
    $prevErrorAction = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $Executable @Arguments
        $exitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $prevErrorAction
    }
    if ($exitCode -ne 0) {
        throw "'$Executable' failed with exit code $exitCode."
    }
}

function Find-IsccExecutable {
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($null -ne $cmd) {
        if ($cmd.PSObject.Properties['Source'] -and -not [string]::IsNullOrWhiteSpace($cmd.Source)) {
            return $cmd.Source
        }
        if ($cmd.PSObject.Properties['Path'] -and -not [string]::IsNullOrWhiteSpace($cmd.Path)) {
            return $cmd.Path
        }
    }

    $candidates = [System.Collections.Generic.List[string]]::new()
    $localAppData = [Environment]::GetEnvironmentVariable("LOCALAPPDATA")
    if (-not [string]::IsNullOrWhiteSpace($localAppData)) {
        $candidates.Add((Join-Path $localAppData "Programs\Inno Setup 6\ISCC.exe"))
    }
    $candidates.Add("C:\Program Files (x86)\Inno Setup 6\ISCC.exe")
    $candidates.Add("C:\Program Files\Inno Setup 6\ISCC.exe")

    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    return $null
}

function Resolve-BuildNumber {
    if (-not [string]::IsNullOrWhiteSpace($BuildNumber)) {
        return $BuildNumber.Trim()
    }
    # Match HostCore::app_build_number without maintaining a second fallback.
    if ($null -ne $env:LUMEN_BUILD_NUMBER -and -not [string]::IsNullOrWhiteSpace($env:LUMEN_BUILD_NUMBER)) {
        return $env:LUMEN_BUILD_NUMBER.Trim()
    }
    $state = [System.IO.File]::ReadAllText((Join-Path $WindowsDir "src\shell\state.rs"))
    if ($state -match 'option_env!\("LUMEN_BUILD_NUMBER"\)\s*\.unwrap_or\("(\d+)"\)') {
        return $Matches[1]
    }
    throw "Could not resolve LUMEN_BUILD_NUMBER from windows/src/shell/state.rs."
}

$ResolvedBuild = Resolve-BuildNumber

if (-not $SkipBuild) {
    $null = Get-Command cargo -ErrorAction Stop
    Write-Host "Building lumen-win release binary..."
    Invoke-ExternalCommand -Executable "cargo" -Arguments @(
        "build",
        "--manifest-path", $CargoToml,
        "--locked",
        "--release"
    )
    Write-Host "Building lumen CLI release binary..."
    Invoke-ExternalCommand -Executable "cargo" -Arguments @(
        "build",
        "--manifest-path", $RootCargoToml,
        "--bin", "lumen",
        "--locked",
        "--release"
    )
}

if (-not (Test-Path -LiteralPath $SourceExe -PathType Leaf)) {
    throw "Expected release executable not found at '$SourceExe'."
}
if (-not (Test-Path -LiteralPath $CliExe -PathType Leaf)) {
    throw "Expected CLI release executable not found at '$CliExe'."
}

$IsccPath = $null
if (-not $SkipInstaller) {
    $IsccPath = Find-IsccExecutable
    if ([string]::IsNullOrWhiteSpace($IsccPath)) {
        [Console]::Error.WriteLine("ERROR: Inno Setup 6 compiler (ISCC.exe) was not found.")
        [Console]::Error.WriteLine("Install Inno Setup 6 via Winget and re-run:")
        [Console]::Error.WriteLine("  winget install JRSoftware.InnoSetup")
        [Console]::Error.WriteLine("Or pass -SkipInstaller to build only the portable archive and checksums.")
        exit 1
    }
    if (-not (Test-Path -LiteralPath $InstallerScript -PathType Leaf)) {
        throw "Inno Setup script not found at '$InstallerScript'."
    }
}

$null = New-Item -ItemType Directory -Force -Path $DistDir

$ShaSumsPath = Join-Path $DistDir "SHA256SUMS.txt"
if (Test-Path -LiteralPath $ShaSumsPath -PathType Leaf) {
    Remove-Item -LiteralPath $ShaSumsPath -Force
}

$PortableZipName = "Lumen-$Version-win64-portable.zip"
$PortableZipPath = Join-Path $DistDir $PortableZipName
if (Test-Path -LiteralPath $PortableZipPath -PathType Leaf) {
    Remove-Item -LiteralPath $PortableZipPath -Force
}

if (-not (Test-Path -LiteralPath $GemmaAssetsManifest -PathType Leaf)) {
    throw "Required Gemma asset manifest not found at '$GemmaAssetsManifest'."
}
if (-not (Test-Path -LiteralPath $LicenseFile -PathType Leaf)) {
    throw "Required license file not found at '$LicenseFile'."
}
if (-not (Test-Path -LiteralPath $ThirdPartyFile -PathType Leaf)) {
    throw "Required third-party notices file not found at '$ThirdPartyFile'."
}

Write-Host "Creating portable archive '$PortableZipPath'..."
$PortableStageDir = Join-Path ([System.IO.Path]::GetTempPath()) ("lumen-portable-stage-" + [Guid]::NewGuid().ToString("N"))
$null = New-Item -ItemType Directory -Force -Path $PortableStageDir
try {
    $StagedExePath = Join-Path $PortableStageDir "lumen-win.exe"
    $StagedCliExePath = Join-Path $PortableStageDir "lumen.exe"
    $StagedGemmaPath = Join-Path $PortableStageDir "gemma-assets.json"
    $StagedLicensePath = Join-Path $PortableStageDir "LICENSE"
    $StagedThirdPartyPath = Join-Path $PortableStageDir "THIRD_PARTY.md"
    $StagedPortableFlagPath = Join-Path $PortableStageDir "portable.flag"

    Copy-Item -LiteralPath $SourceExe -Destination $StagedExePath -Force
    Copy-Item -LiteralPath $CliExe -Destination $StagedCliExePath -Force
    Copy-Item -LiteralPath $GemmaAssetsManifest -Destination $StagedGemmaPath -Force
    Copy-Item -LiteralPath $LicenseFile -Destination $StagedLicensePath -Force
    Copy-Item -LiteralPath $ThirdPartyFile -Destination $StagedThirdPartyPath -Force
    Write-Utf8NoBom -Path $StagedPortableFlagPath -Content "# Keep this file next to lumen-win.exe to enable portable mode (stores data in .\data).`n"

    Compress-Archive -LiteralPath @(
        $StagedExePath,
        $StagedCliExePath,
        $StagedGemmaPath,
        $StagedLicensePath,
        $StagedThirdPartyPath,
        $StagedPortableFlagPath
    ) -DestinationPath $PortableZipPath -Force
}
finally {
    if (Test-Path -LiteralPath $PortableStageDir -PathType Container) {
        Remove-Item -LiteralPath $PortableStageDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
if (-not (Test-Path -LiteralPath $PortableZipPath -PathType Leaf)) {
    throw "Failed to create portable archive at '$PortableZipPath'."
}

$SetupExeName = "Lumen-$Version-win64-setup.exe"
$SetupExePath = Join-Path $DistDir $SetupExeName
$InstallerBuilt = $false

if (-not $SkipInstaller) {
    if (Test-Path -LiteralPath $SetupExePath -PathType Leaf) {
        Remove-Item -LiteralPath $SetupExePath -Force
    }
    Write-Host "Compiling Inno Setup installer via '$IsccPath'..."
    Invoke-ExternalCommand -Executable $IsccPath -Arguments @(
        "/DMyAppVersion=$Version",
        "/DMySourceExe=$SourceExe",
        "/DMyCliExe=$CliExe",
        "/DMyOutputDir=$DistDir",
        $InstallerScript
    )
    if (-not (Test-Path -LiteralPath $SetupExePath -PathType Leaf)) {
        throw "ISCC completed without producing '$SetupExePath'."
    }
    $InstallerBuilt = $true
}

$PrimaryArtifactPath = if ($InstallerBuilt) { $SetupExePath } else { $PortableZipPath }
if (-not $InstallerBuilt) {
    Write-Warning "Installer .exe build skipped (-SkipInstaller); lumen-update-windows.json will reference '$PortableZipName'."
}

$PrimaryItem = Get-Item -LiteralPath $PrimaryArtifactPath
$PrimaryShaLower = (Get-FileHash -LiteralPath $PrimaryArtifactPath -Algorithm SHA256).Hash.ToLowerInvariant()
$PortableItem = Get-Item -LiteralPath $PortableZipPath
$PortableShaLower = (Get-FileHash -LiteralPath $PortableZipPath -Algorithm SHA256).Hash.ToLowerInvariant()

function Test-AuthenticodeArtifact {
    param(
        [Parameter(Mandatory = $true)][string]$ArtifactPath,
        [Parameter(Mandatory = $true)][bool]$Required
    )
    $sig = Get-AuthenticodeSignature -LiteralPath $ArtifactPath
    $status = $sig.Status.ToString()
    if ($status -eq "Valid") {
        $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { "unknown" }
        Write-Host "Authenticode VALID: '$ArtifactPath' ($subject)"
        return "signed_valid"
    }
    if ($status -eq "NotSigned") {
        if ($Required) {
            throw "Authenticode signature required but '$ArtifactPath' is unsigned (NotSigned)."
        }
        Write-Warning "Authenticode DEV_UNSIGNED: '$ArtifactPath' is not signed (no formal certificate configured)."
        return "dev_unsigned"
    }
    throw "Authenticode INVALID ($status) for '$ArtifactPath': $($sig.StatusMessage)"
}

$null = Test-AuthenticodeArtifact -ArtifactPath $SourceExe -Required ([bool]$RequireAuthenticode)
$null = Test-AuthenticodeArtifact -ArtifactPath $CliExe -Required ([bool]$RequireAuthenticode)
if ($InstallerBuilt) {
    $null = Test-AuthenticodeArtifact -ArtifactPath $SetupExePath -Required ([bool]$RequireAuthenticode)
}

$UpdateManifestPath = Join-Path $DistDir "lumen-update-windows.json"
$UpdateManifest = [ordered]@{
    version  = $Version
    build    = $ResolvedBuild
    url      = "https://github.com/Surfire/Lumen/releases/download/v$Version/$($PrimaryItem.Name)"
    sha256   = $PrimaryShaLower
    size     = [int64]$PrimaryItem.Length
    notes    = "Lumen $Version for Windows"
    portable = [ordered]@{
        url    = "https://github.com/Surfire/Lumen/releases/download/v$Version/$($PortableItem.Name)"
        sha256 = $PortableShaLower
        size   = [int64]$PortableItem.Length
    }
}
$UpdateJson = ($UpdateManifest | ConvertTo-Json -Depth 4) -replace "`r`n", "`n"
Write-Utf8NoBom -Path $UpdateManifestPath -Content ($UpdateJson.TrimEnd() + "`n")
Write-Host "Wrote update feed manifest '$UpdateManifestPath'."

$DistFiles = @(
    Get-ChildItem -LiteralPath $DistDir -File |
        Where-Object { $_.Name -ne "SHA256SUMS.txt" } |
        Sort-Object Name
)

$SumLines = @(
    foreach ($file in $DistFiles) {
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $($file.Name)"
    }
)
Write-Utf8NoBom -Path $ShaSumsPath -Content (($SumLines -join "`n") + "`n")
Write-Host "Wrote checksums file '$ShaSumsPath'."

if ($UpdateWingetSha) {
    if ([string]::IsNullOrWhiteSpace($WingetInstallerManifest)) {
        throw "WinGet manifest updates require an explicit -WingetInstallerManifest path for a verified unique PackageIdentifier (Lumen.Lumen is already occupied in microsoft/winget-pkgs)."
    }
    if ($WingetInstallerManifest -match '(?i)Lumen\.Lumen') {
        throw "Refusing to update occupied WinGet PackageIdentifier 'Lumen.Lumen': '$WingetInstallerManifest'."
    }
    if (-not $InstallerBuilt) {
        Write-Warning "Skipping Winget InstallerSha256 update because installer .exe was not built (-SkipInstaller)."
    }
    else {
        if (-not (Test-Path -LiteralPath $WingetInstallerManifest -PathType Leaf)) {
            throw "Winget installer manifest not found at '$WingetInstallerManifest'."
        }
        $SetupShaUpper = $PrimaryShaLower.ToUpperInvariant()
        $ManifestRaw = [System.IO.File]::ReadAllText($WingetInstallerManifest, $Utf8NoBom)
        $Pattern = '(?m)^(\s*InstallerSha256:\s*)[0-9A-Fa-f]{64}(\s*)$'
        if ($ManifestRaw -notmatch $Pattern) {
            throw "Could not find an InstallerSha256 64-hex line in '$WingetInstallerManifest'."
        }
        $UpdatedManifest = [System.Text.RegularExpressions.Regex]::Replace(
            $ManifestRaw,
            $Pattern,
            ('${1}' + $SetupShaUpper + '${2}')
        )
        Write-Utf8NoBom -Path $WingetInstallerManifest -Content $UpdatedManifest
        Write-Host "Updated InstallerSha256 in '$WingetInstallerManifest' to $SetupShaUpper."
    }
}

Write-Host "Windows packaging complete. Output directory: $DistDir"
