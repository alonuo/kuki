use leptos::*;
use serde_json::Value;

use crate::{api, types::*};

// ============================ 辅助函数 ============================

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

fn opt_text(value: &Option<String>) -> String {
    match value {
        Some(v) if !v.trim().is_empty() => v.clone(),
        _ => "—".to_string(),
    }
}

fn time_text(value: &Option<String>) -> String {
    match value {
        Some(v) if !v.trim().is_empty() => fmt_time(v),
        _ => "—".to_string(),
    }
}

/// 把一行的某一列转为展示文本，并标记是否为 SQL NULL。
fn cell_pair(row: &Value, column: &str) -> (String, bool) {
    match row.get(column) {
        None | Some(Value::Null) => ("NULL".to_string(), true),
        Some(Value::String(s)) => (s.clone(), false),
        Some(other) => (other.to_string(), false),
    }
}

fn cell_class(is_null: bool) -> &'static str {
    if is_null {
        "db-cell-null"
    } else {
        ""
    }
}

/// 渲染动态列数据表（列名来自后端，每一行是 JSON 对象）。
fn data_table(columns: Vec<String>, rows: Vec<Value>, empty_hint: &'static str) -> impl IntoView {
    let is_empty = rows.is_empty();
    let head = columns
        .iter()
        .map(|c| {
            let name = c.clone();
            view! { <th>{name}</th> }
        })
        .collect_view();
    let body_cols = columns;
    let body = rows
        .into_iter()
        .map(move |row| {
            let cols = body_cols.clone();
            view! {
                <tr>
                    {cols
                        .into_iter()
                        .map(move |col| {
                            let (text, is_null) = cell_pair(&row, &col);
                            let cls = cell_class(is_null);
                            view! { <td class=cls>{text}</td> }
                        })
                        .collect_view()}
                </tr>
            }
        })
        .collect_view();
    view! {
        <div class="table-wrap">
            {is_empty
                .then(|| view! { <p class="muted small table-empty">{empty_hint}</p> })
                .into_view()}
            <table class="table db-data">
                <thead>
                    <tr>{head}</tr>
                </thead>
                <tbody>{body}</tbody>
            </table>
        </div>
    }
}

// ============================ 数据库管理（管理员） ============================

#[component]
pub fn DbAdminPage() -> impl IntoView {
    let (tab, set_tab) = create_signal("overview".to_string());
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
                    <h2>"数据库管理"</h2>
                    <p class="muted">"管理 PostgreSQL 数据库：查看版本与容量概览、终止异常会话、浏览表结构与表数据、按条件筛选与分页、导出表数据为 JSON、执行 ANALYZE / VACUUM 维护、在 SQL 终端执行只读查询或（勾选后）写操作，以及整库备份与从备份恢复数据。仅拥有 db:manage 权限的管理员可见，所有操作均写入审计日志。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class=move || tab_class("overview") on:click=move |_| set_tab.set("overview".to_string())>"概览与会话"</button>
                    <button type="button" class=move || tab_class("tables") on:click=move |_| set_tab.set("tables".to_string())>"数据表"</button>
                    <button type="button" class=move || tab_class("sql") on:click=move |_| set_tab.set("sql".to_string())>"SQL 查询"</button>
                    <button type="button" class=move || tab_class("backup") on:click=move |_| set_tab.set("backup".to_string())>"备份与恢复"</button>
                    <button type="button" class=move || tab_class("conn") on:click=move |_| set_tab.set("conn".to_string())>"连接设置"</button>
                </div>
            </header>

            {move || (tab.get() == "overview").then(|| view! { <DbOverviewTab/> })}
            {move || (tab.get() == "tables").then(|| view! { <DbTablesTab/> })}
            {move || (tab.get() == "sql").then(|| view! { <DbSqlTab/> })}
            {move || (tab.get() == "backup").then(|| view! { <DbBackupTab/> })}
            {move || (tab.get() == "conn").then(|| view! { <DbConnectionTab/> })}
        </div>
    }
}

// ============================ 页签一：概览与会话 ============================

