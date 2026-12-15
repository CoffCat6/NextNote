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
# Windows 图标：五档多分辨率 ICO，随便携包携带
Copy-Item assets\nextnote.ico "$OutDir\nextnote.ico"
# 文件关联注册脚本（与 exe 同目录，-Unregister 可撤销）
Copy-Item scripts\windows\register-filetypes.ps1 "$OutDir\register-filetypes.ps1"

# 便携包：exe + 图标 + 关联脚本（.desktop 与 hicolor 图标为 Linux 专用，不含）
Compress-Archive -Path "$OutDir\nextnote.exe", "$OutDir\nextnote.ico", "$OutDir\register-filetypes.ps1" `
    -DestinationPath "target\nextnote-$Version-windows-x64.zip" -Force

Write-Host "产物：target\nextnote-$Version-windows-x64.zip"
Write-Host "提示：分发需代码签名证书（SmartScreen），见 docs/项目计划书.md M3"
