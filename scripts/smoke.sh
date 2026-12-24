#!/usr/bin/env bash
# 冒烟测试：假定已设置 DATABASE_URL / ADMIN_USERNAME / ADMIN_PASSWORD / EXPOSE_RESET_TOKEN=true
# 依赖：curl、jq、已编译的 ./target/debug/kuki（在 backend/ 目录下执行）
set -euo pipefail

BASE="${BASE_URL:-http://127.0.0.1:3000}"
LOG="${SMOKE_LOG:-/tmp/kuki.log}"
ADMIN_USER="${ADMIN_USERNAME:-admin}"
ADMIN_PASS="${ADMIN_PASSWORD:-Admin@12345}"
BIN="${SMOKE_BIN:-./target/debug/kuki}"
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
    -H "Content-Type: application/json" -H "x-requested-with: kuki" \
    "$@" -d "$data" "$BASE$path"
}
api() { # jar method path
  local jar="$1" method="$2" path="$3"
  curl -sS -X "$method" -b "$jar" -c "$jar" -H "x-requested-with: kuki" "$BASE$path"
}
status_code() { # jar method path [json] [extra curl args...]
  local jar="$1" method="$2" path="$3" data=""
  shift 3
  if [ $# -gt 0 ]; then data="$1"; shift; fi
  if [ -n "$data" ]; then
    curl -sS -o /dev/null -w '%{http_code}' -X "$method" -b "$jar" -c "$jar" \
      -H "Content-Type: application/json" -H "x-requested-with: kuki" \
      "$@" -d "$data" "$BASE$path"
  else
    curl -sS -o /dev/null -w '%{http_code}' -X "$method" -b "$jar" -c "$jar" \
      -H "x-requested-with: kuki" "$@" "$BASE$path"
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
   "audit:read,cloud:mount,db:manage,media:manage,media:read,pay:manage,player:manage,role:manage,settings:manage,strm:manage,user:read,user:write" "admin has all permissions"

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

bad3=$(printf '{"name":"坏间隔","mount_id":%s,"local_dir":"bad","realtime_interval_secs":30}' "$MOUNT_ID")
code=$(status_code "$ADMIN_JAR" POST /api/strm/jobs "$bad3")
expect_eq "$code" "400" "strm job rejects realtime interval below 60s"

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

# 14d-2b. 云端整理 / 归档（mock 驱动：只重命名/移动，不删除；默认运行即预览）
code=$(status_code "$ALICE_JAR" GET /api/archive/jobs)
expect_eq "$code" "403" "regular user cannot manage archive jobs"
bad_archive=$(printf '{"name":"坏整理","mount_id":%s,"source_dir":"d_movies","dest_dir":"d_movies"}' "$MOUNT_ID")
code=$(status_code "$ADMIN_JAR" POST /api/archive/jobs "$bad_archive")
expect_eq "$code" "400" "archive job rejects same source and dest"
code=$(status_code "$ADMIN_JAR" POST /api/archive/jobs '{"name":"坏挂载","mount_id":999999,"source_dir":"d_movies","dest_dir":"0"}')
expect_eq "$code" "400" "archive job rejects missing mount"
archive_body=$(printf '{"name":"电影云端整理","mount_id":%s,"source_dir":"d_movies","dest_dir":"0","enabled":true}' "$MOUNT_ID")
archive_job=$(post_json "$ADMIN_JAR" POST /api/archive/jobs "$archive_body")
ARCHIVE_ID=$(echo "$archive_job" | jq -r .id)
expect_eq "$(echo "$archive_job" | jq -r .source_dir)" "d_movies" "admin creates archive job"
archive_prev=$(post_json "$ADMIN_JAR" POST "/api/archive/jobs/$ARCHIVE_ID/preview" '{}')
expect_eq "$(echo "$archive_prev" | jq -r .dry_run)" "true" "archive preview is dry-run"
expect_eq "$(echo "$archive_prev" | jq -r .total)" "2" "archive preview scans 2 mock videos"
expect_eq "$(echo "$archive_prev" | jq -r '.items | length')" "2" "archive preview returns plan items"
expect_eq "$(echo "$archive_prev" | jq -r .items[0].status)" "planned" "archive preview items are planned"
expect_eq "$(echo "$archive_prev" | jq -r '.items[0].target_name | endswith(".mkv")')" "true" "archive plan keeps video extension"
archive_run=$(post_json "$ADMIN_JAR" POST "/api/archive/jobs/$ARCHIVE_ID/run" '{"dry_run":false}')
expect_eq "$(echo "$archive_run" | jq -r .moved)" "2" "mock archive execution moved 2 items"
expect_eq "$(echo "$archive_run" | jq -r .failed)" "0" "mock archive execution has no failure"
expect_eq "$(api "$ADMIN_JAR" GET /api/archive/jobs | jq -r '.[0].last_status')" "ok" "archive job records last status"
archive_default=$(post_json "$ADMIN_JAR" POST "/api/archive/jobs/$ARCHIVE_ID/run" '{}')
expect_eq "$(echo "$archive_default" | jq -r .dry_run)" "true" "archive run defaults to preview"
archive_disabled=$(printf '{"name":"电影云端整理（停用）","mount_id":%s,"source_dir":"d_movies","dest_dir":"0","enabled":false}' "$MOUNT_ID")
archive_upd=$(post_json "$ADMIN_JAR" PUT "/api/archive/jobs/$ARCHIVE_ID" "$archive_disabled")
expect_eq "$(echo "$archive_upd" | jq -r .enabled)" "false" "admin disables archive job"
code=$(status_code "$ADMIN_JAR" POST "/api/archive/jobs/$ARCHIVE_ID/run" '{"dry_run":false}')
expect_eq "$code" "400" "disabled archive job cannot execute"
archive_del=$(api "$ADMIN_JAR" DELETE "/api/archive/jobs/$ARCHIVE_ID")
expect_eq "$(echo "$archive_del" | jq -r .ok)" "true" "admin deletes archive job"
expect_eq "$(api "$ADMIN_JAR" GET /api/archive/jobs | jq -r 'length')" "0" "archive job list empty after deletion"

# 14d-3. 刮削规则与命名模板（mock 驱动：开启刮削时生成确定性演示刮削结果，不请求 TMDB）
SCRAPE_LOCAL="${STRM_ROOT_DIR:-strm_library}/scrape"
rm -rf "$SCRAPE_LOCAL"

code=$(status_code "$ALICE_JAR" GET /api/strm/rules)
expect_eq "$code" "403" "regular user cannot manage scrape rules"
code=$(status_code "$ALICE_JAR" GET /api/strm/settings)
expect_eq "$code" "403" "regular user cannot read strm scrape settings"

defset=$(api "$ADMIN_JAR" GET /api/strm/settings)
expect_eq "$(echo "$defset" | jq -r .movie_file_tpl)" "{title} ({year})" "default movie template"
expect_eq "$(echo "$defset" | jq -r .language)" "zh-CN" "default scrape language"

code=$(status_code "$ADMIN_JAR" PUT /api/strm/settings '{"movie_file_tpl":"a/b"}')
expect_eq "$code" "400" "settings reject slash in file template"
code=$(status_code "$ADMIN_JAR" PUT /api/strm/settings '{"language":"xx-XX"}')
expect_eq "$code" "400" "settings reject unsupported language"

set2=$(post_json "$ADMIN_JAR" PUT /api/strm/settings '{"movie_file_tpl":"{title} [{year}]","tv_file_tpl":"{title} S{season}E{episode}","unmatched_dir":"未匹配","download_poster":false}')
expect_eq "$(echo "$set2" | jq -r .movie_file_tpl)" "{title} [{year}]" "admin updates movie file template"
expect_eq "$(echo "$set2" | jq -r .tv_file_tpl)" "{title} S{season}E{episode}" "admin updates tv file template"
expect_eq "$(echo "$set2" | jq -r .unmatched_dir)" "未匹配" "admin updates unmatched dir"
expect_eq "$(echo "$set2" | jq -r .download_poster)" "false" "admin disables poster download"
expect_eq "$(echo "$set2" | jq -r .movie_dir_tpl)" "{title} ({year})" "unspecified template kept"

code=$(status_code "$ADMIN_JAR" POST /api/strm/rules '{"name":"坏规则","pattern":"x","action":"map_tmdb"}')
expect_eq "$code" "400" "map_tmdb rule requires tmdb_id"
code=$(status_code "$ADMIN_JAR" POST /api/strm/rules '{"name":"坏规则2","pattern":"x","action":"rename"}')
expect_eq "$code" "400" "rename rule requires at least one field"
code=$(status_code "$ADMIN_JAR" POST /api/strm/rules '{"name":"坏规则3","pattern":"x","action":"ignore","match_mode":"regex"}')
expect_eq "$code" "400" "rule rejects unsupported match mode"

rule1=$(post_json "$ADMIN_JAR" POST /api/strm/rules '{"name":"忽略流浪地球","pattern":"流浪","match_mode":"contains","action":"ignore","priority":1}')
expect_eq "$(echo "$rule1" | jq -r .action)" "ignore" "admin creates ignore rule"
RULE1_ID=$(echo "$rule1" | jq -r .id)
rule2=$(post_json "$ADMIN_JAR" POST /api/strm/rules '{"name":"改名星际穿越","pattern":"星际","match_mode":"prefix","action":"rename","priority":10,"rename_title":"星际穿越 IMAX","rename_year":"2014"}')
expect_eq "$(echo "$rule2" | jq -r .rename_year)" "2014" "admin creates rename rule"
RULE2_ID=$(echo "$rule2" | jq -r .id)

sjob_body=$(printf '{"name":"115 刮削规则测试","mount_id":%s,"local_dir":"scrape","scrape_tmdb":true,"schedule_mode":"manual","realtime":false,"enabled":true}' "$MOUNT_ID")
sjob=$(post_json "$ADMIN_JAR" POST /api/strm/jobs "$sjob_body")
SJOB_ID=$(echo "$sjob" | jq -r .id)
expect_eq "$(echo "$sjob" | jq -r .scrape_tmdb)" "true" "scrape job created"

rule3_body=$(printf '{"name":"指定三体 TMDB","pattern":"三体","match_mode":"contains","action":"map_tmdb","priority":20,"tmdb_id":123456,"tmdb_media_type":"tv","rename_title":"三体重置","job_id":%s}' "$SJOB_ID")
rule3=$(post_json "$ADMIN_JAR" POST /api/strm/rules "$rule3_body")
expect_eq "$(echo "$rule3" | jq -r .tmdb_id)" "123456" "admin creates map_tmdb rule bound to job"
RULE3_ID=$(echo "$rule3" | jq -r .id)
expect_eq "$(echo "$rule3" | jq -r .job_id)" "$SJOB_ID" "rule bound to scrape job"

rule3_off_body=$(printf '{"name":"指定三体 TMDB","pattern":"三体","match_mode":"contains","action":"map_tmdb","priority":20,"tmdb_id":123456,"tmdb_media_type":"tv","rename_title":"三体重置","enabled":false,"job_id":%s}' "$SJOB_ID")
rule3_off=$(post_json "$ADMIN_JAR" PUT "/api/strm/rules/$RULE3_ID" "$rule3_off_body")
expect_eq "$(echo "$rule3_off" | jq -r .enabled)" "false" "admin disables rule"
rule3_on_body=$(printf '{"name":"指定三体 TMDB","pattern":"三体","match_mode":"contains","action":"map_tmdb","priority":20,"tmdb_id":123456,"tmdb_media_type":"tv","rename_title":"三体重置","job_id":%s}' "$SJOB_ID")
rule3_on=$(post_json "$ADMIN_JAR" PUT "/api/strm/rules/$RULE3_ID" "$rule3_on_body")
expect_eq "$(echo "$rule3_on" | jq -r .enabled)" "true" "admin re-enables rule"

rl=$(api "$ADMIN_JAR" GET /api/strm/rules)
expect_eq "$(echo "$rl" | jq -r 'length')" "3" "three scrape rules listed"
expect_eq "$(echo "$rl" | jq -r '.[0].priority')" "1" "rules sorted by priority"

srun=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$SJOB_ID/run" '{}')
expect_eq "$(echo "$srun" | jq -r .scanned)" "4" "scrape run scans 4 videos"
expect_eq "$(echo "$srun" | jq -r .skipped)" "1" "ignore rule skips 1 file"
expect_eq "$(echo "$srun" | jq -r .generated)" "3" "scrape run generates 3 strm"
expect_eq "$(echo "$srun" | jq -r .scraped)" "3" "demo scrape produces 3 results"
expect_eq "$(find "$SCRAPE_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "3" "3 strm files generated with rules"
test -f "$SCRAPE_LOCAL/星际穿越 IMAX (2014)/星际穿越 IMAX [2014].strm" || { echo "FAIL: rename rule template not applied"; find "$SCRAPE_LOCAL" -type f; exit 1; }
echo "OK: rename rule + custom movie template applied"
test -f "$SCRAPE_LOCAL/三体重置 (2024)/Season 01/三体重置 S01E01.strm" || { echo "FAIL: map_tmdb rule tv template not applied"; find "$SCRAPE_LOCAL" -type f; exit 1; }
test -f "$SCRAPE_LOCAL/三体重置 (2024)/Season 01/三体重置 S01E02.strm" || { echo "FAIL: map_tmdb rule tv template not applied (ep2)"; find "$SCRAPE_LOCAL" -type f; exit 1; }
echo "OK: map_tmdb rule + custom tv template applied"
expect_eq "$(find "$SCRAPE_LOCAL" -type f -name '*.strm' -path '*流浪*' | wc -l | tr -d ' ')" "0" "ignored file has no strm"
test -f "$SCRAPE_LOCAL/星际穿越 IMAX (2014)/movie.nfo" || { echo "FAIL: movie nfo missing"; exit 1; }
test -f "$SCRAPE_LOCAL/三体重置 (2024)/tvshow.nfo" || { echo "FAIL: tv nfo missing"; exit 1; }
echo "OK: nfo files written into template dirs"
expect_eq "$(find "$SCRAPE_LOCAL" -type f -name 'poster.jpg' | wc -l | tr -d ' ')" "0" "poster download disabled respected"

# 14d-4. Jellyfin 兼容网关：Kuki 账号登录、海报/剧集浏览、Direct Play 302 与播放进度
printf '\xff\xd8\xff\xd9' > "$SCRAPE_LOCAL/星际穿越 IMAX (2014)/poster.jpg"
printf '\xff\xd8\xff\xd9' > "$SCRAPE_LOCAL/三体重置 (2024)/poster.jpg"

jf_public=$(curl -sS "$BASE/System/Info/Public")
expect_eq "$(echo "$jf_public" | jq -r .ServerName)" "Kuki" "jellyfin public info server name"
expect_eq "$(echo "$jf_public" | jq -r .ProductName)" "Jellyfin Server" "jellyfin public info product"
expect_eq "$(echo "$jf_public" | jq -r .StartupWizardCompleted)" "true" "jellyfin public info startup completed"
expect_eq "$(curl -sS "$BASE/Users/Public")" "[]" "jellyfin public users empty"
expect_eq "$(curl -sS "$BASE/System/Ping")" "Jellyfin Server" "jellyfin ping text"

code=$(curl -sS -o "$JARS/jf_unknown.json" -w '%{http_code} %{content_type}' "$BASE/System/NotImplemented")
expect_eq "$code" "404 application/json" "unknown jellyfin endpoint returns JSON 404"
code=$(curl -sS -o /dev/null -w '%{http_code}' "$BASE/Users/Me")
expect_eq "$code" "401" "jellyfin me without token rejected"

jf_login=$(curl -sS -X POST "$BASE/Users/AuthenticateByName" \
  -H "Content-Type: application/json" \
  -H 'X-Emby-Authorization: MediaBrowser Client="Kuki Smoke", Device="CI", DeviceId="kuki-smoke-jf", Version="1.0"' \
  -d '{"Username":"alice","Pw":"Alice@12345"}')
expect_eq "$(echo "$jf_login" | jq -r .User.Name)" "alice" "jellyfin login with kuki account"
expect_eq "$(echo "$jf_login" | jq -r '.ServerId | length')" "32" "jellyfin login returns server id"
JF_TOKEN=$(echo "$jf_login" | jq -r .AccessToken)
JF_UID=$(echo "$jf_login" | jq -r .User.Id)
test -n "$JF_TOKEN" && [ "$JF_TOKEN" != "null" ] || { echo "FAIL: jellyfin access token missing"; exit 1; }
test -n "$JF_UID" && [ "$JF_UID" != "null" ] || { echo "FAIL: jellyfin user id missing"; exit 1; }
echo "OK: jellyfin login returns token and user id"

expect_eq "$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/Me" | jq -r .Name)" "alice" "jellyfin me uses token header"
jf_views=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Views")
expect_eq "$(echo "$jf_views" | jq -r '.Items | length')" "2" "jellyfin views returns two libraries"
expect_eq "$(echo "$jf_views" | jq -r '[.Items[].CollectionType] | sort | join(",")')" "movies,tvshows" "jellyfin views include movies and tvshows"

jf_movies=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items?IncludeItemTypes=Movie&limit=100")
STAR_ID=$(echo "$jf_movies" | jq -r '[.Items[] | select(.Name=="星际穿越 IMAX")][0].Id // empty')
test -n "$STAR_ID" && [ "$STAR_ID" != "null" ] || { echo "FAIL: jellyfin movie not found"; echo "$jf_movies"; exit 1; }
expect_eq "$(echo "$jf_movies" | jq -r --arg id "$STAR_ID" '[.Items[] | select(.Id==$id)][0].ProductionYear')" "2014" "jellyfin movie year from nfo"
expect_eq "$(echo "$jf_movies" | jq -r --arg id "$STAR_ID" '([.Items[] | select(.Id==$id)][0].PrimaryImageTag | length) > 0')" "true" "jellyfin movie has primary image tag"
jf_img=$(curl -sS -o "$JARS/jf_poster.jpg" -w '%{http_code} %{content_type}' -H "X-Emby-Token: $JF_TOKEN" "$BASE/Items/$STAR_ID/Images/Primary?maxWidth=300")
expect_eq "$jf_img" "200 image/jpeg" "jellyfin poster image served"
test "$(wc -c < "$JARS/jf_poster.jpg" | tr -d ' ')" -gt 0 || { echo "FAIL: jellyfin poster response empty"; exit 1; }
echo "OK: jellyfin poster response has bytes"

jf_series=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items?IncludeItemTypes=Series&limit=100")
SERIES_ID=$(echo "$jf_series" | jq -r '[.Items[] | select(.Name=="三体重置")][0].Id // empty')
test -n "$SERIES_ID" && [ "$SERIES_ID" != "null" ] || { echo "FAIL: jellyfin series not found"; echo "$jf_series"; exit 1; }
expect_eq "$(echo "$jf_series" | jq -r '.Items | length')" "1" "jellyfin series library lists one series"
jf_seasons=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Shows/$SERIES_ID/Seasons?UserId=$JF_UID")
expect_eq "$(echo "$jf_seasons" | jq -r '.Items | length')" "1" "jellyfin series lists one season"
expect_eq "$(echo "$jf_seasons" | jq -r '.Items[0].IndexNumber')" "1" "jellyfin season index is 1"
SEASON_ID=$(echo "$jf_seasons" | jq -r '.Items[0].Id')
test -n "$SEASON_ID" && [ "$SEASON_ID" != "null" ] || { echo "FAIL: jellyfin season id missing"; exit 1; }
jf_episodes=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Shows/$SERIES_ID/Episodes?SeasonId=$SEASON_ID&UserId=$JF_UID")
expect_eq "$(echo "$jf_episodes" | jq -r '.Items | length')" "2" "jellyfin season lists two episodes"
expect_eq "$(echo "$jf_episodes" | jq -r '[.Items[].IndexNumber] | sort | join(",")')" "1,2" "jellyfin episode indexes are 1 and 2"
EP_ID=$(echo "$jf_episodes" | jq -r '[.Items[] | select(.IndexNumber==1)][0].Id // empty')
test -n "$EP_ID" && [ "$EP_ID" != "null" ] || { echo "FAIL: jellyfin episode id missing"; exit 1; }

jf_pb=$(curl -sS -X POST -H "X-Emby-Token: $JF_TOKEN" -H "Content-Type: application/json" \
  -d '{}' "$BASE/Items/$EP_ID/PlaybackInfo?UserId=$JF_UID")
expect_eq "$(echo "$jf_pb" | jq -r '.MediaSources[0].SupportsDirectPlay')" "true" "jellyfin playback info supports direct play"
expect_eq "$(echo "$jf_pb" | jq -r '.MediaSources[0].SupportsTranscoding')" "false" "jellyfin playback info disables transcoding"
JF_PLAY_URL=$(echo "$jf_pb" | jq -r '.MediaSources[0].Path // empty')
echo "$JF_PLAY_URL" | grep -q '/api/play/u/' || { echo "FAIL: jellyfin playback path missing kuki play url"; echo "$jf_pb"; exit 1; }
echo "OK: jellyfin playback path uses kuki play url"
outjf=$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' -A 'Jellyfin/10.9' "$JF_PLAY_URL")
code="${outjf%% *}"
loc="${outjf#* }"
expect_eq "$code" "302" "jellyfin direct play path redirects (302)"
echo "$loc" | grep -q "mock.cdn.local" && echo "OK: jellyfin direct play redirects to user cloud link" || { echo "FAIL: unexpected jellyfin redirect '$loc'"; exit 1; }

code=$(curl -sS -o /dev/null -w '%{http_code}' -X POST -H "X-Emby-Token: $JF_TOKEN" -H "Content-Type: application/json" \
  -d "{\"ItemId\":\"$EP_ID\",\"PositionTicks\":123456789000,\"PlayedToCompletion\":false}" "$BASE/Sessions/Playing/Stopped")
expect_eq "$code" "204" "jellyfin playing stopped accepts progress"
jf_item=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items/$EP_ID")
expect_eq "$(echo "$jf_item" | jq -r .UserData.PlaybackPositionTicks)" "123456789000" "jellyfin progress persisted"
expect_eq "$(echo "$jf_item" | jq -r .UserData.Played)" "false" "jellyfin progress not marked played"
jf_resume=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items/Resume?limit=50")
expect_eq "$(echo "$jf_resume" | jq -r --arg id "$EP_ID" '[.Items[] | select(.Id==$id)] | length')" "1" "jellyfin resume lists in-progress item"

code=$(curl -sS -o /dev/null -w '%{http_code}' -X POST -H "X-Emby-Token: $JF_TOKEN" -H "Content-Type: application/json" \
  -d "{\"ItemId\":\"$EP_ID\",\"PositionTicks\":123456789000,\"PlayedToCompletion\":true}" "$BASE/Sessions/Playing/Stopped")
expect_eq "$code" "204" "jellyfin playing stopped accepts completion"
expect_eq "$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items/$EP_ID" | jq -r .UserData.Played)" "true" "jellyfin progress marked played"
jf_resume2=$(curl -sS -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/$JF_UID/Items/Resume?limit=50")
expect_eq "$(echo "$jf_resume2" | jq -r --arg id "$EP_ID" '[.Items[] | select(.Id==$id)] | length')" "0" "jellyfin resume hides played item"

code=$(curl -sS -o /dev/null -w '%{http_code}' -X POST -H "X-Emby-Token: $JF_TOKEN" "$BASE/Sessions/Logout")
expect_eq "$code" "204" "jellyfin logout succeeds"
code=$(curl -sS -o /dev/null -w '%{http_code}' -H "X-Emby-Token: $JF_TOKEN" "$BASE/Users/Me")
expect_eq "$code" "401" "jellyfin token invalid after logout"

delr=$(api "$ADMIN_JAR" DELETE "/api/strm/rules/$RULE1_ID")
expect_eq "$(echo "$delr" | jq -r .ok)" "true" "admin deletes ignore rule"
api "$ADMIN_JAR" DELETE "/api/strm/rules/$RULE2_ID" >/dev/null
api "$ADMIN_JAR" DELETE "/api/strm/rules/$RULE3_ID" >/dev/null
expect_eq "$(api "$ADMIN_JAR" GET /api/strm/rules | jq -r 'length')" "0" "all scrape rules deleted"
del_sjob=$(api "$ADMIN_JAR" DELETE "/api/strm/jobs/$SJOB_ID")
expect_eq "$(echo "$del_sjob" | jq -r .remote_untouched)" "true" "deleting scrape job leaves remote untouched"
restore=$(post_json "$ADMIN_JAR" PUT /api/strm/settings '{"movie_file_tpl":"{title} ({year})","tv_file_tpl":"{title} - S{season}E{episode}","unmatched_dir":"_未识别","download_poster":true}')
expect_eq "$(echo "$restore" | jq -r .download_poster)" "true" "strm scrape settings restored"
expect_eq "$(echo "$restore" | jq -r .movie_file_tpl)" "{title} ({year})" "movie file template restored"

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

# 14f. 支付 / 会员 / 余额（PAY_MOCK=true 演示渠道；支付宝当面付与易支付在 CI 未配置，不请求真实网关）
code=$(status_code "$ANON_JAR" GET /api/pay/catalog)
expect_eq "$code" "401" "anonymous cannot read pay catalog"
cat=$(api "$ALICE_JAR" GET /api/pay/catalog)
expect_eq "$(echo "$cat" | jq -r '.vip_packages | length >= 1')" "true" "catalog lists default vip packages"
expect_eq "$(echo "$cat" | jq -r '.topup_packages | length >= 1')" "true" "catalog lists default topup packages"
expect_eq "$(echo "$cat" | jq -r '.channels.mock')" "true" "mock pay channel enabled in CI"
expect_eq "$(echo "$cat" | jq -r '.balance_cents')" "0" "alice starts with zero balance"
expect_eq "$(echo "$cat" | jq -r '.vip_expires_at')" "null" "alice starts without vip"
TOPUP_ID=$(echo "$cat" | jq -r '[.topup_packages[] | select(.amount_cents==1000)][0].id')
test -n "$TOPUP_ID" && [ "$TOPUP_ID" != "null" ] || { echo "FAIL: default topup package missing"; exit 1; }
echo "OK: default topup package exists"

code=$(status_code "$ALICE_JAR" GET /api/pay/vip-packages)
expect_eq "$code" "403" "regular user cannot manage vip packages"
code=$(status_code "$ALICE_JAR" GET /api/pay/admin/orders)
expect_eq "$code" "403" "regular user cannot list all orders"
code=$(status_code "$ANON_JAR" GET "/api/pay/orders")
expect_eq "$code" "401" "anonymous cannot list orders"
code=$(status_code "$ADMIN_JAR" POST /api/pay/vip-packages '{"name":"坏套餐","days":0,"price_cents":100}')
expect_eq "$code" "400" "vip package rejects invalid days"
code=$(status_code "$ADMIN_JAR" POST /api/pay/topup-packages '{"label":"坏档位","amount_cents":0}')
expect_eq "$code" "400" "topup package rejects zero amount"

pkg=$(post_json "$ADMIN_JAR" POST /api/pay/vip-packages '{"name":"测试月卡","days":30,"price_cents":900,"description":"CI 测试套餐","enabled":true,"sort":5}')
VPKG_ID=$(echo "$pkg" | jq -r .id)
expect_eq "$(echo "$pkg" | jq -r .price_cents)" "900" "admin creates vip package"
pkg_upd=$(post_json "$ADMIN_JAR" PUT "/api/pay/vip-packages/$VPKG_ID" '{"name":"测试月卡","days":30,"price_cents":900,"description":"CI 测试套餐（更新）","enabled":true,"sort":5}')
expect_eq "$(echo "$pkg_upd" | jq -r .description)" "CI 测试套餐（更新）" "admin updates vip package"
tpkg=$(post_json "$ADMIN_JAR" POST /api/pay/topup-packages '{"label":"测试充值","amount_cents":500,"bonus_cents":50,"enabled":true,"sort":5}')
TPKG_ID=$(echo "$tpkg" | jq -r .id)
expect_eq "$(echo "$tpkg" | jq -r .bonus_cents)" "50" "admin creates topup package"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$TPKG_ID,\"channel\":\"mock\"}")
expect_eq "$code" "404" "cross-kind package id rejected"