#[component]
fn DbOverviewTab() -> impl IntoView {
    let (overview, set_overview) = create_signal::<Option<DbOverviewDto>>(None);
    let (sessions, set_sessions) = create_signal(Vec::<DbSessionDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    let (analyzing, set_analyzing) = create_signal(false);
    let (busy_pid, set_busy_pid) = create_signal::<Option<i32>>(None);

    let reload = move || {
        set_loading.set(true);
        set_err.set(String::new());
        spawn_local(async move {
            match api::db_overview().await {
                Ok(o) => set_overview.set(Some(o)),
                Err(e) => set_err.set(e),
            }
            match api::db_sessions().await {
                Ok(list) => set_sessions.set(list),
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload();

    let analyze_all = move || {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_analyzing.set(true);
        spawn_local(async move {
            match api::db_maintenance("analyze_all", None, None).await {
                Ok(r) => {
                    if r.ok {
                        set_msg.set(r.message);
                    } else {
                        set_err.set(r.message);
                    }
                }
                Err(e) => set_err.set(e),
            }
            set_analyzing.set(false);
        });
    };

    let terminate = move |pid: i32| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!(
                    "确定终止数据库会话 pid={pid} 吗？该会话正在执行的查询会被中断，未提交的事务会回滚。"
                ))
                .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy_pid.set(Some(pid));
        spawn_local(async move {
            match api::db_terminate_session(pid).await {
                Ok(r) => {
                    if r.ok {
                        set_msg.set(format!("已终止数据库会话 pid={pid}"));
                    } else {
                        set_err.set(r.message);
                    }
                }
                Err(e) => set_err.set(e),
            }
            set_busy_pid.set(None);
            reload();
        });
    };

    view! {
        <div class="stack">
            <div class="head-actions">
                <button type="button" class="btn btn-secondary" on:click=move |_| reload()>
                    {move || if loading.get() { "刷新中…" } else { "刷新概览与会话" }}
                </button>
                <span class="muted small">{move || format!("共 {} 个数据库会话", sessions.get().len())}</span>
            </div>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || overview.get().map(|o| {
                let started = time_text(&o.started_at);
                let conn = format!("{} 活跃 / 上限 {}", o.active_connections, o.max_connections);
                let table_count = o.table_count.to_string();
                let own_pid = o.own_pid.to_string();
                view! {
                    <div class="panel">
                        <h3>"PostgreSQL 概览"</h3>
                        <div class="grid-2">
                            <div class="kv"><span>"服务器版本"</span><div>{o.server_version}</div></div>
                            <div class="kv"><span>"当前数据库"</span><div class="mono">{o.database}</div></div>
                            <div class="kv"><span>"数据库占用"</span><div>{o.database_size}</div></div>
                            <div class="kv"><span>"启动时间"</span><div>{started}</div></div>
                            <div class="kv"><span>"连接数"</span><div>{conn}</div></div>
                            <div class="kv"><span>"数据表数量"</span><div>{table_count}</div></div>
                            <div class="kv"><span>"当前会话 PID"</span><div class="mono">{own_pid}</div></div>
                        </div>
                        <div class="form-actions">
                            <button type="button" class="btn btn-secondary" prop:disabled=move || analyzing.get() on:click=move |_| analyze_all()>
                                {move || if analyzing.get() { "分析中…" } else { "ANALYZE 全库（更新统计信息）" }}
                            </button>
                            <span class="muted small">"ANALYZE 不会锁表，可安全执行；面板自身连接池中的会话受保护、无法在此终止，其他外部客户端会话可在下方列表中终止。"</span>
                        </div>
                    </div>
                }
            })}

            <div class="panel">
                <h3>"数据库会话（pg_stat_activity）"</h3>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"PID"</th>
                                <th>"用户"</th>
                                <th>"客户端"</th>
                                <th>"应用"</th>
                                <th>"状态"</th>
                                <th>"开始时间"</th>
                                <th>"当前 / 最近 SQL"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || sessions.get().into_iter().map(|s| {
                                let pid = s.pid;
                                let is_self = s.is_self;
                                let user = opt_text(&s.usename);
                                let client = opt_text(&s.client);
                                let app = opt_text(&s.application_name);
                                let state = opt_text(&s.state);
                                let start = time_text(&s.backend_start);
                                let query: String = s.query.chars().take(240).collect();
                                let op = if is_self {
                                    view! { <span class="badge badge-ok">"当前会话"</span> }.into_view()
                                } else {
                                    view! {
                                        <button
                                            type="button"
                                            class="btn btn-danger small"
                                            prop:disabled=move || busy_pid.get() == Some(pid)
                                            on:click=move |_| terminate(pid)
                                        >
                                            {move || if busy_pid.get() == Some(pid) { "终止中…" } else { "终止" }}
                                        </button>
                                    }.into_view()
                                };
                                view! {
                                    <tr>
                                        <td class="mono">{pid.to_string()}</td>
                                        <td>{user}</td>
                                        <td class="mono">{client}</td>
                                        <td>{app}</td>
                                        <td>{state}</td>
                                        <td class="mono">{start}</td>
                                        <td class="audit-sql">{query}</td>
                                        <td>{op}</td>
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

// ============================ 页签二：数据表 ============================

#[component]
fn DbTablesTab() -> impl IntoView {
    let (tables, set_tables) = create_signal(Vec::<DbTableDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    let (busy, set_busy) = create_signal(false);

    let (sel_schema, set_sel_schema) = create_signal(String::new());
    let (sel_table, set_sel_table) = create_signal(String::new());
    let (view_mode, set_view_mode) = create_signal("data".to_string());
    let (structure, set_structure) = create_signal::<Option<DbStructureDto>>(None);
    let (rows_page, set_rows_page) = create_signal::<Option<DbRowsPageDto>>(None);
    let (page_no, set_page_no) = create_signal(1i64);
    let (page_limit, set_page_limit) = create_signal("30".to_string());
    let (sort_col, set_sort_col) = create_signal(String::new());
    let (sort_dir, set_sort_dir) = create_signal("asc".to_string());
    let (search, set_search) = create_signal(String::new());

    let reload_tables = move || {
        set_loading.set(true);
        set_err.set(String::new());
        spawn_local(async move {
            match api::db_tables().await {
                Ok(list) => set_tables.set(list),
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload_tables();

    let load_structure = move |schema: String, table: String| {
        spawn_local(async move {
            match api::db_table_structure(&schema, &table).await {
                Ok(s) => set_structure.set(Some(s)),
                Err(e) => set_err.set(e),
            }
        });
    };

    let fetch_rows = move |schema: String, table: String, pg: i64| {
        let limit = page_limit.get_untracked().parse::<i64>().unwrap_or(30);
        let sort = sort_col.get_untracked();
        let dir = sort_dir.get_untracked();
        let term = search.get_untracked();
        set_busy.set(true);
        spawn_local(async move {
            match api::db_table_rows(&schema, &table, pg, limit, &sort, &dir, &term).await {
                Ok(resp) => {
                    set_rows_page.set(Some(resp));
                    set_page_no.set(pg);
                }
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    let refresh_selected = move || {
        let schema = sel_schema.get_untracked();
        let table = sel_table.get_untracked();
        if schema.is_empty() || table.is_empty() {
            return;
        }
        load_structure(schema.clone(), table.clone());
        fetch_rows(schema, table, page_no.get_untracked());
    };

    let select_table = move |schema: String, table: String, mode: &'static str| {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_sel_schema.set(schema.clone());
        set_sel_table.set(table.clone());
        set_view_mode.set(mode.to_string());
        set_page_no.set(1);
        set_sort_col.set(String::new());
        set_sort_dir.set("asc".to_string());
        set_search.set(String::new());
        set_rows_page.set(None);
        set_structure.set(None);
        load_structure(schema.clone(), table.clone());
        fetch_rows(schema, table, 1);
    };

    let close_selected = move || {
        set_sel_schema.set(String::new());
        set_sel_table.set(String::new());
        set_structure.set(None);
        set_rows_page.set(None);
    };

    let run_maint = move |action: &'static str, schema: String, table: String| {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::db_maintenance(action, Some(&schema), Some(&table)).await {
                Ok(r) => {
                    if r.ok {
                        set_msg.set(r.message);
                    } else {
                        set_err.set(r.message);
                    }
                }
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    view! {
        <div class="stack">
            <div class="head-actions">
                <button type="button" class="btn btn-secondary" on:click=move |_| reload_tables()>
                    {move || if loading.get() { "刷新中…" } else { "刷新表列表" }}
                </button>
                <span class="muted small">{move || format!("当前数据库共 {} 张表", tables.get().len())}</span>
            </div>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"数据表列表"</h3>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"表（schema.name）"</th>
                                <th>"行数（估算）"</th>
                                <th>"占用空间"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || tables.get().into_iter().map(|t| {
                                let schema_data = t.schema.clone();
                                let name_data = t.name.clone();
                                let schema_struct = t.schema.clone();
                                let name_struct = t.name.clone();
                                view! {
                                    <tr>
                                        <td class="mono">{format!("{}.{}", t.schema, t.name)}</td>
                                        <td>{t.row_estimate.to_string()}</td>
                                        <td>{t.total_size}</td>
                                        <td>
                                            <div class="row-actions">
                                                <button
                                                    type="button"
                                                    class="btn btn-primary small"
                                                    on:click=move |_| select_table(schema_data.clone(), name_data.clone(), "data")
                                                >
                                                    "浏览数据"
                                                </button>
                                                <button
                                                    type="button"
                                                    class="btn btn-secondary small"
                                                    on:click=move |_| select_table(schema_struct.clone(), name_struct.clone(), "structure")
                                                >
                                                    "查看结构"
                                                </button>
                                            </div>
                                        </td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </div>

            {move || sel_schema.get().is_empty().then(|| view! {
                <p class="muted">"选择上方任意表的「浏览数据」或「查看结构」，即可分页浏览、排序、搜索、导出 JSON，并执行 ANALYZE / VACUUM 维护。"</p>
            })}

            {move || (!sel_schema.get().is_empty()).then(|| {
                let schema = sel_schema.get();
                let table = sel_table.get();
                let export_href = api::db_table_export_url(&schema, &table);
                let title = format!("{schema}.{table}");
                view! {
                    <div class="panel">
                        <div class="media-head">
                            <div>
                                <h3>{title}</h3>
                                <p class="muted small">
                                    {move || match rows_page.get() {
                                        Some(p) => format!("共 {} 行（实时计数）", p.total),
                                        None => "加载中…".to_string(),
                                    }}
                                </p>
                            </div>
                            <div class="row-actions">
                                <button
                                    type="button"
                                    class=move || if view_mode.get() == "data" { "btn btn-primary small".to_string() } else { "btn btn-secondary small".to_string() }
                                    on:click=move |_| set_view_mode.set("data".to_string())
                                >
                                    "数据"
                                </button>
                                <button
                                    type="button"
                                    class=move || if view_mode.get() == "structure" { "btn btn-primary small".to_string() } else { "btn btn-secondary small".to_string() }
                                    on:click=move |_| set_view_mode.set("structure".to_string())
                                >
                                    "结构"
                                </button>
                                <a class="btn btn-secondary small" href=export_href target="_blank" rel="noopener noreferrer">"导出 JSON"</a>
                                <button
                                    type="button"
                                    class="btn btn-secondary small"
                                    prop:disabled=move || busy.get()
                                    on:click=move |_| {
                                        let s = sel_schema.get_untracked();
                                        let t = sel_table.get_untracked();
                                        run_maint("analyze_table", s, t);
                                    }
                                >
                                    "ANALYZE"
                                </button>
                                <button
                                    type="button"
                                    class="btn btn-secondary small"
                                    prop:disabled=move || busy.get()
                                    on:click=move |_| {
                                        let s = sel_schema.get_untracked();
                                        let t = sel_table.get_untracked();
                                        run_maint("vacuum_analyze_table", s, t);
                                    }
                                >
                                    "VACUUM ANALYZE"
                                </button>
                                <button type="button" class="btn btn-ghost small" on:click=move |_| close_selected()>"关闭"</button>
                            </div>
                        </div>

                        {move || (view_mode.get() == "data").then(|| view! {
                            <div class="stack">
                                <div class="inline-controls">
                                    <span class="muted small">"排序字段"</span>
                                    <select on:change=move |ev| {
                                        set_sort_col.set(event_target_value(&ev));
                                        set_page_no.set(1);
                                        fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), 1);
                                    }>
                                        <option value="" prop:selected=move || sort_col.get().is_empty()>"（默认顺序）"</option>
                                        {move || rows_page.get().map(|p| p.columns).unwrap_or_default().into_iter().map(|c| {
                                            let value = c.clone();
                                            let selected = c.clone();
                                            view! {
                                                <option value=value prop:selected=move || sort_col.get() == selected.clone()>{c}</option>
                                            }
                                        }).collect_view()}
                                    </select>
                                    <select on:change=move |ev| {
                                        set_sort_dir.set(event_target_value(&ev));
                                        fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), 1);
                                    }>
                                        <option value="asc" prop:selected=move || sort_dir.get() == "asc">"升序"</option>
                                        <option value="desc" prop:selected=move || sort_dir.get() == "desc">"降序"</option>
                                    </select>
                                    <span class="muted small">"每页"</span>
                                    <select on:change=move |ev| {
                                        set_page_limit.set(event_target_value(&ev));
                                        set_page_no.set(1);
                                        fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), 1);
                                    }>
                                        <option value="30" prop:selected=move || page_limit.get() == "30">"30 行"</option>
                                        <option value="50" prop:selected=move || page_limit.get() == "50">"50 行"</option>
                                        <option value="100" prop:selected=move || page_limit.get() == "100">"100 行"</option>
                                    </select>
                                    <input
                                        type="text"
                                        placeholder="按任意列模糊搜索…"
                                        prop:value=move || search.get()
                                        on:input=move |ev| set_search.set(event_target_value(&ev))
                                    />
                                    <button
                                        type="button"
                                        class="btn btn-secondary small"
                                        on:click=move |_| fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), 1)
                                    >
                                        "搜索"
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-ghost small"
                                        on:click=move |_| {
                                            set_search.set(String::new());
                                            fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), 1);
                                        }
                                    >
                                        "重置"
                                    </button>
                                </div>

                                <div class="head-actions">
                                    <button
                                        type="button"
                                        class="btn btn-secondary small"
                                        prop:disabled=move || page_no.get() <= 1 || busy.get()
                                        on:click=move |_| {
                                            let next = (page_no.get_untracked() - 1).max(1);
                                            fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), next);
                                        }
                                    >
                                        "上一页"
                                    </button>
                                    <span class="muted small">
                                        {move || match rows_page.get() {
                                            Some(p) => {
                                                let lim = p.limit.max(1);
                                                let pages = ((p.total + lim - 1) / lim).max(1);
                                                format!("第 {} / {} 页 · 共 {} 行", p.page, pages, p.total)
                                            }
                                            None => "加载中…".to_string(),
                                        }}
                                    </span>
                                    <button
                                        type="button"
                                        class="btn btn-secondary small"
                                        prop:disabled=move || {
                                            if busy.get() {
                                                return true;
                                            }
                                            match rows_page.get() {
                                                Some(p) => {
                                                    let lim = p.limit.max(1);
                                                    let pages = ((p.total + lim - 1) / lim).max(1);
                                                    p.page >= pages
                                                }
                                                None => true,
                                            }
                                        }
                                        on:click=move |_| {
                                            let next = page_no.get_untracked() + 1;
                                            fetch_rows(sel_schema.get_untracked(), sel_table.get_untracked(), next);
                                        }
                                    >
                                        "下一页"
                                    </button>
                                    <button type="button" class="btn btn-ghost small" prop:disabled=move || busy.get() on:click=move |_| refresh_selected()>"刷新"</button>
                                </div>

                                {move || rows_page.get().map(|p| data_table(p.columns, p.rows, "该表暂无数据"))}
                            </div>
                        })}

                        {move || (view_mode.get() == "structure").then(|| match structure.get() {
                            Some(s) => {
                                let col_count = s.columns.len();
                                let head_text = format!("字段（{}.{}，共 {} 列）", s.schema, s.table, col_count);
                                let pk = s.primary_key.clone();
                                view! {
                                    <div class="stack">
                                        <div>
                                            <h4>{head_text}</h4>
                                            <div class="table-wrap">
                                                <table class="table">
                                                    <thead>
                                                        <tr>
                                                            <th>"列名"</th>
                                                            <th>"数据类型"</th>
                                                            <th>"可空"</th>
                                                            <th>"默认值"</th>
                                                            <th>"主键"</th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>
                                                        {s.columns.into_iter().map(|c| {
                                                            let is_pk = pk.iter().any(|k| k == &c.name);
                                                            let type_text = match c.max_length {
                                                                Some(n) if !c.data_type.contains('(') => format!("{}({})", c.data_type, n),
                                                                _ => c.data_type.clone(),
                                                            };
                                                            let default_text = opt_text(&c.default_value);
                                                            let nullable_text = if c.nullable { "是" } else { "否" };
                                                            let pk_text = if is_pk { "是" } else { "" };
                                                            view! {
                                                                <tr>
                                                                    <td class="mono">{c.name}</td>
                                                                    <td class="mono">{type_text}</td>
                                                                    <td>{nullable_text}</td>
                                                                    <td class="mono">{default_text}</td>
                                                                    <td>{pk_text}</td>
                                                                </tr>
                                                            }
                                                        }).collect_view()}
                                                    </tbody>
                                                </table>
                                            </div>
                                        </div>
                                        <div>
                                            <h4>"索引"</h4>
                                            <div class="table-wrap">
                                                <table class="table">
                                                    <thead>
                                                        <tr>
                                                            <th>"索引名"</th>
                                                            <th>"类型"</th>
                                                            <th>"定义"</th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>
                                                        {s.indexes.into_iter().map(|idx| {
                                                            let kind = if idx.is_primary {
                                                                "主键"
                                                            } else if idx.is_unique {
                                                                "唯一"
                                                            } else {
                                                                "普通"
                                                            };
                                                            let def = idx.definition.clone();
                                                            view! {
                                                                <tr>
                                                                    <td class="mono">{idx.name}</td>
                                                                    <td>{kind}</td>
                                                                    <td class="audit-sql">{def}</td>
                                                                </tr>
                                                            }
                                                        }).collect_view()}
                                                    </tbody>
                                                </table>
                                            </div>
                                        </div>
                                    </div>
                                }.into_view()
                            }
                            None => view! { <p class="muted">"正在加载表结构…"</p> }.into_view(),
                        })}
                    </div>
                }
            })}
        </div>
    }
}

// ============================ 页签三：SQL 查询 ============================

#[component]
fn DbSqlTab() -> impl IntoView {
    let (sql, set_sql) = create_signal(String::new());
    let (allow_write, set_allow_write) = create_signal(false);
    let (outcome, set_outcome) = create_signal::<Option<DbQueryOutcomeDto>>(None);
    let (err, set_err) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);

    let run = move || {
        let text = sql.get_untracked();
        if text.trim().is_empty() {
            set_err.set("请输入要执行的 SQL 语句".to_string());
            return;
        }
        set_err.set(String::new());
        set_busy.set(true);
        let write = allow_write.get_untracked();
        spawn_local(async move {
            match api::db_run_query(&text, write).await {
                Ok(o) => set_outcome.set(Some(o)),
                Err(e) => {
                    set_outcome.set(None);
                    set_err.set(e);
                }
            }
            set_busy.set(false);
        });
    };

    let samples: [(&'static str, &'static str); 4] = [
        ("用户表前 20 行", "SELECT * FROM users ORDER BY id LIMIT 20"),
        (
            "各表行数估算",
            "SELECT relname, n_live_tup, pg_size_pretty(pg_total_relation_size(relid)) AS size FROM pg_stat_user_tables ORDER BY n_live_tup DESC",
        ),
        (
            "活跃会话",
            "SELECT pid, usename, state, left(query, 80) AS query FROM pg_stat_activity WHERE state IS NOT NULL ORDER BY query_start",
        ),
        (
            "当前时间与版本",
            "SELECT now() AS now, version() AS version",
        ),
    ];

    view! {
        <div class="stack">
            <div class="panel">
                <h3>"SQL 查询 / 维护终端"</h3>
                <p class="muted small">
                    "默认只读：仅允许 SELECT / WITH / VALUES / TABLE，单次最多返回 500 行，超时 8 秒；需要 INSERT / UPDATE / DELETE / DDL 时勾选「允许写操作」，写操作在事务中执行（超时 15 秒）并自动提交。一次只能执行一条语句，所有执行都会记入审计日志。"
                </p>
                <div class="inline-controls">
                    {samples.iter().map(|(label, sample)| {
                        let label = *label;
                        let sample = *sample;
                        view! {
                            <button type="button" class="btn btn-ghost small" on:click=move |_| set_sql.set(sample.to_string())>{label}</button>
                        }
                    }).collect_view()}
                </div>
                <textarea
                    class="sql-editor"
                    placeholder="SELECT * FROM users LIMIT 20;"
                    prop:value=move || sql.get()
                    on:input=move |ev| set_sql.set(event_target_value(&ev))
                ></textarea>
                <div class="form-actions">
                    <label class="check">
                        <input
                            type="checkbox"
                            prop:checked=move || allow_write.get()
                            on:change=move |ev| set_allow_write.set(event_target_checked(&ev))
                        />
                        <span>"允许写操作 / DDL（谨慎使用）"</span>
                    </label>
                    <button type="button" class="btn btn-primary" prop:disabled=move || busy.get() on:click=move |_| run()>
                        {move || if busy.get() { "执行中…" } else { "执行 SQL" }}
                    </button>
                    <button
                        type="button"
                        class="btn btn-ghost small"
                        on:click=move |_| {
                            set_sql.set(String::new());
                            set_outcome.set(None);
                            set_err.set(String::new());
                        }
                    >
                        "清空"
                    </button>
                </div>
            </div>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if busy.get() { view! { <p class="muted">"正在执行 SQL…"</p> }.into_view() } else { ().into_view() }}

            {move || outcome.get().map(|o| {
                let message = o.message.clone();
                let is_rows = o.kind == "rows";
                view! {
                    <div class="panel">
                        <h3>"执行结果"</h3>
                        <p class="muted">{message}</p>
                        {if is_rows {
                            data_table(o.columns, o.rows, "查询没有返回数据行").into_view()
                        } else {
                            ().into_view()
                        }}
                    </div>
                }
            })}
        </div>
    }
}

// ============================ 页签四：备份与恢复 ============================

#[component]
fn DbBackupTab() -> impl IntoView {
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
        <div class="stack">
            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"导出整库备份"</h3>
                <p class="muted small">"把所有用户表（结构与全部行数据，按外键依赖顺序）导出为一个 JSON 文件；其中包含用户密码哈希、网盘 CK 密文等敏感数据，请妥善保管。可用于迁移到本机已有 PostgreSQL 或新服务器后一键恢复。"</p>
                <div class="form-actions">
                    <a class="btn btn-primary" href=backup_href target="_blank" rel="noopener noreferrer">"下载完整备份（JSON）"</a>
                    <span class="muted small">"命令行备份：docker compose exec app user-panel-backend backup /app/data/backup.json"</span>
                </div>
            </div>

            <div class="panel">
                <h3>"从备份恢复数据"</h3>
                <p class="muted small">"支持两种文件：① 面板或 CLI 导出的 JSON 备份（覆盖式恢复：事务内清空对应表后按备份重建数据，并自动修正自增序列）；② 纯 SQL 文件（多条语句一次执行，建议用 pg_dump --clean --if-exists --no-owner --no-privileges --inserts 导出；默认 COPY ... FROM stdin 格式不可用）。恢复会覆盖当前数据，单次最多 64 MB，恢复前建议先下载一份当前备份。"</p>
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
                                None => format!("已选择：{}（等待读取完成…）", file_name.get()),
                            }
                        }}
                    </p>
                    <label class="check">
                        <input
                            type="checkbox"
                            prop:checked=move || confirmed.get()
                            on:change=move |ev| set_confirmed.set(event_target_checked(&ev))
                        />
                        <span>"我已确认：恢复会用备份覆盖当前数据库中的对应表（建议先下载一份当前备份）"</span>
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
                        <span class="muted small">"命令行恢复：docker compose exec app user-panel-backend restore /app/data/backup.json"</span>
                    </div>
                </div>
            </div>

            {move || outcome.get().map(|o| view! {
                <div class="panel">
                    <h3>"恢复结果"</h3>
                    <div class="kv"><span>"格式"</span><div>{o.format}</div></div>
                    <div class="kv"><span>"表 / 行"</span><div>{format!("{} 张表 · {} 行", o.tables, o.rows)}</div></div>
                    <div class="kv"><span>"说明"</span><div>{o.message}</div></div>
                </div>
            })}
        </div>
    }
}

