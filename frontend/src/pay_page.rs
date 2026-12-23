use gloo_timers::future::TimeoutFuture;
use leptos::*;

use crate::{api, types::*};

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

fn fmt_yuan(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

fn channel_label(ch: &str) -> &'static str {
    match ch {
        "alipay_f2f" => "支付宝当面付",
        "epay" => "易支付",
        "balance" => "余额支付",
        "mock" => "演示支付",
        _ => "未知渠道",
    }
}

fn status_label(st: &str) -> &'static str {
    match st {
        "paid" => "已支付",
        "closed" => "已关闭",
        _ => "待支付",
    }
}

fn kind_label(kind: &str) -> &'static str {
    if kind == "vip" {
        "VIP 会员"
    } else {
        "余额充值"
    }
}

fn yuan_text_to_cents(raw: &str) -> i64 {
    let t = raw.trim();
    let (int_part, frac_part) = match t.split_once('.') {
        Some((a, b)) => (a, b),
        None => (t, ""),
    };
    let int: i64 = int_part.parse().unwrap_or(0);
    let frac: i64 = format!("{:0<2}", frac_part.chars().take(2).collect::<String>())
        .parse()
        .unwrap_or(0);
    (int * 100 + frac).max(0)
}

#[derive(Clone, Debug)]
struct ActiveOrder {
    order_no: String,
    package_name: String,
    amount_cents: i64,
    channel: String,
    pay_type: String,
    qr_svg: Option<String>,
    pay_url: Option<String>,
    status: String,
    expires_at: String,
}

// ============================ 用户端：会员与充值 ============================