code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"balance\"}")
expect_eq "$code" "400" "balance pay rejected when balance insufficient"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"topup\",\"package_id\":$TOPUP_ID,\"channel\":\"balance\"}")
expect_eq "$code" "400" "balance channel rejected for topup"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"alipay_f2f\"}")
expect_eq "$code" "400" "unconfigured alipay channel rejected"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"epay\"}")
expect_eq "$code" "400" "unconfigured epay channel rejected"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":999999,\"channel\":\"mock\"}")
expect_eq "$code" "404" "unknown package rejected"

# 充值订单（mock 渠道）→ 模拟支付 → 余额到账（幂等）
ord=$(post_json "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"topup\",\"package_id\":$TOPUP_ID,\"channel\":\"mock\"}")
ORD_NO=$(echo "$ord" | jq -r .order.order_no)
expect_eq "$(echo "$ord" | jq -r .pay_type)" "mock" "mock topup order created"
expect_eq "$(echo "$ord" | jq -r .order.status)" "pending" "new order pending"
expect_eq "$(echo "$ord" | jq -r .order.amount_cents)" "1000" "order amount comes from server package price"
pending=$(api "$ALICE_JAR" GET "/api/pay/orders/$ORD_NO")
expect_eq "$(echo "$pending" | jq -r .status)" "pending" "pending order not settled by polling"
code=$(status_code "$ANON_JAR" GET "/api/pay/orders/$ORD_NO")
expect_eq "$code" "401" "anonymous cannot view order"
code=$(status_code "$ANON_JAR" POST "/api/pay/orders/$ORD_NO/mock-pay" '{}')
expect_eq "$code" "401" "anonymous cannot mock-pay order"
paid=$(post_json "$ALICE_JAR" POST "/api/pay/orders/$ORD_NO/mock-pay" '{}')
expect_eq "$(echo "$paid" | jq -r .status)" "paid" "mock payment settles order"
expect_eq "$(echo "$paid" | jq -r '.trade_no | startswith("MOCK")')" "true" "mock trade no recorded"
paid2=$(post_json "$ALICE_JAR" POST "/api/pay/orders/$ORD_NO/mock-pay" '{}')
expect_eq "$(echo "$paid2" | jq -r .status)" "paid" "mock payment idempotent"
cat2=$(api "$ALICE_JAR" GET /api/pay/catalog)
expect_eq "$(echo "$cat2" | jq -r .balance_cents)" "1000" "balance credited exactly once (idempotent)"
expect_eq "$(echo "$cat2" | jq -r '.vip_expires_at')" "null" "topup does not activate vip"

