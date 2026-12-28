# Mangosteen 一键安装脚本 —— Windows PowerShell
#
# 用法（推荐：实测可直接执行的 CDN 源，@main 有缓存滞后故绑定 tag）：
#   irm https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@v0.2.0/install.ps1 | iex
# 备用（实时跟随 main）：
#   irm https://gh-proxy.com/https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.ps1 | iex
#
# 可选环境变量：
#   $env:MANGOSTEEN_VERSION      指定 Release 版本（默认 latest）
#   $env:MANGOSTEEN_INSTALL_DIR  指定安装目录（默认 $env:LOCALAPPDATA\Mangosteen\bin）
#   $env:MANGOSTEEN_NO_INIT      设为 1 跳过 config init
#   $env:MANGOSTEEN_NO_UI        设为 1 跳过安装后自动重启刷新 UI 网关
#   $env:MANGOSTEEN_NO_DOCTOR    设为 1 跳过 doctor 自检
#   $env:MANGOSTEEN_RELEASE_BASE 指定 Release 下载镜像（默认自动探测官方源与 gh-proxy 回退）

$ErrorActionPreference = 'Stop'
$Repo = 'zhuzhichaoTM/mangosteen'
$ReleaseBases = if ($env:MANGOSTEEN_RELEASE_BASE) {
  @($env:MANGOSTEEN_RELEASE_BASE)
} else {
  @("https://github.com/$Repo/releases/download", "https://gh-proxy.com/https://github.com/$Repo/releases/download")
}
$FallbackTag = 'v0.2.0'

function Info($msg)  { Write-Host "-> $msg" -ForegroundColor Cyan }
function Ok($msg)    { Write-Host "OK $msg" -ForegroundColor Green }
function Warn($msg)  { Write-Host "!! $msg" -ForegroundColor Yellow }
function Fail($msg)  { Write-Host "XX $msg" -ForegroundColor Red; exit 1 }

Write-Host '=========================================='
Write-Host '  Mangosteen 一键安装 (Windows)'
Write-Host '=========================================='

# 1. 探测架构
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
switch ($arch) {
  'X64'   { $ArchName = 'x86_64' }
  'Arm64' { Fail 'Windows ARM64 暂未提供发布包，请使用 x86_64 版本' }
  default { Fail "不支持的 CPU 架构：$arch" }
}
$Asset = "mangosteen-windows-$ArchName.zip"

# 2. 解析版本
$Version = if ($env:MANGOSTEEN_VERSION) { $env:MANGOSTEEN_VERSION } else { 'latest' }
if ($Version -eq 'latest') {
  try {
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -UseBasicParsing -TimeoutSec 20
    $Tag = $release.tag_name
  } catch {
    Warn "无法获取最新版本（可能限流或网络受限），使用内置版本 $FallbackTag"
    $Tag = $FallbackTag
  }
  if (-not $Tag) { $Tag = $FallbackTag }
} else {
  $Tag = if ($Version.StartsWith('v')) { $Version } else { "v$Version" }
}
Info "目标平台：windows / $ArchName · 版本：$Tag"

