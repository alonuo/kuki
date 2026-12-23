use leptos::*;

use crate::{api, types::*};

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

fn schedule_text(j: &StrmJobDto) -> String {
    let hm = format!("{:02}:{:02}", j.schedule_hour, j.schedule_minute);
    match j.schedule_mode.as_str() {
        "daily" => format!("每天 {hm}"),
        "weekly" => {
            let names = ["", "周一", "周二", "周三", "周四", "周五", "周六", "周日"];
            let wd = names
                .get(j.schedule_weekday.max(1) as usize)
                .copied()
                .unwrap_or("周一");
            format!("每{wd} {hm}")
        }
        "monthly" => format!("每月 {} 日 {hm}", j.schedule_day),
        _ => "手动（仅立即运行 / 实时监测）".to_string(),
    }
}

fn bool_text(v: bool) -> &'static str {
    if v {
        "开启"
    } else {
        "关闭"
    }
}

fn action_label(action: &str) -> &'static str {
    match action {
        "ignore" => "忽略该文件（不生成 strm）",
        "rename" => "改名（覆盖标题 / 年份 / 季集）",
        "map_tmdb" => "指定 TMDB（强制 TMDB ID 与类型）",
        "set_type" => "强制类型（电影 / 剧集）",
        _ => "未知动作",
    }
}

fn match_mode_label(mode: &str) -> &'static str {
    match mode {
        "prefix" => "前缀",
        "suffix" => "后缀",
        "equals" => "完全相等",
        _ => "包含",
    }
}

// ============================ STRM 同步（管理员） ============================