# 余额支付购买 VIP（900 分）→ 余额剩 100，VIP 生效
vord=$(post_json "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"balance\"}")
expect_eq "$(echo "$vord" | jq -r .order.status)" "paid" "balance pays vip order immediately"
expect_eq "$(echo "$vord" | jq -r .order.channel)" "balance" "balance channel recorded"
cat3=$(api "$ALICE_JAR" GET /api/pay/catalog)
expect_eq "$(echo "$cat3" | jq -r .balance_cents)" "100" "balance deducted by vip price"
expect_eq "$(echo "$cat3" | jq -r '.vip_expires_at != null')" "true" "vip activated after purchase"

# 再次用 mock 渠道购买 VIP（续费，VIP 到期时间顺延，不动余额）
vip_mock=$(post_json "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"mock\"}")
VORD2=$(echo "$vip_mock" | jq -r .order.order_no)
expect_eq "$(echo "$vip_mock" | jq -r .order.status)" "pending" "mock vip order pending"
vip_paid=$(post_json "$ALICE_JAR" POST "/api/pay/orders/$VORD2/mock-pay" '{}')
expect_eq "$(echo "$vip_paid" | jq -r .status)" "paid" "mock pays vip order"
cat4=$(api "$ALICE_JAR" GET /api/pay/catalog)
expect_eq "$(echo "$cat4" | jq -r .balance_cents)" "100" "vip renewal via mock does not touch balance"
VIP1=$(echo "$cat3" | jq -r .vip_expires_at)
VIP2=$(echo "$cat4" | jq -r .vip_expires_at)
if [ "$VIP1" = "$VIP2" ] || [ "$(printf '%s\n%s\n' "$VIP1" "$VIP2" | sort | tail -n1)" != "$VIP2" ]; then
  echo "FAIL: vip expiry not extended ($VIP1 -> $VIP2)"; exit 1
