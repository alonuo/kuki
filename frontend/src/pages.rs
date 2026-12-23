use leptos::*;

use crate::{api, types::*};

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

// ============================ 影视资源（用户） ============================

#[component]
pub fn MediaPage() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<MediaDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    let (msg, set_msg) = create_signal(String::new());
    let revealed = create_rw_signal::<Option<(String, FetchResp)>>(None);
    let play_info = create_rw_signal::<Option<(String, PlayResp)>>(None);

    let reload = move || {
        set_loading.set(true);
        spawn_local(async move {
            match api::list_media(false).await {
                Ok(list) => {
                    set_items.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload();

    let fetch = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        revealed.set(None);
        spawn_local(async move {
            match api::fetch_media(id).await {
                Ok(resp) => revealed.set(Some((title, resp))),
                Err(e) => set_err.set(e),
            }
        });
    };

    let receive = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::receive_media(id).await {
                Ok(resp) => {
                    revealed.set(Some((title.clone(), resp)));
                    set_msg.set(format!("已接收《{title}》：已记录到你自己的账号，可打开链接转存 / 观看"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let mark_watched = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::mark_media_watched(id).await {
                Ok(()) => {
                    set_msg.set(format!("已把《{title}》标记为看完，可点击“看完清理”删除你自己的副本"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let transfer = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::transfer_media(id).await {
                Ok(()) => {
                    set_msg.set(format!("已把《{title}》转存到你的网盘，可点击“播放”获取直链"));
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let play = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        spawn_local(async move {
            match api::play_media(id).await {
                Ok(resp) => play_info.set(Some((title, resp))),
                Err(e) => set_err.set(e),
            }
        });
    };

    let cleanup = move |m: MediaDto| {
        let id = m.id;
        let title = m.title.clone();
        let confirmed = web_sys::window()
            .and_then(|w| {
                let question = format!("确定清理《{title}》在你名下的副本吗？\n仅删除你自己的转存副本，不会删除管理员网盘中的原始资源。");
                w.confirm_with_message(&question).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::cleanup_media(id).await {
                Ok(()) => {
                    revealed.set(None);
                    set_msg.set(format!("已清理《{title}》的用户副本（管理员资源不受影响）"));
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
                    <h2>"影视资源"</h2>
                    <p class="muted">"管理员发布的影视资源；在“网盘账号”绑定对应 115 / 123 网盘 CK 后即可获取分享链接与提取码"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "加载中…" } else { "刷新" }}</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || revealed.get().map(|(title, resp)| {
                let share_url = resp.share_url.clone();
                let access_code = if resp.access_code.is_empty() { "无（无需提取码）".to_string() } else { resp.access_code.clone() };
                let provider = resp.provider.clone();
                view! {
                    <div class="panel reveal-panel">
                        <h3>"已获取资源：" {title}</h3>
                        <div class="grid-2">
                            <label class="field">
                                <span>"分享链接"</span>
                                <input type="text" readonly=true prop:value=move || share_url.clone()/>
                            </label>
                            <label class="field">
                                <span>"提取码"</span>
                                <input type="text" readonly=true prop:value=move || access_code.clone()/>
                            </label>
                        </div>
                        <p class="muted small">"请使用已绑定 CK 的 " {provider} " 网盘账号打开链接并保存 / 转存；请仅用于合法授权的资源。"</p>
                    </div>
                }
            })}

            {move || play_info.get().map(|(title, resp)| {
                let url = resp.url.clone();
                let hint = if resp.expires_hint.is_empty() {
                    "直链可能有时效，过期请重新获取".to_string()
                } else {
                    resp.expires_hint.clone()
                };
                let provider = resp.provider.clone();
                let mock_text = if resp.mock {
                    "（演示直链 / mock 驱动，非真实网盘地址）".to_string()
                } else {
                    String::new()
                };
                view! {
                    <div class="panel reveal-panel">
                        <h3>"播放直链：" {title} <span class="muted small">{mock_text}</span></h3>
                        <label class="field">
                            <span>"直链地址（" {provider} "）"</span>
                            <input type="text" readonly=true prop:value=move || url.clone()/>
                        </label>
                        <p class="muted small">{hint}</p>
                        <p class="muted small">"请使用你自己的网盘账号/播放器打开该直链；直链仅代表你本人网盘中的副本，与管理员网盘无关。"</p>
                    </div>
                }
            })}

            <div class="media-grid">
                {move || items.get().into_iter().map(|m| {
                    let title = m.title.clone();
                    let category = m.category.clone();
                    let provider = m.provider.clone();
                    let description = m.description.clone();
                    let poster = m.poster_url.clone();
                    let can_fetch = m.can_fetch;
                    let receipt_status = m.receipt_status.clone().unwrap_or_default();
                    let has_remote = m
                        .remote_name
                        .as_deref()
                        .map(|s| !s.is_empty())
                        .unwrap_or(false);
                    let transfer_label = if receipt_status == "received" || receipt_status == "watched" {
                        "重新转存"
                    } else {
                        "转存到网盘"
                    };
                    let badge_class = if provider == "115" { "badge badge-115" } else { "badge badge-123" };
                    let provider_for_hint = provider.clone();
                    let provider_for_cover = provider.clone();
                    let m_transfer = m.clone();
                    let m_play = m.clone();
                    let m_watch = m.clone();
                    let m_clean = m.clone();
                    let m_fetch = m.clone();
                    view! {
                        <div class="panel media-card">
                            <div class="media-cover">
                                {if poster.is_empty() {
                                    view! { <span class="media-cover-fallback">{provider_for_cover}</span> }.into_view()
                                } else {
                                    view! { <img src=poster alt=title.clone()/> }.into_view()
                                }}
                            </div>
                            <div class="media-body">
                                <div class="media-head">
                                    <h3>{title.clone()}</h3>
                                    <span class=badge_class>{provider.clone()}</span>
                                </div>
                                {if category.is_empty() { ().into_view() } else { view! { <div><span class="badge badge-cat">{category.clone()}</span></div> }.into_view() }}
                                <p class="muted media-desc">{if description.is_empty() { "暂无简介".to_string() } else { description.clone() }}</p>
                                <div class="media-foot">
                                    <div class="chips">
                                        {if !can_fetch {
                                            view! { <span class="badge badge-off">{format!("未绑定 {provider_for_hint} CK")}</span> }.into_view()
                                        } else {
                                            match receipt_status.as_str() {
                                                "received" => view! { <span class="badge badge-ok">"已接收 · 待观看"</span> }.into_view(),
                                                "watched" => view! { <span class="badge badge-wait">"已看完 · 待清理"</span> }.into_view(),
                                                "cleaned" => view! { <span class="badge badge-cat">"已清理"</span> }.into_view(),
                                                _ => view! { <span class="badge badge-ok">"已绑定 CK，可接收"</span> }.into_view(),
                                            }
                                        }}
                                    </div>
                                    <div class="row-actions">
                                        <button type="button" class="btn btn-ghost small" on:click=move |_| fetch(m_fetch.clone())>"获取链接"</button>
                                        {if can_fetch && receipt_status != "cleaned" {
                                            view! { <button type="button" class="btn btn-primary small" on:click=move |_| transfer(m_transfer.clone())>{transfer_label}</button> }.into_view()
                                        } else { ().into_view() }}
                                        {if has_remote && receipt_status != "cleaned" {
                                            view! { <button type="button" class="btn btn-ghost small" on:click=move |_| play(m_play.clone())>"播放"</button> }.into_view()
                                        } else { ().into_view() }}
                                        {if receipt_status == "watched" {
                                            view! { <button type="button" class="btn btn-danger small" on:click=move |_| cleanup(m_clean.clone())>"看完清理"</button> }.into_view()
                                        } else if receipt_status == "received" {
                                            view! { <button type="button" class="btn btn-secondary small" on:click=move |_| mark_watched(m_watch.clone())>"标记已看完"</button> }.into_view()
                                        } else { ().into_view() }}
                                    </div>
                                </div>
                            </div>
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

// ============================ 网盘账号（CK 绑定） ============================

#[component]
pub fn CloudPage() -> impl IntoView {
    let (accounts, set_accounts) = create_signal(Vec::<CloudAccountDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (ck115, set_ck115) = create_signal(String::new());
    let (ck123, set_ck123) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);

    let reload = move || {
        spawn_local(async move {
            match api::list_cloud_accounts().await {
                Ok(list) => set_accounts.set(list),
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let cards: [(&'static str, &'static str, &'static str); 2] = [
        (
            "115",
            "115 网盘",
            "从已登录 115 的浏览器复制完整 Cookie，需包含 UID 以及 CID（或 SEID）字段",
        ),
        (
            "123",
            "123 云盘",
            "从已登录 123 云盘的浏览器复制完整 Cookie，需包含登录令牌字段（如 authorToken / accessToken）",
        ),
    ];

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"网盘账号"</h2>
                    <p class="muted">"绑定你自己的 115 / 123 网盘 CK（Cookie）。CK 加密保存、仅显示脱敏预览，用于获取管理员发布的对应网盘资源。"</p>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="cloud-grid">
                {move || cards.into_iter().map(|(provider, label, hint)| {
                    let account = accounts.get().into_iter().find(|a| a.provider == provider);
                    let (val, set_val): (ReadSignal<String>, WriteSignal<String>) = if provider == "115" {
                        (ck115, set_ck115)
                    } else {
                        (ck123, set_ck123)
                    };
                    let p_bind = provider;
                    let p_unbind = provider;
                    view! {
                        <div class="panel cloud-card">
                            <div class="cloud-head">
                                <h3>{label}</h3>
                                {match &account {
                                    Some(_) => view! { <span class="badge badge-ok">"已绑定"</span> }.into_view(),
                                    None => view! { <span class="badge badge-off">"未绑定"</span> }.into_view(),
                                }}
                            </div>
                            <p class="muted small">{hint}</p>
                            {match account {
                                Some(a) => view! {
                                    <div class="kv"><span>"CK 预览"</span><strong class="mono">{a.masked_cookie.clone()}</strong></div>
                                    <div class="kv"><span>"更新时间"</span><span class="mono muted">{fmt_time(&a.updated_at)}</span></div>
                                    <p class="muted small">"可直接粘贴新的 CK 覆盖旧的绑定。"</p>
                                }.into_view(),
                                None => view! { <p class="muted small">"尚未绑定。粘贴 CK 后点击“保存 CK”。"</p> }.into_view(),
                            }}
                            <label class="field">
                                <span>"粘贴 CK（Cookie）"</span>
                                <textarea rows="3" placeholder=hint prop:value=move || val.get() on:input=move |ev| set_val.set(event_target_value(&ev))></textarea>
                            </label>
                            <div class="form-actions">
                                <button type="button" class="btn btn-primary" prop:disabled=move || busy.get() on:click=move |_| {
                                    let cookie = val.get_untracked().trim().to_string();
                                    if cookie.is_empty() {
                                        set_err.set("请先粘贴 CK".into());
                                        return;
                                    }
                                    set_err.set(String::new());
                                    set_msg.set(String::new());
                                    set_busy.set(true);
                                    spawn_local(async move {
                                        match api::bind_cloud_cookie(p_bind, &cookie).await {
                                            Ok(_) => {
                                                set_busy.set(false);
                                                set_val.set(String::new());
                                                set_msg.set(format!("{label} CK 已保存"));
                                                reload();
                                            }
                                            Err(e) => {
                                                set_busy.set(false);
                                                set_err.set(e);
                                            }
                                        }
                                    });
                                }>"保存 CK"</button>
                                <button type="button" class="btn btn-danger" on:click=move |_| {
                                    set_err.set(String::new());
                                    set_msg.set(String::new());
                                    spawn_local(async move {
                                        match api::unbind_cloud_cookie(p_unbind).await {
                                            Ok(()) => {
                                                set_msg.set(format!("{label} CK 已解绑"));
                                                reload();
                                            }
                                            Err(e) => set_err.set(e),
                                        }
                                    });
                                }>"解绑"</button>
                            </div>
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

// ============================ 资源管理（管理员） ============================

#[component]
pub fn MediaAdminPage() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<MediaDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);

    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_title, set_f_title) = create_signal(String::new());
    let (f_category, set_f_category) = create_signal(String::new());
    let (f_provider, set_f_provider) = create_signal("115".to_string());
    let (f_url, set_f_url) = create_signal(String::new());
    let (f_code, set_f_code) = create_signal(String::new());
    let (f_desc, set_f_desc) = create_signal(String::new());
    let (f_poster, set_f_poster) = create_signal(String::new());
    let (saving, set_saving) = create_signal(false);
    let (tmdb_query, set_tmdb_query) = create_signal(String::new());
    let (tmdb_type, set_tmdb_type) = create_signal("movie".to_string());
    let (tmdb_results, set_tmdb_results) = create_signal(Vec::<TmdbItem>::new());
    let (tmdb_busy, set_tmdb_busy) = create_signal(false);

    let reload = move || {
        set_loading.set(true);
        spawn_local(async move {
            match api::list_media(true).await {
                Ok(list) => {
                    set_items.set(list);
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
        set_f_title.set(String::new());
        set_f_category.set(String::new());
        set_f_provider.set("115".into());
        set_f_url.set(String::new());
        set_f_code.set(String::new());
        set_f_desc.set(String::new());
        set_f_poster.set(String::new());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |m: MediaDto| {
        set_edit_id.set(Some(m.id));
        set_f_title.set(m.title.clone());
        set_f_category.set(m.category.clone());
        set_f_provider.set(m.provider.clone());
        set_f_url.set(m.share_url.clone().unwrap_or_default());
        set_f_code.set(m.access_code.clone().unwrap_or_default());
        set_f_desc.set(m.description.clone());
        set_f_poster.set(m.poster_url.clone());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let run_tmdb = move || {
        let query = tmdb_query.get_untracked().trim().to_string();
        let media_type = tmdb_type.get_untracked();
        if query.is_empty() {
            set_err.set("请输入要刮削的片名关键词".into());
            return;
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        set_tmdb_busy.set(true);
        spawn_local(async move {
            match api::tmdb_search(&query, &media_type).await {
                Ok(list) => {
                    set_tmdb_busy.set(false);
                    if list.is_empty() {
                        set_msg.set("TMDB 未找到匹配结果，请换个关键词或切换电影/剧集".into());
                    }
                    set_tmdb_results.set(list);
                }
                Err(e) => {
                    set_tmdb_busy.set(false);
                    set_err.set(e);
                }
            }
        });
    };

    let fill_from_tmdb = move |t: TmdbItem| {
        set_f_title.set(t.title.clone());
        set_f_category.set(if t.media_type == "tv" {
            "剧集".to_string()
        } else {
            "电影".to_string()
        });
        if !t.overview.is_empty() {
            set_f_desc.set(t.overview.clone());
        }
        if !t.poster_url.is_empty() {
            set_f_poster.set(t.poster_url.clone());
        }
        set_msg.set(format!(
            "已从 TMDB 填入《{}》（tmdb_id={}），请核对后保存",
            t.title, t.tmdb_id
        ));
    };

    let save = move || {
        let title = f_title.get_untracked().trim().to_string();
        let category = f_category.get_untracked().trim().to_string();
        let provider = f_provider.get_untracked();
        let share_url = f_url.get_untracked().trim().to_string();
        let access_code = f_code.get_untracked().trim().to_string();
        let description = f_desc.get_untracked().trim().to_string();
        let poster_url = f_poster.get_untracked().trim().to_string();
        let editing = edit_id.get_untracked();
        if title.is_empty() || share_url.is_empty() {
            set_err.set("标题和分享链接不能为空".into());
            return;
        }
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_media(&title, &category, &provider, &share_url, &access_code, &description, &poster_url)
                    .await
                    .map(|_| ()),
                Some(id) => api::update_media(id, &title, &category, &provider, &share_url, &access_code, &description, &poster_url)
                    .await
                    .map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() { "资源已更新".into() } else { "资源已发布".into() });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |m: MediaDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let question = format!("确定删除资源《{}》吗？", m.title);
                w.confirm_with_message(&question).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = m.id;
        let title = m.title.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_media(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除资源《{title}》"));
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
                    <h2>"资源管理"</h2>
                    <p class="muted">"发布 / 编辑 / 删除影视资源（分享链接 + 提取码）；用户需绑定对应网盘 CK 后才能获取"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 发布资源"</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑资源" } else { "发布新资源" }}</h3>
                    <div class="tmdb-box">
                        <div class="tmdb-head">
                            <strong>"TMDB 刮削"</strong>
                            <span class="muted small">"搜索电影 / 剧集，一键填入标题、分类、简介与海报（需管理员配置 TMDB_API_KEY）"</span>
                        </div>
                        <div class="tmdb-bar">
                            <input type="text" placeholder="输入片名，如：星际穿越" prop:value=move || tmdb_query.get() on:input=move |ev| set_tmdb_query.set(event_target_value(&ev))/>
                            <select on:change=move |ev| set_tmdb_type.set(event_target_value(&ev))>
                                <option value="movie" prop:selected=move || tmdb_type.get() == "movie">"电影"</option>
                                <option value="tv" prop:selected=move || tmdb_type.get() == "tv">"剧集"</option>
                            </select>
                            <button type="button" class="btn btn-secondary" prop:disabled=move || tmdb_busy.get() on:click=move |_| run_tmdb()>{move || if tmdb_busy.get() { "搜索中…" } else { "TMDB 搜索" }}</button>
                        </div>
                        {move || if tmdb_results.get().is_empty() { ().into_view() } else { view! {
                            <div class="tmdb-results">
                                {move || tmdb_results.get().into_iter().map(|t| {
                                    let t_fill = t.clone();
                                    let title = t.title.clone();
                                    let year: String = t.release_date.chars().take(4).collect();
                                    let score = format!("{:.1}", t.vote_average);
                                    let overview: String = if t.overview.is_empty() { "（暂无简介）".to_string() } else { t.overview.chars().take(90).collect() };
                                    view! {
                                        <div class="tmdb-item">
                                            <div class="tmdb-item-info">
                                                <strong>{title}</strong>
                                                <span class="muted small">{year} " · 评分 " {score}</span>
                                                <span class="muted small tmdb-overview">{overview}</span>
                                            </div>
                                            <button type="button" class="btn btn-primary small" on:click=move |_| fill_from_tmdb(t_fill.clone())>"填入"</button>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_view() }}
                    </div>
                    <div class="grid-2">
                        <label class="field">
                            <span>"标题"</span>
                            <input type="text" placeholder="影片 / 剧集名称" prop:value=move || f_title.get() on:input=move |ev| set_f_title.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"分类"</span>
                            <input type="text" placeholder="电影 / 剧集 / 动漫 / 纪录片…" prop:value=move || f_category.get() on:input=move |ev| set_f_category.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"网盘类型"</span>
                            <select on:change=move |ev| set_f_provider.set(event_target_value(&ev))>
                                <option value="115" prop:selected=move || f_provider.get() == "115">"115 网盘"</option>
                                <option value="123" prop:selected=move || f_provider.get() == "123">"123 云盘"</option>
                            </select>
                        </label>
                        <label class="field">
                            <span>"提取码（可留空）"</span>
                            <input type="text" placeholder="如 a1b2" prop:value=move || f_code.get() on:input=move |ev| set_f_code.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"分享链接"</span>
                            <input type="text" placeholder="https://..." prop:value=move || f_url.get() on:input=move |ev| set_f_url.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"海报链接（可留空）"</span>
                            <input type="text" placeholder="https://.../poster.jpg" prop:value=move || f_poster.get() on:input=move |ev| set_f_poster.set(event_target_value(&ev))/>
                        </label>
                    </div>
                    <label class="field">
                        <span>"简介（可留空）"</span>
                        <textarea rows="3" placeholder="剧情 / 清晰度 / 集数等说明" prop:value=move || f_desc.get() on:input=move |ev| set_f_desc.set(event_target_value(&ev))></textarea>
                    </label>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="panel">
                <div class="toolbar">
                    <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "加载中…" } else { "刷新" }}</button>
                    <span class="muted small">{move || format!("共 {} 个资源", items.get().len())}</span>
                </div>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"ID"</th>
                                <th>"标题"</th>
                                <th>"分类"</th>
                                <th>"网盘"</th>
                                <th>"分享链接"</th>
                                <th>"提取码"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || items.get().into_iter().map(|m| {
                                let id = m.id;
                                let title = m.title.clone();
                                let category = m.category.clone();
                                let provider = m.provider.clone();
                                let share_url = m.share_url.clone().unwrap_or_default();
                                let code_text = m.access_code.clone().unwrap_or_default();
                                let code_view = if code_text.is_empty() { "—".to_string() } else { code_text };
                                let badge_class = if provider == "115" { "badge badge-115" } else { "badge badge-123" };
                                let m_edit = m.clone();
                                let m_del = m.clone();
                                view! {
                                    <tr>
                                        <td class="mono">{id}</td>
                                        <td class="strong">{title}</td>
                                        <td>{if category.is_empty() { "—".to_string() } else { category }}</td>
                                        <td><span class=badge_class>{provider}</span></td>
                                        <td class="mono url-cell" title=share_url.clone()>{share_url}</td>
                                        <td class="mono">{code_view}</td>
                                        <td>
                                            <div class="row-actions">
                                                <button type="button" class="btn btn-ghost small" on:click=move |_| open_edit(m_edit.clone())>"编辑"</button>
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
        </div>
    }
}
