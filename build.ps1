param(
    [switch]$Test
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$cargo = if ($env:CARGO) { $env:CARGO } else { 'cargo' }

if (-not (Get-Command $cargo -ErrorAction SilentlyContinue)) {
    throw '未找到 Cargo。请先安装 Rust 1.95 或更高版本的稳定工具链，或用 CARGO 环境变量指定 cargo.exe。'
}

Push-Location -LiteralPath $root
try {
    Write-Host '正在编译墨隐阅读器（Rust release）...'
    & $cargo build --release --locked --bin inkveil
    if ($LASTEXITCODE -ne 0) {
        throw "编译失败，退出码：$LASTEXITCODE"
    }

    if ($Test) {
        Write-Host '正在运行墨隐测试...'
        & $cargo test --release --locked
        if ($LASTEXITCODE -ne 0) {
            throw "测试失败，退出码：$LASTEXITCODE"
        }
    }

    $executable = Join-Path $root 'target\release\inkveil.exe'
    if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
        throw "编译完成但未找到输出文件：$executable"
    }

    $distDirectory = Join-Path $root 'dist'
    if (-not (Test-Path -LiteralPath $distDirectory)) {
        New-Item -ItemType Directory -Path $distDirectory | Out-Null
    }

    $output = Join-Path $distDirectory 'Inkveil.exe'
    Copy-Item -LiteralPath $executable -Destination $output -Force
    Write-Host "构建完成：$output"
} finally {
    Pop-Location
}
