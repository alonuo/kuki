# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动；
# 若本机已有 PostgreSQL（127.0.0.1:5432 可连，含以 Docker 容器方式运行的 psql/postgres）或配置了 HOST_PG_* / USE_HOST_PG=1，
# 会自动对接该数据库（不再启动 db 容器）。面板只会使用/按需新建目标库（默认 kuki），不会修改或删除任何已有数据库。
# 否则使用 Compose 内置 postgres 容器。拉取镜像失败时自动回退本地构建。最后提示初始管理员密码。
# 用法：.\scripts\docker-up.ps1
# 环境变量 / .env：
#   KUKI_SKIP_PULL=1   跳过拉取直接本地构建
#   USE_HOST_PG=0 禁用宿主机/外部库对接（始终用内置 db 容器）/ =1 强制对接 / auto（默认）自动探测 127.0.0.1:5432
#   HOST_PG_URL 完整连接串（容器内视角）；或分项 HOST_PG_HOST / HOST_PG_PORT / HOST_PG_USER / HOST_PG_PASSWORD / HOST_PG_DATABASE
#   IGNORE_SAVED_DB=1 忽略面板「连接设置」保存的自定义连接配置
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not (Test-Path '.env')) {
    Copy-Item '.env.example' '.env'
    Write-Host '已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）'
}

function Get-EnvFileValue {
    param([string]$Key)
    if (-not (Test-Path '.env')) { return $null }
    $found = $null
    foreach ($line in Get-Content '.env' -Encoding UTF8) {
        if ($line -match ("^\s*" + [regex]::Escape($Key) + "=(.*)$")) {
            $found = $Matches[1].Trim().Trim('"')
        }
    }
    return $found
}

function Get-EffectiveValue {
    param([string]$Key)
    $shellVal = [Environment]::GetEnvironmentVariable($Key)
    if ($shellVal) { return $shellVal.Trim() }
    $fileVal = Get-EnvFileValue $Key
    if ($fileVal) { return $fileVal }
    return ''
}

# 优先 shell 环境变量，其次 .env
$hostPgUrlV = Get-EffectiveValue 'HOST_PG_URL'
$useHostPgV = Get-EffectiveValue 'USE_HOST_PG'
$hostPgHostV = Get-EffectiveValue 'HOST_PG_HOST'
$hostPgPortV = Get-EffectiveValue 'HOST_PG_PORT'
$hostPgUserV = Get-EffectiveValue 'HOST_PG_USER'
$hostPgPasswordV = Get-EffectiveValue 'HOST_PG_PASSWORD'
$hostPgDatabaseV = Get-EffectiveValue 'HOST_PG_DATABASE'
$pgTargetDb = if ($hostPgDatabaseV) { $hostPgDatabaseV } else { 'kuki' }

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

function Show-DockerPostgres {
    try {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $out = & docker ps --format '{{.Names}} ({{.Image}}) {{.Ports}}' 2>$null | Where-Object { $_ -match 'postgres' } | Select-Object -First 3
        $ErrorActionPreference = $prevEap
        if ($out) {
            Write-Host '检测到正在运行的 PostgreSQL 容器（将以宿主机端口方式对接，不会停止/重建该容器，也不会改动其已有数据库）：'
            foreach ($l in $out) { Write-Host "  - $l" }
        }
    } catch {
        # 忽略 docker ps 失败
    }
}

$composeArgs = @()
$customPg = $false
if ($hostPgUrlV -or $useHostPgV -eq '1' -or $hostPgHostV -or $hostPgPortV -or $hostPgUserV -or $hostPgPasswordV -or $hostPgDatabaseV) {
    $customPg = $true
    Write-Host '使用自定义 / 宿主机 PostgreSQL（HOST_PG_* 或 USE_HOST_PG=1），不启动数据库容器'
} elseif ($useHostPgV -eq '0') {
    Write-Host 'USE_HOST_PG=0：使用 Compose 内置 PostgreSQL 容器'
} elseif (Test-HostPostgres) {
    $customPg = $true
    Write-Host '检测到本机已有 PostgreSQL（127.0.0.1:5432 可连接），自动对接该数据库，不启动数据库容器'
} else {
    Write-Host '未检测到本机 PostgreSQL，使用 Compose 内置 PostgreSQL 容器'
}

if ($customPg) {
    $composeArgs = @('-f', 'docker-compose.yml', '-f', 'docker-compose.hostdb.yml')
    Write-Host "数据库安全说明：面板只使用目标库 '$pgTargetDb'（仅在该库不存在时新建它）并维护自己的表，不会修改或删除服务器上任何已有数据库。"
    Write-Host '（默认按 postgres/postgres@host.docker.internal:5432 连接；凭据或地址不同时在 .env 配置 HOST_PG_URL 或 HOST_PG_HOST/HOST_PG_PORT/HOST_PG_USER/HOST_PG_PASSWORD/HOST_PG_DATABASE；强制用内置库：USE_HOST_PG=0）'
    Show-DockerPostgres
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
if ($env:KUKI_SKIP_PULL -eq '1') {
    Write-Host 'KUKI_SKIP_PULL=1：跳过拉取预构建镜像，直接本地构建（首次需要几分钟）…'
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
    Write-Host '开始本地构建镜像 ghcr.io/alonuo/kuki:latest（首次需要几分钟）…'
    & docker build -t ghcr.io/alonuo/kuki:latest .
    if ($LASTEXITCODE -ne 0) { throw 'docker build 失败' }
    Invoke-Compose up -d --no-build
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
Write-Host '说明：部署后可在面板「数据库管理 → 连接设置」查看当前连接并预留自定义 PostgreSQL 对接（重启生效）。'
