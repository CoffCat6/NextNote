# 注册 Windows 文件关联（HKCU，免提权；加入「打开方式」而不抢默认）。
# 便携包内与 nextnote.exe 同目录运行：
#   powershell -ExecutionPolicy Bypass -File register-filetypes.ps1
#   powershell -ExecutionPolicy Bypass -File register-filetypes.ps1 -Unregister
param([switch]$Unregister)
$ErrorActionPreference = "Stop"

$ProgId = "NextNote.Text"
$Exe = Join-Path $PSScriptRoot "nextnote.exe"
$Exts = @(
    ".txt", ".md", ".rs", ".json", ".toml", ".yaml", ".yml", ".log", ".ini",
    ".js", ".ts", ".py", ".sh", ".html", ".css", ".xml", ".sql", ".conf"
)

if ($Unregister) {
    Remove-Item "HKCU:\Software\Classes\$ProgId" -Recurse -ErrorAction SilentlyContinue
    foreach ($ext in $Exts) {
        $key = "HKCU:\Software\Classes\$ext\OpenWithProgids"
        if (Test-Path $key) {
            Remove-ItemProperty -Path $key -Name $ProgId -ErrorAction SilentlyContinue
        }
    }
    Write-Host "已移除 NextNote 文件关联"
    exit 0
}

if (-not (Test-Path $Exe)) {
    Write-Warning "未找到 nextnote.exe（应与本脚本同目录）：$Exe"
}

New-Item -Path "HKCU:\Software\Classes\$ProgId\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId" -Name "(Default)" -Value "NextNote 文本文件"
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\shell\open\command" -Name "(Default)" `
    -Value "`"$Exe`" `"%1`""
New-Item -Path "HKCU:\Software\Classes\$ProgId\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\DefaultIcon" -Name "(Default)" `
    -Value "`"$Exe`",0"

foreach ($ext in $Exts) {
    $key = "HKCU:\Software\Classes\$ext\OpenWithProgids"
    New-Item -Path $key -Force | Out-Null
    New-ItemProperty -Path $key -Name $ProgId -Value ([byte[]]@()) -PropertyType None -Force | Out-Null
}

Write-Host "已注册 NextNote 到「打开方式」（未抢默认；可在 设置 → 默认应用 中指定）"