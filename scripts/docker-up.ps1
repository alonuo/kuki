# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动；
# 若检测到本机已有 PostgreSQL（127.0.0.1:5432 可连）会自动对接宿主机数据库（不再启动 db 容器，缺库自动创建）；
# 否则使用 Compose 内置 postgres 容器。拉取镜像失败时自动回退本地构建。最后提示初始管理员密码。
# 用法：.\scripts\docker-up.ps1
# 环境变量：$env:USER_PANEL_SKIP_PULL = '1' 跳过拉取直接本地构建；$env:USER_PANEL_IMAGE 覆盖镜像地址；
#   $env:USE_HOST_PG = '0' 禁用自动探测（始终用内置 db 容器）/ '1' 强制用宿主机数据库；$env:HOST_PG_URL 连接串
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not (Test-Path '.env')) {
    Copy-Item '.env.example' '.env'
    Write-Host '已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）'
}

# 读取 .env 中的 HOST_PG_URL / USE_HOST_PG（未在 shell 环境中显式指定时）
$envFileHostPg = $null
$envFileUseHostPg = $null
if (Test-Path '.env') {
    foreach ($line in Get-Content '.env' -Encoding UTF8) {
        if ($line -match '^\s*HOST_PG_URL=(.+)$') { $envFileHostPg = $Matches[1].Trim().Trim('"') }
        if ($line -match '^\s*USE_HOST_PG=(.+)$') { $envFileUseHostPg = $Matches[1].Trim().Trim('"') }
    }
}
if (-not $env:HOST_PG_URL -and $envFileHostPg) { $env:HOST_PG_URL = $envFileHostPg }
if (-not $env:USE_HOST_PG -and $envFileUseHostPg) { $env:USE_HOST_PG = $envFileUseHostPg }

function Test-HostPostgres {
    $port = if ($env:PGPORT) { [int]$env:PGPORT } else { 5432 }
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $iar = $client.BeginConnect('127.0.0.1', $port, $null, $null)
        if ($iar.AsyncWaitHandle.WaitOne(600)) {
            $client.EndConnect($iar)
            return $true
        }
        return $false
    } catch {
        return $false
    } finally {
        $client.Close()
    }
}

$composeArgs = @()
if ($env:HOST_PG_URL -or $env:USE_HOST_PG -eq '1') {
    Write-Host '使用宿主机已有 PostgreSQL（HOST_PG_URL / USE_HOST_PG=1），不启动数据库容器'
    $composeArgs = @('-f', 'docker-compose.yml', '-f', 'docker-compose.hostdb.yml')
} elseif ($env:USE_HOST_PG -eq '0') {
    Write-Host 'USE_HOST_PG=0：使用 Compose 内置 PostgreSQL 容器'
} elseif (Test-HostPostgres) {
    Write-Host '检测到本机 PostgreSQL（127.0.0.1:5432 可连接），自动对接宿主机数据库，不启动数据库容器'
    Write-Host '（如认证失败：在 .env 设置 HOST_PG_URL=postgres://用户:密码@host.docker.internal:5432/user_panel；强制用内置库：USE_HOST_PG=0）'
    $composeArgs = @('-f', 'docker-compose.yml', '-f', 'docker-compose.hostdb.yml')
    if (-not $env:HOST_PG_URL) {
        $pgUser = if ($env:PGUSER) { $env:PGUSER } else { 'postgres' }
        $pgPass = if ($env:PGPASSWORD) { $env:PGPASSWORD } else { 'postgres' }
        $pgPort = if ($env:PGPORT) { $env:PGPORT } else { '5432' }
        $pgDb = if ($env:PGDATABASE) { $env:PGDATABASE } else { 'user_panel' }
        $encUser = [Uri]::EscapeDataString($pgUser)
        $encPass = [Uri]::EscapeDataString($pgPass)
        $env:HOST_PG_URL = "postgres://${encUser}:${encPass}@host.docker.internal:${pgPort}/$pgDb"
    }
} else {
    Write-Host '未检测到本机 PostgreSQL，使用 Compose 内置 PostgreSQL 容器'
}

function Invoke-Compose {
    param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest)
    if ($composeArgs.Count -gt 0) {
        & docker compose @composeArgs @Rest
    } else {
        & docker compose @Rest
    }
}

$started = $false
if ($env:USER_PANEL_SKIP_PULL -eq '1') {
    Write-Host 'USER_PANEL_SKIP_PULL=1：跳过拉取预构建镜像，直接本地构建（首次需要几分钟）…'
} else {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    Invoke-Compose pull app
    $pullExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($pullExit -eq 0) {
        Write-Host '已拉取预构建镜像，直接启动（无需本地编译 Rust）…'
        Invoke-Compose up -d --no-build
        if ($LASTEXITCODE -eq 0) { $started = $true }
    } else {
        Write-Host '拉取预构建镜像失败（可能网络受限、GHCR 包尚未设为 Public 或架构不匹配），改为本地构建（首次需要几分钟）…'
    }
}

if (-not $started) {
    if (-not $env:USER_PANEL_IMAGE) { $env:USER_PANEL_IMAGE = 'user-panel:local' }
    Invoke-Compose up -d --build
    if ($LASTEXITCODE -ne 0) { throw 'docker compose up 失败' }
}

Write-Host ''
Write-Host '正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）：'
$ErrorActionPreference = 'Continue'
$logs = Invoke-Compose logs app 2>&1 | Out-String
$ErrorActionPreference = 'Stop'
$hit = $logs -split "`r?`n" | Where-Object { $_ -match '随机密码' } | Select-Object -First 1
if ($hit) { Write-Host $hit.Trim() } else { Write-Host '（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）' }

$port = if ($env:APP_PORT) { $env:APP_PORT } else { '3000' }
Write-Host ''
Write-Host "启动完成：http://localhost:$port"
Write-Host '查看日志：docker compose logs -f app    停止：docker compose down'
