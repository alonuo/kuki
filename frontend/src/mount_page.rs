use leptos::*;

use crate::{api, types::*};

#[derive(Clone, Debug)]
struct BrowseState {
    mount: CloudMountDto,
    dir: String,
    entries: Vec<CloudEntry>,
}

fn fmt_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "—".to_string();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= 1024.0 && idx < units.len() - 1 {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} {}", units[0])
    } else {
        format!("{value:.2} {}", units[idx])
    }
}

// ============================ 网盘挂载（管理员） ============================

#[component]
pub fn MountPage() -> impl IntoView {
    let (mounts, set_mounts) = create_signal(Vec::<CloudMountDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);

    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_name, set_f_name) = create_signal(String::new());
    let (f_provider, set_f_provider) = create_signal("115".to_string());
    let (f_root, set_f_root) = create_signal("0".to_string());
    let (f_path, set_f_path) = create_signal("/".to_string());
    let (f_status, set_f_status) = create_signal("mounted".to_string());
    let (saving, set_saving) = create_signal(false);

    let (dir_input, set_dir_input) = create_signal(String::new());
    let browse = create_rw_signal::<Option<BrowseState>>(None);

    let reload = move || {
        set_loading.set(true);
        spawn_local(async move {
            match api::list_mounts().await {
                Ok(list) => {
                    set_mounts.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload();

    let open_create = move || {
        set_edit_id.set(None);
        set_f_name.set(String::new());
        set_f_provider.set("115".into());
        set_f_root.set("0".into());
        set_f_path.set("/".into());
        set_f_status.set("mounted".into());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |m: CloudMountDto| {
        set_edit_id.set(Some(m.id));
        set_f_name.set(m.name.clone());
        set_f_provider.set(m.provider.clone());
        set_f_root.set(m.remote_root.clone());
        set_f_path.set(m.mount_path.clone());
        set_f_status.set(m.status.clone());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let name = f_name.get_untracked().trim().to_string();
        let provider = f_provider.get_untracked();
        let root = f_root.get_untracked().trim().to_string();
        let path = f_path.get_untracked().trim().to_string();
        let status = f_status.get_untracked();
        let editing = edit_id.get_untracked();
        if name.is_empty() {
            set_err.set("挂载名称不能为空".into());
            return;
        }
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_mount(&name, &provider, &root, &path)
                    .await
                    .map(|_| ()),
                Some(id) => api::update_mount(id, &name, &root, &path, &status)
                    .await
                    .map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() {
                        "挂载已更新".into()
                    } else {
                        "挂载已创建".into()
                    });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let toggle_status = move |m: CloudMountDto| {
        let id = m.id;
        let name = m.name.clone();
        let root = m.remote_root.clone();
        let path = m.mount_path.clone();
        let new_status = if m.status == "mounted" { "disabled" } else { "mounted" };
        let label = if new_status == "mounted" { "启用" } else { "停用" };
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::update_mount(id, &name, &root, &path, new_status).await {
                Ok(_) => {
                    set_msg.set(format!("挂载「{name}」已{label}"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |m: CloudMountDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let question = format!(
                    "确定删除挂载「{}」吗？\n只会删除面板中的挂载记录，不会删除网盘里的任何文件。",
                    m.name
                );
                w.confirm_with_message(&question).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = m.id;
        let name = m.name.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_mount(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除挂载「{name}」（网盘文件未受影响）"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let browse_dir = move |mount: CloudMountDto, dir: String| {
        let mid = mount.id;
        let mname = mount.name.clone();
        set_err.set(String::new());
        spawn_local(async move {
            match api::ls_mount(mid, &dir).await {
                Ok(resp) => {
                    let display_name = if resp.mount_name.is_empty() {
                        mname
                    } else {
                        resp.mount_name
                    };
                    browse.set(Some(BrowseState {
                        mount: CloudMountDto {
                            name: display_name,
                            provider: resp.provider,
                            ..mount
                        },
                        dir: resp.dir,
                        entries: resp.entries,
                    }));
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"网盘挂载"</h2>
                    <p class="muted">"把管理员自己的 115 / 123 网盘目录只读挂载到面板中浏览；需先在「网盘账号」绑定自己的 CK。挂载/删除挂载都不会修改网盘里的文件。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建挂载"</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑挂载" } else { "新建挂载" }}</h3>
                    <div class="grid-2">
                        <label class="field">
                            <span>"挂载名称"</span>
                            <input type="text" placeholder="如：115 电影库" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"网盘类型"</span>
                            <select prop:disabled=move || edit_id.get().is_some() on:change=move |ev| set_f_provider.set(event_target_value(&ev))>
                                <option value="115" prop:selected=move || f_provider.get() == "115">"115 网盘"</option>
                                <option value="123" prop:selected=move || f_provider.get() == "123">"123 云盘"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"远端根目录 ID（根目录为 0）"</span>
                            <input type="text" placeholder="0" prop:value=move || f_root.get() on:input=move |ev| set_f_root.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"面板挂载路径"</span>
                            <input type="text" placeholder="/115-电影" prop:value=move || f_path.get() on:input=move |ev| set_f_path.set(event_target_value(&ev))/>
                        </label>
                    </div>
                    {move || edit_id.get().is_some().then(|| view! {
                        <label class="field">
                            <span>"状态"</span>
                            <select on:change=move |ev| set_f_status.set(event_target_value(&ev))>
                                <option value="mounted" prop:selected=move || f_status.get() == "mounted">"启用 (mounted)"</option>
                                <option value="disabled" prop:selected=move || f_status.get() == "disabled">"停用 (disabled)"</option>
                            </select>
                        </label>
                    })}
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="panel">
                <div class="toolbar">
                    <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "加载中…" } else { "刷新" }}</button>
                    <span class="muted small">{move || format!("共 {} 个挂载", mounts.get().len())}</span>
                </div>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"ID"</th>
                                <th>"名称"</th>
                                <th>"网盘"</th>
                                <th>"远端根目录"</th>
                                <th>"挂载路径"</th>
                                <th>"状态"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || mounts.get().into_iter().map(|m| {
                                let id = m.id;
                                let name = m.name.clone();
                                let badge_class = if m.provider == "115" { "badge badge-115" } else { "badge badge-123" };
                                let provider = m.provider.clone();
                                let root = m.remote_root.clone();
                                let path = m.mount_path.clone();
                                let status = m.status.clone();
                                let status_class = if status == "mounted" { "badge badge-ok" } else { "badge badge-off" };
                                let status_label = if status == "mounted" { "已挂载" } else { "已停用" };
                                let toggle_label = if status == "mounted" { "停用" } else { "启用" };
                                let m_browse = m.clone();
                                let m_edit = m.clone();
                                let m_toggle = m.clone();
                                let m_del = m.clone();
                                view! {
                                    <tr>
                                        <td class="mono">{id}</td>
                                        <td class="strong">{name}</td>
                                        <td><span class=badge_class>{provider}</span></td>
                                        <td class="mono muted">{root}</td>
                                        <td class="mono">{path}</td>
                                        <td><span class=status_class>{status_label}</span></td>
                                        <td>
                                            <div class="row-actions">
                                                <button type="button" class="btn btn-primary small" on:click=move |_| { let mm = m_browse.clone(); browse_dir(mm, String::new()); }>"浏览"</button>
                                                <button type="button" class="btn btn-ghost small" on:click=move |_| open_edit(m_edit.clone())>"编辑"</button>
                                                <button type="button" class="btn btn-secondary small" on:click=move |_| toggle_status(m_toggle.clone())>{toggle_label}</button>
                                                <button type="button" class="btn btn-danger small" on:click=move |_| remove(m_del.clone())>"删除"</button>
                                            </div>
                                        </td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </div>

            {move || browse.get().map(|b| {
                let mount = b.mount.clone();
                let mount_open = b.mount.clone();
                let mount_root = b.mount.clone();
                let mname = b.mount.name.clone();
                let provider = b.mount.provider.clone();
                let cur_dir = if b.dir.is_empty() { "0".to_string() } else { b.dir.clone() };
                let badge_class = if provider == "115" { "badge badge-115" } else { "badge badge-123" };
                view! {
                    <div class="panel">
                        <div class="toolbar">
                            <h3>"浏览挂载：" {mname} <span class=badge_class>{provider.clone()}</span></h3>
                            <span class="muted small">"只读浏览，不会修改或删除网盘文件 · 当前目录 ID：" {cur_dir}</span>
                        </div>
                        <div class="toolbar">
                            <input class="search" type="text" placeholder="输入目录 ID（留空 = 挂载根目录）" prop:value=move || dir_input.get() on:input=move |ev| set_dir_input.set(event_target_value(&ev))/>
                            <button type="button" class="btn btn-secondary" on:click=move |_| { let d = dir_input.get_untracked().trim().to_string(); browse_dir(mount_open.clone(), d); }>"打开目录"</button>
                            <button type="button" class="btn btn-secondary" on:click=move |_| { set_dir_input.set(String::new()); browse_dir(mount_root.clone(), String::new()); }>"返回根目录"</button>
                            <button type="button" class="btn btn-ghost" on:click=move |_| browse.set(None)>"关闭浏览"</button>
                        </div>
                        <div class="table-wrap">
                            <table class="table">
                                <thead>
                                    <tr>
                                        <th>"名称"</th>
                                        <th>"类型"</th>
                                        <th>"大小"</th>
                                        <th>"修改时间"</th>
                                        <th>"操作"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {b.entries.into_iter().map(|en| {
                                        let name = en.name.clone();
                                        let is_dir = en.is_dir;
                                        let type_label = if is_dir { "目录" } else { "文件" };
                                        let icon = if is_dir { "📁 " } else { "📄 " };
                                        let size_text = if is_dir { "—".to_string() } else { fmt_size(en.size) };
                                        let modified = en.modified.clone();
                                        let en_id = en.id.clone();
                                        let mount_enter = mount.clone();
                                        view! {
                                            <tr>
                                                <td class="strong">{icon}{name}</td>
                                                <td>{type_label}</td>
                                                <td class="mono muted">{size_text}</td>
                                                <td class="mono muted">{modified}</td>
                                                <td>
                                                    {if is_dir {
                                                        view! { <button type="button" class="btn btn-ghost small" on:click=move |_| { let d = en_id.clone(); browse_dir(mount_enter.clone(), d); }>"进入目录"</button> }.into_view()
                                                    } else {
                                                        view! { <span class="muted">"—"</span> }.into_view()
                                                    }}
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    </div>
                }
            })}
        </div>
    }
}
