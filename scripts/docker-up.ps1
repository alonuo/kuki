# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动，
# 拉取失败（网络受限 / 镜像尚未公开 / ARM 架构）时自动回退本地构建，最后提示初始管理员密码。
# 用法：.\scripts\docker-up.ps1
# 环境变量：$env:USER_PANEL_SKIP_PULL = '1' 跳过拉取直接本地构建；$env:USER_PANEL_IMAGE 覆盖镜像地址
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not (Test-Path '.env')) {
    Copy-Item '.env.example' '.env'
    Write-Host '已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）'
}

$started = $false
if ($env:USER_PANEL_SKIP_PULL -eq '1') {
    Write-Host 'USER_PANEL_SKIP_PULL=1：跳过拉取预构建镜像，直接本地构建（首次需要几分钟）…'
} else {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    docker compose pull app
    $pullExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($pullExit -eq 0) {
        Write-Host '已拉取预构建镜像，直接启动（无需本地编译 Rust）…'
        docker compose up -d --no-build
        if ($LASTEXITCODE -eq 0) { $started = $true }
    } else {
        Write-Host '拉取预构建镜像失败（可能网络受限、GHCR 包尚未设为 Public 或架构不匹配），改为本地构建（首次需要几分钟）…'
    }
}

if (-not $started) {
    if (-not $env:USER_PANEL_IMAGE) { $env:USER_PANEL_IMAGE = 'user-panel:local' }
    docker compose up -d --build
    if ($LASTEXITCODE -ne 0) { throw 'docker compose up 失败' }
}

Write-Host ''
Write-Host '正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）：'
$ErrorActionPreference = 'Continue'
$logs = docker compose logs app 2>&1 | Out-String
$ErrorActionPreference = 'Stop'
$hit = $logs -split "`r?`n" | Where-Object { $_ -match '随机密码' } | Select-Object -First 1
if ($hit) { Write-Host $hit.Trim() } else { Write-Host '（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）' }

$port = if ($env:APP_PORT) { $env:APP_PORT } else { '3000' }
Write-Host ''
Write-Host "启动完成：http://localhost:$port"
Write-Host '查看日志：docker compose logs -f app    停止：docker compose down'
