use leptos::*;

use crate::{api, types::*};

fn provider_icon(provider: &str) -> &'static str {
    match provider {
        "emby" => "🎬",
        "infuse" => "🍿",
        "senplayer" => "▶",
        "hills" => "⛰",
        _ => "🎵",
    }
}

// ============================ 用户端：播放器 ============================

#[component]
pub fn PlayersPage() -> impl IntoView {
    let (media, set_media) = create_signal(Vec::<MediaDto>::new());
    let (players, set_players) = create_signal(Vec::<PlayerDto>::new());
    let (selected, set_selected) = create_signal::<Option<i64>>(None);
    let (ttl, set_ttl) = create_signal("21600".to_string());
    let (link, set_link) = create_signal::<Option<PlayLinkDto>>(None);
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);

    spawn_local(async move {
        match api::list_media(false).await {
            Ok(list) => {
                // 仅保留已转存到本人网盘且未清理的资源
                let ready: Vec<MediaDto> = list
                    .into_iter()
                    .filter(|m| {
                        m.remote_name.is_some() && m.receipt_status.as_deref() != Some("cleaned")
                    })
                    .collect();
                if let Some(first) = ready.first() {
                    set_selected.set(Some(first.id));
                }
                set_media.set(ready);
            }
            Err(e) => set_err.set(e),
        }
    });
    spawn_local(async move {
        if let Ok(list) = api::list_players().await {
            set_players.set(list);
        }
    });

    let generate = move || {
        let Some(media_id) = selected.get_untracked() else {
            set_err.set("请先在「影视资源」页把资源转存到网盘，再生成播放器链接".to_string());
            return;
        };
        let ttl_val = ttl.get_untracked().trim().parse::<i64>().ok();
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::create_play_link(media_id, ttl_val).await {
                Ok(res) => {
                    set_msg.set(format!(
                        "已生成《{}》的播放器链接（{} 秒内有效），可点击下方播放器按钮或复制链接",
                        res.title, res.expires_in
                    ));
                    set_link.set(Some(res));
                }
                Err(e) => {
                    set_link.set(None);
                    set_err.set(e);
                }
            }
            set_busy.set(false);
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"播放器"</h2>
                    <p class="muted">"为已转存到本人网盘的资源生成『签名播放链接』并一键交给 Infuse / SenPlayer / Hills / Emby 等主流播放器播放：外部播放器访问该链接时，面板会实时换取最新网盘直链并 302 跳转（带签名与有效期，不直接暴露网盘直链，也无需在播放器中登录面板）。请先在「影视资源」页把资源转存到网盘；外部播放器需要能访问面板地址（APP_BASE_URL）。"</p>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"生成播放器链接"</h3>
                <div class="inline-controls">
                    <select on:change=move |ev| { set_selected.set(event_target_value(&ev).parse::<i64>().ok()); }>
                        {move || {
                            let list = media.get();
                            if list.is_empty() {
                                return view! { <option value="">"（暂无已转存到网盘的资源，请先到「影视资源」转存）"</option> }.into_view();
                            }
                            list.into_iter().map(|m| {
                                let id_s = m.id.to_string();
                                let sel = m.id;
                                view! {
                                    <option value=id_s prop:selected=move || selected.get() == Some(sel)>{format!("{}（{}）", m.title, m.provider)}</option>
                                }
                            }).collect_view().into_view()
                        }}
                    </select>
                    <span class="muted small">"有效期（秒）"</span>
                    <input type="number" min="300" max="604800" prop:value=move || ttl.get() on:input=move |ev| set_ttl.set(event_target_value(&ev))/>
                    <button type="button" class="btn btn-primary" prop:disabled=move || busy.get() on:click=move |_| generate()>{move || if busy.get() { "生成中…" } else { "生成签名播放链接" }}</button>
                </div>
                <p class="muted small">"默认有效期 6 小时（可调 5 分钟 - 7 天）；链接泄露只影响该用户自己的这一个资源副本，过期即失效；清理网盘副本后链接也会立即失效。"</p>
            </div>

            {move || link.get().map(|l| {
                let url = l.url.clone();
                let expires = l.expires_at.clone();
                let title = l.title.clone();
                let player_btns = l.players.into_iter().map(|p| {
                    let name = p.name.clone();
                    let provider = p.provider.clone();
                    let icon = provider_icon(&provider);
                    let base = p.base_url.clone();
                    match p.deep_link {
                        Some(d) => view! {
                            <a class="btn btn-primary" href=d target="_blank" rel="noopener noreferrer">{format!("{} {}", icon, name)}</a>
                        }.into_view(),
                        None => {
                            if provider == "emby" && !base.is_empty() {
                                let href = base.clone();
                                let label = format!("{} Emby 服务器（{}）", icon, base);
                                view! {
                                    <a class="btn btn-secondary" href=href target="_blank" rel="noopener noreferrer">{label}</a>
                                }.into_view()
                            } else {
                                let label = format!("{} {}（未配置跳转模板，可复制链接到播放器打开）", icon, name);
                                view! { <span class="badge badge-off">{label}</span> }.into_view()
                            }
                        }
                    }
                }).collect_view();
                view! {
                    <div class="panel">
                        <h3>{format!("《{}》播放器链接", title)}</h3>
                        <div class="kv"><span>"签名播放链接"</span><div class="mono audit-sql">{url}</div></div>
                        <div class="kv"><span>"有效期至"</span><div>{expires}</div></div>
                        <div class="form-actions">
                            <span class="muted small">"用播放器打开："</span>
                            {player_btns}
                        </div>
                        <p class="muted small">"通用做法：在任意支持『打开网络 URL / URL Scheme』的播放器中粘贴上面的签名播放链接；Infuse 使用默认的 infuse://x-callback-url/play?url=... 一键唤起；SenPlayer / Hills 由管理员在「播放器对接」中按其 URL Scheme 配置模板；Emby 用户可直接访问 Emby 服务器（管理员在「播放器对接」配置 Emby 地址，并把 STRM 媒体库加入 Emby）。"</p>
                    </div>
                }
            })}
        </div>
    }
}

