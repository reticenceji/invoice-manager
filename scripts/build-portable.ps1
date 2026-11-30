param(
  [switch]$KeepWork
)

$ErrorActionPreference = 'Stop'
$appDir = Split-Path -Parent $PSScriptRoot
Set-Location $appDir

function Find-Node {
  $candidates = @()
  if ($env:INVOICE_NODE) { $candidates += $env:INVOICE_NODE }
  $command = Get-Command node -ErrorAction SilentlyContinue
  if ($command) { $candidates += $command.Source }
  if ($env:ProgramFiles) { $candidates += (Join-Path $env:ProgramFiles 'nodejs\node.exe') }
  if (${env:ProgramFiles(x86)}) { $candidates += (Join-Path ${env:ProgramFiles(x86)} 'nodejs\node.exe') }
  if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\nodejs\node.exe') }
  $runtimeRoot = Join-Path $env:USERPROFILE '.dsh\dsh-runtimes'
  if (Test-Path $runtimeRoot) {
    Get-ChildItem $runtimeRoot -Directory -ErrorAction SilentlyContinue |
      Sort-Object Name -Descending |
      ForEach-Object { $candidates += (Join-Path $_.FullName 'dependencies\node\bin\node.exe') }
  }
  foreach ($candidate in $candidates) {
    if ($candidate -and (Test-Path $candidate)) { return $candidate }
  }
  return $null
}

function Copy-AppFile($relativePath) {
  $source = Join-Path $appDir $relativePath
  $target = Join-Path $appPayload $relativePath
  if (-not (Test-Path $source)) { throw "缺少文件：$relativePath" }
  New-Item -ItemType Directory -Force -Path (Split-Path $target -Parent) | Out-Null
  Copy-Item -Path $source -Destination $target -Recurse -Force
}

$node = Find-Node
if (-not $node) {
  throw '找不到 node.exe。请安装 Node.js 22.13+，或设置 INVOICE_NODE 指向 node.exe。'
}
$versionText = (& $node --version).Trim()
if ($versionText -notmatch '^v(\d+)\.(\d+)') { throw "无法识别 Node 版本：$versionText" }
$major = [int]$Matches[1]
$minor = [int]$Matches[2]
if ($major -lt 22 -or ($major -eq 22 -and $minor -lt 13)) {
  throw "Node.js 版本过低（$versionText），需要 22.13 或更高。"
}

$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $csc)) { throw "找不到 C# 编译器：$csc" }
$compressionDll = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\System.IO.Compression.dll'
if (-not (Test-Path $compressionDll)) { throw "找不到 System.IO.Compression.dll" }

$dist = Join-Path $appDir 'dist'
$payload = Join-Path $dist 'payload'
$appPayload = Join-Path $payload 'app'
$runtimePayload = Join-Path $payload 'runtime'
$zipPath = Join-Path $dist 'payload.zip'
$exePath = Join-Path $dist '发票报销管家-便携版.exe'
$launcherSource = Join-Path $PSScriptRoot 'portable-launcher.cs'

New-Item -ItemType Directory -Force -Path $dist | Out-Null
foreach ($path in @($payload, $zipPath, $exePath)) {
  if (Test-Path $path) { Remove-Item $path -Recurse -Force }
}
New-Item -ItemType Directory -Force -Path $appPayload, $runtimePayload | Out-Null

Write-Host "使用 Node：$node ($versionText)"
Copy-Item -Path $node -Destination (Join-Path $runtimePayload 'node.exe') -Force
$nodeRoot = Split-Path (Split-Path $node -Parent) -Parent
$nodeLicense = Join-Path $nodeRoot 'LICENSE'
if (Test-Path $nodeLicense) {
  Copy-Item -Path $nodeLicense -Destination (Join-Path $runtimePayload 'LICENSE') -Force
} else {
  Write-Warning '未找到 Node.js 的 LICENSE 文件，便携包将不包含它。'
}

$appFiles = @(
  'server.mjs',
  'src',
  'web',
  'README.md',
  'config.example.json',
  'THIRD_PARTY_NOTICES.md'
)
foreach ($file in $appFiles) { Copy-AppFile $file }

Add-Type -AssemblyName System.IO.Compression.FileSystem
Write-Host '正在压缩运行环境（约 90 MB，请稍候）...'
[System.IO.Compression.ZipFile]::CreateFromDirectory(
  $payload,
  $zipPath,
  [System.IO.Compression.CompressionLevel]::Optimal,
  $false
)
$zipSize = (Get-Item $zipPath).Length
Write-Host ("压缩完成：{0:N1} MB" -f ($zipSize / 1MB))

Write-Host '正在编译便携 EXE...'
$cscArgs = @(
  '/nologo',
  '/target:exe',
  '/optimize+',
  '/platform:anycpu',
  "/out:$exePath",
  "/resource:$zipPath,payload.zip",
  "/r:$compressionDll",
  $launcherSource
)
& $csc $cscArgs
if ($LASTEXITCODE -ne 0) { throw 'C# 编译失败' }

$usage = @'
发票报销管家 便携版
====================

1. 双击「发票报销管家-便携版.exe」。
2. 首次启动会解压内置的 Node.js 运行环境（约 90 MB），需要几秒钟；
   之后启动会直接复用，不再解压。
3. 浏览器会自动打开 http://127.0.0.1:8737。
4. 数据默认保存在 EXE 所在目录的 data\ 下；也可以在前端「设置 → 数据保存位置」
   改到 OneDrive 等目录。config.json 也在 EXE 所在目录。
5. 停止程序：关闭弹出的控制台窗口，或在窗口里按 Ctrl+C。
6. 若 EXE 所在目录不可写，程序会自动改用
   %LOCALAPPDATA%\InvoiceManager\home 保存配置和数据。
7. 这是未签名的自解压程序，Windows SmartScreen 可能提示，请选择「仍要运行」。

注意：解压出来的运行环境位于 %LOCALAPPDATA%\InvoiceManager\app-<hash>，
删除该目录不会影响数据；下次启动会重新解压。
'@
$usagePath = Join-Path $dist '便携版说明.txt'
[System.IO.File]::WriteAllText($usagePath, $usage, (New-Object System.Text.UTF8Encoding($true)))

if (-not $KeepWork) {
  Remove-Item $payload -Recurse -Force
  Remove-Item $zipPath -Force
}

$exeSize = (Get-Item $exePath).Length
Write-Host ''
Write-Host ("便携版已生成：{0}" -f $exePath)
Write-Host ("文件大小：{0:N1} MB" -f ($exeSize / 1MB))
Write-Host ("使用说明：{0}" -f $usagePath)
