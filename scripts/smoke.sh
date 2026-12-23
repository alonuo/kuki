#!/usr/bin/env bash
# 冒烟测试：假定已设置 DATABASE_URL / ADMIN_USERNAME / ADMIN_PASSWORD / EXPOSE_RESET_TOKEN=true
# 依赖：curl、jq、已编译的 ./target/debug/user-panel-backend（在 backend/ 目录下执行）
set -euo pipefail

BASE="${BASE_URL:-http://127.0.0.1:3000}"
LOG="${SMOKE_LOG:-/tmp/user-panel-backend.log}"
ADMIN_USER="${ADMIN_USERNAME:-admin}"
ADMIN_PASS="${ADMIN_PASSWORD:-Admin@12345}"
BIN="${SMOKE_BIN:-./target/debug/user-panel-backend}"
JARS="$(mktemp -d)"
SERVER_PID=""

cleanup() {
  if [ -n "$SERVER_PID" ]; then kill "$SERVER_PID" 2>/dev/null || true; fi
  rm -rf "$JARS"
}
trap cleanup EXIT

if [ ! -x "$BIN" ]; then
  echo "backend binary not found: $BIN ($(pwd))"
  exit 1
fi

"$BIN" >"$LOG" 2>&1 &
SERVER_PID=$!

READY=0
for _ in $(seq 1 60); do
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    echo "server exited early"; cat "$LOG"; exit 1
  fi
  if curl -fsS "$BASE/api/health" >/dev/null 2>&1; then READY=1; break; fi
  sleep 1
done
if [ "$READY" != "1" ]; then echo "health check timeout"; cat "$LOG"; exit 1; fi
echo "OK: health"

ADMIN_JAR="$JARS/admin.jar"; ADMIN2_JAR="$JARS/admin2.jar"
ALICE_JAR="$JARS/alice.jar"; BOB_JAR="$JARS/bob.jar"; ANON_JAR="$JARS/anon.jar"
touch "$ADMIN_JAR" "$ADMIN2_JAR" "$ALICE_JAR" "$BOB_JAR" "$ANON_JAR"

