# Builds target\release\whatsapp.exe.
# Needs Rust (https://rustup.rs) and the MSVC C++ build tools.
# Picks a Visual Studio install that actually has the x64 desktop libraries, which
# avoids "LNK1104: cannot open file 'msvcrt.lib'" when another install lacks them.
param([string]$Command = "build", [switch]$Debug)
$cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
if (-not (Test-Path $cargo)) { $cargo = "cargo" }
$profile = if ($Debug -or $Command -eq "test") { "" } else { "--release" }

$vcvars = $null
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere) {
    foreach ($p in & $vswhere -all -products * -property installationPath) {
        $msvc = Get-ChildItem "$p\VC\Tools\MSVC" -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending | Select-Object -First 1
        if ($msvc -and (Test-Path "$($msvc.FullName)\lib\x64\msvcrt.lib")) {
            $vcvars = "$p\VC\Auxiliary\Build\vcvars64.bat"; break
        }
    }
}
Push-Location $PSScriptRoot
try {
    # whatsapp-rust with a small addition (patches\whatsapp-rust-pdo.rs): Cargo.toml's
    # [patch.crates-io] points at vendor\, which is made here from the published crate.
    $wr = "whatsapp-rust-0.8.0"
    $patch = Join-Path $PSScriptRoot "patches\whatsapp-rust-pdo.rs"
    $dir = Join-Path $PSScriptRoot "vendor\$wr"
    $stamp = Join-Path $dir ".whatsapp-rs-patch"
    $want = (Get-FileHash $patch -Algorithm SHA256).Hash
    if (-not ((Test-Path $stamp) -and (Get-Content $stamp -Raw).Trim() -eq $want)) {
        $crate = Join-Path $env:TEMP "$wr.crate"
        $sha = "204a05d308aa7fc32e53ae4f0ffddce5e4c0722d6676eeb76375b066842e1dd6"
        if (-not ((Test-Path $crate) -and (Get-FileHash $crate -Algorithm SHA256).Hash -eq $sha)) {
            Invoke-WebRequest "https://static.crates.io/crates/whatsapp-rust/$wr.crate" -OutFile $crate -UseBasicParsing
            if ((Get-FileHash $crate -Algorithm SHA256).Hash -ne $sha) { throw "$wr.crate doesn't match its checksum" }
        }
        if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
        New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot "vendor") | Out-Null
        tar -xzf $crate -C (Join-Path $PSScriptRoot "vendor")
        $pdo = Join-Path $dir "src\pdo.rs"
        $src = [IO.File]::ReadAllText($pdo)
        [IO.File]::WriteAllText($pdo, $src + [IO.File]::ReadAllText($patch), (New-Object Text.UTF8Encoding $false))
        Set-Content $stamp $want
    }

    if ($vcvars) { cmd /c "`"$vcvars`" >nul && `"$cargo`" $Command $profile" }
    else { & $cargo $Command $profile }
} finally { Pop-Location }