# 3. 下载、校验、解压
$InstallDir = if ($env:MANGOSTEEN_INSTALL_DIR) { $env:MANGOSTEEN_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Mangosteen\bin' }
$Tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("mangosteen-install-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $Tmp | Out-Null
$Archive = Join-Path $Tmp $Asset
$SumFile = Join-Path $Tmp "$Asset.sha256"
$Downloaded = $false

try {
  Info "下载 $Tag / $Asset ..."
  foreach ($Base in $ReleaseBases) {
    $Url = "$Base/$Tag/$Asset"
    try {
      $Head = Invoke-WebRequest -Uri $Url -Method Head -UseBasicParsing -TimeoutSec 20
      if ([int]$Head.StatusCode -ne 200) { continue }
    } catch {
      Warn "下载源不可达，尝试下一个：$Base"
      continue
    }
    try {
      Invoke-WebRequest -Uri $Url -OutFile $Archive -UseBasicParsing -TimeoutSec 300
      try {
        Invoke-WebRequest -Uri "$Url.sha256" -OutFile $SumFile -UseBasicParsing -TimeoutSec 30
        $Expected = ((Get-Content $SumFile -Raw) -split '\s+')[0].Trim().ToLower()
        $Actual = (Get-FileHash -Path $Archive -Algorithm SHA256).Hash.ToLower()
        if ($Expected -notmatch '^[0-9a-f]{64}$') { throw '无效的 .sha256 内容' }
        if ($Expected -ne $Actual) { throw "SHA-256 校验失败：期望 $Expected，实际 $Actual" }
        Ok "SHA-256 校验通过（$Base）"
      } catch {
        Warn "校验未通过，尝试下一个下载源：$($_.Exception.Message)"
        continue
      }
      $Downloaded = $true
      break
    } catch {
      Warn "下载失败，尝试下一个源：$Base"
    }
  }
  if (-not $Downloaded) { Fail '所有 Release 下载源均失败，可设置 MANGOSTEEN_RELEASE_BASE 指定镜像' }

  $Extract = Join-Path $Tmp 'extract'
  Expand-Archive -LiteralPath $Archive -DestinationPath $Extract -Force
  $Bin = Join-Path $Extract "mangosteen-windows-$ArchName\mangosteen.exe"
  if (-not (Test-Path $Bin)) { Fail "归档中找不到 mangosteen.exe" }

  New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
  $Dest = Join-Path $InstallDir 'mangosteen.exe'
  Copy-Item -LiteralPath $Bin -Destination $Dest -Force
  Ok "已安装到 $Dest"
} finally {
  Remove-Item -LiteralPath $Tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# 4. PATH 持久化
$EnvPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($EnvPath -notlike "*$InstallDir*") {
  $NewPath = if ($EnvPath) { "$EnvPath;$InstallDir" } else { $InstallDir }
  [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
  Ok "已写入用户 PATH：$InstallDir"
} else {
  Ok "用户 PATH 已包含 $InstallDir"
}
if ($env:Path -notlike "*$InstallDir*") {
  $env:Path = "$env:Path;$InstallDir"
}

# 5. 初始化
$Dest = Join-Path $InstallDir 'mangosteen.exe'
Info "验证安装：$( & $Dest --version )"
if (-not $env:MANGOSTEEN_NO_INIT) {
  $InitOut = & $Dest config init 2>&1 | Out-String
  if ($LASTEXITCODE -eq 0) {
    Write-Host $InitOut
    Ok '配置模板已生成'
  } elseif ($InitOut -match '配置文件已存在') {
    Ok '检测到已有配置，保留不覆盖'
  } else {
    Warn "config init 未成功：$($InitOut.Trim())"
  }
}
if (-not $env:MANGOSTEEN_NO_UI) {
  Info '重启刷新 UI 网关：'
  try {
    & $Dest ui restart 2>&1 | Out-Null
    Ok 'UI 网关已刷新'
  } catch {
    Warn "UI 网关重启未成功，可手动执行：mangosteen ui restart（$($_.Exception.Message)）"
  }
}
if (-not $env:MANGOSTEEN_NO_DOCTOR) {
  Info '环境自检（mangosteen doctor）：'
  & $Dest doctor
}

Write-Host ''
Ok 'Mangosteen 安装完成！'
Write-Host ''
Write-Host '  接下来：'
Write-Host '    1. 配置云服务商凭证：mangosteen cloud key <厂商> --secret <密钥> --public-key <公钥>'
Write-Host '       或编辑配置文件：mangosteen config path'
Write-Host '    2. 环境自检：mangosteen doctor'
Write-Host '    3. 一键部署模型：mangosteen deploy <模型名> --context 8192'
Write-Host '  可选：本地推理引擎见 https://github.com/ggml-org/llama.cpp/releases'
$Existing = Get-Command mangosteen -ErrorAction SilentlyContinue
if ($Existing -and $Existing.Source -ne $Dest) {
  Warn "当前 PATH 中仍优先命中旧版：$($Existing.Source)，请重新打开终端或移除旧版"
} else {
  Write-Host '  提示：当前 PowerShell 会话已刷新 PATH；新开终端自动生效'
}
Write-Host "  文档：https://github.com/$Repo#readme"
Write-Host ''