// ============================ 页签五：连接设置（自定义 PostgreSQL 对接） ============================

fn source_label(src: &str) -> &'static str {
    match src {
        "saved" => "面板保存的自定义配置（DATA_DIR/db_connection.json，重启后生效）",
        "env" => "环境变量 DATABASE_URL",
        "pg_env" => "PG* 环境变量（PGHOST / PGPORT / PGUSER / PGPASSWORD / PGDATABASE）",
        "default" => "默认本机 PostgreSQL（127.0.0.1:5432 / 用户 postgres / 库 user_panel）",
        _ => "未知来源",
    }
}

#[component]
fn DbConnectionTab() -> impl IntoView {
    let (info, set_info) = create_signal::<Option<DbConnectionDto>>(None);
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);
    let (test_result, set_test_result) = create_signal::<Option<DbConnTestDto>>(None);
    let (f_host, set_f_host) = create_signal(String::new());
    let (f_port, set_f_port) = create_signal("5432".to_string());
    let (f_database, set_f_database) = create_signal("user_panel".to_string());
    let (f_user, set_f_user) = create_signal("postgres".to_string());
    let (f_password, set_f_password) = create_signal(String::new());

    let reload = move || {
        set_err.set(String::new());
        spawn_local(async move {
            match api::db_connection().await {
                Ok(c) => {
                    if f_host.get_untracked().is_empty() {
                        if let Some(saved) = &c.saved {
                            set_f_host.set(saved.host.clone());
                            set_f_port.set(saved.port.to_string());
                            set_f_database.set(saved.database.clone());
                            set_f_user.set(saved.user.clone());
                        } else {
                            set_f_host.set(c.host.clone());
                            set_f_port.set(c.port.to_string());
                            set_f_database.set(c.database.clone());
                            set_f_user.set(c.user.clone());
                        }
                    }
                    set_info.set(Some(c));
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let payload = move || -> serde_json::Value {
        let port = f_port.get_untracked().parse::<u16>().unwrap_or(0);
        serde_json::json!({
            "host": f_host.get_untracked(),
            "port": port,
            "database": f_database.get_untracked(),
            "user": f_user.get_untracked(),
            "password": f_password.get_untracked(),
        })
    };

    let do_test = move || {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_test_result.set(None);
        set_busy.set(true);
        let body = payload();
        spawn_local(async move {
            match api::db_connection_test(&body).await {
                Ok(r) => set_test_result.set(Some(r)),
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    let do_save = move || {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy.set(true);
        let body = payload();
        spawn_local(async move {
            match api::db_connection_save(&body).await {
                Ok(r) => set_msg.set(r.message),
                Err(e) => set_err.set(e),
            }
            set_busy.set(false);
        });
    };

    let do_clear = move || {
        set_err.set(String::new());
        set_msg.set(String::new());
        set_test_result.set(None);
        set_busy.set(true);
        spawn_local(async move {
            match api::db_connection_clear().await {
                Ok(r) => {
                    set_msg.set(r.message);
                    set_busy.set(false);
                    reload();
                }
                Err(e) => {
                    set_err.set(e);
                    set_busy.set(false);
                }
            }
        });
    };

    view! {
        <div class="stack">
            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel">
                <h3>"当前数据库连接"</h3>
                {move || info.get().map(|c| {
                    let source = source_label(&c.source);
                    let target = format!("{}:{}/{}", c.host, c.port, c.database);
                    let user = c.user.clone();
                    let config_file = c.config_file.clone();
                    let ignore_saved = if c.ignore_saved { "是（IGNORE_SAVED_DB=1）".to_string() } else { "否".to_string() };
                    let saved_text = match &c.saved {
                        Some(s) => format!(
                            "{}:{} / 库 {} / 用户 {} / {}",
                            s.host, s.port, s.database, s.user,
                            if s.has_password { "已设置密码" } else { "无密码" }
                        ),
                        None => "无".to_string(),
                    };
                    let auto_create = if c.can_auto_create_database {
                        "允许（仅在目标库缺失时新建该库，不会改动任何已有数据库）".to_string()
                    } else {
                        "不允许（目标库名属于保留名，需手动创建）".to_string()
                    };
                    let note = c.note.clone();
                    view! {
                        <div class="kv"><span>"连接来源"</span><div>{source}</div></div>
                        <div class="kv"><span>"当前目标"</span><div class="mono">{target}</div></div>
                        <div class="kv"><span>"用户"</span><div class="mono">{user}</div></div>
                        <div class="kv"><span>"自动建库"</span><div>{auto_create}</div></div>
                        <div class="kv"><span>"已保存的自定义连接"</span><div>{saved_text}</div></div>
                        <div class="kv"><span>"配置文件路径"</span><div class="mono">{config_file}</div></div>
                        <div class="kv"><span>"忽略已保存配置"</span><div>{ignore_saved}</div></div>
                        <p class="muted small">{note}</p>
                    }
                })}
            </div>

            <div class="panel">
                <h3>"自定义对接 PostgreSQL（预留）"</h3>
                <p class="muted small">"可填写任意可达的 PostgreSQL：本机已有实例、宿主机上以 Docker 容器运行的 psql/postgres，或远程数据库。「测试连接」只做只读探测，不会创建或修改任何数据库与数据；「保存」只写入面板配置目录下的 db_connection.json（权限 0600），重启面板后生效。面板只会使用目标库（缺失时仅新建这一个库）并维护自己的表，绝不会影响服务器上其它已有数据库。若重启后无法连接，可删除该配置文件，或在环境变量设置 IGNORE_SAVED_DB=1 忽略它。"</p>
                <div class="grid-2">
                    <label class="field">
                        <span>"主机（容器内视角，宿主机 Docker 网关为 host.docker.internal）"</span>
                        <input type="text" placeholder="host.docker.internal / 127.0.0.1 / 远程 IP" prop:value=move || f_host.get() on:input=move |ev| set_f_host.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"端口"</span>
                        <input type="number" min="1" max="65535" prop:value=move || f_port.get() on:input=move |ev| set_f_port.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"数据库名（仅使用/新建该库）"</span>
                        <input type="text" placeholder="user_panel" prop:value=move || f_database.get() on:input=move |ev| set_f_database.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"用户名"</span>
                        <input type="text" placeholder="postgres" prop:value=move || f_user.get() on:input=move |ev| set_f_user.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"密码（仅保存到本地配置文件，接口不回显）"</span>
                        <input type="password" placeholder="留空表示无密码" prop:value=move || f_password.get() on:input=move |ev| set_f_password.set(event_target_value(&ev))/>
                    </label>
                </div>
                <div class="form-actions">
                    <button type="button" class="btn btn-secondary" prop:disabled=move || busy.get() on:click=move |_| do_test()>{move || if busy.get() { "处理中…" } else { "测试连接" }}</button>
                    <button type="button" class="btn btn-primary" prop:disabled=move || busy.get() on:click=move |_| do_save()>"保存自定义连接（重启后生效）"</button>
                    <button type="button" class="btn btn-ghost" prop:disabled=move || busy.get() on:click=move |_| do_clear()>"清除自定义连接"</button>
                </div>
                {move || test_result.get().map(|r| {
                    let cls = if r.ok { "alert alert-success" } else { "alert alert-error" };
                    let detail = if r.ok && !r.server_version.is_empty() {
                        format!("{}（服务器版本 {}）", r.message, r.server_version)
                    } else {
                        r.message.clone()
                    };
                    view! {
                        <div class=cls>
                            <div>{detail}</div>
                        </div>
                    }
                })}
            </div>
        </div>
    }
}
