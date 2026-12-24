use leptos::*;
use serde_json::json;

use crate::{api, types::SystemSettingsDto};

#[derive(Clone, Default)]
struct Form {
    app_base_url: String,
    pay_notify_base_url: String,
    cookie_secure: bool,
    expose_reset_token: bool,
    trust_proxy_headers: bool,
    login_rate_limit_max: String,
    login_rate_limit_window_secs: String,
    tmdb_api_key: String,
    tmdb_api_key_set: bool,
    smtp_host: String,
    smtp_port: String,
    smtp_tls: String,
    smtp_username: String,
    smtp_password: String,
    smtp_password_set: bool,
    smtp_from: String,
    alipay_app_id: String,
    alipay_private_key: String,
    alipay_private_key_set: bool,
    alipay_public_key: String,
    alipay_gateway: String,
    epay_gateway: String,
    epay_pid: String,
    epay_key: String,
    epay_key_set: bool,
    clear_tmdb: bool,
    clear_smtp: bool,
    clear_alipay: bool,
    clear_epay: bool,
}

impl Form {
    fn from_dto(d: SystemSettingsDto) -> Self {
        Self {
            app_base_url: d.app_base_url,
            pay_notify_base_url: d.pay_notify_base_url,
            cookie_secure: d.cookie_secure,
            expose_reset_token: d.expose_reset_token,
            trust_proxy_headers: d.trust_proxy_headers,
            login_rate_limit_max: d.login_rate_limit_max.to_string(),
            login_rate_limit_window_secs: d.login_rate_limit_window_secs.to_string(),
            tmdb_api_key: String::new(),
            tmdb_api_key_set: d.tmdb_api_key_set,
            smtp_host: d.smtp_host,
            smtp_port: d.smtp_port.to_string(),
            smtp_tls: if d.smtp_tls.is_empty() {
                "tls".into()
            } else {
                d.smtp_tls
            },
            smtp_username: d.smtp_username,
            smtp_password: String::new(),
            smtp_password_set: d.smtp_password_set,
            smtp_from: d.smtp_from,
            alipay_app_id: d.alipay_app_id,
            alipay_private_key: String::new(),
            alipay_private_key_set: d.alipay_private_key_set,
            alipay_public_key: d.alipay_public_key,
            alipay_gateway: d.alipay_gateway,
            epay_gateway: d.epay_gateway,
            epay_pid: d.epay_pid,
            epay_key: String::new(),
            epay_key_set: d.epay_key_set,
            clear_tmdb: false,
            clear_smtp: false,
            clear_alipay: false,
            clear_epay: false,
        }
    }
}

fn set_badge(is_set: bool) -> &'static str {
    if is_set {
        "badge badge-ok"
    } else {
        "badge"
    }
}

fn set_text(is_set: bool) -> &'static str {
    if is_set {
        "已配置（留空保持不变）"
    } else {
        "未配置"
    }
}

