param(
    [ValidateSet("quick", "full")]
    [string]$Mode = "full",
    [switch]$IncludeLinux,
    [switch]$KeepArtifacts,
    [switch]$RequireAdminSmoke,
    [string]$TargetDir = "target-win"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $RepoRoot

$ArtifactsDir = Join-Path $RepoRoot "artifacts\local"
$LocalTargetPath = [IO.Path]::GetFullPath((Join-Path $RepoRoot $TargetDir))
$RepoPrefix = [IO.Path]::GetFullPath($RepoRoot).TrimEnd('\') + '\'
if (-not $LocalTargetPath.StartsWith($RepoPrefix, [StringComparison]::OrdinalIgnoreCase)) {
    throw "TargetDir must resolve inside the repository"
}
$TargetWasPresent = Test-Path -LiteralPath $LocalTargetPath
$MsiPath = Join-Path $ArtifactsDir "Smriti-Setup-x64.msi"
$ZipPath = Join-Path $ArtifactsDir "smriti-x86_64-pc-windows-msvc.zip"
$AssetPackPath = Join-Path $ArtifactsDir "Smriti-Assets.zip"
$BuiltExeName = "smriti-tauri.exe"

$results = [System.Collections.Generic.List[object]]::new()
$installedMsi = $false

function Add-Result([string]$Name, [string]$Status, [string]$Info = "") {
    $results.Add([PSCustomObject]@{
        Step = $Name
        Status = $Status
        Info = $Info
    }) | Out-Null
}

function Is-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($id)
    return $principal.IsInRole([Security.Principal.WindowsBuiltinRole]::Administrator)
}

function Require-Command([string]$Name) {
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "Required command not found: $Name"
    }
}

function Invoke-Step([string]$Name, [scriptblock]$Body) {
    try {
        & $Body
        Add-Result $Name "PASS"
    } catch {
        Add-Result $Name "FAIL" $_.Exception.Message
        throw
    }
}

function Remove-PathSafe([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        $item = Get-Item -LiteralPath $Path
        if (-not $item.FullName.StartsWith($RepoPrefix, [StringComparison]::OrdinalIgnoreCase) -or
            ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing to remove directory: $Path"
        }
        Remove-Item -LiteralPath $item.FullName -Recurse -Force
    }
}

function Build-AssetPack([string]$OutputZip) {
    function Resolve-GeonamesDb {
        $repoDb = Join-Path $RepoRoot "data\geonames.db"
        $managedDb = Join-Path ([Environment]::GetFolderPath("ApplicationData")) "smriti\assets\data\geonames.db"
        foreach ($candidate in @($repoDb, $managedDb)) {
            if ((Test-Path $candidate) -and (Get-Item $candidate).Length -gt 1MB) {
                return $candidate
            }
        }
        return $null
    }

    if (-not (Test-Path "libs\onnxruntime\onnxruntime.dll") -or
        -not (Test-Path "models\scrfd_10g_bnkps.onnx") -or
        -not (Test-Path "models\adaface_ir101_webface12m.onnx") -or
        -not (Resolve-GeonamesDb)) {
        & powershell -ExecutionPolicy Bypass -File "scripts\setup_assets.ps1" | Out-Null
        if ($LASTEXITCODE -ne 0) {
            throw "setup_assets.ps1 failed with exit code $LASTEXITCODE"
        }
    }

    $geonamesDb = Resolve-GeonamesDb
    if (-not $geonamesDb) {
        throw "GeoNames database missing after asset setup"
    }

    $tempPack = Join-Path $ArtifactsDir "assets-pack-staging"
    Remove-PathSafe $tempPack
    New-Item -ItemType Directory -Path "$tempPack\libs\onnxruntime" -Force | Out-Null
    New-Item -ItemType Directory -Path "$tempPack\models" -Force | Out-Null
    New-Item -ItemType Directory -Path "$tempPack\data" -Force | Out-Null

    Copy-Item "libs\onnxruntime\onnxruntime.dll" "$tempPack\libs\onnxruntime\onnxruntime.dll" -Force
    Copy-Item "models\scrfd_10g_bnkps.onnx" "$tempPack\models\scrfd_10g_bnkps.onnx" -Force
    Copy-Item "models\adaface_ir101_webface12m.onnx" "$tempPack\models\adaface_ir101_webface12m.onnx" -Force
    Copy-Item $geonamesDb "$tempPack\data\geonames.db" -Force

    if (Test-Path $OutputZip) {
        Remove-Item $OutputZip -Force
    }
    Compress-Archive -Path "$tempPack\*" -DestinationPath $OutputZip -Force
    Remove-PathSafe $tempPack
}