fi
echo "OK: vip expiry extended after renewal"

# 我的订单 / 管理员订单（含状态过滤）
myo=$(api "$ALICE_JAR" GET /api/pay/orders)
expect_eq "$(echo "$myo" | jq -r 'length >= 3')" "true" "alice lists own orders"
all_orders=$(api "$ADMIN_JAR" GET "/api/pay/admin/orders?status=paid&page=1&limit=20")
expect_eq "$(echo "$all_orders" | jq -r '.items | length >= 3')" "true" "admin lists paid orders"
expect_eq "$(echo "$all_orders" | jq -r '.items | all(.status == "paid")')" "true" "order status filter works"

# 通知端点：未配置渠道 / 签名错误时返回 failure（不会被误结算），且无需 CSRF 头（靠验签保护）
nfy=$(curl -sS -X POST -H "Content-Type: application/x-www-form-urlencoded" -d "out_trade_no=$ORD_NO&trade_status=TRADE_SUCCESS&money=10.00&sign=bad" "$BASE/api/pay/notify/epay")
expect_eq "$nfy" "failure" "epay notify rejected without valid signature/config"
nfy2=$(curl -sS -X POST -H "Content-Type: application/x-www-form-urlencoded" -d "out_trade_no=$ORD_NO&trade_status=TRADE_SUCCESS&total_amount=10.00&sign=bad" "$BASE/api/pay/notify/alipay")
expect_eq "$nfy2" "failure" "alipay notify rejected without valid signature/config"

# 删除测试套餐后不可再下单
dvp=$(api "$ADMIN_JAR" DELETE "/api/pay/vip-packages/$VPKG_ID")
expect_eq "$(echo "$dvp" | jq -r .ok)" "true" "admin deletes vip package"
dtp=$(api "$ADMIN_JAR" DELETE "/api/pay/topup-packages/$TPKG_ID")
expect_eq "$(echo "$dtp" | jq -r .ok)" "true" "admin deletes topup package"
code=$(status_code "$ALICE_JAR" POST /api/pay/orders "{\"kind\":\"vip\",\"package_id\":$VPKG_ID,\"channel\":\"mock\"}")
expect_eq "$code" "404" "order for deleted package rejected"
expect_eq "$(api "$ADMIN_JAR" GET /api/pay/catalog | jq -r .balance_cents)" "0" "admin catalog reads own wallet (sanity)"

# 14g. 数据库功能区已收缩：仅保留备份/恢复，高风险接口应全部不存在（404）
for db_removed_path in /api/db/overview /api/db/tables /api/db/sessions /api/db/connection; do
  code=$(status_code "$ADMIN_JAR" GET "$db_removed_path")
  expect_eq "$code" "404" "removed db endpoint $db_removed_path"
done
code=$(status_code "$ADMIN_JAR" POST /api/db/query '{"sql":"SELECT 1"}')
expect_eq "$code" "404" "removed SQL query endpoint"
code=$(status_code "$ADMIN_JAR" POST /api/db/maintenance '{"action":"analyze_all"}')
expect_eq "$code" "404" "removed db maintenance endpoint"
code=$(status_code "$ADMIN_JAR" POST /api/db/connection/save '{"host":"127.0.0.1","port":5432,"database":"kuki","user":"postgres","password":"postgres"}')
expect_eq "$code" "404" "removed db connection save endpoint"

# 14h. 备份与恢复（仅 db:manage 管理员；禁止缓存；恢复需显式确认并自动备份当前整库）
TMP_BAK="$(mktemp -d)"
BACKUP_HDR="$TMP_BAK/backup.headers"
code=$(status_code "$ALICE_JAR" GET /api/db/backup)
expect_eq "$code" "403" "regular user cannot download backup"
code=$(status_code "$ANON_JAR" GET /api/db/backup)
expect_eq "$code" "401" "anonymous cannot download backup"
code=$(curl -sS -D "$BACKUP_HDR" -o "$TMP_BAK/api-backup.json" -w '%{http_code}' -b "$ADMIN_JAR" -H "x-requested-with: kuki" "$BASE/api/db/backup")
expect_eq "$code" "200" "admin downloads backup"
grep -qi '^cache-control:.*no-store' "$BACKUP_HDR" && echo "OK: backup cache-control no-store" || { echo "FAIL: backup cache-control missing"; cat "$BACKUP_HDR"; exit 1; }
grep -qi '^pragma:.*no-cache' "$BACKUP_HDR" && echo "OK: backup pragma no-cache" || { echo "FAIL: backup pragma missing"; exit 1; }
grep -qi '^x-content-type-options:.*nosniff' "$BACKUP_HDR" && echo "OK: backup nosniff" || { echo "FAIL: backup nosniff missing"; exit 1; }
grep -qi '^content-disposition:.*attachment' "$BACKUP_HDR" && echo "OK: backup attachment disposition" || { echo "FAIL: backup disposition missing"; exit 1; }
bk=$(cat "$TMP_BAK/api-backup.json")
expect_eq "$(echo "$bk" | jq -r .format)" "kuki-backup" "backup has format marker"
expect_eq "$(echo "$bk" | jq -r .version)" "1" "backup has version"
expect_eq "$(echo "$bk" | jq -r '([.tables[].name] | index("roles")) < ([.tables[].name] | index("user_roles"))')" "true" "backup orders tables by foreign keys"
code=$(status_code "$ALICE_JAR" POST /api/db/restore '{"content":"SELECT 1","format":"sql","confirm":true}')
expect_eq "$code" "403" "regular user cannot restore backup"

