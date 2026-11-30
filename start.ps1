$ErrorActionPreference = 'Stop'
$appDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $appDir

function Find-Node {
  $candidates = @()
  if ($env:INVOICE_NODE) { $candidates += $env:INVOICE_NODE }
  $command = Get-Command node -ErrorAction SilentlyContinue
  if ($command) { $candidates += $command.Source }
  if ($env:ProgramFiles) { $candidates += (Join-Path $env:ProgramFiles 'nodejs\node.exe') }
  if (${env:ProgramFiles(x86)}) { $candidates += (Join-Path ${env:ProgramFiles(x86)} 'nodejs\node.exe') }
  if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\nodejs\node.exe') }
  if ($env:APPDATA) {
    $nvmHome = Join-Path $env:APPDATA 'nvm'
    if (Test-Path $nvmHome) {
      Get-ChildItem $nvmHome -Directory -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending |
        ForEach-Object { $candidates += (Join-Path $_.FullName 'node.exe') }
    }
  }
  # DeepSeek Harness 自带的 Node 运行时（本机未单独安装 Node 时使用）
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

$node = Find-Node
if (-not $node) {
  Write-Host '未找到 Node.js。' -ForegroundColor Red
  Write-Host '请安装 Node.js 22.13 或更高版本（https://nodejs.org），或设置 INVOICE_NODE 指向 node.exe。'
  Read-Host '按回车退出'
  exit 1
}

$versionText = & $node --version 2>$null
$major = 0
$minor = 0
if ($versionText -match '^v(\d+)\.(\d+)') {
  $major = [int]$Matches[1]
  $minor = [int]$Matches[2]
}
if ($major -lt 22 -or ($major -eq 22 -and $minor -lt 13)) {
  Write-Host "Node.js 版本过低（$versionText），需要 22.13 或更高版本。" -ForegroundColor Red
  Write-Host "当前使用的 Node：$node"
  Read-Host '按回车退出'
  exit 1
}

Write-Host "使用 Node：$node"
Write-Host ''

& $node --disable-warning=ExperimentalWarning server.mjs
$exitCode = $LASTEXITCODE
if ($exitCode -ne 0 -and $exitCode -ne -1073741510) {
  Read-Host '程序已退出，按回车关闭窗口'
}
exit $exitCode