try {
    Write-Host "Smriti local release verification"
    Write-Host "===================================="

    Invoke-Step "validate-toolchain" {
        Require-Command cargo
        Require-Command rustc
        $rustc = (& rustc -Vv) -join "`n"
        if ($rustc -notmatch "host:\s+x86_64-pc-windows-msvc") {
            throw "rustc host is not x86_64-pc-windows-msvc"
        }
    }

    Invoke-Step "prepare-artifacts-dir" {
        Remove-PathSafe $ArtifactsDir
        New-Item -ItemType Directory -Path $ArtifactsDir -Force | Out-Null
    }

    Invoke-Step "build-windows-release" {
        if (-not $env:VCPKG_ROOT) {
            throw 'Set VCPKG_ROOT and install libheif[core]:x64-windows-static-md before building.'
        }
        & npm ci --prefix src-ui
        if ($LASTEXITCODE -ne 0) { throw "npm ci failed" }
        & npm run build --prefix src-ui
        if ($LASTEXITCODE -ne 0) { throw "Frontend build failed" }
        $previousTarget = $env:CARGO_TARGET_DIR
        $previousTriplet = $env:VCPKGRS_TRIPLET
        $env:CARGO_TARGET_DIR = $LocalTargetPath
        $env:VCPKGRS_TRIPLET = "x64-windows-static-md"
        Push-Location src-tauri
        try {
            & cargo tauri build --ci --config tauri.release.conf.json --target x86_64-pc-windows-msvc --features heic --bundles msi
            if ($LASTEXITCODE -ne 0) { throw "Tauri Windows build failed" }
        } finally {
            Pop-Location
            $env:CARGO_TARGET_DIR = $previousTarget
            $env:VCPKGRS_TRIPLET = $previousTriplet
        }
        $release = Join-Path $RepoRoot "$TargetDir\x86_64-pc-windows-msvc\release"
        if (-not (Test-Path (Join-Path $release $BuiltExeName))) { throw "Release executable missing" }
        $manifest = Get-Content -Raw (Join-Path $RepoRoot 'src-tauri\tauri.conf.json') | ConvertFrom-Json
        $msi = Join-Path $release "bundle\msi\Smriti_$($manifest.version)_x64_en-US.msi"
        if (-not (Test-Path -LiteralPath $msi)) { throw "MSI output missing: $msi" }
        Copy-Item -LiteralPath $msi -Destination $MsiPath
    }

    Invoke-Step "lint-clippy-gate" {
        & cargo clippy --all-targets
        if ($LASTEXITCODE -ne 0) {
            throw "cargo clippy failed"
        }
    }

    Invoke-Step "build-portable-zip" {
        $stage = Join-Path $ArtifactsDir "zip-stage\smriti"
        Remove-PathSafe (Join-Path $ArtifactsDir "zip-stage")
        New-Item -ItemType Directory -Path $stage -Force | Out-Null
        Copy-Item "$TargetDir\x86_64-pc-windows-msvc\release\$BuiltExeName" "$stage\smriti.exe" -Force
        Copy-Item "README.md" "$stage\README.md" -Force
        Copy-Item "LICENSE" "$stage\LICENSE" -Force
        if (Test-Path $ZipPath) {
            Remove-Item $ZipPath -Force
        }
        Compress-Archive -Path "$($ArtifactsDir)\zip-stage\smriti" -DestinationPath $ZipPath -Force
        Remove-PathSafe (Join-Path $ArtifactsDir "zip-stage")
        if (-not (Test-Path $ZipPath)) {
            throw "ZIP output missing: $ZipPath"
        }
    }

    Invoke-Step "build-asset-pack" {
        Build-AssetPack $AssetPackPath
        if (-not (Test-Path $AssetPackPath)) {
            throw "Asset pack output missing: $AssetPackPath"
        }
    }

    if ($Mode -eq "full") {
        $isAdmin = Is-Admin
        if ($RequireAdminSmoke -and -not $isAdmin) {
            throw "Full MSI smoke test requires Administrator PowerShell session"
        }

        if (-not $isAdmin) {
            Add-Result "smoke-msi-install" "SKIP" "Run as Administrator for install/uninstall smoke test"
        } else {
            Invoke-Step "smoke-msi-install" {
                $p = Start-Process msiexec.exe -ArgumentList "/i `"$MsiPath`" /qn /norestart" -PassThru -Wait
                if ($p.ExitCode -ne 0) {
                    throw "MSI install failed with exit code $($p.ExitCode)"
                }
                $installedMsi = $true

                $installedExe = Join-Path $env:ProgramFiles "Smriti\smriti.exe"
                if (-not (Test-Path $installedExe)) {
                    throw "Installed exe missing: $installedExe"
                }

                $proc = Start-Process -FilePath $installedExe -PassThru
                Start-Sleep -Seconds 8
                if ($proc.HasExited -and $proc.ExitCode -ne 0) {
                    throw "Installed app exited unexpectedly with code $($proc.ExitCode)"
                }
                if (-not $proc.HasExited) {
                    Stop-Process -Id $proc.Id -Force
                }
            }
        }
    }

    if ($IncludeLinux) {
        Invoke-Step "linux-verifier" {
            & wsl bash ./scripts/verify_installers_local.sh
            if ($LASTEXITCODE -ne 0) {
                throw "Linux verifier failed"
            }
        }
    }
} catch {
    # Exception already recorded by Invoke-Step
} finally {
    if ($installedMsi) {
        $p = Start-Process msiexec.exe -ArgumentList "/x `"$MsiPath`" /qn /norestart" -PassThru -Wait
        if ($p.ExitCode -eq 0) {
            Add-Result "smoke-msi-uninstall" "PASS"
        } else {
            Add-Result "smoke-msi-uninstall" "FAIL" "Exit code $($p.ExitCode)"
        }
    }

    if (-not $KeepArtifacts -and -not $TargetWasPresent) {
        Remove-PathSafe $LocalTargetPath
    }

    "" | Write-Host
    $results | Format-Table -AutoSize

    $reportPath = Join-Path $ArtifactsDir "local-release-report.txt"
    New-Item -ItemType Directory -Path (Split-Path $reportPath -Parent) -Force | Out-Null
    $results | Out-String | Set-Content -Path $reportPath -Encoding UTF8
    Write-Host "Report: $reportPath"

    if ($results.Status -contains "FAIL") {
        Write-Host "Overall: FAIL"
        exit 1
    }

    Write-Host "Overall: PASS"
}