post_json() { # jar method path json [extra curl args...]
  local jar="$1" method="$2" path="$3" data="$4"
  shift 4
  curl -sS -X "$method" -b "$jar" -c "$jar" \
    -H "Content-Type: application/json" -H "x-requested-with: user-panel" \
    "$@" -d "$data" "$BASE$path"
}
api() { # jar method path
  local jar="$1" method="$2" path="$3"
  curl -sS -X "$method" -b "$jar" -c "$jar" -H "x-requested-with: user-panel" "$BASE$path"
}
status_code() { # jar method path [json] [extra curl args...]
  local jar="$1" method="$2" path="$3" data=""
  shift 3
  if [ $# -gt 0 ]; then data="$1"; shift; fi
  if [ -n "$data" ]; then
    curl -sS -o /dev/null -w '%{http_code}' -X "$method" -b "$jar" -c "$jar" \
      -H "Content-Type: application/json" -H "x-requested-with: user-panel" \
      "$@" -d "$data" "$BASE$path"
  else
    curl -sS -o /dev/null -w '%{http_code}' -X "$method" -b "$jar" -c "$jar" \
      -H "x-requested-with: user-panel" "$@" "$BASE$path"
  fi
}
expect_eq() {
  if [ "$1" != "$2" ]; then
    echo "FAIL: $3 (got '$1', want '$2')"; cat "$LOG"; exit 1
  fi
  echo "OK: $3"
}

# 1. 未登录访问 /api/auth/me -> 401
code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/auth/me")
expect_eq "$code" "401" "unauthenticated me returns 401"

# 2. 缺少 CSRF 头 -> 403
code=$(curl -s -o /dev/null -w '%{http_code}' -X POST -H "Content-Type: application/json" \
  -d "{\"identifier\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}" "$BASE/api/auth/login")
expect_eq "$code" "403" "missing csrf header rejected"

# 3. admin 登录
login=$(post_json "$ADMIN_JAR" POST /api/auth/login "{\"identifier\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}")
expect_eq "$(echo "$login" | jq -r .username)" "$ADMIN_USER" "admin login"
expect_eq "$(echo "$login" | jq -r '.permissions | sort | join(",")')" \
  "audit:read,cloud:mount,media:manage,media:read,role:manage,strm:manage,user:read,user:write" "admin has all permissions"

# 4. 注册 alice（普通用户，自动登录）
reg=$(post_json "$ALICE_JAR" POST /api/auth/register \
  '{"username":"alice","email":"alice@example.com","password":"Alice@12345"}')
expect_eq "$(echo "$reg" | jq -r .username)" "alice" "register alice"
expect_eq "$(echo "$reg" | jq -r '.permissions | join(",")')" "media:read" "new user only has media:read"

# 5. 普通用户无权访问用户列表 / 审计日志
code=$(status_code "$ALICE_JAR" GET /api/users)
expect_eq "$code" "403" "regular user cannot list users"
code=$(status_code "$ALICE_JAR" GET /api/audit)
expect_eq "$code" "403" "regular user cannot read audit logs"

# 6. admin 创建 bob（不带角色）
bob=$(post_json "$ADMIN_JAR" POST /api/users \
  '{"username":"bob","email":"bob@example.com","password":"Bob@12345","status":"active","role_ids":[]}')
BOB_ID=$(echo "$bob" | jq -r .id)
expect_eq "$(echo "$bob" | jq -r .username)" "bob" "admin creates bob"

# 7. 搜索用户
found=$(api "$ADMIN_JAR" GET "/api/users?q=bob" | jq -r '.[0].username')
expect_eq "$found" "bob" "search users by q"

# 8. 把 admin 角色赋给 bob
ADMIN_ROLE_ID=$(api "$ADMIN_JAR" GET /api/roles | jq -r '.[] | select(.name=="admin") | .id')
test -n "$ADMIN_ROLE_ID" && [ "$ADMIN_ROLE_ID" != "null" ] || { echo "FAIL: admin role not found"; exit 1; }
setroles=$(post_json "$ADMIN_JAR" PUT "/api/users/$BOB_ID/roles" "{\"role_ids\":[$ADMIN_ROLE_ID]}")
expect_eq "$(echo "$setroles" | jq -r '[.roles[].name] | join(",")')" "admin" "assign admin role to bob"

# 9. bob 用邮箱登录并获得权限
bl=$(post_json "$BOB_JAR" POST /api/auth/login '{"identifier":"bob@example.com","password":"Bob@12345"}')
expect_eq "$(echo "$bl" | jq -r '.permissions | contains(["user:write"])')" "true" "bob gets user:write via admin role"

# 10. 角色 CRUD（自定义角色）
role=$(post_json "$ADMIN_JAR" POST /api/roles \
  '{"name":"operator","description":"运营角色","permission_codes":["user:read","audit:read"]}')
ROLE_ID=$(echo "$role" | jq -r .id)
expect_eq "$(echo "$role" | jq -r '.permissions | sort | join(",")')" "audit:read,user:read" "create role with permissions"
upd=$(post_json "$ADMIN_JAR" PUT "/api/roles/$ROLE_ID" \
  '{"description":"运营角色（已更新）","permission_codes":["user:read"]}')
expect_eq "$(echo "$upd" | jq -r .description)" "运营角色（已更新）" "update role description"
expect_eq "$(echo "$upd" | jq -r '.permissions | join(",")')" "user:read" "update role permissions"
code=$(status_code "$ADMIN_JAR" DELETE "/api/roles/$ROLE_ID")
expect_eq "$code" "200" "delete custom role"

# 内置角色不可删除，admin 角色权限锁定
USER_ROLE_ID=$(api "$ADMIN_JAR" GET /api/roles | jq -r '.[] | select(.name=="user") | .id')
code=$(status_code "$ADMIN_JAR" DELETE "/api/roles/$USER_ROLE_ID")
expect_eq "$code" "400" "cannot delete builtin role"
admA=$(api "$ADMIN_JAR" GET /api/roles | jq -r '.[] | select(.name=="admin") | .permissions | length')
lock=$(post_json "$ADMIN_JAR" PUT "/api/roles/$ADMIN_ROLE_ID" '{"permission_codes":["user:read"]}')
expect_eq "$(echo "$lock" | jq -r '.permissions | length')" "$admA" "admin role permissions stay locked"

# 11. admin 不能删除/禁用自己
ADMIN_ID=$(api "$ADMIN_JAR" GET /api/auth/me | jq -r .id)
code=$(status_code "$ADMIN_JAR" DELETE "/api/users/$ADMIN_ID")
expect_eq "$code" "400" "admin cannot delete self"
code=$(status_code "$ADMIN_JAR" PATCH "/api/users/$ADMIN_ID" '{"status":"disabled"}')
expect_eq "$code" "400" "admin cannot disable self"

# 12. 禁用 bob -> 会话失效且无法再登录
patch=$(post_json "$ADMIN_JAR" PATCH "/api/users/$BOB_ID" '{"status":"disabled"}')
expect_eq "$(echo "$patch" | jq -r .status)" "disabled" "disable bob"
code=$(status_code "$BOB_JAR" GET /api/auth/me)
expect_eq "$code" "401" "disabled bob session invalidated"
code=$(status_code "$ANON_JAR" POST /api/auth/login '{"identifier":"bob","password":"Bob@12345"}')
expect_eq "$code" "403" "disabled bob cannot login"

# 13. 忘记密码 -> 重置令牌（开发模式返回） -> 重置成功
forgot=$(post_json "$ANON_JAR" POST /api/auth/forgot-password '{"email":"alice@example.com"}')
RESET_TOKEN=$(echo "$forgot" | jq -r .reset_token)
test -n "$RESET_TOKEN" && [ "$RESET_TOKEN" != "null" ] || { echo "FAIL: reset token not returned in dev mode"; exit 1; }
echo "OK: forgot password returns dev reset token"
rp=$(post_json "$ANON_JAR" POST /api/auth/reset-password "{\"token\":\"$RESET_TOKEN\",\"new_password\":\"Newpass@12345\"}")
expect_eq "$(echo "$rp" | jq -r .ok)" "true" "reset password"
code=$(status_code "$ALICE_JAR" GET /api/auth/me)
expect_eq "$code" "401" "old alice session invalidated after reset"
al=$(post_json "$ALICE_JAR" POST /api/auth/login '{"identifier":"alice","password":"Newpass@12345"}')
expect_eq "$(echo "$al" | jq -r .username)" "alice" "login with new password"
code=$(status_code "$ANON_JAR" POST /api/auth/reset-password "{\"token\":\"$RESET_TOKEN\",\"new_password\":\"Another@12345\"}")
expect_eq "$code" "400" "reset token is single-use"

# 14. alice 修改自己的密码
cp=$(post_json "$ALICE_JAR" POST /api/auth/change-password \
  '{"old_password":"Newpass@12345","new_password":"Alice@12345"}')
expect_eq "$(echo "$cp" | jq -r .ok)" "true" "alice changes own password"

# 14b. 网盘 CK 绑定与影视资源
cl=$(api "$ALICE_JAR" GET /api/me/cloud)
expect_eq "$(echo "$cl" | jq -r 'length')" "0" "alice has no bound cloud cookie initially"

code=$(status_code "$ALICE_JAR" POST /api/media '{"title":"未授权资源","provider":"115","share_url":"https://115cdn.com/s/x"}')
expect_eq "$code" "403" "regular user cannot create media"

m115=$(post_json "$ADMIN_JAR" POST /api/media '{"title":"测试影片A","category":"电影","provider":"115","share_url":"https://115cdn.com/s/abc123","access_code":"a1b2","description":"演示用 115 资源"}')
M115_ID=$(echo "$m115" | jq -r .id)
expect_eq "$(echo "$m115" | jq -r .share_url)" "https://115cdn.com/s/abc123" "admin creates 115 media with secret visible"
m123=$(post_json "$ADMIN_JAR" POST /api/media '{"title":"测试剧集B","category":"剧集","provider":"123","share_url":"https://www.123pan.com/s/xyz789","access_code":"","description":"演示用 123 资源"}')
M123_ID=$(echo "$m123" | jq -r .id)
expect_eq "$(echo "$m123" | jq -r .provider)" "123" "admin creates 123 media"

ml=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$ml" | jq -r 'length')" "2" "alice lists media"
expect_eq "$(echo "$ml" | jq -r '.[0].share_url // "hidden"')" "hidden" "media list hides share_url from regular user"
expect_eq "$(echo "$ml" | jq -r '[.[] | select(.provider=="115")][0].can_fetch')" "false" "can_fetch false without ck"
mls=$(api "$ALICE_JAR" GET "/api/media?include_secret=true")
expect_eq "$(echo "$mls" | jq -r '.[0].share_url // "hidden"')" "hidden" "include_secret ignored for non-manager"

code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/fetch" '{}')
expect_eq "$code" "400" "fetch media without ck rejected"

code=$(status_code "$ALICE_JAR" PUT /api/me/cloud/115 '{"cookie":"not-a-cookie"}')
expect_eq "$code" "400" "malformed 115 cookie rejected"
code=$(status_code "$ALICE_JAR" PUT /api/me/cloud/115 '{"cookie":"CID=abcdef123456; SEID=xyz789"}')
expect_eq "$code" "400" "115 cookie missing UID rejected"
code=$(status_code "$ALICE_JAR" PUT /api/me/cloud/999 '{"cookie":"UID=1; CID=2"}')
expect_eq "$code" "400" "unknown provider rejected"
code=$(status_code "$ALICE_JAR" PUT /api/me/cloud/123 '{"cookie":"foo=bar; baz=qux"}')
expect_eq "$code" "400" "123 cookie without token field rejected"

COOKIE115='UID=12345_A1; CID=abcdef123456; SEID=secret-seid-7890'
bind=$(post_json "$ALICE_JAR" PUT /api/me/cloud/115 "{\"cookie\":\"$COOKIE115\"}")
expect_eq "$(echo "$bind" | jq -r .provider)" "115" "alice binds 115 cookie"
MASKED=$(echo "$bind" | jq -r .masked_cookie)
test "$MASKED" != "$COOKIE115" && echo "$MASKED" | grep -q '\*\*\*\*' || { echo "FAIL: cookie not masked ($MASKED)"; exit 1; }
echo "OK: 115 cookie masked as $MASKED"
expect_eq "$(echo "$bind" | jq -r 'has("cookie") or has("cookie_ciphertext")')" "false" "bind response does not leak cookie"

ml=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$ml" | jq -r '[.[] | select(.provider=="115")][0].can_fetch')" "true" "can_fetch true after binding 115"
got=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/fetch" '{}')
expect_eq "$(echo "$got" | jq -r .share_url)" "https://115cdn.com/s/abc123" "fetch 115 media returns share url"
expect_eq "$(echo "$got" | jq -r .access_code)" "a1b2" "fetch 115 media returns access code"
expect_eq "$(echo "$got" | jq -r .provider)" "115" "fetch response includes provider"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M123_ID/fetch" '{}')
expect_eq "$code" "400" "fetch 123 media without 123 ck rejected"

bind2=$(post_json "$ALICE_JAR" PUT /api/me/cloud/123 '{"cookie":"authorToken=abc123token; accessToken=def456token"}')
expect_eq "$(echo "$bind2" | jq -r .provider)" "123" "alice binds 123 cookie"
got2=$(post_json "$ALICE_JAR" POST "/api/media/$M123_ID/fetch" '{}')
expect_eq "$(echo "$got2" | jq -r .share_url)" "https://www.123pan.com/s/xyz789" "fetch 123 media returns share url"

# 14c. 接收 -> 看完 -> 清理（仅清理用户自己的副本，不影响管理员资源）与 TMDB 刮削权限
rc=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$rc" | jq -r '[.[] | select(.provider=="115")][0].receipt_status // "none"')" "none" "receipt_status none before receive"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/watched" '{}')
expect_eq "$code" "400" "mark watched before receive rejected"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/cleanup" '{}')
expect_eq "$code" "400" "cleanup before receive rejected"

rcv=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/receive" '{}')
expect_eq "$(echo "$rcv" | jq -r .share_url)" "https://115cdn.com/s/abc123" "alice receives 115 media"
rc=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$rc" | jq -r '[.[] | select(.provider=="115")][0].receipt_status')" "received" "receipt_status received after receive"

# 仅“接收”未转存时不能获取播放直链
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/play" '{}')
expect_eq "$code" "400" "play before transfer rejected"

# 真正转存到本人网盘（mock 驱动）并获取播放直链
tr=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/transfer" '{}')
expect_eq "$(echo "$tr" | jq -r .ok)" "true" "alice transfers 115 media to own drive"
expect_eq "$(echo "$tr" | jq -r '.remote_file_id | startswith("mock-115-")')" "true" "transfer returns mock remote id"
expect_eq "$(echo "$tr" | jq -r '.remote_name | length > 0')" "true" "transfer returns remote name"
expect_eq "$(echo "$tr" | jq -r '.remote_pickcode | startswith("mock-pc-115-")')" "true" "transfer returns mock pickcode"
ml2=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$ml2" | jq -r '[.[] | select(.provider=="115")][0].remote_name | length > 0')" "true" "media list exposes remote_name after transfer"
pl=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/play" '{}')
expect_eq "$(echo "$pl" | jq -r .mock)" "true" "play returns mock direct link in mock mode"
expect_eq "$(echo "$pl" | jq -r '.url | startswith("https://mock.cdn.local/115/")')" "true" "play url points to mock cdn"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/cleanup" '{}')
expect_eq "$code" "400" "cleanup before watching rejected"

wtc=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/watched" '{}')
expect_eq "$(echo "$wtc" | jq -r .status)" "watched" "alice marks 115 media watched"
rc=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$rc" | jq -r '[.[] | select(.provider=="115")][0].receipt_status')" "watched" "receipt_status watched after mark watched"

cln=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/cleanup" '{}')
expect_eq "$(echo "$cln" | jq -r .scope)" "user_receipt_only" "cleanup only touches user's own receipt"
expect_eq "$(echo "$cln" | jq -r .remote_deleted)" "true" "cleanup deleted user's remote copy"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/play" '{}')
expect_eq "$code" "400" "play after cleanup rejected"
rc=$(api "$ALICE_JAR" GET /api/media)
expect_eq "$(echo "$rc" | jq -r '[.[] | select(.provider=="115")][0].receipt_status')" "cleaned" "receipt_status cleaned after cleanup"

# 管理员资源和网盘不受影响：资源仍在、管理员仍能看到链接，且管理员/其他用户没有该清理记录
amedia=$(api "$ADMIN_JAR" GET "/api/media?include_secret=true")
expect_eq "$(echo "$amedia" | jq -r --argjson id "$M115_ID" '.[] | select(.id==$id) | .share_url')" "https://115cdn.com/s/abc123" "admin media untouched after user cleanup"
expect_eq "$(echo "$amedia" | jq -r --argjson id "$M115_ID" '.[] | select(.id==$id) | .receipt_status // "none"')" "none" "cleanup does not affect other users or admin receipt"
got3=$(post_json "$ALICE_JAR" POST "/api/media/$M115_ID/fetch" '{}')
expect_eq "$(echo "$got3" | jq -r .share_url)" "https://115cdn.com/s/abc123" "resource still fetchable after user cleanup"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/cleanup" '{}')
expect_eq "$code" "400" "duplicate cleanup rejected"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/watched" '{}')
expect_eq "$code" "400" "mark watched after cleanup requires re-receive"

# TMDB 刮削权限：仅管理员（media:manage）可调用；CI 未配置 TMDB_API_KEY 时返回 503
code=$(status_code "$ALICE_JAR" GET "/api/tmdb/search?query=test&media_type=movie")
expect_eq "$code" "403" "regular user cannot use tmdb search"
code=$(status_code "$ADMIN_JAR" GET "/api/tmdb/search?query=test&media_type=movie")
expect_eq "$code" "503" "tmdb search without api key returns 503"

# 14d. 网盘挂载（仅 cloud:mount 管理员；CI 开启 CLOUD_DRIVER_MOCK=true 使用演示目录树）
code=$(status_code "$ALICE_JAR" GET /api/mounts)
expect_eq "$code" "403" "regular user cannot manage mounts"

mt=$(post_json "$ADMIN_JAR" POST /api/mounts '{"name":"115 电影库","provider":"115","remote_root":"0","mount_path":"/115-电影"}')
MOUNT_ID=$(echo "$mt" | jq -r .id)
expect_eq "$(echo "$mt" | jq -r .status)" "mounted" "admin creates 115 mount"

# 管理员尚未绑定 115 CK 时浏览应被拒绝
code=$(status_code "$ADMIN_JAR" GET "/api/mounts/$MOUNT_ID/ls")
expect_eq "$code" "400" "browse mount without admin ck rejected"

# 管理员绑定自己的 115 CK 后可只读浏览演示目录树
adminbind=$(post_json "$ADMIN_JAR" PUT /api/me/cloud/115 '{"cookie":"UID=90001_Admin; CID=admincid123; SEID=adminseid456"}')
expect_eq "$(echo "$adminbind" | jq -r .provider)" "115" "admin binds 115 cookie"
rootls=$(api "$ADMIN_JAR" GET "/api/mounts/$MOUNT_ID/ls")
expect_eq "$(echo "$rootls" | jq -r .read_only)" "true" "mount ls is read-only"
expect_eq "$(echo "$rootls" | jq -r '[.entries[] | select(.is_dir)] | length')" "2" "mock mount root shows 2 dirs"
expect_eq "$(echo "$rootls" | jq -r '.entries[] | select(.name=="电影") | .id')" "d_movies" "mock mount root has movie dir"
expect_eq "$(echo "$rootls" | jq -r .dir)" "0" "mount ls defaults to remote root"
sub=$(api "$ADMIN_JAR" GET "/api/mounts/$MOUNT_ID/ls?dir=d_movies")
expect_eq "$(echo "$sub" | jq -r '.entries | length')" "2" "mock mount subdir lists 2 files"
expect_eq "$(echo "$sub" | jq -r '.entries[0].is_dir')" "false" "subdir entries are files"
expect_eq "$(echo "$sub" | jq -r '.entries[0].size > 0')" "true" "mock file has size"

# 更新 / 停用 / 浏览被拒 / 重新启用
upd=$(post_json "$ADMIN_JAR" PUT "/api/mounts/$MOUNT_ID" '{"name":"115 电影库（更新）","status":"disabled"}')
expect_eq "$(echo "$upd" | jq -r .status)" "disabled" "admin disables mount"
expect_eq "$(echo "$upd" | jq -r .name)" "115 电影库（更新）" "admin renames mount"
code=$(status_code "$ADMIN_JAR" GET "/api/mounts/$MOUNT_ID/ls")
expect_eq "$code" "400" "disabled mount cannot be browsed"
en=$(post_json "$ADMIN_JAR" PUT "/api/mounts/$MOUNT_ID" '{"status":"mounted"}')
expect_eq "$(echo "$en" | jq -r .status)" "mounted" "admin re-enables mount"

# 14d-2. 本地 STRM 同步（仅 strm:manage 管理员；CI 用 mock 驱动，无需真实网盘）
STRM_LOCAL="${STRM_ROOT_DIR:-strm_library}/smoke"
rm -rf "$STRM_LOCAL"

code=$(status_code "$ALICE_JAR" GET /api/strm/jobs)
expect_eq "$code" "403" "regular user cannot manage strm jobs"

bad1=$(printf '{"name":"越权目录","mount_id":%s,"local_dir":"../escape"}' "$MOUNT_ID")
code=$(status_code "$ADMIN_JAR" POST /api/strm/jobs "$bad1")
expect_eq "$code" "400" "strm job rejects unsafe local_dir"
bad2=$(printf '{"name":"坏时间","mount_id":%s,"local_dir":"bad","schedule_mode":"daily","schedule_hour":25}' "$MOUNT_ID")
code=$(status_code "$ADMIN_JAR" POST /api/strm/jobs "$bad2")
expect_eq "$code" "400" "strm job rejects invalid schedule hour"

strm_body=$(printf '{"name":"115 电影库同步","mount_id":%s,"local_dir":"smoke","scrape_tmdb":false,"schedule_mode":"weekly","schedule_hour":3,"schedule_minute":30,"schedule_weekday":5,"realtime":true,"realtime_interval_secs":120,"enabled":true}' "$MOUNT_ID")
job=$(post_json "$ADMIN_JAR" POST /api/strm/jobs "$strm_body")
STRM_ID=$(echo "$job" | jq -r .id)
expect_eq "$(echo "$job" | jq -r .local_dir)" "smoke" "admin creates strm job"
expect_eq "$(echo "$job" | jq -r .schedule_mode)" "weekly" "strm job keeps weekly schedule"
expect_eq "$(echo "$job" | jq -r .schedule_weekday)" "5" "strm job keeps weekday"
expect_eq "$(echo "$job" | jq -r .realtime)" "true" "strm job keeps realtime monitor"
expect_eq "$(echo "$job" | jq -r .strm_count)" "0" "new strm job has no files yet"

run1=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$STRM_ID/run" '{}')
expect_eq "$(echo "$run1" | jq -r .scanned)" "4" "strm run scans 4 mock videos"
expect_eq "$(echo "$run1" | jq -r .generated)" "4" "strm run generates 4 strm files"
expect_eq "$(echo "$run1" | jq -r .failed)" "0" "strm run has no failures"
expect_eq "$(find "$STRM_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "4" "4 strm files exist on disk"
grep -rq 'f_movie_1' "$STRM_LOCAL" || { echo "FAIL: strm content missing play url"; exit 1; }
echo "OK: strm file contains play url"

# 手工写入一个旧 strm，验证重跑时「以新为准」清理旧文件
mkdir -p "$STRM_LOCAL/旧目录"
echo "https://stale.invalid/old.m3u8" > "$STRM_LOCAL/旧目录/old.strm"
run2=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$STRM_ID/run" '{}')
expect_eq "$(echo "$run2" | jq -r .removed)" "1" "strm rerun removes stale strm files"
if [ -e "$STRM_LOCAL/旧目录/old.strm" ]; then echo "FAIL: stale strm not deleted"; exit 1; fi
echo "OK: stale strm deleted"

upd=$(post_json "$ADMIN_JAR" PUT "/api/strm/jobs/$STRM_ID" '{"schedule_mode":"daily","realtime":false}')
expect_eq "$(echo "$upd" | jq -r .schedule_mode)" "daily" "admin updates strm schedule"
expect_eq "$(echo "$upd" | jq -r .realtime)" "false" "admin turns off realtime monitor"
expect_eq "$(echo "$upd" | jq -r .strm_count)" "4" "strm job tracks 4 files"
lst=$(api "$ADMIN_JAR" GET /api/strm/jobs)
expect_eq "$(echo "$lst" | jq -r 'length')" "1" "strm job list returns 1 job"
expect_eq "$(echo "$lst" | jq -r '.[0].last_status')" "ok" "strm job records last status"

deljob=$(api "$ADMIN_JAR" DELETE "/api/strm/jobs/$STRM_ID")
expect_eq "$(echo "$deljob" | jq -r .remote_untouched)" "true" "deleting strm job leaves remote untouched"
expect_eq "$(echo "$deljob" | jq -r '.removed_local_files >= 4')" "true" "deleting strm job cleans local strm files"
if [ -d "$STRM_LOCAL" ]; then
  expect_eq "$(find "$STRM_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "0" "no strm left after job deletion"
fi
expect_eq "$(api "$ADMIN_JAR" GET /api/strm/jobs | jq -r 'length')" "0" "strm job list empty after deletion"

# 删除挂载仅删除本地记录，远端不受影响
delmnt=$(api "$ADMIN_JAR" DELETE "/api/mounts/$MOUNT_ID")
expect_eq "$(echo "$delmnt" | jq -r .remote_untouched)" "true" "deleting mount leaves remote untouched"
code=$(status_code "$ADMIN_JAR" GET "/api/mounts/$MOUNT_ID/ls")
expect_eq "$code" "404" "deleted mount returns 404"

# 14e. 登录限流：同一 IP 连续失败 5 次后，第 6 次即使密码正确也返回 429；换 IP 不受影响
RL_JAR="$JARS/rl.jar"; touch "$RL_JAR"
for i in 1 2 3 4 5; do
  code=$(status_code "$RL_JAR" POST /api/auth/login '{"identifier":"admin","password":"WrongPass9"}' -H "X-Forwarded-For: 203.0.113.77")
  expect_eq "$code" "401" "rate limit: failed login #$i returns 401"
done
code=$(status_code "$RL_JAR" POST /api/auth/login "{\"identifier\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}" -H "X-Forwarded-For: 203.0.113.77")
expect_eq "$code" "429" "rate limit: 6th attempt returns 429"
rlbody=$(post_json "$RL_JAR" POST /api/auth/login '{"identifier":"admin","password":"WrongPass9"}' -H "X-Forwarded-For: 203.0.113.77")
expect_eq "$(echo "$rlbody" | jq -r '.error | length > 0')" "true" "rate limit returns error message"
code=$(status_code "$RL_JAR" POST /api/auth/login "{\"identifier\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}" -H "X-Forwarded-For: 203.0.113.88")
expect_eq "$code" "200" "rate limit: other IP unaffected"

cl=$(api "$ALICE_JAR" GET /api/me/cloud)
expect_eq "$(echo "$cl" | jq -r 'length')" "2" "alice has two bound cookies"
echo "$cl" | grep -q 'secret-seid-7890' && { echo "FAIL: full cookie leaked via list"; exit 1; }
echo "OK: cloud account list masks cookies"

upd=$(post_json "$ADMIN_JAR" PUT "/api/media/$M123_ID" '{"title":"测试剧集B（更新）","category":"剧集"}')
expect_eq "$(echo "$upd" | jq -r .title)" "测试剧集B（更新）" "admin updates media"
delm=$(api "$ADMIN_JAR" DELETE "/api/media/$M123_ID")
expect_eq "$(echo "$delm" | jq -r .ok)" "true" "admin deletes media"

unb=$(api "$ALICE_JAR" DELETE /api/me/cloud/115)
expect_eq "$(echo "$unb" | jq -r .ok)" "true" "alice unbinds 115 cookie"
code=$(status_code "$ALICE_JAR" POST "/api/media/$M115_ID/fetch" '{}')
expect_eq "$code" "400" "fetch 115 media rejected after unbind"
code=$(status_code "$ALICE_JAR" DELETE "/api/me/cloud/115")
expect_eq "$code" "404" "unbinding missing cookie returns 404"

# 15. 审计日志
audit=$(api "$ADMIN_JAR" GET "/api/audit?page=1&limit=100")
total=$(echo "$audit" | jq -r .total)
test "$total" -ge 10 || { echo "FAIL: audit total too small ($total)"; exit 1; }
echo "OK: audit log total=$total"
for action in auth.login auth.login_failed auth.register user.create user.set_roles user.update role.create role.update role.delete auth.password_reset auth.password_change; do
  echo "$audit" | jq -e --arg a "$action" '.items[] | select(.action == $a)' >/dev/null || { echo "FAIL: audit missing action $action"; exit 1; }
  echo "OK: audit has $action"
done

# 16. 登出后会话失效
lo=$(post_json "$ADMIN_JAR" POST /api/auth/logout '{}')
expect_eq "$(echo "$lo" | jq -r .ok)" "true" "logout"
code=$(status_code "$ADMIN_JAR" GET /api/auth/me)
expect_eq "$code" "401" "session invalid after logout"

# 17. 重新登录后删除 bob -> 404
relogin=$(post_json "$ADMIN2_JAR" POST /api/auth/login "{\"identifier\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}")
expect_eq "$(echo "$relogin" | jq -r .username)" "$ADMIN_USER" "admin re-login"
del=$(api "$ADMIN2_JAR" DELETE "/api/users/$BOB_ID")
expect_eq "$(echo "$del" | jq -r .ok)" "true" "delete bob"
code=$(status_code "$ADMIN2_JAR" GET "/api/users/$BOB_ID")
expect_eq "$code" "404" "deleted bob returns 404"

# 删除/登出之后再次检查审计日志
audit2=$(api "$ADMIN2_JAR" GET "/api/audit?page=1&limit=100")
for action in auth.logout user.delete media.create media.update media.delete media.fetch media.receive media.transfer media.play media.watched media.cleanup cloud.bind_cookie cloud.unbind_cookie mount.create mount.update mount.delete strm.job_create strm.job_update strm.job_delete strm.run; do
  echo "$audit2" | jq -e --arg a "$action" '.items[] | select(.action == $a)' >/dev/null || { echo "FAIL: audit missing action $action"; exit 1; }
  echo "OK: audit has $action"
done

echo "ALL SMOKE TESTS PASSED"