RESTORE_NO_CONFIRM=$(jq -n --rawfile b "$TMP_BAK/api-backup.json" '{content:$b,format:"json"}')
code=$(status_code "$ADMIN_JAR" POST /api/db/restore "$RESTORE_NO_CONFIRM")
expect_eq "$code" "400" "restore requires explicit confirmation"
code=$(status_code "$ADMIN_JAR" POST /api/db/restore '{"content":"{not-json","format":"json","confirm":true}')
expect_eq "$code" "400" "invalid json backup rejected"
code=$(status_code "$ADMIN_JAR" POST /api/db/restore '{"content":"   ","format":"auto","confirm":true}')
expect_eq "$code" "400" "empty restore content rejected"

# 通过用户 API 修改 bob 邮箱 → 用刚下载的 JSON 备份覆盖恢复 → 邮箱回滚，并自动生成恢复前备份
mod_bob=$(post_json "$ADMIN_JAR" PATCH "/api/users/$BOB_ID" '{"email":"restore-api@example.com"}')
expect_eq "$(echo "$mod_bob" | jq -r .email)" "restore-api@example.com" "bob email modified before api restore"
RESTORE_JSON=$(jq -n --rawfile b "$TMP_BAK/api-backup.json" '{content:$b,format:"json",confirm:true}')
RESTORE_HDR="$TMP_BAK/restore.headers"
rs=$(curl -sS -D "$RESTORE_HDR" -b "$ADMIN_JAR" -c "$ADMIN_JAR" -H "Content-Type: application/json" -H "x-requested-with: kuki" -X POST -d "$RESTORE_JSON" "$BASE/api/db/restore")
expect_eq "$(echo "$rs" | jq -r .ok)" "true" "admin restores json backup via api"
expect_eq "$(echo "$rs" | jq -r '.tables >= 5')" "true" "restore reports restored tables"
grep -qi '^cache-control:.*no-store' "$RESTORE_HDR" && echo "OK: restore cache-control no-store" || { echo "FAIL: restore cache-control missing"; cat "$RESTORE_HDR"; exit 1; }
PRE_BACKUP=$(echo "$rs" | jq -r .pre_restore_backup)
echo "$PRE_BACKUP" | grep -q 'pre-restore-.*\.json$' && echo "OK: pre-restore backup path returned" || { echo "FAIL: missing pre-restore backup path ($PRE_BACKUP)"; exit 1; }
test -s "$PRE_BACKUP" && echo "OK: pre-restore backup file exists" || { echo "FAIL: pre-restore backup file missing ($PRE_BACKUP)"; exit 1; }
after_api=$(api "$ADMIN_JAR" GET "/api/users/$BOB_ID")
expect_eq "$(echo "$after_api" | jq -r .email)" "bob@example.com" "api restore rolled back bob email"

# CLI：backup / restore（与面板相同格式；CLI 恢复前同样自动备份当前整库）
"$BIN" backup "$TMP_BAK/cli-backup.json" >/dev/null 2>&1
expect_eq "$(jq -r .format "$TMP_BAK/cli-backup.json")" "kuki-backup" "cli backup writes valid json"
mod_bob_cli=$(post_json "$ADMIN_JAR" PATCH "/api/users/$BOB_ID" '{"email":"restore-cli@example.com"}')
expect_eq "$(echo "$mod_bob_cli" | jq -r .email)" "restore-cli@example.com" "bob email modified before cli restore"
"$BIN" restore "$TMP_BAK/cli-backup.json" >"$TMP_BAK/cli-restore.out" 2>&1
grep -q '恢复前自动备份' "$TMP_BAK/cli-restore.out" && echo "OK: cli restore auto backup announced" || { echo "FAIL: cli restore did not announce pre-restore backup"; cat "$TMP_BAK/cli-restore.out"; exit 1; }
after_cli=$(api "$ADMIN_JAR" GET "/api/users/$BOB_ID")
expect_eq "$(echo "$after_cli" | jq -r .email)" "bob@example.com" "cli restore rolled back bob email"

# SQL 文件只允许通过恢复功能导入；用备份接口验证结果，再用 JSON 备份回滚临时表
SQL_FILE="$TMP_BAK/restore.sql"
cat > "$SQL_FILE" <<'SQL'
CREATE TABLE public.db_sql_restore_tmp (id serial PRIMARY KEY, note text);
INSERT INTO public.db_sql_restore_tmp (note) VALUES ('from-sql');
SQL
SQL_PAYLOAD=$(jq -n --rawfile s "$SQL_FILE" '{content:$s,format:"sql",confirm:true}')
sr=$(post_json "$ADMIN_JAR" POST /api/db/restore "$SQL_PAYLOAD")
expect_eq "$(echo "$sr" | jq -r .format)" "sql" "sql file restore executes statements"
bk_after_sql=$(api "$ADMIN_JAR" GET /api/db/backup)
expect_eq "$(echo "$bk_after_sql" | jq -r '[.tables[] | select(.name=="db_sql_restore_tmp")][0].rows[0].note')" "from-sql" "sql restore created table and row"
DROP_SQL_PAYLOAD=$(jq -n --arg s "DROP TABLE public.db_sql_restore_tmp;" '{content:$s,format:"sql",confirm:true}')
drop_rs=$(post_json "$ADMIN_JAR" POST /api/db/restore "$DROP_SQL_PAYLOAD")
expect_eq "$(echo "$drop_rs" | jq -r .ok)" "true" "sql restore can run drop statement"
bk_final=$(api "$ADMIN_JAR" GET /api/db/backup)
expect_eq "$(echo "$bk_final" | jq -r '[.tables[] | select(.name=="db_sql_restore_tmp")] | length')" "0" "sql restore drops sql test table"
# 最终恢复已覆盖 audit_logs：回补 db.backup / db.restore / db.restore_failed 审计事件
code=$(status_code "$ADMIN_JAR" POST /api/db/restore '{"content":"{not-json","format":"json","confirm":true}')
expect_eq "$code" "400" "invalid json backup rejected after final restore"
rm -rf "$TMP_BAK"

# 14j. 播放器对接：Emby（EMBY_MOCK=true 演示响应）+ Infuse/SenPlayer/Hills 模板 + 签名播放链接（免登录 302 直链）
p=$(api "$ALICE_JAR" GET /api/players)
expect_eq "$(echo "$p" | jq -r '[.[] | select(.provider=="emby")] | length')" "1" "players list includes emby"
expect_eq "$(echo "$p" | jq -r '[.[] | select(.provider=="infuse")][0].deep_link_template | startswith("infuse://")')" "true" "infuse default deep link template"
expect_eq "$(echo "$p" | jq -r '[.[] | select(.provider=="senplayer")] | length')" "1" "players list includes senplayer"
expect_eq "$(echo "$p" | jq -r '[.[] | select(.provider=="hills")] | length')" "1" "players list includes hills"
expect_eq "$(echo "$p" | jq -r '[.[] | select(.provider=="generic")] | length')" "1" "players list includes generic"
expect_eq "$(echo "$p" | jq -r 'all(.has_api_key == false)')" "true" "regular user does not see api key flags"
code=$(status_code "$ALICE_JAR" PUT /api/players/emby '{"name":"Emby","enabled":true}')
expect_eq "$code" "403" "regular user cannot update players"
code=$(status_code "$ALICE_JAR" POST /api/players/emby/test '{}')
expect_eq "$code" "403" "regular user cannot test emby"
code=$(status_code "$ALICE_JAR" GET /api/players/emby/libraries)
expect_eq "$code" "403" "regular user cannot list emby libraries"
code=$(status_code "$ADMIN_JAR" PUT /api/players/unknown '{"name":"x"}')
expect_eq "$code" "400" "unknown player provider rejected"
code=$(status_code "$ADMIN_JAR" PUT /api/players/emby '{"name":"Emby","enabled":true,"base_url":"ftp://bad"}')
expect_eq "$code" "400" "invalid player base url rejected"

# 管理员：保存 Emby 配置（API Key 加密存储、不回显）→ 演示模式测试连接 / 媒体库 / 扫描 / 会话
upd=$(post_json "$ADMIN_JAR" PUT /api/players/emby '{"name":"Emby","description":"家庭 Emby","enabled":true,"base_url":"http://emby.local:8096","deep_link_template":"","sort":10,"api_key":"emby-secret-key-123"}')
expect_eq "$(echo "$upd" | jq -r .has_api_key)" "true" "admin saves emby api key (encrypted)"
expect_eq "$(echo "$upd" | jq -r '.base_url')" "http://emby.local:8096" "admin saves emby base url"
expect_eq "$(echo "$upd" | jq -r 'has("api_key") | not')" "true" "emby api key never echoed"
et=$(post_json "$ADMIN_JAR" POST /api/players/emby/test '{}')
expect_eq "$(echo "$et" | jq -r .ok)" "true" "emby test connection (mock)"
expect_eq "$(echo "$et" | jq -r .mock)" "true" "emby test uses mock mode in CI"
expect_eq "$(echo "$et" | jq -r '.version | length > 0')" "true" "emby test reports version"
el=$(api "$ADMIN_JAR" GET /api/players/emby/libraries)
expect_eq "$(echo "$el" | jq -r '.items | length >= 1')" "true" "emby lists libraries (mock)"
er=$(post_json "$ADMIN_JAR" POST /api/players/emby/refresh '{}')
expect_eq "$(echo "$er" | jq -r .ok)" "true" "emby triggers library refresh (mock)"
es=$(api "$ADMIN_JAR" GET /api/players/emby/sessions)
expect_eq "$(echo "$es" | jq -r '.items | type')" "array" "emby sessions returns array (mock)"
upd2=$(post_json "$ADMIN_JAR" PUT /api/players/emby '{"name":"Emby","description":"家庭 Emby","enabled":true,"base_url":"http://emby.local:8096","deep_link_template":"","sort":10}')
expect_eq "$(echo "$upd2" | jq -r .has_api_key)" "true" "emby api key kept when omitted"
upd3=$(post_json "$ADMIN_JAR" PUT /api/players/senplayer '{"name":"SenPlayer","description":"自定义 Scheme","enabled":true,"base_url":"","deep_link_template":"senplayer://play?url={encoded_url}","sort":30}')
expect_eq "$(echo "$upd3" | jq -r .deep_link_template)" "senplayer://play?url={encoded_url}" "admin configures senplayer template"
upd4=$(post_json "$ADMIN_JAR" PUT /api/players/hills '{"name":"Hills","description":"自定义 Scheme","enabled":true,"base_url":"","deep_link_template":"hills://play?url={encoded_url}","sort":40}')
expect_eq "$(echo "$upd4" | jq -r .deep_link_template)" "hills://play?url={encoded_url}" "admin configures hills template"

