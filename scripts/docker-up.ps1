# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），构建并启动，然后提示初始管理员密码。
# 用法：.\scripts\docker-up.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not (Test-Path '.env')) {
    Copy-Item '.env.example' '.env'
    Write-Host '已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）'
}

docker compose up -d --build
if ($LASTEXITCODE -ne 0) { throw 'docker compose up 失败' }

Write-Host ''
Write-Host '正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）：'
$logs = docker compose logs app 2>&1 | Out-String
$hit = $logs -split "`r?`n" | Where-Object { $_ -match '随机密码' } | Select-Object -First 1
if ($hit) { Write-Host $hit.Trim() } else { Write-Host '（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）' }

$port = if ($env:APP_PORT) { $env:APP_PORT } else { '3000' }
Write-Host ''
Write-Host "启动完成：http://localhost:$port"
Write-Host '查看日志：docker compose logs -f app    停止：docker compose down'