#[component]
pub fn SettingsPage() -> impl IntoView {
    let form = create_rw_signal(Form::default());
    let (loading, set_loading) = create_signal(true);
    let (saving, set_saving) = create_signal(false);
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());

    let reload = move || {
        set_loading.set(true);
        set_err.set(String::new());
        spawn_local(async move {
            match api::get_system_settings().await {
                Ok(dto) => form.set(Form::from_dto(dto)),
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    reload();

    let save = move || {
        let f = form.get_untracked();
        let rate_max = match f.login_rate_limit_max.trim().parse::<i64>() {
            Ok(v) => v,
            Err(_) => {
                set_err.set("登录失败次数上限必须为数字".into());
                return;
            }
        };
        let rate_win = match f.login_rate_limit_window_secs.trim().parse::<i64>() {
            Ok(v) => v,
            Err(_) => {
                set_err.set("登录限流窗口必须为数字".into());
                return;
            }
        };
        let smtp_port = match f.smtp_port.trim().parse::<u16>() {
            Ok(v) if v > 0 => v,
            _ => {
                set_err.set("SMTP 端口必须为 1-65535 的数字".into());
                return;
            }
        };
        let mut clear = Vec::<String>::new();
        if f.clear_tmdb {
            clear.push("tmdb_api_key".into());
        }
        if f.clear_smtp {
            clear.push("smtp_password".into());
        }
        if f.clear_alipay {
            clear.push("alipay_private_key".into());
        }
        if f.clear_epay {
            clear.push("epay_key".into());
        }
        let body = json!({
            "app_base_url": f.app_base_url.trim(),
            "pay_notify_base_url": f.pay_notify_base_url.trim(),
            "cookie_secure": f.cookie_secure,
            "expose_reset_token": f.expose_reset_token,
            "trust_proxy_headers": f.trust_proxy_headers,
            "login_rate_limit_max": rate_max,
            "login_rate_limit_window_secs": rate_win,
            "tmdb_api_key": f.tmdb_api_key.trim(),
            "smtp_host": f.smtp_host.trim(),
            "smtp_port": smtp_port,
            "smtp_tls": f.smtp_tls.trim(),
            "smtp_username": f.smtp_username.trim(),
            "smtp_password": f.smtp_password.trim(),
            "smtp_from": f.smtp_from.trim(),
            "alipay_app_id": f.alipay_app_id.trim(),
            "alipay_private_key": f.alipay_private_key.trim(),
            "alipay_public_key": f.alipay_public_key.trim(),
            "alipay_gateway": f.alipay_gateway.trim(),
            "epay_gateway": f.epay_gateway.trim(),
            "epay_pid": f.epay_pid.trim(),
            "epay_key": f.epay_key.trim(),
            "clear_secrets": clear,
        });
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::update_system_settings(&body).await {
                Ok(dto) => {
                    form.set(Form::from_dto(dto));
                    set_msg.set("设置已保存并立即生效（敏感密钥已加密保存，留空表示保持原值）".into());
                }
                Err(e) => set_err.set(e),
            }
            set_saving.set(false);
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"系统设置"</h2>
                    <p class="muted">"面板运行配置统一在此维护；保存后立即生效并写入数据库（敏感密钥加密存储）"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" prop:disabled=move || loading.get() on:click=move |_| reload()>
                        {move || if loading.get() { "加载中…" } else { "重新加载" }}
                    </button>
                    <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() || loading.get() on:click=move |_| save()>
                        {move || if saving.get() { "保存中…" } else { "保存设置" }}
                    </button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel form-panel">
                <h3>"基础与安全"</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"面板地址（用于播放链接 / 邮件正文）"</span>
                        <input type="text" placeholder="https://panel.example.com" prop:value=move || form.get().app_base_url on:input=move |ev| form.update(|f| f.app_base_url = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"支付回调地址（留空跟随面板地址）"</span>
                        <input type="text" placeholder="https://panel.example.com" prop:value=move || form.get().pay_notify_base_url on:input=move |ev| form.update(|f| f.pay_notify_base_url = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"登录失败次数上限（1-100）"</span>
                        <input type="number" prop:value=move || form.get().login_rate_limit_max on:input=move |ev| form.update(|f| f.login_rate_limit_max = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"登录限流窗口（秒，10-86400）"</span>
                        <input type="number" prop:value=move || form.get().login_rate_limit_window_secs on:input=move |ev| form.update(|f| f.login_rate_limit_window_secs = event_target_value(&ev))/>
                    </label>
                </div>
                <div class="settings-checks">
                    <label class="check-row"><input type="checkbox" prop:checked=move || form.get().cookie_secure on:change=move |ev| form.update(|f| f.cookie_secure = event_target_checked(&ev))/>"会话 Cookie 使用 Secure（HTTPS 部署开启）"</label>
                    <label class="check-row"><input type="checkbox" prop:checked=move || form.get().expose_reset_token on:change=move |ev| form.update(|f| f.expose_reset_token = event_target_checked(&ev))/>"忘记密码响应回显重置令牌（仅开发调试，生产禁止）"</label>
                    <label class="check-row"><input type="checkbox" prop:checked=move || form.get().trust_proxy_headers on:change=move |ev| form.update(|f| f.trust_proxy_headers = event_target_checked(&ev))/>"信任反向代理的 X-Forwarded-For（仅当面板前有可信代理）"</label>
                </div>
            </div>

            <div class="panel form-panel">
                <h3>"TMDB 刮削"</h3>
                <label class="field">
                    <span>"TMDB API Key（v3 key 或 v4 Read Access Token）" <span class=move || set_badge(form.get().tmdb_api_key_set)>{move || if form.get().tmdb_api_key_set { "已配置" } else { "未配置" }}</span></span>
                    <input type="password" placeholder=move || set_text(form.get().tmdb_api_key_set) prop:value=move || form.get().tmdb_api_key on:input=move |ev| form.update(|f| f.tmdb_api_key = event_target_value(&ev))/>
                </label>
                <label class="check-row"><input type="checkbox" prop:checked=move || form.get().clear_tmdb on:change=move |ev| form.update(|f| f.clear_tmdb = event_target_checked(&ev))/>"保存时清除已保存的 TMDB Key"</label>
            </div>

            <div class="panel form-panel">
                <h3>"SMTP 邮件（找回密码）"</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"SMTP 主机"</span>
                        <input type="text" placeholder="smtp.example.com" prop:value=move || form.get().smtp_host on:input=move |ev| form.update(|f| f.smtp_host = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"端口"</span>
                        <input type="number" placeholder="465" prop:value=move || form.get().smtp_port on:input=move |ev| form.update(|f| f.smtp_port = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"加密方式"</span>
                        <select prop:value=move || form.get().smtp_tls on:change=move |ev| form.update(|f| f.smtp_tls = event_target_value(&ev))>
                            <option value="tls" prop:selected=move || form.get().smtp_tls == "tls">"TLS（通常 465）"</option>
                            <option value="starttls" prop:selected=move || form.get().smtp_tls == "starttls">"STARTTLS（通常 587）"</option>
                            <option value="none" prop:selected=move || form.get().smtp_tls == "none">"无加密（仅本地测试）"</option>
                        </select>
                    </label>
                    <label class="field">
                        <span>"SMTP 用户名"</span>
                        <input type="text" placeholder="noreply@example.com" prop:value=move || form.get().smtp_username on:input=move |ev| form.update(|f| f.smtp_username = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"发件人（留空同用户名）"</span>
                        <input type="text" placeholder="曲奇 <noreply@example.com>" prop:value=move || form.get().smtp_from on:input=move |ev| form.update(|f| f.smtp_from = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"SMTP 密码" <span class=move || set_badge(form.get().smtp_password_set)>{move || if form.get().smtp_password_set { "已配置" } else { "未配置" }}</span></span>
                        <input type="password" placeholder=move || set_text(form.get().smtp_password_set) prop:value=move || form.get().smtp_password on:input=move |ev| form.update(|f| f.smtp_password = event_target_value(&ev))/>
                    </label>
                </div>
                <label class="check-row"><input type="checkbox" prop:checked=move || form.get().clear_smtp on:change=move |ev| form.update(|f| f.clear_smtp = event_target_checked(&ev))/>"保存时清除已保存的 SMTP 密码"</label>
            </div>

            <div class="panel form-panel">
                <h3>"支付宝当面付"</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"App ID"</span>
                        <input type="text" prop:value=move || form.get().alipay_app_id on:input=move |ev| form.update(|f| f.alipay_app_id = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"网关"</span>
                        <input type="text" placeholder="https://openapi.alipay.com/gateway.do" prop:value=move || form.get().alipay_gateway on:input=move |ev| form.update(|f| f.alipay_gateway = event_target_value(&ev))/>
                    </label>
                </div>
                <label class="field">
                    <span>"应用私钥（PEM）" <span class=move || set_badge(form.get().alipay_private_key_set)>{move || if form.get().alipay_private_key_set { "已配置" } else { "未配置" }}</span></span>
                    <textarea rows="4" placeholder=move || if form.get().alipay_private_key_set { "已配置（留空保持不变）" } else { "-----BEGIN PRIVATE KEY-----..." } prop:value=move || form.get().alipay_private_key on:input=move |ev| form.update(|f| f.alipay_private_key = event_target_value(&ev))></textarea>
                </label>
                <label class="field">
                    <span>"支付宝公钥（PEM）"</span>
                    <textarea rows="3" placeholder="-----BEGIN PUBLIC KEY-----..." prop:value=move || form.get().alipay_public_key on:input=move |ev| form.update(|f| f.alipay_public_key = event_target_value(&ev))></textarea>
                </label>
                <label class="check-row"><input type="checkbox" prop:checked=move || form.get().clear_alipay on:change=move |ev| form.update(|f| f.clear_alipay = event_target_checked(&ev))/>"保存时清除已保存的支付宝应用私钥"</label>
            </div>

            <div class="panel form-panel">
                <h3>"易支付"</h3>
                <div class="grid-2">
                    <label class="field">
                        <span>"网关地址"</span>
                        <input type="text" placeholder="https://pay.example.com" prop:value=move || form.get().epay_gateway on:input=move |ev| form.update(|f| f.epay_gateway = event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"商户 PID"</span>
                        <input type="text" prop:value=move || form.get().epay_pid on:input=move |ev| form.update(|f| f.epay_pid = event_target_value(&ev))/>
                    </label>
                </div>
                <label class="field">
                    <span>"商户密钥" <span class=move || set_badge(form.get().epay_key_set)>{move || if form.get().epay_key_set { "已配置" } else { "未配置" }}</span></span>
                    <input type="password" placeholder=move || set_text(form.get().epay_key_set) prop:value=move || form.get().epay_key on:input=move |ev| form.update(|f| f.epay_key = event_target_value(&ev))/>
                </label>
                <label class="check-row"><input type="checkbox" prop:checked=move || form.get().clear_epay on:change=move |ev| form.update(|f| f.clear_epay = event_target_checked(&ev))/>"保存时清除已保存的易支付商户密钥"</label>
            </div>
        </div>
    }
}