// ============================ 管理员：播放器对接 ============================

#[component]
pub fn PlayerAdminPage() -> impl IntoView {
    let (players, set_players) = create_signal(Vec::<PlayerDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);
    let (editing, set_editing) = create_signal(String::new());
    let (f_name, set_f_name) = create_signal(String::new());
    let (f_desc, set_f_desc) = create_signal(String::new());
    let (f_enabled, set_f_enabled) = create_signal("true".to_string());
    let (f_base_url, set_f_base_url) = create_signal(String::new());
    let (f_template, set_f_template) = create_signal(String::new());
    let (f_sort, set_f_sort) = create_signal("100".to_string());
    let (f_api_key, set_f_api_key) = create_signal(String::new());
    let (f_clear_key, set_f_clear_key) = create_signal(false);
    let (emby_result, set_emby_result) = create_signal(String::new());

    let reload = move || {
        spawn_local(async move {
            match api::list_players().await {
                Ok(list) => set_players.set(list),
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let pick = move |p: PlayerDto| {
        set_editing.set(p.provider.clone());
        set_f_name.set(p.name.clone());
        set_f_desc.set(p.description.clone());
        set_f_enabled.set(if p.enabled {
            "true".to_string()
        } else {
            "false".to_string()
        });
        set_f_base_url.set(p.base_url.clone());
        set_f_template.set(p.deep_link_template.clone());
        set_f_sort.set(p.sort.to_string());
        set_f_api_key.set(String::new());
        set_f_clear_key.set(false);
        set_err.set(String::new());
        set_msg.set(String::new());
    };

    let save = move || {
        let provider = editing.get_untracked();
        if provider.is_empty() {
            set_err.set("请先在列表中选择要编辑的播放器".to_string());
            return;
        }
        let mut body = serde_json::json!({
            "name": f_name.get_untracked(),
            "description": f_desc.get_untracked(),
            "enabled": f_enabled.get_untracked() == "true",
            "base_url": f_base_url.get_untracked(),
            "deep_link_template": f_template.get_untracked(),
            "sort": f_sort.get_untracked().parse::<i32>().unwrap_or(100),
        });
        let key = f_api_key.get_untracked();
        if f_clear_key.get_untracked() {
            body["api_key"] = serde_json::json!("");
        } else if !key.trim().is_empty() {
            body["api_key"] = serde_json::json!(key.trim());
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::update_player(&provider, &body).await {
                Ok(updated) => {
                    set_msg.set(format!("已保存「{}」的配置", updated.name));
                    set_f_api_key.set(String::new());
                    set_f_clear_key.set(false);
                    reload();
                }
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    let emby_call = move |action: &'static str| {
        set_err.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            let result = match action {
                "test" => api::emby_test(&serde_json::json!({}))
                    .await
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
                "libraries" => api::emby_libraries()
                    .await
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
                "refresh" => api::emby_refresh()
                    .await
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
                "sessions" => api::emby_sessions()
                    .await
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
                _ => Ok(String::new()),
            };
            match result {
                Ok(text) => set_emby_result.set(text),
                Err(e) => {
                    set_emby_result.set(String::new());
                    set_err.set(e);
                }
            }
            set_busy.set(false);
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"播放器对接"</h2>
                    <p class="muted">"管理 Emby 服务器（测试连接 / 媒体库 / 触发媒体库扫描 / 正在播放会话）与 Infuse / SenPlayer / Hills / 通用播放器的跳转模板；这些模板用于用户端「播放器」页的『签名播放链接』一键唤起。Emby API Key 使用与网盘 CK 相同的 AES-256-GCM 加密存储，接口不回显。"</p>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"播放器列表"</h3>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"播放器"</th>
                                <th>"启用"</th>
                                <th>"服务器地址"</th>
                                <th>"跳转模板"</th>
                                <th>"API Key"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || players.get().into_iter().map(|p| {
                                let name = p.name.clone();
                                let provider_icon_text = provider_icon(&p.provider);
                                let provider = p.provider.clone();
                                let enabled = if p.enabled { "是" } else { "否" };
                                let base = if p.base_url.is_empty() { "—".to_string() } else { p.base_url.clone() };
                                let tmpl = if p.deep_link_template.is_empty() { "—".to_string() } else { p.deep_link_template.clone() };
                                let key_text = if p.has_api_key { "已设置" } else { "未设置" };
                                let p_edit = p.clone();
                                view! {
                                    <tr>
                                        <td>{format!("{} {}（{}）", provider_icon_text, name, provider)}</td>
                                        <td>{enabled}</td>
                                        <td class="mono">{base}</td>
                                        <td class="audit-sql">{tmpl}</td>
                                        <td>{key_text}</td>
                                        <td>
                                            <button type="button" class="btn btn-secondary small" on:click=move |_| pick(p_edit.clone())>"编辑"</button>
                                        </td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </div>

            <div class="panel form-panel">
                <h3>{move || if editing.get().is_empty() { "编辑播放器配置（请先在上方选择）".to_string() } else { format!("编辑播放器配置：{}", editing.get()) }}</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"显示名称"</span>
                        <input type="text" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"是否启用（用户端可见/可用）"</span>
                        <select on:change=move |ev| set_f_enabled.set(event_target_value(&ev))>
                            <option value="true" prop:selected=move || f_enabled.get() == "true">"启用"</option>
                            <option value="false" prop:selected=move || f_enabled.get() == "false">"停用"</option>
                        </select>
                    </label>
                    <label class="field">
                        <span>"服务器地址（Emby 填 http(s)://host:8096；其他播放器留空即可）"</span>
                        <input type="text" placeholder="http://192.168.1.10:8096" prop:value=move || f_base_url.get() on:input=move |ev| set_f_base_url.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"API Key（Emby；加密保存、不回显；留空表示保持不变）"</span>
                        <input type="password" prop:value=move || f_api_key.get() on:input=move |ev| set_f_api_key.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"跳转模板（支持 {url} / {encoded_url} / {title}，如 Infuse：infuse://x-callback-url/play?url={encoded_url}）"</span>
                        <input type="text" placeholder="app://play?url={encoded_url}" prop:value=move || f_template.get() on:input=move |ev| set_f_template.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"排序（越小越靠前）"</span>
                        <input type="number" min="0" max="10000" prop:value=move || f_sort.get() on:input=move |ev| set_f_sort.set(event_target_value(&ev))/>
                    </label>
                </div>
                <label class="field">
                    <span>"说明"</span>
                    <input type="text" prop:value=move || f_desc.get() on:input=move |ev| set_f_desc.set(event_target_value(&ev))/>
                </label>
                <label class="check">
                    <input type="checkbox" prop:checked=move || f_clear_key.get() on:change=move |ev| set_f_clear_key.set(event_target_checked(&ev))/>
                    <span>"清除已保存的 API Key"</span>
                </label>
                <div class="form-actions">
                    <button type="button" class="btn btn-primary" prop:disabled=move || busy.get() on:click=move |_| save()>{move || if busy.get() { "保存中…" } else { "保存配置" }}</button>
                </div>
            </div>

            <div class="panel">
                <h3>"Emby 服务器对接"</h3>
                <p class="muted small">"先在上方编辑 emby 并保存服务器地址与 API Key（Emby 后台 → 控制台 → API 密钥 创建），再执行下列操作。演示模式（EMBY_MOCK=true，仅开发/测试）下返回内置演示响应，不访问真实 Emby 服务器。"</p>
                <div class="form-actions">
                    <button type="button" class="btn btn-secondary" prop:disabled=move || busy.get() on:click=move |_| emby_call("test")>"测试连接"</button>
                    <button type="button" class="btn btn-secondary" prop:disabled=move || busy.get() on:click=move |_| emby_call("libraries")>"查看媒体库"</button>
                    <button type="button" class="btn btn-secondary" prop:disabled=move || busy.get() on:click=move |_| emby_call("refresh")>"触发媒体库扫描"</button>
                    <button type="button" class="btn btn-secondary" prop:disabled=move || busy.get() on:click=move |_| emby_call("sessions")>"正在播放会话"</button>
                </div>
                {move || if emby_result.get().is_empty() { ().into_view() } else { view! { <pre class="audit-sql">{move || emby_result.get()}</pre> }.into_view() }}
            </div>
        </div>
    }
}
