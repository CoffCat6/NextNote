# Windows 打包（跨平台适配 Batch 6）：release 构建 + 便携 zip 产物。
# 安装器（MSI/winget）与代码签名见方案 §6 决策点 2——未拍板前以便携包交付。
# 用法：pwsh ./scripts/package-windows.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$Version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"$').Matches[0].Groups[1].Value

cargo build --release -p nn-app

$OutDir = "target\windows"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item target\release\nextnote.exe "$OutDir\nextnote.exe"

# 运行所需的最小资源（.desktop 与图标为 Linux 专用，Windows 便携包不含）
Compress-Archive -Path "$OutDir\nextnote.exe" `
    -DestinationPath "target\nextnote-$Version-windows-x64.zip" -Force

Write-Host "产物：target\nextnote-$Version-windows-x64.zip"
Write-Host "提示：分发需代码签名证书（SmartScreen），见 docs/项目计划书.md M3"