# 签名播放链接：需先把资源转存到本人网盘（alice 仍绑定 123 CK）
pm=$(post_json "$ADMIN_JAR" POST /api/media '{"title":"播放器测试资源","category":"电影","provider":"123","share_url":"https://www.123pan.com/s/player1","access_code":"","description":"播放器对接测试"}')
PM_ID=$(echo "$pm" | jq -r .id)
code=$(status_code "$ALICE_JAR" POST /api/play/links "{\"media_id\":$PM_ID}")
expect_eq "$code" "400" "play link rejected before transfer"
tr2=$(post_json "$ALICE_JAR" POST "/api/media/$PM_ID/transfer" '{}')
expect_eq "$(echo "$tr2" | jq -r .ok)" "true" "alice transfers media for player link"
plink=$(post_json "$ALICE_JAR" POST /api/play/links "{\"media_id\":$PM_ID,\"ttl_secs\":600}")
expect_eq "$(echo "$plink" | jq -r .ok)" "true" "alice creates signed play link"
expect_eq "$(echo "$plink" | jq -r '.url | contains("/api/play/")')" "true" "signed play link points to panel play endpoint"
expect_eq "$(echo "$plink" | jq -r .expires_in)" "600" "signed play link honours ttl"
expect_eq "$(echo "$plink" | jq -r '[.players[] | select(.provider=="infuse")][0].deep_link | startswith("infuse://x-callback-url/play?url=")')" "true" "infuse deep link generated"
expect_eq "$(echo "$plink" | jq -r '[.players[] | select(.provider=="senplayer")][0].deep_link | startswith("senplayer://play?url=")')" "true" "senplayer deep link generated from custom template"
expect_eq "$(echo "$plink" | jq -r '[.players[] | select(.provider=="hills")][0].deep_link | startswith("hills://play?url=")')" "true" "hills deep link generated from custom template"
expect_eq "$(echo "$plink" | jq -r '[.players[] | select(.provider=="emby")][0].base_url')" "http://emby.local:8096" "emby server url exposed to users"
PLAY_TOKEN=$(echo "$plink" | jq -r .token)
# 外部播放器免登录访问签名链接 → 302 跳转到网盘直链（mock 驱动）
code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/play/$PLAY_TOKEN")
expect_eq "$code" "302" "public signed play link redirects without cookies"
loc=$(curl -s -o /dev/null -w '%{redirect_url}' "$BASE/api/play/$PLAY_TOKEN")
echo "$loc" | grep -q "mock.cdn.local" && echo "OK: signed play link redirects to cloud play url" || { echo "FAIL: unexpected redirect '$loc'"; exit 1; }
code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/play/not-a-valid-token")
expect_eq "$code" "401" "malformed signed play token rejected"
code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/play/${PLAY_TOKEN}x")
expect_eq "$code" "401" "modified signed play token rejected"
# 清理网盘副本后旧链接立即失效：alice 看完 → 清理 → 旧链接 404
post_json "$ALICE_JAR" POST "/api/media/$PM_ID/watched" '{}' >/dev/null
post_json "$ALICE_JAR" POST "/api/media/$PM_ID/cleanup" '{}' >/dev/null
code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/play/$PLAY_TOKEN")
expect_eq "$code" "404" "signed play link invalid after cleanup"
# 14k. STRM 资源分享（直接按本地挂载 / STRM 记录）：面板用挂载所属管理员的 CK 为源文件自动创建分享并缓存
#      → 用用户自己的 CK 转存到用户网盘 → 302 播放；看完清理只删用户网盘副本，管理员源文件与磁盘 .strm 全程不动
PLAY_LOCAL="${STRM_ROOT_DIR:-strm_library}/play"
rm -rf "$PLAY_LOCAL"
pmount=$(post_json "$ADMIN_JAR" POST /api/mounts '{"name":"115 播放测试库","provider":"115","remote_root":"0","mount_path":"/115-播放"}')
PLAY_MOUNT_ID=$(echo "$pmount" | jq -r .id)
expect_eq "$(echo "$pmount" | jq -r .status)" "mounted" "admin creates 115 mount for playback test"
pjob_body=$(printf '{"name":"115 用户播放测试","mount_id":%s,"local_dir":"play","scrape_tmdb":false,"schedule_mode":"manual","realtime":false,"enabled":true}' "$PLAY_MOUNT_ID")
pjob=$(post_json "$ADMIN_JAR" POST /api/strm/jobs "$pjob_body")
# 本地目录与已有任务重叠（相同或父子目录）会被拒绝，避免同步/删除时互相清理 .strm 文件
dup_body=$(printf '{"name":"重叠目录任务","mount_id":%s,"local_dir":"play/sub","scrape_tmdb":false,"schedule_mode":"manual","realtime":false,"enabled":true}' "$PLAY_MOUNT_ID")
code=$(status_code "$ADMIN_JAR" POST /api/strm/jobs "$dup_body")
expect_eq "$code" "409" "overlapping strm local_dir rejected"
PJOB_ID=$(echo "$pjob" | jq -r .id)
prun=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$PJOB_ID/run" '{}')
expect_eq "$(echo "$prun" | jq -r .generated)" "4" "playback strm job generates 4 strm files"
expect_eq "$(find "$PLAY_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "4" "4 strm files on disk for playback test"
hash_before=$(cd "$PLAY_LOCAL" && find . -type f -name '*.strm' | sort | xargs sha256sum | sha256sum | awk '{print $1}')
echo "OK: strm file hashes recorded"
media_count_before=$(api "$ADMIN_JAR" GET /api/media | jq -r 'length')

# 新建普通用户 player_u（走注册接口，自动获得默认 user 角色即 media:read，并自动登录），再绑定该用户自己的 115 网盘 CK
PJAR="$JARS/player.jar"; touch "$PJAR"
pplayer=$(post_json "$PJAR" POST /api/auth/register '{"username":"player_u","email":"player_u@example.com","password":"Player@12345"}')
PUSER_ID=$(echo "$pplayer" | jq -r .id)
expect_eq "$(echo "$pplayer" | jq -r .username)" "player_u" "player user registers"
expect_eq "$(echo "$pplayer" | jq -r '.permissions | join(",")')" "media:read" "player user has media:read"
pbind=$(post_json "$PJAR" PUT /api/me/cloud/115 '{"cookie":"UID=90002_Player; CID=playercid123; SEID=playerseid456"}')
expect_eq "$(echo "$pbind" | jq -r .provider)" "115" "player user binds own 115 cookie"

# 用户获取自己的 STRM 播放地址列表（分享源来自本地挂载 / STRM 记录，无需管理员另行发布资源）
splay=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay" | jq -r .ok)" "true" "user lists own strm playback urls"
PLAY_KEY=$(echo "$splay" | jq -r .play_key)
expect_eq "$(echo "$splay" | jq -r '.base_url | contains("/api/play/u/")')" "true" "strm playback base url uses personal play key"
expect_eq "$(echo "$splay" | jq -r '.items | length')" "4" "strm playback list shows 4 items"
expect_eq "$(echo "$splay" | jq -r '.items[0].share_ready')" "true" "share link prewarmed during sync"
expect_eq "$(echo "$splay" | jq -r '.items[0].share_state')" "ready" "share state ready after prewarm"
expect_eq "$(echo "$splay" | jq -r '.items[0].receipt_status // "none"')" "none" "no user cloud copy before first play"
STRM_ITEM_ID=$(echo "$splay" | jq -r '[.items[] | select(.remote_name | contains("流浪地球"))][0].strm_file_id')
STRM_OTHER_ID=$(echo "$splay" | jq -r '[.items[] | select(.remote_name | contains("星际穿越"))][0].strm_file_id')
STRM_THIRD_ID=$(echo "$splay" | jq -r '[.items[] | select(.remote_name | contains("三体.S01E01"))][0].strm_file_id')
test -n "$STRM_THIRD_ID" && [ "$STRM_THIRD_ID" != "null" ] || { echo "FAIL: strm item for 三体.S01E01 not found"; exit 1; }
test -n "$STRM_ITEM_ID" && [ "$STRM_ITEM_ID" != "null" ] || { echo "FAIL: strm item for 流浪地球 not found"; exit 1; }
test -n "$STRM_OTHER_ID" && [ "$STRM_OTHER_ID" != "null" ] || { echo "FAIL: strm item for 星际穿越 not found"; exit 1; }

# 未在自己的网盘生成副本之前：看完 / 清理 都应被拒绝
code=$(status_code "$PJAR" POST "/api/play/strm/$STRM_OTHER_ID/watched" '{}')
expect_eq "$code" "400" "watched rejected without own cloud copy"
code=$(status_code "$PJAR" POST "/api/play/strm/$STRM_OTHER_ID/cleanup" '{}')
expect_eq "$code" "400" "cleanup rejected without own cloud copy"

