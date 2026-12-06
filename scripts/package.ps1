param([string]$FfmpegDirectory = 'C:\ffmpeg\bin', [string]$BundleName = 'Noclip')
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$bundleDirectory = Join-Path (Join-Path $projectDirectory 'dist') $BundleName
$releaseExecutable = Join-Path $projectDirectory 'target\release\noclip.exe'
if (-not (Test-Path -LiteralPath $releaseExecutable)) { throw 'Build first with cargo build --release.' }
New-Item -ItemType Directory -Force -Path $bundleDirectory | Out-Null
Copy-Item -LiteralPath $releaseExecutable -Destination (Join-Path $bundleDirectory 'Noclip.exe')
foreach ($tool in @('ffmpeg.exe', 'ffprobe.exe')) {
    Copy-Item -LiteralPath (Join-Path $FfmpegDirectory $tool) -Destination (Join-Path $bundleDirectory $tool)
}
$runtimeFiles = Get-ChildItem 'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT\vcruntime140*.dll' -ErrorAction SilentlyContinue
if ($runtimeFiles) {
    foreach ($runtimeFile in $runtimeFiles) { Copy-Item -LiteralPath $runtimeFile.FullName -Destination $bundleDirectory }
} else {
    Write-Warning 'Install the Microsoft Visual C++ 2015-2022 x64 Redistributable on target PCs if VCRUNTIME140.dll is unavailable.'
}
foreach ($notice in @('README.md', 'LICENSE', 'THIRD_PARTY.md', 'Cargo.lock')) {
    Copy-Item -LiteralPath (Join-Path $projectDirectory $notice) -Destination $bundleDirectory
}
Copy-Item -LiteralPath (Join-Path $projectDirectory 'CHANGELOG.md') -Destination $bundleDirectory
$bundleDocs = Join-Path $bundleDirectory 'docs'
New-Item -ItemType Directory -Force -Path (Join-Path $bundleDocs 'images') | Out-Null
Copy-Item -LiteralPath (Join-Path $projectDirectory 'docs\USER_GUIDE.md') -Destination $bundleDocs
foreach ($screenshot in @('recorder.png', 'sharing.png', 'editor.png')) {
    Copy-Item -LiteralPath (Join-Path $projectDirectory "docs\images\$screenshot") -Destination (Join-Path $bundleDocs 'images')
}
Copy-Item -LiteralPath (Join-Path $projectDirectory 'assets\Silkscreen-OFL.txt') -Destination $bundleDirectory
Copy-Item -LiteralPath (Join-Path $projectDirectory 'assets\yuvutils-LICENSE.md') -Destination $bundleDirectory
& (Join-Path $FfmpegDirectory 'ffmpeg.exe') -version | Out-File -LiteralPath (Join-Path $bundleDirectory 'ffmpeg-build.txt') -Encoding utf8
Invoke-WebRequest 'https://raw.githubusercontent.com/FFmpeg/FFmpeg/76b2bb96b4/COPYING.GPLv3' -OutFile (Join-Path $bundleDirectory 'COPYING.GPLv3')
$archivePath = Join-Path $projectDirectory 'dist\Noclip-Windows-x64.zip'
Compress-Archive -LiteralPath $bundleDirectory -DestinationPath $archivePath -Force
Write-Output "Portable app: $bundleDirectory"
Write-Output "Shareable ZIP: $archivePath"
