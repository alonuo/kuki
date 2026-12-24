use leptos::*;

use crate::{api, types::*};

/// 数据库功能区：仅保留整库备份下载与恢复。
/// 高风险能力（SQL 终端、表数据浏览/导出、维护、会话终止、自定义连接设置）已移除。
#[component]
pub fn DbAdminPage() -> impl IntoView {
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);
    let (reading, set_reading) = create_signal(false);
    let (file_name, set_file_name) = create_signal(String::new());
    let (file_text, set_file_text) = create_signal::<Option<String>>(None);
    let (confirmed, set_confirmed) = create_signal(false);
    let (outcome, set_outcome) = create_signal::<Option<DbRestoreOutcomeDto>>(None);

    let on_pick = move |ev: web_sys::Event| {
        let input: web_sys::HtmlInputElement = event_target(&ev);
        let file = input.files().and_then(|list| list.get(0));
        set_err.set(String::new());
        set_msg.set(String::new());
        set_outcome.set(None);
        match file {
            Some(f) => {
                set_file_name.set(f.name());
                set_file_text.set(None);
                set_reading.set(true);
                spawn_local(async move {
                    match wasm_bindgen_futures::JsFuture::from(f.text()).await {
                        Ok(value) => match value.as_string() {
                            Some(text) => {
                                set_file_text.set(Some(text));
                                set_reading.set(false);
                            }
                            None => {
                                set_reading.set(false);
                                set_err.set("读取文件内容失败（不是文本文件？）".to_string());
                            }
                        },
                        Err(_) => {
                            set_reading.set(false);
                            set_err.set("读取文件失败".to_string());
                        }
                    }
                });
            }
            None => {
                set_file_name.set(String::new());
                set_file_text.set(None);
            }
        }
    };

    let do_restore = move || {
        let Some(text) = file_text.get_untracked() else {
            set_err.set("请先选择要恢复的备份文件（.json 或 .sql）".to_string());
            return;
        };
        if !confirmed.get_untracked() {
            set_err.set("请先勾选确认：恢复会覆盖当前数据库中的对应表".to_string());
            return;
        }
        let sure = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(
                    "再次确认：即将覆盖恢复数据库，并自动把当前整库备份到服务器 data/db_backups。\n\n确定继续吗？",
                )
                .ok()
            })
            .unwrap_or(false);
        if !sure {
            return;
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        set_outcome.set(None);
        set_busy.set(true);
        spawn_local(async move {
            match api::db_restore(&text, "auto").await {
                Ok(res) => {
                    set_msg.set(res.message.clone());
                    set_outcome.set(Some(res));
                    set_file_text.set(None);
                    set_confirmed.set(false);
                }
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    let backup_href = api::db_backup_url();

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"数据库备份与恢复"</h2>
                    <p class="muted">"仅保留整库 JSON 备份下载与恢复；已移除 SQL 终端、表数据浏览/导出、维护、会话终止和自定义连接设置等高风险管理功能。仅拥有 db:manage 权限的管理员可用，所有备份/恢复操作都会写入审计日志。"</p>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"下载整库备份"</h3>
                <p class="muted small">"导出所有用户表（结构、列名与全部行，按外键依赖顺序）为一个 JSON 文件。备份包含密码哈希、网盘 CK 密文等敏感数据，请妥善保管；下载响应禁止浏览器/代理缓存，并会记录审计日志。"</p>
                <div class="form-actions">
                    <a class="btn btn-primary" href=backup_href target="_blank" rel="noopener noreferrer">"下载完整备份（JSON）"</a>
                    <span class="muted small">"命令行备份：docker compose exec app kuki backup /app/data/backup.json"</span>
                </div>
            </div>

            <div class="panel">
                <h3>"从备份恢复"</h3>
                <p class="muted small">"支持面板或 CLI 导出的 JSON 备份，以及纯 SQL 文件（pg_dump 请使用 --inserts / --column-inserts；默认 COPY ... FROM stdin 格式不可用）。恢复为覆盖式：服务端会先要求显式确认，并自动把当前整库备份到 data/db_backups/pre-restore-*.json；随后在事务内清空对应表并按备份重建数据、修正自增序列。单次上传上限 64 MB。恢复前建议先下载一份当前备份。"</p>
                <div class="stack">
                    <input type="file" accept=".json,.sql,application/json,text/plain" on:change=move |ev| on_pick(ev)/>
                    <p class="muted small">
                        {move || if reading.get() {
                            "正在读取文件…".to_string()
                        } else if file_name.get().is_empty() {
                            "尚未选择文件".to_string()
                        } else {
                            match file_text.get() {
                                Some(t) => format!("已选择：{}（{} 字节）", file_name.get(), t.len()),
                                None => format!("已选择：{}（等待读取完成）", file_name.get()),
                            }
                        }}
                    </p>
                    <label class="check">
                        <input
                            type="checkbox"
                            prop:checked=move || confirmed.get()
                            on:change=move |ev| set_confirmed.set(event_target_checked(&ev))
                        />
                        <span>"我已确认：恢复会覆盖当前数据库中的对应表（服务端会自动先保存当前整库备份）"</span>
                    </label>
                    <div class="form-actions">
                        <button
                            type="button"
                            class="btn btn-danger"
                            prop:disabled=move || busy.get() || reading.get() || file_text.get().is_none()
                            on:click=move |_| do_restore()
                        >
                            {move || if busy.get() { "恢复中…" } else { "上传并恢复" }}
                        </button>
                        <span class="muted small">"命令行恢复：docker compose exec app kuki restore /app/data/backup.json（同样会先自动备份当前整库）"</span>
                    </div>
                </div>
            </div>

            {move || outcome.get().map(|o| {
                let pre_backup = o.pre_restore_backup.clone();
                view! {
                    <div class="panel">
                        <h3>"恢复结果"</h3>
                        <div class="kv"><span>"格式"</span><div>{o.format}</div></div>
                        <div class="kv"><span>"表 / 行"</span><div>{format!("{} 张表 · {} 行", o.tables, o.rows)}</div></div>
                        <div class="kv"><span>"说明"</span><div>{o.message}</div></div>
                        {(!pre_backup.is_empty()).then(|| view! {
                            <div class="kv"><span>"恢复前自动备份"</span><div class="mono">{pre_backup.clone()}</div></div>
                        })}
                    </div>
                }
            })}
        </div>
    }
}
