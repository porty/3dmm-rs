# Download the GeneralUser GS SoundFont (v2.0.3, 31 MB) for the MIDI music, opt-in.
# The PowerShell twin of get-soundfont.sh (same pinned URL and SHA-256).
#
# GeneralUser GS is (c) S. Christian Collins; its license (v2.0) allows use in software
# projects and redistribution: https://www.schristiancollins.com/generaluser
# It is fetched from the author's GitHub repository at a pinned commit and checked
# against a pinned SHA-256. Nothing in 3dmm-rs downloads anything by itself.
#
# Usage: powershell -ExecutionPolicy Bypass -File scripts\get-soundfont.ps1 [DIR]
#   DIR defaults to %APPDATA%\3dmm-rs on Windows (~/.local/share/soundfonts elsewhere),
#   which is one of the places searched for SoundFonts. Use the "soundfonts" folder next
#   to the executables for a portable copy, or set MM_SOUNDFONT.
param([string]$Dir)

$ErrorActionPreference = 'Stop'

$Url = 'https://raw.githubusercontent.com/mrbumpy409/GeneralUser-GS/97049183643d5fc5a9322a69c5b09efb667c6c3a/GeneralUser-GS.sf2'
$Sha256 = '9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe'
$Name = 'GeneralUser-GS.sf2'

if (-not $Dir) {
    if ($env:APPDATA) {
        $Dir = Join-Path $env:APPDATA '3dmm-rs'
    } else {
        $Dir = Join-Path $HOME '.local/share/soundfonts'
    }
}
New-Item -ItemType Directory -Force -Path $Dir | Out-Null
$Out = Join-Path $Dir $Name
$Tmp = "$Out.part"

function Get-Sha256([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

if ((Test-Path -LiteralPath $Out) -and ((Get-Sha256 $Out) -eq $Sha256)) {
    Write-Output "$Out is already there"
    exit 0
}

Write-Output "Downloading GeneralUser GS v2.0.3 to $Out"
# Windows PowerShell 5.1 may default to TLS 1.0; GitHub needs 1.2.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$ProgressPreference = 'SilentlyContinue' # much faster Invoke-WebRequest on 5.1
try {
    Invoke-WebRequest -Uri $Url -OutFile $Tmp -UseBasicParsing
} catch {
    Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath $Tmp
    throw
}

$Got = Get-Sha256 $Tmp
if ($Got -ne $Sha256) {
    Remove-Item -Force -LiteralPath $Tmp
    Write-Error "checksum mismatch: got $Got, expected $Sha256"
    exit 1
}
Move-Item -Force -LiteralPath $Tmp -Destination $Out
Write-Output "Done. It is found automatically there, or set MM_SOUNDFONT=$Out"
