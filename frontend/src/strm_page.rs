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

// ============================ STRM 同步（管理员） ============================

#[component]
pub fn StrmPage() -> impl IntoView {
    let (jobs, set_jobs) = create_signal(Vec::<StrmJobDto>::new());
    let (mounts, set_mounts) = create_signal(Vec::<CloudMountDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);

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

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"STRM 同步"</h2>
                    <p class="muted">"把网盘挂载目录中的视频生成到本地 STRM 媒体库（.strm 内容为播放直链），可选 TMDB 刮削命名；每次同步以最新扫描为准，自动删除不再存在的旧 .strm 与空目录。支持每天 / 每周 / 每月固定时间，以及按间隔实时监测网盘目录变化。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "刷新中…" } else { "刷新" }}</button>
                    <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建同步任务"</button>
                </div>
            </header>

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
                            <span>"实时监测间隔（秒，30-86400）"</span>
                            <input type="number" min="30" max="86400" prop:value=move || f_interval.get() on:input=move |ev| set_f_interval.set(event_target_value(&ev))/>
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
    }
}
