param([Parameter(Mandatory)][string]$Package)

$ErrorActionPreference = "Stop"
$sandbox = Join-Path ([IO.Path]::GetTempPath()) ("vellir-check-" + [guid]::NewGuid())
$previousData = $env:LOCALAPPDATA
$process = $null
try {
    # 解压最终产物，校验证书/开源声明文件，并以独立配置打开中文文件名，确认窗口完成初始化并能正常退出。
    Expand-Archive -LiteralPath $Package -DestinationPath $sandbox
    foreach ($required in @("LICENSE", "THIRD-PARTY-NOTICES.txt")) {
        $requiredPath = Join-Path $sandbox $required
        if (!(Test-Path -LiteralPath $requiredPath) -or (Get-Item -LiteralPath $requiredPath).Length -le 0) {
            throw "安装包缺少必需的开源声明文件: $required"
        }
    }
    $exe = Join-Path $sandbox "Vellir.exe"
    $env:LOCALAPPDATA = Join-Path $sandbox "profile"
    $doc = Join-Path $sandbox "试写 Markdown.md"
    Set-Content -LiteralPath $doc -Value "# Vellir" -Encoding utf8
    $process = Start-Process -FilePath $exe -ArgumentList ('"' + $doc + '"') -WorkingDirectory $sandbox -PassThru
    $timeout = [DateTime]::UtcNow.AddSeconds(30)
    do {
        Start-Sleep -Milliseconds 250
        $process.Refresh()
        if ($process.HasExited) {
            throw "程序在窗口就绪前退出，退出码 $($process.ExitCode)"
        }
        if ($process.MainWindowTitle.Contains("试写 Markdown.md")) {
            break
        }
    } while ([DateTime]::UtcNow -lt $timeout)
    if (!$process.MainWindowTitle.Contains("试写 Markdown.md") -or !$process.Responding) {
        throw "窗口未能按时打开测试文稿"
    }
    if (!$process.CloseMainWindow() -or !$process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
        throw "主窗口未能正常关闭"
    }
    if ((Get-Content -LiteralPath $doc -Raw).Trim() -cne "# Vellir") {
        throw "打开文稿时意外修改了文件"
    }
    Write-Output "已验证 Windows 安装包启动、打开文稿和退出"
} finally {
    $env:LOCALAPPDATA = $previousData
    if ($process) {
        if (!$process.HasExited) {
            $process.Kill()
            $process.WaitForExit()
        }
        $process.Dispose()
    }
    if (Test-Path -LiteralPath $sandbox) {
        Remove-Item -LiteralPath $sandbox -Recurse -Force
    }
}
