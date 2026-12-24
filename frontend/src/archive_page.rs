use leptos::*;

use crate::{api, types::*};

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

fn status_badge(status: &str) -> (&'static str, &'static str) {
    match status {
        "ok" | "moved" => ("badge badge-ok", "成功"),
        "error" | "failed" | "verify_failed" => ("badge badge-off", "失败"),
        "skipped" => ("badge", "已跳过"),
        "planned" => ("badge", "待整理"),
        "" => ("badge", "未运行"),
        _ => ("badge", "已完成"),
    }
}

fn item_status_label(status: &str) -> (&'static str, &'static str) {
    match status {
        "planned" => ("badge", "待整理"),
        "moved" => ("badge badge-ok", "已移动"),
        "skipped" => ("badge", "已跳过"),
        "failed" => ("badge badge-off", "失败"),
        "verify_failed" => ("badge badge-off", "待核对"),
        _ => ("badge", "—"),
    }
}

#[component]
pub fn ArchivePage() -> impl IntoView {
    let (jobs, set_jobs) = create_signal(Vec::<ArchiveJobDto>::new());
    let (mounts, set_mounts) = create_signal(Vec::<CloudMountDto>::new());
    let (strm_jobs, set_strm_jobs) = create_signal(Vec::<StrmJobDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    let (running, set_running) = create_signal::<Option<i64>>(None);
    let outcome = create_rw_signal::<Option<ArchiveRunDto>>(None);

    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_name, set_f_name) = create_signal(String::new());
    let (f_mount, set_f_mount) = create_signal(String::new());
    let (f_source, set_f_source) = create_signal("0".to_string());
    let (f_dest, set_f_dest) = create_signal("0".to_string());
    let (f_strm_job, set_f_strm_job) = create_signal(String::new());
    let (f_enabled, set_f_enabled) = create_signal(true);
    let (saving, set_saving) = create_signal(false);

    let reload = move || {
        set_loading.set(true);
        set_err.set(String::new());
        spawn_local(async move {
            match api::list_archive_jobs().await {
                Ok(list) => set_jobs.set(list),
                Err(e) => set_err.set(e),
            }
            if let Ok(list) = api::list_mounts().await {
                set_mounts.set(list);
            }
            if let Ok(list) = api::list_strm_jobs().await {
                set_strm_jobs.set(list);
            }
            set_loading.set(false);
        });
    };
    reload();

    let open_create = move || {
        let first_mount = mounts.get_untracked().first().map(|m| m.id.to_string()).unwrap_or_default();
        set_edit_id.set(None);
        set_f_name.set(String::new());
        set_f_mount.set(first_mount);
        set_f_source.set("0".into());
        set_f_dest.set("0".into());
        set_f_strm_job.set(String::new());
        set_f_enabled.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |job: ArchiveJobDto| {
        set_edit_id.set(Some(job.id));
        set_f_name.set(job.name.clone());
        set_f_mount.set(job.mount_id.to_string());
        set_f_source.set(job.source_dir.clone());
        set_f_dest.set(job.dest_dir.clone());
        set_f_strm_job.set(job.strm_job_id.map(|v| v.to_string()).unwrap_or_default());
        set_f_enabled.set(job.enabled);
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let name = f_name.get_untracked().trim().to_string();
        let mount_raw = f_mount.get_untracked();
        let source = f_source.get_untracked().trim().to_string();
        let dest = f_dest.get_untracked().trim().to_string();
        let strm_raw = f_strm_job.get_untracked();
        let enabled = f_enabled.get_untracked();
        if name.is_empty() {
            set_err.set("请填写整理任务名称".into());
            return;
        }
        let Ok(mount_id) = mount_raw.trim().parse::<i64>() else {
            set_err.set("请选择已创建的网盘挂载（可先在「网盘挂载」中新增）".into());
            return;
        };
        if source.is_empty() || dest.is_empty() {
            set_err.set("源目录 ID 与归档目录 ID 不能为空（根目录填 0）".into());
            return;
        }
        if source == dest {
            set_err.set("源目录与归档目录不能相同".into());
            return;
        }
        let strm_job_id = if strm_raw.trim().is_empty() {
            None
        } else {
            match strm_raw.trim().parse::<i64>() {
                Ok(v) => Some(v),
                Err(_) => {
                    set_err.set("关联的 STRM 同步任务无效".into());
                    return;
                }
            }
        };
        let editing = edit_id.get_untracked();
        let body = serde_json::json!({
            "name": name,
            "mount_id": mount_id,
            "source_dir": source,
            "dest_dir": dest,
            "strm_job_id": strm_job_id,
            "enabled": enabled,
        });
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result = match editing {
                Some(id) => api::update_archive_job(id, &body).await.map(|_| "整理任务已更新"),
                None => api::create_archive_job(&body).await.map(|_| "整理任务已创建"),
            };
            set_saving.set(false);
            match result {
                Ok(text) => {
                    set_form_open.set(false);
                    set_msg.set(text.into());
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |job: ArchiveJobDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!(
                    "确定删除云端整理任务「{}」吗？只会删除任务配置，不会删除网盘或本地任何文件。",
                    job.name
                ))
                .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = job.id;
        let name = job.name.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_archive_job(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除整理任务「{name}」"));
                    if outcome.get_untracked().is_some() {
                        outcome.set(None);
                    }
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let preview = move |id: i64| {
        set_running.set(Some(id));
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::preview_archive_job(id).await {
                Ok(res) => {
                    set_msg.set(res.message.clone());
                    outcome.set(Some(res));
                }
                Err(e) => set_err.set(e),
            }
            set_running.set(None);
        });
    };

    let execute = move |job: ArchiveJobDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!(
                    "确定立即执行云端整理「{}」吗？\n\n将按 TMDB/命名模板在网盘中重命名并移动源目录 {} 中的视频到归档目录 {}；同名文件会跳过，失败保留源文件，不会硬删除任何文件。",
                    job.name, job.source_dir, job.dest_dir
                ))
                .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = job.id;
        set_running.set(Some(id));
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::run_archive_job(id, false).await {
                Ok(res) => {
                    set_msg.set(res.message.clone());
                    outcome.set(Some(res));
                }
                Err(e) => set_err.set(e),
            }
            set_running.set(None);
            reload();
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"云端整理 / 归档"</h2>
                    <p class="muted">"把网盘「未整理」目录中的视频按 TMDB 刮削结果与命名模板重命名，并移动到「已整理」目录树；只重命名/移动，不做硬删除。可先预览计划，再执行；执行后可联动 STRM 同步重新生成 .strm / .nfo / 海报并预热分享。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" prop:disabled=move || loading.get() on:click=move |_| reload()>
                        {move || if loading.get() { "刷新中…" } else { "刷新" }}
                    </button>
                    <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建整理任务"</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"安全说明"</h3>
                <ul class="muted small" style="margin:0;padding-left:18px;line-height:1.8;">
                    <li>"预览只读取网盘并计算目标路径，不创建目录、不重命名、不移动。"</li>
                    <li>"执行前先确认目标目录没有同名文件；存在同名文件时跳过该项并保留源文件。"</li>
                    <li>"顺序为先重命名再移动；任一步失败会记录原因并保留源文件，不执行删除。"</li>
                    <li>"移动后会在目标目录核对文件；未能确认时标记为「待核对」，请人工检查网盘。"</li>
                    <li>"执行成功后如配置了关联 STRM 同步任务，会自动重新扫描生成 STRM 与刮削文件（只影响本地磁盘）。"</li>
                </ul>
            </div>

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑整理任务" } else { "新建整理任务" }}</h3>
                    <div class="grid-2">
                        <label class="field">
                            <span>"任务名称"</span>
                            <input type="text" placeholder="如：电影未整理 → 已整理" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"网盘挂载（使用挂载所属管理员的 CK）"</span>
                            <select on:change=move |ev| set_f_mount.set(event_target_value(&ev))>
                                <option value="" prop:selected=move || f_mount.get().is_empty()>"请选择网盘挂载"</option>
                                {move || mounts.get().into_iter().map(|m| {
                                    let id = m.id.to_string();
                                    let id_sel = id.clone();
                                    let label = format!("{}（{} / {}）", m.name, m.provider, m.mount_path);
                                    view! {
                                        <option value=id prop:selected=move || f_mount.get() == id_sel>{label}</option>
                                    }
                                }).collect_view()}
                            </select>
                        </label>
                        <label class="field">
                            <span>"源目录 ID（未整理目录，根目录为 0）"</span>
                            <input type="text" placeholder="0" prop:value=move || f_source.get() on:input=move |ev| set_f_source.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"归档根目录 ID（已整理目录，根目录为 0）"</span>
                            <input type="text" placeholder="0" prop:value=move || f_dest.get() on:input=move |ev| set_f_dest.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"完成后联动 STRM 同步（可选）"</span>
                            <select on:change=move |ev| set_f_strm_job.set(event_target_value(&ev))>
                                <option value="" prop:selected=move || f_strm_job.get().is_empty()>"不联动"</option>
                                {move || strm_jobs.get().into_iter().map(|j| {
                                    let id = j.id.to_string();
                                    let id_sel = id.clone();
                                    let label = format!("{}（挂载 #{}）", j.name, j.mount_id);
                                    view! {
                                        <option value=id prop:selected=move || f_strm_job.get() == id_sel>{label}</option>
                                    }
                                }).collect_view()}
                            </select>
                        </label>
                        <label class="field">
                            <span>"任务状态"</span>
                            <label class="check-row">
                                <input type="checkbox" prop:checked=move || f_enabled.get() on:change=move |ev| set_f_enabled.set(event_target_checked(&ev))/>
                                "启用该整理任务"
                            </label>
                        </label>
                    </div>
                    <p class="muted small">"源目录与归档目录填写网盘目录 ID（不是名称路径）；可在「网盘挂载」中浏览目录确认 ID。目标目录树由右侧设置的命名模板自动生成：电影为 标题 (年份)/标题 (年份)，剧集为 标题 (年份)/Season XX/标题 - SXXEXX。"</p>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| save()>
                            {move || if saving.get() { "保存中…" } else { "保存" }}
                        </button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="panel">
                <div class="toolbar">
                    <strong>"整理任务"</strong>
                    <span class="muted small">{move || format!("共 {} 个任务", jobs.get().len())}</span>
                </div>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"ID"</th>
                                <th>"名称"</th>
                                <th>"网盘挂载"</th>
                                <th>"源目录 → 归档目录"</th>
                                <th>"联动 STRM"</th>
                                <th>"启用"</th>
                                <th>"最近状态"</th>
                                <th>"最近运行"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || jobs.get().into_iter().map(|job| {
                                let id = job.id;
                                let mount_id = job.mount_id;
                                let strm_job_id = job.strm_job_id;
                                let enabled_label = if job.enabled { "启用" } else { "停用" };
                                let enabled_class = if job.enabled { "badge badge-ok" } else { "badge badge-off" };
                                let source = job.source_dir.clone();
                                let dest = job.dest_dir.clone();
                                let last_run = job.last_run_at.as_deref().map(fmt_time).unwrap_or_else(|| "—".into());
                                let (badge_class, badge_label) = status_badge(&job.last_status);
                                let last_message = job.last_message.clone();
                                let job_edit = job.clone();
                                let job_run = job.clone();
                                let job_del = job.clone();
                                view! {
                                    <tr>
                                        <td class="mono">{id}</td>
                                        <td class="strong">{job.name.clone()}</td>
                                        <td>{move || mounts.get().into_iter().find(|m| m.id == mount_id).map(|m| format!("{}（{}）", m.name, m.provider)).unwrap_or_else(|| format!("挂载 #{mount_id}"))}</td>
                                        <td class="mono">{format!("{source} → {dest}")}</td>
                                        <td>{move || strm_job_id.map(|sid| strm_jobs.get().into_iter().find(|j| j.id == sid).map(|j| j.name).unwrap_or_else(|| format!("STRM #{sid}"))).unwrap_or_else(|| "不联动".into())}</td>
                                        <td><span class=enabled_class>{enabled_label}</span></td>
                                        <td>
                                            <span class=badge_class>{badge_label}</span>
                                            {(!last_message.is_empty()).then(|| view! { <div class="muted small">{last_message.clone()}</div> })}
                                        </td>
                                        <td class="mono muted">{last_run}</td>
                                        <td>
                                            <div class="row-actions">
                                                <button type="button" class="btn btn-secondary small" prop:disabled=move || running.get().is_some() on:click=move |_| preview(id)>"预览"</button>
                                                <button type="button" class="btn btn-primary small" prop:disabled=move || running.get().is_some() on:click=move |_| execute(job_run.clone())>"执行整理"</button>
                                                <button type="button" class="btn btn-secondary small" on:click=move |_| open_edit(job_edit.clone())>"编辑"</button>
                                                <button type="button" class="btn btn-danger small" on:click=move |_| remove(job_del.clone())>"删除"</button>
                                            </div>
                                        </td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                    {move || (jobs.get().is_empty() && !loading.get()).then(|| view! {
                        <div class="table-empty">"还没有云端整理任务。先创建网盘挂载并绑定 CK，再点击右上角「新建整理任务」。"</div>
                    })}
                </div>
            </div>

            {move || match outcome.get() {
                Some(res) => view! {
                    <div class="panel">
                        <div class="toolbar">
                            <strong>{if res.dry_run { "预览结果（未修改网盘）" } else { "执行结果" }}</strong>
                            <span class="muted small">{format!("共 {} 个 · 已移动 {} · 跳过 {} · 失败 {}", res.total, res.moved, res.skipped, res.failed)}</span>
                        </div>
                        <p class="muted small">{res.message.clone()}</p>
                        <div class="table-wrap">
                            <table class="table">
                                <thead>
                                    <tr>
                                        <th>"源文件"</th>
                                        <th>"目标目录 / 文件名"</th>
                                        <th>"识别标题"</th>
                                        <th>"状态"</th>
                                        <th>"说明"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {res.items.into_iter().map(|it| {
                                        let (cls, label) = item_status_label(&it.status);
                                        let target = if it.target_dir.is_empty() {
                                            it.target_name.clone()
                                        } else {
                                            format!("{}/{}", it.target_dir, it.target_name)
                                        };
                                        let meta = match (&it.year.is_empty(), it.tmdb_id) {
                                            (false, Some(t)) => format!("{} ({}) · TMDB {t}", it.title, it.year),
                                            (true, Some(t)) => format!("{} · TMDB {t}", it.title),
                                            _ => it.title.clone(),
                                        };
                                        view! {
                                            <tr>
                                                <td>{it.source_name.clone()}</td>
                                                <td class="mono">{target}</td>
                                                <td>{meta}</td>
                                                <td><span class=cls>{label}</span></td>
                                                <td class="muted small">{it.detail.clone()}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                        {(!res.strm_message.is_empty()).then(|| view! {
                            <div class="alert alert-success">{format!("STRM 联动：{}", res.strm_message)}</div>
                        })}
                    </div>
                }.into_view(),
                None => ().into_view(),
            }}
        </div>
    }
}