# 首次播放：面板用管理员 CK 为 STRM 对应的网盘源文件自动创建分享 → 用户 CK 自动转存到用户自己的网盘 → 302 直链
PLAY_URL1="$BASE/api/play/u/$PLAY_KEY/strm/$STRM_ITEM_ID"
out1=$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' -A 'Infuse/7.6' "$PLAY_URL1")
code="${out1%% *}"
loc="${out1#* }"
expect_eq "$code" "302" "strm play url redirects (302) without login"
echo "$loc" | grep -q "mock.cdn.local" && echo "OK: strm play redirects to user cloud direct link" || { echo "FAIL: unexpected redirect '$loc'"; exit 1; }
expect_eq "$(cd "$PLAY_LOCAL" && find . -type f -name '*.strm' | sort | xargs sha256sum | sha256sum | awk '{print $1}')" "$hash_before" "playback never touches strm files on disk"

# 播放记录 + 自动分享缓存 + 用户网盘副本收据
prec=$(api "$PJAR" GET /api/play/records)
expect_eq "$(echo "$prec" | jq -r .scope)" "own" "play records scope is own for regular user"
expect_eq "$(echo "$prec" | jq -r '.items[0].status')" "played" "play record stored as played"
expect_eq "$(echo "$prec" | jq -r '.items[0].client')" "Infuse" "play record classifies player client"
expect_eq "$(echo "$prec" | jq -r '.items[0].username')" "player_u" "play record stores username"
expect_eq "$(echo "$prec" | jq -r '.items[0].provider')" "115" "play record stores provider"
expect_eq "$(echo "$prec" | jq -r '.items[0].title | contains("流浪地球")')" "true" "play record title comes from local strm"
expect_eq "$(echo "$prec" | jq -r '.items[0].strm_file_id')" "$STRM_ITEM_ID" "play record links strm file id"
expect_eq "$(echo "$prec" | jq -r '.items[0].detail | contains("自动转存")')" "true" "first play auto-transferred share to user cloud"
splay2=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay2" | jq -r --argjson sid "$STRM_ITEM_ID" '[.items[] | select(.strm_file_id==$sid)][0].share_ready')" "true" "share link auto-created from local strm and cached"
expect_eq "$(echo "$splay2" | jq -r --argjson sid "$STRM_ITEM_ID" '[.items[] | select(.strm_file_id==$sid)][0].receipt_status')" "received" "user cloud copy receipt recorded"

# 重新同步同一任务：STRM 记录 id 保持不变（播放地址、分享缓存、用户副本收据都保留），二次播放复用用户网盘副本
rerun=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$PJOB_ID/run" '{}')
expect_eq "$(echo "$rerun" | jq -r .generated)" "4" "strm resync refreshes 4 files"
expect_eq "$(find "$PLAY_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "4" "strm resync keeps 4 files on disk"
splay3=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay3" | jq -r --argjson sid "$STRM_ITEM_ID" '[.items[] | select(.strm_file_id==$sid)][0].share_ready')" "true" "share cache kept after resync"
expect_eq "$(echo "$splay3" | jq -r --argjson sid "$STRM_ITEM_ID" '[.items[] | select(.strm_file_id==$sid)][0].receipt_status')" "received" "user copy receipt kept after resync"
loc2=$(curl -s -o /dev/null -w '%{redirect_url}' -A 'SenPlayer/2.1' "$PLAY_URL1")
echo "$loc2" | grep -q "mock.cdn.local" && echo "OK: second strm play reuses own cloud copy" || { echo "FAIL: unexpected second redirect '$loc2'"; exit 1; }
prec2=$(api "$PJAR" GET /api/play/records)
expect_eq "$(echo "$prec2" | jq -r '.total')" "2" "second play recorded"
expect_eq "$(echo "$prec2" | jq -r '[.items[] | select(.client=="SenPlayer")][0].detail | contains("复用")')" "true" "second play reuses existing user cloud copy"

# 管理员可见全站播放记录
arec=$(api "$ADMIN_JAR" GET /api/play/records)
expect_eq "$(echo "$arec" | jq -r .scope)" "all" "admin play records scope is all"
expect_eq "$(echo "$arec" | jq -r '[.items[] | select(.username=="player_u")] | length')" "2" "admin sees player records"

# 看完 → 清理：只删除用户自己网盘里的副本；管理员网盘的源文件保持不变
watched=$(post_json "$PJAR" POST "/api/play/strm/$STRM_ITEM_ID/watched" '{}')
expect_eq "$(echo "$watched" | jq -r .status)" "watched" "user marks strm copy watched"
clean=$(post_json "$PJAR" POST "/api/play/strm/$STRM_ITEM_ID/cleanup" '{}')
expect_eq "$(echo "$clean" | jq -r .ok)" "true" "user cleans own cloud copy"
expect_eq "$(echo "$clean" | jq -r .remote_deleted)" "true" "cleanup deletes user cloud copy"
expect_eq "$(echo "$clean" | jq -r .admin_source_untouched)" "true" "cleanup keeps admin source untouched"
splay4=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay4" | jq -r --argjson sid "$STRM_ITEM_ID" '[.items[] | select(.strm_file_id==$sid)][0].receipt_status')" "cleaned" "receipt marked cleaned after cleanup"
code=$(status_code "$PJAR" POST "/api/play/strm/$STRM_ITEM_ID/cleanup" '{}')
expect_eq "$code" "400" "second cleanup rejected (already cleaned)"

# 清理后再次播放：重新用用户 CK 自动转存（说明用户网盘副本确实已被清理）
loc3=$(curl -s -o /dev/null -w '%{redirect_url}' -A 'VLC/3.0.20' "$PLAY_URL1")
echo "$loc3" | grep -q "mock.cdn.local" && echo "OK: strm play re-transfers after cleanup" || { echo "FAIL: unexpected third redirect '$loc3'"; exit 1; }
prec3=$(api "$PJAR" GET /api/play/records)
expect_eq "$(echo "$prec3" | jq -r '.total')" "3" "third play recorded after cleanup"
expect_eq "$(echo "$prec3" | jq -r '[.items[] | select(.client=="VLC")][0].detail | contains("自动转存")')" "true" "re-transfer after cleanup reuses cached admin share link"