#[component]
pub fn StrmPage() -> impl IntoView {
    let (jobs, set_jobs) = create_signal(Vec::<StrmJobDto>::new());
    let (mounts, set_mounts) = create_signal(Vec::<CloudMountDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    let (tab, set_tab) = create_signal("jobs".to_string());

    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_name, set_f_name) = create_signal(String::new());
    let (f_mount, set_f_mount) = create_signal(String::new());
    let (f_local_dir, set_f_local_dir) = create_signal("电影".to_string());
    let (f_scrape, set_f_scrape) = create_signal("true".to_string());
    let (f_mode, set_f_mode) = create_signal("daily".to_string());
    let (f_hour, set_f_hour) = create_signal("3".to_string());
    let (f_minute, set_f_minute) = create_signal("0".to_string());
    let (f_weekday, set_f_weekday) = create_signal("1".to_string());
    let (f_day, set_f_day) = create_signal("1".to_string());
    let (f_realtime, set_f_realtime) = create_signal("false".to_string());
    let (f_interval, set_f_interval) = create_signal("300".to_string());
    let (f_enabled, set_f_enabled) = create_signal("true".to_string());
    let (saving, set_saving) = create_signal(false);

    let reload = move || {
        set_loading.set(true);
        spawn_local(async move {
            match api::list_strm_jobs().await {
                Ok(list) => {
                    set_jobs.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload();
    spawn_local(async move {
        if let Ok(list) = api::list_mounts().await {
            let first_id = list.first().map(|m| m.id.to_string()).unwrap_or_default();
            set_mounts.set(list);
            if f_mount.get_untracked().is_empty() {
                set_f_mount.set(first_id);
            }
        }
    });

    let open_create = move || {
        set_edit_id.set(None);
        set_f_name.set(String::new());
        let first_id = mounts
            .get_untracked()
            .first()
            .map(|m| m.id.to_string())
            .unwrap_or_default();
        set_f_mount.set(first_id);
        set_f_local_dir.set("电影".to_string());
        set_f_scrape.set("true".to_string());
        set_f_mode.set("daily".to_string());
        set_f_hour.set("3".to_string());
        set_f_minute.set("0".to_string());
        set_f_weekday.set("1".to_string());
        set_f_day.set("1".to_string());
        set_f_realtime.set("false".to_string());
        set_f_interval.set("300".to_string());
        set_f_enabled.set("true".to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |j: StrmJobDto| {
        set_edit_id.set(Some(j.id));
        set_f_name.set(j.name.clone());
        set_f_mount.set(j.mount_id.to_string());
        set_f_local_dir.set(j.local_dir.clone());
        set_f_scrape.set(if j.scrape_tmdb { "true".into() } else { "false".into() });
        set_f_mode.set(j.schedule_mode.clone());
        set_f_hour.set(j.schedule_hour.to_string());
        set_f_minute.set(j.schedule_minute.to_string());
        set_f_weekday.set(j.schedule_weekday.to_string());
        set_f_day.set(j.schedule_day.to_string());
        set_f_realtime.set(if j.realtime { "true".into() } else { "false".into() });
        set_f_interval.set(j.realtime_interval_secs.to_string());
        set_f_enabled.set(if j.enabled { "true".into() } else { "false".into() });
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let name = f_name.get_untracked().trim().to_string();
        let mount_id: i64 = match f_mount.get_untracked().trim().parse() {
            Ok(v) => v,
            Err(_) => {
                set_err.set("请先选择挂载源（如果还没有挂载，请先到「网盘挂载」创建）".into());
                return;
            }
        };
        let local_dir = f_local_dir.get_untracked().trim().to_string();
        if name.is_empty() {
            set_err.set("任务名称不能为空".into());
            return;
        }
        if local_dir.is_empty() {
            set_err.set("本地目录不能为空（相对 STRM_ROOT_DIR 的子目录，如：电影）".into());
            return;
        }
        let scrape_tmdb = f_scrape.get_untracked() == "true";
        let schedule_mode = f_mode.get_untracked();
        let hour: i32 = f_hour.get_untracked().trim().parse().unwrap_or(-1);
        let minute: i32 = f_minute.get_untracked().trim().parse().unwrap_or(-1);
        let weekday: i32 = f_weekday.get_untracked().trim().parse().unwrap_or(1);
        let day: i32 = f_day.get_untracked().trim().parse().unwrap_or(1);
        let realtime = f_realtime.get_untracked() == "true";
        let interval: i32 = f_interval.get_untracked().trim().parse().unwrap_or(300);
        let enabled = f_enabled.get_untracked() == "true";
        let editing = edit_id.get_untracked();
        let body = serde_json::json!({
            "name": name,
            "mount_id": mount_id,
            "local_dir": local_dir,
            "scrape_tmdb": scrape_tmdb,
            "schedule_mode": schedule_mode,
            "schedule_hour": hour,
            "schedule_minute": minute,
            "schedule_weekday": weekday,
            "schedule_day": day,
            "realtime": realtime,
            "realtime_interval_secs": interval,
            "enabled": enabled
        });
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_strm_job(&body).await.map(|_| ()),
                Some(id) => api::update_strm_job(id, &body).await.map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() {
                        "同步任务已更新".into()
                    } else {
                        "同步任务已创建（定时/实时监测将由后台调度执行）".into()
                    });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let run_now = move |j: StrmJobDto| {
        let id = j.id;
        let name = j.name.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::run_strm_job(id).await {
                Ok(resp) => {
                    set_msg.set(format!("已运行「{name}」：{}", resp.message));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |j: StrmJobDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let question = format!(
                    "确定删除同步任务「{}」吗？\n会同时清理该任务已生成的本地 .strm 文件，但不会删除网盘中的任何文件。",
                    j.name
                );
                w.confirm_with_message(&question).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = j.id;
        let name = j.name.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_strm_job(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除同步任务「{name}」（网盘文件未受影响）"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let tab_class = move |t: &str| -> String {
        if tab.get() == t {
            "btn btn-primary small".into()
        } else {
            "btn btn-ghost small".into()
        }
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"STRM 同步"</h2>
                    <p class="muted">"把网盘挂载目录中的视频生成到本地 STRM 媒体库（.strm 内容为播放直链）。「同步任务」管理定时/实时监测、生成与核对删旧；「刮削规则」按文件名忽略、改名、指定 TMDB 或强制类型；「命名与模板」设置刮削目录/文件命名模板、语言、是否写 nfo 与海报。每次同步以最新扫描为准，自动删除不再存在的旧 .strm 与空目录。实时监测只做增量比对（未变化的文件不重新请求直链与刮削），网盘请求内置 500ms 间隔限速，连续失败会自动退避，避免触发 115 / 123 频控。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class=move || tab_class("jobs") on:click=move |_| set_tab.set("jobs".to_string())>"同步任务"</button>
                    <button type="button" class=move || tab_class("rules") on:click=move |_| set_tab.set("rules".to_string())>"刮削规则"</button>
                    <button type="button" class=move || tab_class("settings") on:click=move |_| set_tab.set("settings".to_string())>"命名与模板"</button>
                </div>
            </header>

            {move || (tab.get() == "jobs").then(|| view! {
                <div class="stack">
                    <div class="head-actions">
                        <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "刷新中…" } else { "刷新" }}</button>
                        <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建同步任务"</button>
                    </div>

                    {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
                    {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

                    {move || form_open.get().then(|| view! {
                        <div class="panel form-panel">
                            <h3>{move || if edit_id.get().is_some() { "编辑同步任务" } else { "新建同步任务" }}</h3>
                            <div class="grid-2">
                                <label class="field">
                                    <span>"任务名称"</span>
                                    <input type="text" placeholder="如：115 电影库 STRM" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/>
                                </label>
                                <label class="field">
                                    <span>"挂载源（网盘目录）"</span>
                                    <select on:change=move |ev| set_f_mount.set(event_target_value(&ev))>
                                        {move || mounts.get().into_iter().map(|m| {
                                            let id_s = m.id.to_string();
                                            let sel_id = id_s.clone();
                                            view! {
                                                <option value=id_s prop:selected=move || f_mount.get() == sel_id.clone()>{format!("{}（{}，远端根目录 {}）", m.name, m.provider, m.remote_root)}</option>
                                            }
                                        }).collect_view()}
                                    </select>
                                </label>
                                <label class="field">
                                    <span>"本地目录（相对 STRM_ROOT_DIR）"</span>
                                    <input type="text" placeholder="如：电影 或 115/电影" prop:value=move || f_local_dir.get() on:input=move |ev| set_f_local_dir.set(event_target_value(&ev))/>
                                </label>
                                <label class="field">
                                    <span>"TMDB 刮削（按标题归档并写 nfo/poster）"</span>
                                    <select on:change=move |ev| set_f_scrape.set(event_target_value(&ev))>
                                        <option value="true" prop:selected=move || f_scrape.get() == "true">"开启（需配置 TMDB_API_KEY）"</option>
                                        <option value="false" prop:selected=move || f_scrape.get() == "false">"关闭（放到 _未识别）"</option>
                                    </select>
                                </label>
                                <label class="field">
                                    <span>"全局定时"</span>
                                    <select on:change=move |ev| set_f_mode.set(event_target_value(&ev))>
                                        <option value="daily" prop:selected=move || f_mode.get() == "daily">"每天"</option>
                                        <option value="weekly" prop:selected=move || f_mode.get() == "weekly">"每周"</option>
                                        <option value="monthly" prop:selected=move || f_mode.get() == "monthly">"每月"</option>
                                        <option value="manual" prop:selected=move || f_mode.get() == "manual">"仅手动 / 实时监测"</option>
                                    </select>
                                </label>
                                <label class="field">
                                    <span>"时间（时 : 分，服务器本地时间）"</span>
                                    <div class="inline-two">
                                        <input type="number" min="0" max="23" prop:value=move || f_hour.get() on:input=move |ev| set_f_hour.set(event_target_value(&ev))/>
                                        <input type="number" min="0" max="59" prop:value=move || f_minute.get() on:input=move |ev| set_f_minute.set(event_target_value(&ev))/>
                                    </div>
                                </label>
                                {move || (f_mode.get() == "weekly").then(|| view! {
                                    <label class="field">
                                        <span>"每周几"</span>
                                        <select on:change=move |ev| set_f_weekday.set(event_target_value(&ev))>
                                            <option value="1" prop:selected=move || f_weekday.get() == "1">"周一"</option>
                                            <option value="2" prop:selected=move || f_weekday.get() == "2">"周二"</option>
                                            <option value="3" prop:selected=move || f_weekday.get() == "3">"周三"</option>
                                            <option value="4" prop:selected=move || f_weekday.get() == "4">"周四"</option>
                                            <option value="5" prop:selected=move || f_weekday.get() == "5">"周五"</option>
                                            <option value="6" prop:selected=move || f_weekday.get() == "6">"周六"</option>
                                            <option value="7" prop:selected=move || f_weekday.get() == "7">"周日"</option>
                                        </select>
                                    </label>
                                })}
                                {move || (f_mode.get() == "monthly").then(|| view! {
                                    <label class="field">
                                        <span>"每月几号（1-28）"</span>
                                        <input type="number" min="1" max="28" prop:value=move || f_day.get() on:input=move |ev| set_f_day.set(event_target_value(&ev))/>
                                    </label>
                                })}
                                <label class="field">
                                    <span>"实时监测网盘目录变化"</span>
                                    <select on:change=move |ev| set_f_realtime.set(event_target_value(&ev))>
                                        <option value="true" prop:selected=move || f_realtime.get() == "true">"开启"</option>
                                        <option value="false" prop:selected=move || f_realtime.get() == "false">"关闭"</option>
                                    </select>
                                </label>
                                <label class="field">
                                    <span>"实时监测间隔（秒，60-86400，建议 300 以上）"</span>
                                    <input type="number" min="60" max="86400" title="60-86400 秒，建议 300 秒以上" prop:value=move || f_interval.get() on:input=move |ev| set_f_interval.set(event_target_value(&ev))/>
                                </label>
                                <label class="field">
                                    <span>"启用任务"</span>
                                    <select on:change=move |ev| set_f_enabled.set(event_target_value(&ev))>
                                        <option value="true" prop:selected=move || f_enabled.get() == "true">"启用"</option>
                                        <option value="false" prop:selected=move || f_enabled.get() == "false">"停用"</option>
                                    </select>
                                </label>
                            </div>
                            <div class="form-actions">
                                <button type="button" class="btn btn-primary" disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                                <button type="button" class="btn btn-ghost" on:click=move |_| set_form_open.set(false)>"取消"</button>
                            </div>
                        </div>
                    })}

                    <div class="stack">
                        {move || jobs.get().into_iter().map(|j| {
                            let j_edit = j.clone();
                            let j_run = j.clone();
                            let j_del = j.clone();
                            let sched = schedule_text(&j);
                            let rt = if j.realtime { format!("开启（每 {} 秒轮询网盘目录）", j.realtime_interval_secs) } else { "关闭".to_string() };
                            let status_class = if j.last_status == "ok" { "badge badge-ok" } else if j.last_status == "error" { "badge badge-off" } else { "badge badge-cat" };
                            let status_text = match j.last_status.as_str() { "ok" => "上次成功", "error" => "上次失败", _ => "尚未运行" };
                            let last_time = j.last_run_at.clone().map(|t| fmt_time(&t)).unwrap_or_else(|| "—".to_string());
                            let last_msg = if j.last_message.is_empty() { "—".to_string() } else { j.last_message.clone() };
                            let mount_label = format!("{}（{}）", j.mount_name, j.provider);
                            let local_label = format!("STRM_ROOT_DIR/{}", j.local_dir);
                            let enabled_class = if j.enabled { "badge badge-ok" } else { "badge badge-off" };
                            let enabled_text = if j.enabled { "已启用" } else { "已停用" };
                            let count_text = format!("{} 个", j.strm_count);
                            let scrape_text = bool_text(j.scrape_tmdb);
                            view! {
                                <div class="panel">
                                    <div class="media-head">
                                        <h3>{j.name.clone()}</h3>
                                        <span class=status_class>{status_text}</span>
                                        <span class=enabled_class>{enabled_text}</span>
                                    </div>
                                    <div class="kv"><span>"挂载源"</span><div>{mount_label}</div></div>
                                    <div class="kv"><span>"本地目录"</span><div>{local_label}</div></div>
                                    <div class="kv"><span>"全局定时"</span><div>{sched}</div></div>
                                    <div class="kv"><span>"实时监测"</span><div>{rt}</div></div>
                                    <div class="kv"><span>"TMDB 刮削"</span><div>{scrape_text}</div></div>
                                    <div class="kv"><span>"已生成 strm"</span><div>{count_text}</div></div>
                                    <div class="kv"><span>"上次运行"</span><div>{format!("{last_time} · {last_msg}")}</div></div>
                                    <div class="row-actions">
                                        <button type="button" class="btn btn-primary small" on:click=move |_| run_now(j_run.clone())>"立即运行"</button>
                                        <button type="button" class="btn btn-secondary small" on:click=move |_| open_edit(j_edit.clone())>"编辑"</button>
                                        <button type="button" class="btn btn-danger small" on:click=move |_| remove(j_del.clone())>"删除"</button>
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                </div>
            })}

            {move || (tab.get() == "rules").then(|| view! { <RulesTab/> })}
            {move || (tab.get() == "settings").then(|| view! { <SettingsTab/> })}
        </div>
    }
}

// ============================ 刮削规则页签 ============================

fn opt_i64_value(raw: String) -> serde_json::Value {
    let t = raw.trim().to_string();
    if t.is_empty() {
        return serde_json::Value::Null;
    }
    match t.parse::<i64>() {
        Ok(v) => serde_json::json!(v),
        Err(_) => serde_json::Value::Null,
    }
}

fn opt_i32_value(raw: String) -> serde_json::Value {
    let t = raw.trim().to_string();
    if t.is_empty() {
        return serde_json::Value::Null;
    }
    match t.parse::<i32>() {
        Ok(v) => serde_json::json!(v),
        Err(_) => serde_json::Value::Null,
    }
}

#[component]
fn RulesTab() -> impl IntoView {
    let (rules, set_rules) = create_signal(Vec::<ScrapeRuleDto>::new());
    let (jobs, set_jobs) = create_signal(Vec::<StrmJobDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (saving, set_saving) = create_signal(false);

    let (f_name, set_f_name) = create_signal(String::new());
    let (f_priority, set_f_priority) = create_signal("100".to_string());
    let (f_job, set_f_job) = create_signal(String::new());
    let (f_mode, set_f_mode) = create_signal("contains".to_string());
    let (f_pattern, set_f_pattern) = create_signal(String::new());
    let (f_action, set_f_action) = create_signal("ignore".to_string());
    let (f_media_type, set_f_media_type) = create_signal("movie".to_string());
    let (f_tmdb_id, set_f_tmdb_id) = create_signal(String::new());
    let (f_title, set_f_title) = create_signal(String::new());
    let (f_year, set_f_year) = create_signal(String::new());
    let (f_season, set_f_season) = create_signal(String::new());
    let (f_episode, set_f_episode) = create_signal(String::new());
    let (f_note, set_f_note) = create_signal(String::new());
    let (f_enabled, set_f_enabled) = create_signal("true".to_string());

    let reload = move || {
        spawn_local(async move {
            match api::list_strm_rules().await {
                Ok(list) => {
                    set_rules.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();
    spawn_local(async move {
        if let Ok(list) = api::list_strm_jobs().await {
            set_jobs.set(list);
        }
    });

    let open_create = move || {
        set_edit_id.set(None);
        set_f_name.set(String::new());
        set_f_priority.set("100".to_string());
        set_f_job.set(String::new());
        set_f_mode.set("contains".to_string());
        set_f_pattern.set(String::new());
        set_f_action.set("ignore".to_string());
        set_f_media_type.set("movie".to_string());
        set_f_tmdb_id.set(String::new());
        set_f_title.set(String::new());
        set_f_year.set(String::new());
        set_f_season.set(String::new());
        set_f_episode.set(String::new());
        set_f_note.set(String::new());
        set_f_enabled.set("true".to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |r: ScrapeRuleDto| {
        set_edit_id.set(Some(r.id));
        set_f_name.set(r.name.clone());
        set_f_priority.set(r.priority.to_string());
        set_f_job.set(r.job_id.map(|v| v.to_string()).unwrap_or_default());
        set_f_mode.set(r.match_mode.clone());
        set_f_pattern.set(r.pattern.clone());
        set_f_action.set(r.action.clone());
        set_f_media_type.set(r.tmdb_media_type.clone());
        set_f_tmdb_id.set(r.tmdb_id.map(|v| v.to_string()).unwrap_or_default());
        set_f_title.set(r.rename_title.clone());
        set_f_year.set(r.rename_year.clone());
        set_f_season.set(r.rename_season.map(|v| v.to_string()).unwrap_or_default());
        set_f_episode.set(r.rename_episode.map(|v| v.to_string()).unwrap_or_default());
        set_f_note.set(r.note.clone());
        set_f_enabled.set(if r.enabled { "true".into() } else { "false".into() });
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let name = f_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_err.set("规则名称不能为空".into());
            return;
        }
        let pattern = f_pattern.get_untracked().trim().to_string();
        if pattern.is_empty() {
            set_err.set("匹配内容不能为空".into());
            return;
        }
        let priority: i32 = f_priority.get_untracked().trim().parse().unwrap_or(100);
        let job_raw = f_job.get_untracked();
        let job_value = if job_raw.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::json!(job_raw.trim().parse::<i64>().unwrap_or(0))
        };
        let body = serde_json::json!({
            "name": name,
            "enabled": f_enabled.get_untracked() == "true",
            "priority": priority,
            "job_id": job_value,
            "match_mode": f_mode.get_untracked(),
            "pattern": pattern,
            "action": f_action.get_untracked(),
            "tmdb_id": opt_i64_value(f_tmdb_id.get_untracked()),
            "tmdb_media_type": f_media_type.get_untracked(),
            "rename_title": f_title.get_untracked().trim(),
            "rename_year": f_year.get_untracked().trim(),
            "rename_season": opt_i32_value(f_season.get_untracked()),
            "rename_episode": opt_i32_value(f_episode.get_untracked()),
            "note": f_note.get_untracked().trim()
        });
        let editing = edit_id.get_untracked();
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_strm_rule(&body).await.map(|_| ()),
                Some(id) => api::update_strm_rule(id, &body).await.map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() {
                        "规则已更新（下次同步生效）".into()
                    } else {
                        "规则已创建（下次同步生效）".into()
                    });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |r: ScrapeRuleDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let question = format!("确定删除刮削规则「{}」吗？", r.name);
                w.confirm_with_message(&question).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = r.id;
        let name = r.name.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_strm_rule(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除规则「{name}」"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    view! {
        <div class="stack">
            <div class="head-actions">
                <button type="button" class="btn btn-secondary" on:click=move |_| reload()>"刷新"</button>
                <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建刮削规则"</button>
            </div>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑刮削规则" } else { "新建刮削规则" }}</h3>
                    <p class="muted">"按文件名匹配（不区分大小写），优先级数字越小越先匹配，同一文件可叠加多条规则：ignore 会跳过该文件不生成 strm；rename 覆盖解析出的标题/年份/季/集；map_tmdb 强制使用指定 TMDB ID 与类型；set_type 强制按电影或剧集刮削。规则可全局生效，也可绑定某个同步任务。"</p>
                    <div class="grid-2">
                        <label class="field">
                            <span>"规则名称"</span>
                            <input type="text" placeholder="如：忽略花絮" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"优先级（0-10000，越小越先）"</span>
                            <input type="number" min="0" max="10000" prop:value=move || f_priority.get() on:input=move |ev| set_f_priority.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"适用任务"</span>
                            <select on:change=move |ev| set_f_job.set(event_target_value(&ev))>
                                <option value="" prop:selected=move || f_job.get().is_empty()>"全部任务（全局）"</option>
                                {move || jobs.get().into_iter().map(|j| {
                                    let id_s = j.id.to_string();
                                    let sel_id = id_s.clone();
                                    view! {
                                        <option value=id_s prop:selected=move || f_job.get() == sel_id.clone()>{j.name.clone()}</option>
                                    }
                                }).collect_view()}
                            </select>
                        </label>
                        <label class="field">
                            <span>"匹配方式"</span>
                            <select on:change=move |ev| set_f_mode.set(event_target_value(&ev))>
                                <option value="contains" prop:selected=move || f_mode.get() == "contains">"包含"</option>
                                <option value="prefix" prop:selected=move || f_mode.get() == "prefix">"前缀"</option>
                                <option value="suffix" prop:selected=move || f_mode.get() == "suffix">"后缀"</option>
                                <option value="equals" prop:selected=move || f_mode.get() == "equals">"完全相等"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"匹配内容（文件名）"</span>
                            <input type="text" placeholder="如：花絮 或 三体" prop:value=move || f_pattern.get() on:input=move |ev| set_f_pattern.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"动作"</span>
                            <select on:change=move |ev| set_f_action.set(event_target_value(&ev))>
                                <option value="ignore" prop:selected=move || f_action.get() == "ignore">"忽略该文件"</option>
                                <option value="rename" prop:selected=move || f_action.get() == "rename">"改名（覆盖标题/年份/季/集）"</option>
                                <option value="map_tmdb" prop:selected=move || f_action.get() == "map_tmdb">"指定 TMDB（强制 ID + 类型）"</option>
                                <option value="set_type" prop:selected=move || f_action.get() == "set_type">"强制类型（电影/剧集）"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"媒体类型（map_tmdb / set_type 使用）"</span>
                            <select on:change=move |ev| set_f_media_type.set(event_target_value(&ev))>
                                <option value="movie" prop:selected=move || f_media_type.get() == "movie">"电影 (movie)"</option>
                                <option value="tv" prop:selected=move || f_media_type.get() == "tv">"剧集 (tv)"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"TMDB ID（map_tmdb 必填）"</span>
                            <input type="number" min="1" placeholder="如：550" prop:value=move || f_tmdb_id.get() on:input=move |ev| set_f_tmdb_id.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"改名标题（可选）"</span>
                            <input type="text" placeholder="留空表示不改" prop:value=move || f_title.get() on:input=move |ev| set_f_title.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"改名年份（可选，4 位）"</span>
                            <input type="text" placeholder="如：2014" prop:value=move || f_year.get() on:input=move |ev| set_f_year.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"改名季（可选）"</span>
                            <input type="number" min="1" max="999" prop:value=move || f_season.get() on:input=move |ev| set_f_season.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"改名集（可选）"</span>
                            <input type="number" min="1" max="999" prop:value=move || f_episode.get() on:input=move |ev| set_f_episode.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"启用规则"</span>
                            <select on:change=move |ev| set_f_enabled.set(event_target_value(&ev))>
                                <option value="true" prop:selected=move || f_enabled.get() == "true">"启用"</option>
                                <option value="false" prop:selected=move || f_enabled.get() == "false">"停用"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"备注（可选）"</span>
                            <input type="text" prop:value=move || f_note.get() on:input=move |ev| set_f_note.set(event_target_value(&ev))/>
                        </label>
                    </div>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-ghost" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="stack">
                {move || rules.get().into_iter().map(|r| {
                    let r_edit = r.clone();
                    let r_del = r.clone();
                    let scope = match r.job_name.clone() {
                        Some(n) => format!("任务：{n}"),
                        None => match r.job_id {
                            Some(id) => format!("任务 #{id}"),
                            None => "全部任务".to_string(),
                        },
                    };
                    let action_text = action_label(&r.action);
                    let mode_text = match_mode_label(&r.match_mode);
                    let tmdb_text = if r.action == "map_tmdb" || r.action == "set_type" {
                        format!(
                            "类型 {} / TMDB {}",
                            r.tmdb_media_type,
                            r.tmdb_id.map(|v| v.to_string()).unwrap_or_else(|| "—".into())
                        )
                    } else {
                        "—".to_string()
                    };
                    let rename_text = {
                        let mut parts: Vec<String> = Vec::new();
                        if !r.rename_title.is_empty() {
                            parts.push(format!("标题={}", r.rename_title));
                        }
                        if !r.rename_year.is_empty() {
                            parts.push(format!("年份={}", r.rename_year));
                        }
                        if let Some(s) = r.rename_season {
                            parts.push(format!("季={s}"));
                        }
                        if let Some(e) = r.rename_episode {
                            parts.push(format!("集={e}"));
                        }
                        if parts.is_empty() {
                            "—".to_string()
                        } else {
                            parts.join("，")
                        }
                    };
                    let enabled_class = if r.enabled { "badge badge-ok" } else { "badge badge-off" };
                    let enabled_text = if r.enabled { "已启用" } else { "已停用" };
                    let note_text = if r.note.is_empty() { "—".to_string() } else { r.note.clone() };
                    view! {
                        <div class="panel">
                            <div class="media-head">
                                <h3>{r.name.clone()}</h3>
                                <span class=enabled_class>{enabled_text}</span>
                            </div>
                            <div class="kv"><span>"优先级 / 范围"</span><div>{format!("{} · {}", r.priority, scope)}</div></div>
                            <div class="kv"><span>"匹配"</span><div>{format!("文件名{mode_text}「{}」", r.pattern)}</div></div>
                            <div class="kv"><span>"动作"</span><div>{action_text}</div></div>
                            <div class="kv"><span>"类型 / TMDB"</span><div>{tmdb_text}</div></div>
                            <div class="kv"><span>"改名"</span><div>{rename_text}</div></div>
                            <div class="kv"><span>"备注"</span><div>{note_text}</div></div>
                            <div class="row-actions">
                                <button type="button" class="btn btn-secondary small" on:click=move |_| open_edit(r_edit.clone())>"编辑"</button>
                                <button type="button" class="btn btn-danger small" on:click=move |_| remove(r_del.clone())>"删除"</button>
                            </div>
                        </div>
                    }
                }).collect_view()}
            </div>
            {move || rules.get().is_empty().then(|| view! {
                <p class="muted">"还没有刮削规则。可以创建如「忽略花絮文件」「把某部影片改名为指定标题/年份」「忽略规则未覆盖时指定 TMDB ID」的规则；保存后下次同步生效。"</p>
            })}
        </div>
    }
}

// ============================ 命名与模板页签 ============================

#[component]
fn SettingsTab() -> impl IntoView {
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (saving, set_saving) = create_signal(false);
    let (movie_dir, set_movie_dir) = create_signal(String::new());
    let (movie_file, set_movie_file) = create_signal(String::new());
    let (tv_dir, set_tv_dir) = create_signal(String::new());
    let (season_dir, set_season_dir) = create_signal(String::new());
    let (tv_file, set_tv_file) = create_signal(String::new());
    let (unmatched_dir, set_unmatched_dir) = create_signal(String::new());
    let (write_nfo, set_write_nfo) = create_signal("true".to_string());
    let (download_poster, set_download_poster) = create_signal("true".to_string());
    let (language, set_language) = create_signal("zh-CN".to_string());

    let reload = move || {
        spawn_local(async move {
            match api::get_strm_settings().await {
                Ok(s) => {
                    set_movie_dir.set(s.movie_dir_tpl);
                    set_movie_file.set(s.movie_file_tpl);
                    set_tv_dir.set(s.tv_dir_tpl);
                    set_season_dir.set(s.season_dir_tpl);
                    set_tv_file.set(s.tv_file_tpl);
                    set_unmatched_dir.set(s.unmatched_dir);
                    set_write_nfo.set(if s.write_nfo { "true".into() } else { "false".into() });
                    set_download_poster.set(if s.download_poster { "true".into() } else { "false".into() });
                    set_language.set(s.language);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let reset_defaults = move || {
        set_movie_dir.set("{title} ({year})".into());
        set_movie_file.set("{title} ({year})".into());
        set_tv_dir.set("{title} ({year})".into());
        set_season_dir.set("Season {season}".into());
        set_tv_file.set("{title} - S{season}E{episode}".into());
        set_unmatched_dir.set("_未识别".into());
        set_write_nfo.set("true".into());
        set_download_poster.set("true".into());
        set_language.set("zh-CN".into());
        set_msg.set("已填入默认模板，记得点击「保存设置」".into());
        set_err.set(String::new());
    };

    let save = move || {
        let body = serde_json::json!({
            "movie_dir_tpl": movie_dir.get_untracked(),
            "movie_file_tpl": movie_file.get_untracked(),
            "tv_dir_tpl": tv_dir.get_untracked(),
            "season_dir_tpl": season_dir.get_untracked(),
            "tv_file_tpl": tv_file.get_untracked(),
            "unmatched_dir": unmatched_dir.get_untracked(),
            "write_nfo": write_nfo.get_untracked() == "true",
            "download_poster": download_poster.get_untracked() == "true",
            "language": language.get_untracked()
        });
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::update_strm_settings(&body).await {
                Ok(_) => set_msg.set("刮削模板设置已保存（下次同步生效）".into()),
                Err(e) => set_err.set(e),
            }
            set_saving.set(false);
        });
    };

    view! {
        <div class="stack">
            <p class="muted">"可用变量：{title} 标题、{year} 年份、{season} 两位季号、{episode} 两位集号、{tmdb_id} TMDB 编号、{original} 原文件名（不含扩展名）。年份为空时括号会自动折叠；目录模板可用 / 分成多级，文件名模板不能含 /；留空或非法字符会被拒绝。"</p>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel form-panel">
                <h3>"命名与模板设置"</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"电影目录模板（可多级）"</span>
                        <input type="text" placeholder="{title} ({year})" prop:value=move || movie_dir.get() on:input=move |ev| set_movie_dir.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"电影文件名模板（不含扩展名）"</span>
                        <input type="text" placeholder="{title} ({year})" prop:value=move || movie_file.get() on:input=move |ev| set_movie_file.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"剧集目录模板"</span>
                        <input type="text" placeholder="{title} ({year})" prop:value=move || tv_dir.get() on:input=move |ev| set_tv_dir.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"季目录模板"</span>
                        <input type="text" placeholder="Season {season}" prop:value=move || season_dir.get() on:input=move |ev| set_season_dir.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"剧集文件名模板"</span>
                        <input type="text" placeholder="{title} - S{season}E{episode}" prop:value=move || tv_file.get() on:input=move |ev| set_tv_file.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"未识别 / 未刮削目录"</span>
                        <input type="text" placeholder="_未识别" prop:value=move || unmatched_dir.get() on:input=move |ev| set_unmatched_dir.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"刮削语言"</span>
                        <select on:change=move |ev| set_language.set(event_target_value(&ev))>
                            <option value="zh-CN" prop:selected=move || language.get() == "zh-CN">"简体中文 (zh-CN)"</option>
                            <option value="zh-TW" prop:selected=move || language.get() == "zh-TW">"繁体中文 (zh-TW)"</option>
                            <option value="en-US" prop:selected=move || language.get() == "en-US">"English (en-US)"</option>
                            <option value="ja-JP" prop:selected=move || language.get() == "ja-JP">"日本語 (ja-JP)"</option>
                        </select>
                    </label>
                    <label class="field">
                        <span>"写入 nfo 文件"</span>
                        <select on:change=move |ev| set_write_nfo.set(event_target_value(&ev))>
                            <option value="true" prop:selected=move || write_nfo.get() == "true">"写入 movie.nfo / tvshow.nfo"</option>
                            <option value="false" prop:selected=move || write_nfo.get() == "false">"不写 nfo"</option>
                        </select>
                    </label>
                    <label class="field">
                        <span>"下载海报"</span>
                        <select on:change=move |ev| set_download_poster.set(event_target_value(&ev))>
                            <option value="true" prop:selected=move || download_poster.get() == "true">"下载 poster.jpg"</option>
                            <option value="false" prop:selected=move || download_poster.get() == "false">"不下载海报"</option>
                        </select>
                    </label>
                </div>
                <div class="form-actions">
                    <button type="button" class="btn btn-primary" disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存设置" }}</button>
                    <button type="button" class="btn btn-secondary" on:click=move |_| reset_defaults()>"填入默认值"</button>
                    <button type="button" class="btn btn-ghost" on:click=move |_| reload()>"重新加载"</button>
                </div>
            </div>
        </div>
    }
}
