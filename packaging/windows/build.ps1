param([string]$Version = "")

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$dist = Join-Path $root "dist"
$target = "x86_64-pc-windows-msvc"
$manifest = Join-Path $root "Cargo.toml"
$cargoVersion = (Select-String -Path $manifest -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if ($env:GITHUB_REF_TYPE -eq "tag") {
    if ($env:GITHUB_REF_NAME -cne "v$cargoVersion") {
        throw "发布标签与 Cargo.toml 版本不一致"
    }
    $Version = $cargoVersion
}
if (!$Version) {
    $Version = $cargoVersion
}
if ($Version -notmatch '\A[0-9]+\.[0-9]+\.0\z') {
    throw "版本号格式应为主版本.次版本.0"
}

# 仅 Windows 发布包链接图标及版本资源，保持常规开发构建无需运行资源编译器。
$kit = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
$rc = Get-ChildItem -Path "$kit\*\x64\rc.exe" -File | Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (!$rc) {
    throw "未找到 Windows SDK 的 x64 资源编译器"
}
$stage = Join-Path $root "target\windows-bundle"
New-Item -ItemType Directory -Path $stage, $dist -Force | Out-Null
$resource = Join-Path $stage "Vellir.res"
$numbers = $Version.Replace(".", ",") + ",0"
@"
1 ICON "Vellir.ico"
1 VERSIONINFO
FILEVERSION $numbers
PRODUCTVERSION $numbers
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Vellir Markdown Editor\0"
      VALUE "FileVersion", "$Version\0"
      VALUE "OriginalFilename", "Vellir.exe\0"
      VALUE "ProductName", "Vellir\0"
      VALUE "ProductVersion", "$Version\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"@ | Set-Content -Path "$stage\Vellir.rc" -Encoding ascii
Push-Location $PSScriptRoot
try {
    & $rc.FullName /nologo /fo $resource "$stage\Vellir.rc"
    if ($LASTEXITCODE -ne 0) {
        throw "编译 Windows 图标及版本资源失败"
    }
} finally {
    Pop-Location
}

# 将构建机目录从编译产物中移除，静态链接 MSVC 运行库以支持解压后直接运行。
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $env:CARGO_ENCODED_RUSTFLAGS = @("-Ctarget-feature=+crt-static", "--remap-path-prefix=$env:USERPROFILE=~", "--remap-path-prefix=$root=.") -join [char]31
    cargo rustc --locked --release --manifest-path $manifest --target $target --bin vellir -- -C "link-arg=$resource"
    if ($LASTEXITCODE -ne 0) {
        throw "Windows 构建失败"
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
}

$exe = Join-Path $stage "Vellir.exe"
Copy-Item -LiteralPath "$root\target\$target\release\vellir.exe" -Destination $exe -Force
if ((Get-Item $exe).VersionInfo.ProductVersion -cne $Version) {
    throw "程序内嵌版本校验失败"
}
$licenseSrc = Join-Path $root "LICENSE"
$noticesSrc = Join-Path $root "THIRD-PARTY-NOTICES.txt"
foreach ($required in @($licenseSrc, $noticesSrc)) {
    if (!(Test-Path -LiteralPath $required) -or (Get-Item -LiteralPath $required).Length -le 0) {
        throw "缺少必需的开源协议或第三方声明文件: $required"
    }
}
$licenseDst = Join-Path $stage "LICENSE"
$noticesDst = Join-Path $stage "THIRD-PARTY-NOTICES.txt"
Copy-Item -LiteralPath $licenseSrc -Destination $licenseDst -Force
Copy-Item -LiteralPath $noticesSrc -Destination $noticesDst -Force
$zip = Join-Path $dist "Vellir-v$Version-windows-x64.zip"
Compress-Archive -LiteralPath @($exe, $licenseDst, $noticesDst) -DestinationPath $zip -CompressionLevel Optimal -Force
if ($env:VELLIR_UPDATE_PUBLIC_KEY) {
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dist "Vellir-v$Version-windows-x64.exe") -Force
}
if ($env:GITHUB_OUTPUT) {
    "version=$Version" >> $env:GITHUB_OUTPUT
}
Get-FileHash -Algorithm SHA256 $zip