# 重置播放密钥：旧 STRM 播放地址立即失效，新地址可用（不触碰 .strm 文件）
rot=$(post_json "$PJAR" POST /api/play/key/rotate '{}')
NEW_KEY=$(echo "$rot" | jq -r .play_key)
test -n "$NEW_KEY" && [ "$NEW_KEY" != "$PLAY_KEY" ] && [ "$NEW_KEY" != "null" ] || { echo "FAIL: play key not rotated"; exit 1; }
echo "OK: play key rotated"
code=$(curl -s -o /dev/null -w '%{http_code}' -A 'Infuse/7.6' "$PLAY_URL1")
expect_eq "$code" "403" "old strm play url rejected after key rotate"
code=$(curl -s -o /dev/null -w '%{http_code}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_ITEM_ID")
expect_eq "$code" "302" "new strm play url works after key rotate"

# STRM 分享完全基于本地挂载 / STRM 记录，不产出也不依赖管理员手工发布的影视资源
expect_eq "$(api "$ADMIN_JAR" GET /api/media | jq -r 'length')" "$media_count_before" "strm sharing does not create media resources"

# 管理员手动预热：已就绪的分享不会重复创建
prewarm=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$PJOB_ID/prewarm" '{}')
expect_eq "$(echo "$prewarm" | jq -r .prewarmed)" "0" "manual prewarm does not duplicate ready shares"
expect_eq "$(echo "$prewarm" | jq -r .failed)" "0" "manual prewarm has no failures"
code=$(status_code "$PJAR" POST "/api/strm/jobs/$PJOB_ID/prewarm" '{}')
expect_eq "$code" "403" "regular user cannot prewarm shares"

# 14k-2. 分享状态机深测（真实数据库状态驱动）：pending 冷却 → 503 + Retry-After；冷却结束复用缓存恢复播放；
#        创建失败（管理员 CK 未绑定）失败状态真正写入数据库 → 冷却期 503 → 管理员重绑后手动预热恢复
STRM_STATE_BAK="$JARS/strm-state.json"
api "$ADMIN_JAR" GET /api/db/backup > "$STRM_STATE_BAK"
jq --argjson sid "$STRM_OTHER_ID" '(.tables[] | select(.name=="strm_files") | .rows[] | select(.id == $sid)) |= (.share_state = "pending" | .share_error = "pending-test" | .share_next_retry_at = "2999-01-01T00:00:00Z")' "$STRM_STATE_BAK" > "$STRM_STATE_BAK.pending"
dbp=$(post_json "$ADMIN_JAR" POST /api/db/restore "$(jq -n --rawfile b "$STRM_STATE_BAK.pending" '{content:$b,format:"json",confirm:true}')")
expect_eq "$(echo "$dbp" | jq -r .ok)" "true" "smoke sets strm share pending cooldown via backup restore"
outp=$(curl -s -o /dev/null -w '%{http_code} %header{retry-after}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_OTHER_ID")
code="${outp%% *}"
ra="${outp#* }"
expect_eq "$code" "503" "pending share cooldown returns 503 without hitting cloud api"
if [ -n "$ra" ] && [ "$ra" -ge 1 ] 2>/dev/null; then echo "OK: pending retry-after header=$ra"; else echo "FAIL: missing/invalid Retry-After header on pending share ($ra)"; exit 1; fi
api "$ADMIN_JAR" GET /api/db/backup > "$STRM_STATE_BAK"
jq --argjson sid "$STRM_OTHER_ID" '(.tables[] | select(.name=="strm_files") | .rows[] | select(.id == $sid)) |= (.share_next_retry_at = "2000-01-01T00:00:00Z")' "$STRM_STATE_BAK" > "$STRM_STATE_BAK.expired"
dbp2=$(post_json "$ADMIN_JAR" POST /api/db/restore "$(jq -n --rawfile b "$STRM_STATE_BAK.expired" '{content:$b,format:"json",confirm:true}')")
expect_eq "$(echo "$dbp2" | jq -r .ok)" "true" "smoke clears pending cooldown via backup restore"
loc4=$(curl -s -o /dev/null -w '%{redirect_url}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_OTHER_ID")
echo "$loc4" | grep -q "mock.cdn.local" && echo "OK: strm play recovers after pending cooldown" || { echo "FAIL: unexpected redirect '$loc4'"; exit 1; }

# 分享创建失败路径（管理员未绑定 115 CK）：失败状态/退避冷却必须真正写入数据库，不能每次播放都重打网盘接口
api "$ADMIN_JAR" GET /api/db/backup > "$STRM_STATE_BAK"
jq --argjson sid "$STRM_THIRD_ID" '(.tables[] | select(.name=="strm_files") | .rows[] | select(.id == $sid)) |= (.share_state = "none" | .share_url = "" | .access_code = "" | .share_error = "" | .share_attempts = 0 | .share_next_retry_at = null)' "$STRM_STATE_BAK" > "$STRM_STATE_BAK.reset"
dbr=$(post_json "$ADMIN_JAR" POST /api/db/restore "$(jq -n --rawfile b "$STRM_STATE_BAK.reset" '{content:$b,format:"json",confirm:true}')")
expect_eq "$(echo "$dbr" | jq -r .ok)" "true" "smoke resets third strm share state via backup restore"
unbind=$(api "$ADMIN_JAR" DELETE /api/me/cloud/115)
expect_eq "$(echo "$unbind" | jq -r .ok)" "true" "admin unbinds 115 cookie before share failure test"
code=$(curl -s -o /dev/null -w '%{http_code}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_THIRD_ID")
expect_eq "$code" "400" "share creation fails when admin ck missing"
splay7=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay7" | jq -r --argjson sid "$STRM_THIRD_ID" '[.items[] | select(.strm_file_id==$sid)][0].share_state')" "failed" "share failure state persisted to database"
expect_eq "$(echo "$splay7" | jq -r --argjson sid "$STRM_THIRD_ID" '[.items[] | select(.strm_file_id==$sid)][0].share_error | length > 0')" "true" "share failure error persisted to database"
outp2=$(curl -s -o /dev/null -w '%{http_code} %header{retry-after}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_THIRD_ID")
code="${outp2%% *}"
ra2="${outp2#* }"
expect_eq "$code" "503" "failed share cooldown returns 503 immediately"
if [ -n "$ra2" ] && [ "$ra2" -ge 1 ] 2>/dev/null; then echo "OK: failed share retry-after=$ra2"; else echo "FAIL: missing/invalid Retry-After on failed share ($ra2)"; exit 1; fi
rebind=$(post_json "$ADMIN_JAR" PUT /api/me/cloud/115 '{"cookie":"UID=90001_Admin; CID=admincid123; SEID=adminseid456"}')
expect_eq "$(echo "$rebind" | jq -r .provider)" "115" "admin rebinds 115 cookie"
prewarm2=$(post_json "$ADMIN_JAR" POST "/api/strm/jobs/$PJOB_ID/prewarm" '{}')
expect_eq "$(echo "$prewarm2" | jq -r .prewarmed)" "1" "manual prewarm recovers failed share (force ignores cooldown)"
expect_eq "$(echo "$prewarm2" | jq -r .failed)" "0" "manual prewarm recovery has no failures"
splay8=$(api "$PJAR" GET /api/play/strm)
expect_eq "$(echo "$splay8" | jq -r --argjson sid "$STRM_THIRD_ID" '[.items[] | select(.strm_file_id==$sid)][0].share_state')" "ready" "recovered share state ready"
loc5=$(curl -s -o /dev/null -w '%{redirect_url}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_THIRD_ID")
echo "$loc5" | grep -q "mock.cdn.local" && echo "OK: strm play works after manual prewarm recovery" || { echo "FAIL: unexpected redirect '$loc5'"; exit 1; }

# 修改用户信息（改名）→ 播放记录用户名同步更新；.strm 文件不变
updp=$(post_json "$ADMIN_JAR" PATCH "/api/users/$PUSER_ID" '{"username":"player_v"}')
expect_eq "$(echo "$updp" | jq -r .username)" "player_v" "admin renames player user"
expect_eq "$(api "$ADMIN_JAR" GET /api/play/records | jq -r --argjson uid "$PUSER_ID" '[.items[] | select(.user_id==$uid) | .username] | unique | join(",")')" "player_v" "play records username updated after rename"
expect_eq "$(api "$ADMIN_JAR" GET /api/play/records | jq -r '[.items[] | select(.username=="player_v")] | length')" "9" "all renamed user records updated"
expect_eq "$(cd "$PLAY_LOCAL" && find . -type f -name '*.strm' | sort | xargs sha256sum | sha256sum | awk '{print $1}')" "$hash_before" "strm files unchanged after user rename"

# 删除用户 → 播放记录与用户副本收据随数据库级联删除；磁盘 .strm 文件与管理员侧 STRM 记录保持不变
delp=$(api "$ADMIN_JAR" DELETE "/api/users/$PUSER_ID")
expect_eq "$(echo "$delp" | jq -r .ok)" "true" "admin deletes player user"
expect_eq "$(api "$ADMIN_JAR" GET /api/play/records | jq -r --argjson uid "$PUSER_ID" '[.items[] | select(.user_id==$uid)] | length')" "0" "play records removed with deleted user"
expect_eq "$(api "$ADMIN_JAR" GET /api/play/records | jq -r '[.items[] | select(.username=="player_v")] | length')" "0" "deleted user records absent from admin list"
expect_eq "$(find "$PLAY_LOCAL" -type f -name '*.strm' | wc -l | tr -d ' ')" "4" "strm files still exist after user deletion"
expect_eq "$(cd "$PLAY_LOCAL" && find . -type f -name '*.strm' | sort | xargs sha256sum | sha256sum | awk '{print $1}')" "$hash_before" "strm files unchanged after user deletion (sha256)"
expect_eq "$(api "$ADMIN_JAR" GET /api/strm/jobs | jq -r --argjson jid "$PJOB_ID" '[.[] | select(.id==$jid)][0].strm_count')" "4" "admin strm records untouched after user deletion"
code=$(status_code "$PJAR" GET /api/play/records)
expect_eq "$code" "401" "deleted user session invalidated"
code=$(curl -s -o /dev/null -w '%{http_code}' -A 'Infuse/7.6' "$BASE/api/play/u/$NEW_KEY/strm/$STRM_ITEM_ID")
expect_eq "$code" "403" "deleted user strm play url rejected"
api "$ADMIN_JAR" DELETE "/api/mounts/$PLAY_MOUNT_ID" >/dev/null

# 15. 审计日志
audit=$(api "$ADMIN_JAR" GET "/api/audit?page=1&limit=100")
total=$(echo "$audit" | jq -r .total)
test "$total" -ge 10 || { echo "FAIL: audit total too small ($total)"; exit 1; }
echo "OK: audit log total=$total"
audit_items=$(for p in 1 2 3 4 5; do api "$ADMIN_JAR" GET "/api/audit?page=$p&limit=100" | jq -c '.items[]'; done)
for action in auth.login auth.login_failed auth.register user.create user.set_roles user.update role.create role.update role.delete auth.password_reset auth.password_change; do
  echo "$audit_items" | jq -e --arg a "$action" 'select(.action == $a)' >/dev/null || { echo "FAIL: audit missing action $action"; exit 1; }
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
audit2_items=$(for p in 1 2 3 4 5; do api "$ADMIN2_JAR" GET "/api/audit?page=$p&limit=100" | jq -c '.items[]'; done)
for action in auth.logout user.delete media.create media.update media.delete media.fetch media.receive media.transfer media.play media.watched media.cleanup cloud.bind_cookie cloud.unbind_cookie mount.create mount.update mount.delete strm.job_create strm.job_update strm.job_delete strm.run strm.settings_update strm.rule_create strm.rule_update strm.rule_delete archive.job_create archive.job_update archive.job_delete archive.preview archive.run pay.order_request pay.order_paid pay.mock_pay pay.vip_package_create pay.vip_package_update pay.vip_package_delete db.backup db.restore db.restore_failed player.update player.emby_test player.emby_libraries player.emby_refresh play.link; do
  echo "$audit2_items" | jq -e --arg a "$action" 'select(.action == $a)' >/dev/null || { echo "FAIL: audit missing action $action"; exit 1; }
  echo "OK: audit has $action"
done

echo "$audit2_items" | jq -e 'select(.action == "play.key_rotate")' >/dev/null || { echo "FAIL: audit missing action play.key_rotate"; exit 1; }
echo "OK: audit has play.key_rotate"
echo "$audit2_items" | jq -e 'select(.action == "play.strm_cleanup")' >/dev/null || { echo "FAIL: audit missing action play.strm_cleanup"; exit 1; }
echo "OK: audit has play.strm_cleanup"
echo "$audit2_items" | jq -e 'select(.action == "strm.prewarm_share")' >/dev/null || { echo "FAIL: audit missing action strm.prewarm_share"; exit 1; }
echo "OK: audit has strm.prewarm_share"
echo "ALL SMOKE TESTS PASSED"