#[component]
pub fn PayPage() -> impl IntoView {
    let (catalog, set_catalog) = create_signal::<Option<PayCatalog>>(None);
    let (orders, set_orders) = create_signal(Vec::<PayOrderDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);
    let (channel, set_channel) = create_signal("alipay_f2f".to_string());
    let (active, set_active) = create_signal::<Option<ActiveOrder>>(None);
    let (poll_token, set_poll_token) = create_signal(0u32);

    let reload_catalog = move || {
        spawn_local(async move {
            match api::get_pay_catalog().await {
                Ok(c) => {
                    // 默认渠道：优先支付宝当面付 → 易支付 → 余额 → 演示
                    let cur = channel.get_untracked();
                    let cur_ok = match cur.as_str() {
                        "alipay_f2f" => c.channels.alipay_f2f,
                        "epay" => c.channels.epay,
                        "balance" => c.channels.balance,
                        "mock" => c.channels.mock,
                        _ => false,
                    };
                    if !cur_ok {
                        let next = if c.channels.alipay_f2f {
                            "alipay_f2f"
                        } else if c.channels.epay {
                            "epay"
                        } else if c.channels.mock {
                            "mock"
                        } else {
                            "balance"
                        };
                        set_channel.set(next.to_string());
                    }
                    set_catalog.set(Some(c));
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    let reload_orders = move || {
        spawn_local(async move {
            if let Ok(list) = api::list_my_orders().await {
                set_orders.set(list);
            }
        });
    };
    reload_catalog();
    reload_orders();

    let apply_order_result = move |ord: PayOrderDto, quiet: bool| {
        if ord.status == "paid" {
            set_msg.set(format!("订单 {} 已支付成功，权益已到账", ord.order_no));
            set_active.update(|a| {
                if let Some(active) = a {
                    if active.order_no == ord.order_no {
                        active.status = "paid".to_string();
                    }
                }
            });
            reload_catalog();
            reload_orders();
        } else if ord.status == "closed" {
            if !quiet {
                set_err.set("订单已关闭或过期，请重新下单".into());
            }
            set_active.update(|a| {
                if let Some(active) = a {
                    if active.order_no == ord.order_no {
                        active.status = "closed".to_string();
                    }
                }
            });
            reload_orders();
        } else if !quiet {
            set_msg.set("订单仍待支付，请完成支付后稍候（页面会自动刷新状态）".into());
        }
    };

    let start_polling = move |order_no: String, token: u32| {
        spawn_local(async move {
            for _ in 0..40 {
                TimeoutFuture::new(3000).await;
                if poll_token.get_untracked() != token {
                    break;
                }
                match api::get_pay_order(&order_no).await {
                    Ok(ord) => {
                        if ord.status != "pending" {
                            apply_order_result(ord, false);
                            break;
                        }
                    }
                    Err(_) => {}
                }
            }
        });
    };

    let check_active = move || {
        if let Some(a) = active.get_untracked() {
            let no = a.order_no.clone();
            spawn_local(async move {
                match api::get_pay_order(&no).await {
                    Ok(ord) => apply_order_result(ord, false),
                    Err(e) => set_err.set(e),
                }
            });
        }
    };

    let create = move |kind: &'static str, package_id: i64| {
        let ch = channel.get_untracked();
        set_err.set(String::new());
        set_msg.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            let body = serde_json::json!({
                "kind": kind,
                "package_id": package_id,
                "channel": ch
            });
            match api::create_pay_order(&body).await {
                Ok(resp) => {
                    set_busy.set(false);
                    if resp.order.status == "paid" {
                        set_active.set(None);
                        set_msg.set(format!(
                            "支付成功：{}（{} 元）",
                            resp.order.package_name,
                            fmt_yuan(resp.order.amount_cents)
                        ));
                        reload_catalog();
                        reload_orders();
                    } else {
                        let no = resp.order.order_no.clone();
                        set_active.set(Some(ActiveOrder {
                            order_no: resp.order.order_no.clone(),
                            package_name: resp.order.package_name.clone(),
                            amount_cents: resp.order.amount_cents,
                            channel: resp.order.channel.clone(),
                            pay_type: resp.pay_type.clone(),
                            qr_svg: resp.qr_svg.clone(),
                            pay_url: resp.pay_url.clone(),
                            status: resp.order.status.clone(),
                            expires_at: fmt_time(&resp.order.expires_at),
                        }));
                        let token = poll_token.get_untracked().wrapping_add(1);
                        set_poll_token.set(token);
                        reload_orders();
                        start_polling(no, token);
                    }
                }
                Err(e) => {
                    set_busy.set(false);
                    set_err.set(e);
                }
            }
        });
    };

    let mock_pay = move |order_no: String| {
        set_err.set(String::new());
        spawn_local(async move {
            match api::mock_pay_order(&order_no).await {
                Ok(ord) => apply_order_result(ord, false),
                Err(e) => set_err.set(e),
            }
        });
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"会员与充值"</h2>
                    <p class="muted">"这里可以充值余额、用余额或支付宝 / 易支付购买 VIP 会员。VIP 到期时间会在购买成功后自动顺延；支付回调与主动查单都会经过签名校验与金额校验。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" on:click=move |_| { reload_catalog(); reload_orders(); }>"刷新"</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || match catalog.get() {
                None => view! { <p class="muted">"加载中…"</p> }.into_view(),
                Some(c) => {
                    let bal = format!("{} 元", fmt_yuan(c.balance_cents));
                    let vip = match &c.vip_expires_at {
                        Some(t) => format!("VIP 到期时间：{}", fmt_time(t)),
                        None => "尚未开通 VIP".to_string(),
                    };
                    let ch = c.channels.clone();
                    view! {
                        <div class="stack">
                            <div class="panel">
                                <div class="media-head">
                                    <h3>"我的钱包"</h3>
                                </div>
                                <div class="kv"><span>"账户余额"</span><div>{bal}</div></div>
                                <div class="kv"><span>"会员状态"</span><div>{vip}</div></div>
                                <div class="kv"><span>"支付方式"</span>
                                    <div>
                                        <select on:change=move |ev| set_channel.set(event_target_value(&ev))>
                                            {ch.alipay_f2f.then(|| view! { <option value="alipay_f2f" prop:selected=move || channel.get() == "alipay_f2f">"支付宝当面付（扫码）"</option> })}
                                            {ch.epay.then(|| view! { <option value="epay" prop:selected=move || channel.get() == "epay">"易支付（跳转收银台）"</option> })}
                                            <option value="balance" prop:selected=move || channel.get() == "balance">"余额支付（仅购买 VIP）"</option>
                                            {ch.mock.then(|| view! { <option value="mock" prop:selected=move || channel.get() == "mock">"演示支付（测试用）"</option> })}
                                        </select>
                                    </div>
                                </div>
                                {(!ch.alipay_f2f && !ch.epay).then(|| view! {
                                    <p class="muted">"提示：管理员尚未配置支付宝当面付（ALIPAY_*）或易支付（EPAY_*）渠道，目前只能使用余额或演示支付。"</p>
                                })}
                            </div>

                            {move || active.get().map(|a| {
                                let paid_cls = if a.status == "paid" { "badge badge-ok" } else if a.status == "closed" { "badge badge-off" } else { "badge badge-cat" };
                                let st_text = status_label(&a.status).to_string();
                                let a_no = a.order_no.clone();
                                let a_no_mock = a.order_no.clone();
                                let a_no_check = a.order_no.clone();
                                let is_mock = a.pay_type == "mock" && a.status == "pending";
                                let is_qr = a.pay_type == "qr" && a.qr_svg.is_some() && a.status == "pending";
                                let qr_html = a.qr_svg.clone().unwrap_or_default();
                                let is_redirect = a.pay_type == "redirect" && a.pay_url.is_some() && a.status == "pending";
                                let pay_url = a.pay_url.clone().unwrap_or_default();
                                view! {
                                    <div class="panel">
                                        <div class="media-head">
                                            <h3>"当前订单"</h3>
                                            <span class=paid_cls>{st_text}</span>
                                        </div>
                                        <div class="kv"><span>"订单号"</span><div>{a_no.clone()}</div></div>
                                        <div class="kv"><span>"商品"</span><div>{format!("{}（{} 元）", a.package_name, fmt_yuan(a.amount_cents))}</div></div>
                                        <div class="kv"><span>"渠道"</span><div>{format!("{}（{}）", channel_label(&a.channel), a.pay_type)}</div></div>
                                        <div class="kv"><span>"有效期至"</span><div>{a.expires_at.clone()}</div></div>
                                        {is_qr.then(|| view! {
                                            <div class="pay-qr-box">
                                                <div class="pay-qr" inner_html=qr_html.clone()></div>
                                                <p class="muted">"请用支付宝 App 扫码支付，页面每 3 秒自动查询订单状态；支付完成后会员 / 余额会自动到账。"</p>
                                            </div>
                                        })}
                                        {is_redirect.then(|| view! {
                                            <div class="form-actions">
                                                <a class="btn btn-primary" href=pay_url.clone() target="_blank" rel="noopener noreferrer">"前往收银台支付"</a>
                                                <p class="muted">"在新窗口完成支付后回到这里点击「刷新支付状态」；若已回跳本页面，状态会自动更新。"</p>
                                            </div>
                                        })}
                                        {is_mock.then(|| view! {
                                            <div class="form-actions">
                                                <button type="button" class="btn btn-primary" on:click={let no = a_no_mock.clone(); move |_| mock_pay(no.clone())}>"模拟支付成功（演示渠道）"</button>
                                            </div>
                                        })}
                                        <div class="row-actions">
                                            <button type="button" class="btn btn-secondary small" on:click={let no = a_no_check.clone(); move |_| check_active()}>"刷新支付状态"</button>
                                            {(a.status != "pending").then(|| view! {
                                                <button type="button" class="btn btn-ghost small" on:click=move |_| set_active.set(None)>"收起"</button>
                                            })}
                                        </div>
                                    </div>
                                }
                            })}

                            <h3>"VIP 会员套餐"</h3>
                            <div class="stack">
                                {move || catalog.get().map(|c| c.vip_packages.into_iter().map(|p| {
                                    let pid = p.id;
                                    let price = format!("{} 元", fmt_yuan(p.price_cents));
                                    let desc = if p.description.is_empty() { format!("{} 天 VIP 会员", p.days) } else { p.description.clone() };
                                    view! {
                                        <div class="panel">
                                            <div class="media-head">
                                                <h3>{p.name.clone()}</h3>
                                                <span class="badge badge-cat">{format!("{} 天", p.days)}</span>
                                            </div>
                                            <div class="kv"><span>"说明"</span><div>{desc}</div></div>
                                            <div class="kv"><span>"价格"</span><div>{price}</div></div>
                                            <div class="row-actions">
                                                <button type="button" class="btn btn-primary small" disabled=move || busy.get() on:click=move |_| create("vip", pid)>"购买"</button>
                                            </div>
                                        </div>
                                    }
                                }).collect_view()).into_view()}
                            </div>

                            <h3>"余额充值"</h3>
                            <div class="stack">
                                {move || catalog.get().map(|c| c.topup_packages.into_iter().map(|p| {
                                    let pid = p.id;
                                    let amount = format!("{} 元", fmt_yuan(p.amount_cents));
                                    let bonus = if p.bonus_cents > 0 { format!("赠送 {} 元（到账 {} 元）", fmt_yuan(p.bonus_cents), fmt_yuan(p.amount_cents + p.bonus_cents)) } else { "无赠送".to_string() };
                                    view! {
                                        <div class="panel">
                                            <div class="media-head">
                                                <h3>{p.label.clone()}</h3>
                                            </div>
                                            <div class="kv"><span>"支付金额"</span><div>{amount}</div></div>
                                            <div class="kv"><span>"赠送"</span><div>{bonus}</div></div>
                                            <div class="row-actions">
                                                <button type="button" class="btn btn-primary small" disabled=move || busy.get() on:click=move |_| create("topup", pid)>"充值"</button>
                                            </div>
                                        </div>
                                    }
                                }).collect_view()).into_view()}
                            </div>

                            <h3>"我的订单"</h3>
                            <div class="stack">
                                {move || orders.get().into_iter().map(|o| {
                                    let cls = if o.status == "paid" { "badge badge-ok" } else if o.status == "closed" { "badge badge-off" } else { "badge badge-cat" };
                                    let st = status_label(&o.status).to_string();
                                    let amount = if o.kind == "topup" && o.bonus_cents > 0 {
                                        format!("{} 元（含赠送 {} 元）", fmt_yuan(o.amount_cents), fmt_yuan(o.bonus_cents))
                                    } else {
                                        format!("{} 元", fmt_yuan(o.amount_cents))
                                    };
                                    let time = o.paid_at.clone().map(|t| fmt_time(&t)).unwrap_or_else(|| fmt_time(&o.created_at));
                                    view! {
                                        <div class="panel">
                                            <div class="media-head">
                                                <h3>{format!("{} · {}", kind_label(&o.kind), o.package_name)}</h3>
                                                <span class=cls>{st}</span>
                                            </div>
                                            <div class="kv"><span>"订单号"</span><div>{o.order_no.clone()}</div></div>
                                            <div class="kv"><span>"金额"</span><div>{amount}</div></div>
                                            <div class="kv"><span>"渠道"</span><div>{channel_label(&o.channel)}</div></div>
                                            <div class="kv"><span>"时间"</span><div>{time}</div></div>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    }.into_view()
                }
            }}
        </div>
    }
}

// ============================ 管理端：套餐与订单 ============================

#[component]
pub fn PayAdminPage() -> impl IntoView {
    let (tab, set_tab) = create_signal("vip".to_string());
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
                    <h2>"支付管理"</h2>
                    <p class="muted">"维护 VIP 套餐、余额充值档位，并查看全站支付订单。金额单位为元，前端会换算成分提交给后端校验。"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class=move || tab_class("vip") on:click=move |_| set_tab.set("vip".to_string())>"VIP 套餐"</button>
                    <button type="button" class=move || tab_class("topup") on:click=move |_| set_tab.set("topup".to_string())>"充值档位"</button>
                    <button type="button" class=move || tab_class("orders") on:click=move |_| set_tab.set("orders".to_string())>"订单"</button>
                </div>
            </header>
            {move || (tab.get() == "vip").then(|| view! { <VipPackagesAdmin/> })}
            {move || (tab.get() == "topup").then(|| view! { <TopupPackagesAdmin/> })}
            {move || (tab.get() == "orders").then(|| view! { <OrdersAdmin/> })}
        </div>
    }
}

#[component]
fn VipPackagesAdmin() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<VipPackageDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_name, set_f_name) = create_signal(String::new());
    let (f_days, set_f_days) = create_signal("30".to_string());
    let (f_price, set_f_price) = create_signal("15.00".to_string());
    let (f_desc, set_f_desc) = create_signal(String::new());
    let (f_enabled, set_f_enabled) = create_signal("true".to_string());
    let (f_sort, set_f_sort) = create_signal("100".to_string());
    let (saving, set_saving) = create_signal(false);

    let reload = move || {
        spawn_local(async move {
            match api::list_vip_packages_admin().await {
                Ok(list) => {
                    set_items.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let open_create = move || {
        set_edit_id.set(None);
        set_f_name.set(String::new());
        set_f_days.set("30".to_string());
        set_f_price.set("15.00".to_string());
        set_f_desc.set(String::new());
        set_f_enabled.set("true".to_string());
        set_f_sort.set("100".to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |p: VipPackageDto| {
        set_edit_id.set(Some(p.id));
        set_f_name.set(p.name.clone());
        set_f_days.set(p.days.to_string());
        set_f_price.set(fmt_yuan(p.price_cents));
        set_f_desc.set(p.description.clone());
        set_f_enabled.set(if p.enabled { "true".into() } else { "false".into() });
        set_f_sort.set(p.sort.to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let name = f_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_err.set("套餐名称不能为空".into());
            return;
        }
        let body = serde_json::json!({
            "name": name,
            "days": f_days.get_untracked().trim().parse::<i32>().unwrap_or(0),
            "price_cents": yuan_text_to_cents(&f_price.get_untracked()),
            "description": f_desc.get_untracked().trim(),
            "enabled": f_enabled.get_untracked() == "true",
            "sort": f_sort.get_untracked().trim().parse::<i32>().unwrap_or(100)
        });
        let editing = edit_id.get_untracked();
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_vip_package(&body).await.map(|_| ()),
                Some(id) => api::update_vip_package(id, &body).await.map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() { "VIP 套餐已更新".into() } else { "VIP 套餐已创建".into() });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |p: VipPackageDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let q = format!("确定删除 VIP 套餐「{}」吗？历史订单不受影响。", p.name);
                w.confirm_with_message(&q).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = p.id;
        let name = p.name.clone();
        spawn_local(async move {
            match api::delete_vip_package(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除套餐「{name}」"));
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
                <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建 VIP 套餐"</button>
            </div>
            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑 VIP 套餐" } else { "新建 VIP 套餐" }}</h3>
                    <div class="grid-2">
                        <label class="field"><span>"套餐名称"</span>
                            <input type="text" placeholder="如：月卡" prop:value=move || f_name.get() on:input=move |ev| set_f_name.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"VIP 天数（1-3650）"</span>
                            <input type="number" min="1" max="3650" prop:value=move || f_days.get() on:input=move |ev| set_f_days.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"价格（元，如 15.00）"</span>
                            <input type="text" placeholder="15.00" prop:value=move || f_price.get() on:input=move |ev| set_f_price.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"描述（可选）"</span>
                            <input type="text" prop:value=move || f_desc.get() on:input=move |ev| set_f_desc.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"状态"</span>
                            <select on:change=move |ev| set_f_enabled.set(event_target_value(&ev))>
                                <option value="true" prop:selected=move || f_enabled.get() == "true">"启用"</option>
                                <option value="false" prop:selected=move || f_enabled.get() == "false">"停用"</option>
                            </select></label>
                        <label class="field"><span>"排序（越小越前）"</span>
                            <input type="number" prop:value=move || f_sort.get() on:input=move |ev| set_f_sort.set(event_target_value(&ev))/></label>
                    </div>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-ghost" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="stack">
                {move || items.get().into_iter().map(|p| {
                    let p_edit = p.clone();
                    let p_del = p.clone();
                    let cls = if p.enabled { "badge badge-ok" } else { "badge badge-off" };
                    let st = if p.enabled { "启用" } else { "停用" };
                    let desc = if p.description.is_empty() { "—".to_string() } else { p.description.clone() };
                    view! {
                        <div class="panel">
                            <div class="media-head">
                                <h3>{p.name.clone()}</h3>
                                <span class=cls>{st}</span>
                            </div>
                            <div class="kv"><span>"天数 / 价格"</span><div>{format!("{} 天 · {} 元", p.days, fmt_yuan(p.price_cents))}</div></div>
                            <div class="kv"><span>"描述"</span><div>{desc}</div></div>
                            <div class="row-actions">
                                <button type="button" class="btn btn-secondary small" on:click=move |_| open_edit(p_edit.clone())>"编辑"</button>
                                <button type="button" class="btn btn-danger small" on:click=move |_| remove(p_del.clone())>"删除"</button>
                            </div>
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

#[component]
fn TopupPackagesAdmin() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<TopupPackageDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_label, set_f_label) = create_signal(String::new());
    let (f_amount, set_f_amount) = create_signal("10.00".to_string());
    let (f_bonus, set_f_bonus) = create_signal("0".to_string());
    let (f_enabled, set_f_enabled) = create_signal("true".to_string());
    let (f_sort, set_f_sort) = create_signal("100".to_string());
    let (saving, set_saving) = create_signal(false);

    let reload = move || {
        spawn_local(async move {
            match api::list_topup_packages_admin().await {
                Ok(list) => {
                    set_items.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    let open_create = move || {
        set_edit_id.set(None);
        set_f_label.set(String::new());
        set_f_amount.set("10.00".to_string());
        set_f_bonus.set("0".to_string());
        set_f_enabled.set("true".to_string());
        set_f_sort.set("100".to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |p: TopupPackageDto| {
        set_edit_id.set(Some(p.id));
        set_f_label.set(p.label.clone());
        set_f_amount.set(fmt_yuan(p.amount_cents));
        set_f_bonus.set(fmt_yuan(p.bonus_cents));
        set_f_enabled.set(if p.enabled { "true".into() } else { "false".into() });
        set_f_sort.set(p.sort.to_string());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let save = move || {
        let label = f_label.get_untracked().trim().to_string();
        if label.is_empty() {
            set_err.set("档位名称不能为空".into());
            return;
        }
        let body = serde_json::json!({
            "label": label,
            "amount_cents": yuan_text_to_cents(&f_amount.get_untracked()),
            "bonus_cents": yuan_text_to_cents(&f_bonus.get_untracked()),
            "enabled": f_enabled.get_untracked() == "true",
            "sort": f_sort.get_untracked().trim().parse::<i32>().unwrap_or(100)
        });
        let editing = edit_id.get_untracked();
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_topup_package(&body).await.map(|_| ()),
                Some(id) => api::update_topup_package(id, &body).await.map(|_| ()),
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() { "充值档位已更新".into() } else { "充值档位已创建".into() });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |p: TopupPackageDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                let q = format!("确定删除充值档位「{}」吗？历史订单不受影响。", p.label);
                w.confirm_with_message(&q).ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = p.id;
        let label = p.label.clone();
        spawn_local(async move {
            match api::delete_topup_package(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除充值档位「{label}」"));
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
                <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建充值档位"</button>
            </div>
            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑充值档位" } else { "新建充值档位" }}</h3>
                    <div class="grid-2">
                        <label class="field"><span>"档位名称"</span>
                            <input type="text" placeholder="如：充值 10 元" prop:value=move || f_label.get() on:input=move |ev| set_f_label.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"充值金额（元）"</span>
                            <input type="text" placeholder="10.00" prop:value=move || f_amount.get() on:input=move |ev| set_f_amount.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"赠送金额（元，可为 0）"</span>
                            <input type="text" placeholder="0" prop:value=move || f_bonus.get() on:input=move |ev| set_f_bonus.set(event_target_value(&ev))/></label>
                        <label class="field"><span>"状态"</span>
                            <select on:change=move |ev| set_f_enabled.set(event_target_value(&ev))>
                                <option value="true" prop:selected=move || f_enabled.get() == "true">"启用"</option>
                                <option value="false" prop:selected=move || f_enabled.get() == "false">"停用"</option>
                            </select></label>
                        <label class="field"><span>"排序（越小越前）"</span>
                            <input type="number" prop:value=move || f_sort.get() on:input=move |ev| set_f_sort.set(event_target_value(&ev))/></label>
                    </div>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-ghost" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="stack">
                {move || items.get().into_iter().map(|p| {
                    let p_edit = p.clone();
                    let p_del = p.clone();
                    let cls = if p.enabled { "badge badge-ok" } else { "badge badge-off" };
                    let st = if p.enabled { "启用" } else { "停用" };
                    view! {
                        <div class="panel">
                            <div class="media-head">
                                <h3>{p.label.clone()}</h3>
                                <span class=cls>{st}</span>
                            </div>
                            <div class="kv"><span>"充值 / 赠送"</span><div>{format!("{} 元 · 赠送 {} 元", fmt_yuan(p.amount_cents), fmt_yuan(p.bonus_cents))}</div></div>
                            <div class="row-actions">
                                <button type="button" class="btn btn-secondary small" on:click=move |_| open_edit(p_edit.clone())>"编辑"</button>
                                <button type="button" class="btn btn-danger small" on:click=move |_| remove(p_del.clone())>"删除"</button>
                            </div>
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

#[component]
fn OrdersAdmin() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<PayOrderDto>::new());
    let (total, set_total) = create_signal(0i64);
    let (page, set_page) = create_signal(1i64);
    let (status, set_status) = create_signal(String::new());
    let (err, set_err) = create_signal(String::new());

    let reload = move || {
        let p = page.get_untracked();
        let st = status.get_untracked();
        spawn_local(async move {
            match api::list_admin_orders(p, 20, &st).await {
                Ok(resp) => {
                    set_items.set(resp.items);
                    set_total.set(resp.total);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
        });
    };
    reload();

    view! {
        <div class="stack">
            <div class="head-actions">
                <select on:change=move |ev| { set_status.set(event_target_value(&ev)); set_page.set(1); reload(); }>
                    <option value="" prop:selected=move || status.get().is_empty()>"全部状态"</option>
                    <option value="pending" prop:selected=move || status.get() == "pending">"待支付"</option>
                    <option value="paid" prop:selected=move || status.get() == "paid">"已支付"</option>
                    <option value="closed" prop:selected=move || status.get() == "closed">"已关闭"</option>
                </select>
                <button type="button" class="btn btn-secondary" on:click=move |_| reload()>"刷新"</button>
            </div>
            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            <p class="muted">{move || format!("共 {} 条订单，第 {} 页", total.get(), page.get())}</p>
            <div class="stack">
                {move || items.get().into_iter().map(|o| {
                    let cls = if o.status == "paid" { "badge badge-ok" } else if o.status == "closed" { "badge badge-off" } else { "badge badge-cat" };
                    let st = status_label(&o.status).to_string();
                    let amount = format!("{} 元", fmt_yuan(o.amount_cents));
                    let time = o.paid_at.clone().map(|t| fmt_time(&t)).unwrap_or_else(|| fmt_time(&o.created_at));
                    view! {
                        <div class="panel">
                            <div class="media-head">
                                <h3>{format!("{} · {} · {}", o.username, kind_label(&o.kind), o.package_name)}</h3>
                                <span class=cls>{st}</span>
                            </div>
                            <div class="kv"><span>"订单号"</span><div>{o.order_no.clone()}</div></div>
                            <div class="kv"><span>"金额"</span><div>{amount}</div></div>
                            <div class="kv"><span>"渠道 / 交易号"</span><div>{format!("{} / {}", channel_label(&o.channel), if o.trade_no.is_empty() { "—".to_string() } else { o.trade_no.clone() })}</div></div>
                            <div class="kv"><span>"时间"</span><div>{time}</div></div>
                        </div>
                    }
                }).collect_view()}
            </div>
            <div class="head-actions">
                <button type="button" class="btn btn-secondary small" disabled=move || page.get() <= 1 on:click=move |_| { let p = page.get_untracked(); if p > 1 { set_page.set(p - 1); reload(); } }>"上一页"</button>
                <button type="button" class="btn btn-secondary small" disabled=move || page.get() * 20 >= total.get() on:click=move |_| { set_page.set(page.get_untracked() + 1); reload(); }>"下一页"</button>
            </div>
        </div>
    }
}
