use leptos::*;

use crate::{
    api,
    mount_page::MountPage,
    strm_page::StrmPage,
    pay_page::{PayAdminPage, PayPage},
    player_page::{PlayerAdminPage, PlayersPage},
    db_page::DbAdminPage,
    settings_page::SettingsPage,
    archive_page::ArchivePage,
    pages::{CloudPage, MediaAdminPage, MediaPage},
    types::*,
};

#[derive(Clone, Copy)]
pub struct AuthCtx {
    pub user: RwSignal<Option<Me>>,
}

fn fmt_time(raw: &str) -> String {
    raw.replace('T', " ").chars().take(19).collect()
}

fn tab_class(active: bool) -> String {
    if active {
        "tab active".into()
    } else {
        "tab".into()
    }
}

// ============================ App 根组件 ============================

#[component]
pub fn App() -> impl IntoView {
    let user = create_rw_signal::<Option<Me>>(None);
    let (ready, set_ready) = create_signal(false);
    let (boot_err, set_boot_err) = create_signal(String::new());
    provide_context(AuthCtx { user });

    spawn_local(async move {
        match api::me().await {
            Ok(me) => user.set(me),
            Err(e) => set_boot_err.set(e),
        }
        set_ready.set(true);
    });

    view! {
        <div class="root">
            {move || {
                if !ready.get() {
                    view! { <div class="boot">"正在加载…"</div> }.into_view()
                } else if !boot_err.get().is_empty() {
                    view! { <div class="boot error">"无法连接服务：" {move || boot_err.get()}</div> }.into_view()
                } else {
                    match user.get() {
                        Some(me) => view! { <Shell me=me/> }.into_view(),
                        None => view! { <LoginPage/> }.into_view(),
                    }
                }
            }}
        </div>
    }
}

// ============================ 登录 / 注册 / 忘记密码 ============================

#[derive(Clone, Copy, PartialEq)]
enum LoginMode {
    Login,
    Register,
    Forgot,
}

#[component]
fn LoginPage() -> impl IntoView {
    let ctx = expect_context::<AuthCtx>();
    let (mode, set_mode) = create_signal(LoginMode::Login);
    let (identifier, set_identifier) = create_signal(String::new());
    let (username, set_username) = create_signal(String::new());
    let (email, set_email) = create_signal(String::new());
    let (password, set_password) = create_signal(String::new());
    let (password2, set_password2) = create_signal(String::new());
    let (err, set_err) = create_signal(String::new());
    let (info, set_info) = create_signal(String::new());
    let (busy, set_busy) = create_signal(false);
    let (forgot_email, set_forgot_email) = create_signal(String::new());
    let (reset_token, set_reset_token) = create_signal(String::new());
    let (reset_pw, set_reset_pw) = create_signal(String::new());

    let switch = move |m: LoginMode| {
        set_err.set(String::new());
        set_info.set(String::new());
        set_mode.set(m);
    };

    let do_login = move || {
        let identifier = identifier.get_untracked().trim().to_string();
        let password = password.get_untracked();
        if identifier.is_empty() || password.is_empty() {
            set_err.set("请输入账号和密码".into());
            return;
        }
        set_err.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::login(&identifier, &password).await {
                Ok(me) => ctx.user.set(Some(me)),
                Err(e) => {
                    set_err.set(e);
                    set_busy.set(false);
                }
            }
        });
    };

    let do_register = move || {
        let username = username.get_untracked().trim().to_string();
        let email = email.get_untracked().trim().to_string();
        let password = password.get_untracked();
        let password2 = password2.get_untracked();
        if username.is_empty() || email.is_empty() || password.is_empty() {
            set_err.set("请完整填写注册信息".into());
            return;
        }
        if password != password2 {
            set_err.set("两次输入的密码不一致".into());
            return;
        }
        set_err.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::register(&username, &email, &password).await {
                Ok(me) => ctx.user.set(Some(me)),
                Err(e) => {
                    set_err.set(e);
                    set_busy.set(false);
                }
            }
        });
    };

    let do_forgot = move || {
        let email = forgot_email.get_untracked().trim().to_string();
        if email.is_empty() {
            set_err.set("请输入注册邮箱".into());
            return;
        }
        set_err.set(String::new());
        set_info.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::forgot_password(&email).await {
                Ok(resp) => {
                    set_busy.set(false);
                    set_info.set(resp.message);
                    if let Some(token) = resp.reset_token {
                        set_reset_token.set(token);
                    }
                }
                Err(e) => {
                    set_err.set(e);
                    set_busy.set(false);
                }
            }
        });
    };

    let do_reset = move || {
        let token = reset_token.get_untracked().trim().to_string();
        let pw = reset_pw.get_untracked();
        if token.is_empty() || pw.is_empty() {
            set_err.set("请填写重置令牌和新密码".into());
            return;
        }
        set_err.set(String::new());
        set_busy.set(true);
        spawn_local(async move {
            match api::reset_password(&token, &pw).await {
                Ok(()) => {
                    set_busy.set(false);
                    set_reset_token.set(String::new());
                    set_reset_pw.set(String::new());
                    set_err.set(String::new());
                    set_info.set("密码已重置，请使用新密码登录".into());
                    set_mode.set(LoginMode::Login);
                }
                Err(e) => {
                    set_err.set(e);
                    set_busy.set(false);
                }
            }
        });
    };

    view! {
        <div class="auth-wrap">
            <div class="auth-card">
                <div class="brand">
                    <div class="brand-logo">"K"</div>
                    <div>
                        <h1>"曲奇"</h1>
                        <p class="muted">"Rust · axum · PostgreSQL · Leptos"</p>
                    </div>
                </div>

                {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
                {move || if info.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-info">{move || info.get()}</div> }.into_view() }}

                <div class="tabs">
                    <button type="button" class=move || tab_class(mode.get() == LoginMode::Login) on:click=move |_| switch(LoginMode::Login)>"登录"</button>
                    <button type="button" class=move || tab_class(mode.get() == LoginMode::Register) on:click=move |_| switch(LoginMode::Register)>"注册"</button>
                </div>

                {move || match mode.get() {
                    LoginMode::Login => view! {
                        <form class="form" on:submit=move |ev| { ev.prevent_default(); do_login(); }>
                            <label class="field">
                                <span>"用户名或邮箱"</span>
                                <input type="text" placeholder="admin" prop:value=move || identifier.get() on:input=move |ev| set_identifier.set(event_target_value(&ev))/>
                            </label>
                            <label class="field">
                                <span>"密码"</span>
                                <input type="password" placeholder="请输入密码" prop:value=move || password.get() on:input=move |ev| set_password.set(event_target_value(&ev))/>
                            </label>
                            <button type="submit" class="btn btn-primary btn-block" prop:disabled=move || busy.get()>{move || if busy.get() { "登录中…" } else { "登 录" }}</button>
                            <div class="form-foot">
                                <button type="button" class="link" on:click=move |_| switch(LoginMode::Forgot)>"忘记密码？"</button>
                            </div>
                        </form>
                    }.into_view(),
                    LoginMode::Register => view! {
                        <form class="form" on:submit=move |ev| { ev.prevent_default(); do_register(); }>
                            <label class="field">
                                <span>"用户名"</span>
                                <input type="text" placeholder="3-32 位字母、数字、下划线" prop:value=move || username.get() on:input=move |ev| set_username.set(event_target_value(&ev))/>
                            </label>
                            <label class="field">
                                <span>"邮箱"</span>
                                <input type="text" placeholder="you@example.com" prop:value=move || email.get() on:input=move |ev| set_email.set(event_target_value(&ev))/>
                            </label>
                            <label class="field">
                                <span>"密码"</span>
                                <input type="password" placeholder="至少 8 位，含字母和数字" prop:value=move || password.get() on:input=move |ev| set_password.set(event_target_value(&ev))/>
                            </label>
                            <label class="field">
                                <span>"确认密码"</span>
                                <input type="password" placeholder="再输入一次密码" prop:value=move || password2.get() on:input=move |ev| set_password2.set(event_target_value(&ev))/>
                            </label>
                            <button type="submit" class="btn btn-primary btn-block" prop:disabled=move || busy.get()>{move || if busy.get() { "提交中…" } else { "注 册" }}</button>
                        </form>
                    }.into_view(),
                    LoginMode::Forgot => view! {
                        <div class="form">
                            <label class="field">
                                <span>"注册邮箱"</span>
                                <input type="text" placeholder="you@example.com" prop:value=move || forgot_email.get() on:input=move |ev| set_forgot_email.set(event_target_value(&ev))/>
                            </label>
                            <button type="button" class="btn btn-primary btn-block" prop:disabled=move || busy.get() on:click=move |_| do_forgot()>"生成重置令牌"</button>
                            <label class="field">
                                <span>"重置令牌（开发模式下自动填入）"</span>
                                <input type="text" placeholder="粘贴重置令牌" prop:value=move || reset_token.get() on:input=move |ev| set_reset_token.set(event_target_value(&ev))/>
                            </label>
                            <label class="field">
                                <span>"新密码"</span>
                                <input type="password" placeholder="至少 8 位，含字母和数字" prop:value=move || reset_pw.get() on:input=move |ev| set_reset_pw.set(event_target_value(&ev))/>
                            </label>
                            <button type="button" class="btn btn-secondary btn-block" prop:disabled=move || busy.get() on:click=move |_| do_reset()>"重置密码"</button>
                            <div class="form-foot">
                                <button type="button" class="link" on:click=move |_| switch(LoginMode::Login)>"返回登录"</button>
                            </div>
                        </div>
                    }.into_view(),
                }}
            </div>
            <p class="auth-foot">"首次启动时管理员账号由环境变量 ADMIN_USERNAME / ADMIN_PASSWORD 初始化"</p>
        </div>
    }
}

// ============================ 布局 ============================

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Media,
    Players,
    Cloud,
    Pay,
    Profile,
}

#[derive(Clone, Copy, PartialEq)]
enum AdminPage {
    Dashboard,
    Users,
    Roles,
    Media,
    Mount,
    Strm,
    Archive,
    PlayerAdmin,
    Pay,
    Db,
    Settings,
    Audit,
}

#[derive(Clone, Copy, PartialEq)]
enum ShellMode {
    Front,
    Admin,
}

#[derive(Clone, Copy, PartialEq)]
enum AdminGroup {
    Users,
    Media,
    Finance,
    Settings,
    Audit,
}

#[component]
fn Shell(me: Me) -> impl IntoView {
    let ctx = expect_context::<AuthCtx>();
    let perms = me.permissions.clone();
    let is_admin_role = me.is_admin;
    let can_media = perms.iter().any(|p| p == "media:read");
    let can_media_admin = perms.iter().any(|p| p == "media:manage");
    let can_mount = perms.iter().any(|p| p == "cloud:mount");
    let can_strm = perms.iter().any(|p| p == "strm:manage");
    let can_pay_admin = perms.iter().any(|p| p == "pay:manage");
    let can_db_admin = perms.iter().any(|p| p == "db:manage");
    let can_player_admin = perms.iter().any(|p| p == "player:manage");
    let can_users = perms.iter().any(|p| p == "user:read");
    let can_roles = perms.iter().any(|p| p == "role:manage");
    let can_audit = perms.iter().any(|p| p == "audit:read");
    let can_settings = perms.iter().any(|p| p == "settings:manage");
    // 拥有 admin 角色或任意管理权限的账号才会看到“管理区域”；普通用户仅看到前台专属导航
    let has_admin_area = is_admin_role || perms.iter().any(|p| p != "media:read");
    let perm_count = perms.len();
    let can_group_users = can_users || can_roles;
    let can_group_media = can_media_admin || can_mount || can_strm || can_player_admin;
    let can_group_finance = can_pay_admin;
    let can_group_settings = can_db_admin || can_settings;
    let can_group_audit = can_audit;

    let (mode, set_mode) = create_signal(ShellMode::Front);
    let (page, set_page) = create_signal(Page::Home);
    let (admin_page, set_admin_page) = create_signal(AdminPage::Dashboard);
    let (open_group, set_open_group) = create_signal::<Option<AdminGroup>>(None);

    let me_content = me.clone();
    let side_front_avatar = me
        .username
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    let side_front_username = me.username.clone();
    let side_front_email = me.email.clone();
    let side_admin_avatar = side_front_avatar.clone();
    let side_admin_username = me.username.clone();
    let side_admin_email = me.email.clone();
    let home_username = me.username.clone();
    let dash_username = me.username.clone();
    let dash_email = me.email.clone();

    let nav_class = move |p: Page| -> String {
        if page.get() == p {
            "nav-item active".into()
        } else {
            "nav-item".into()
        }
    };
    let admin_nav_class = move |p: AdminPage| -> String {
        if admin_page.get() == p {
            "nav-item active".into()
        } else {
            "nav-item".into()
        }
    };
    let group_button_class = move |g: AdminGroup| -> String {
        if open_group.get() == Some(g) {
            "nav-item nav-group-btn open".into()
        } else {
            "nav-item nav-group-btn".into()
        }
    };
    let group_sub_class = move |g: AdminGroup| -> String {
        if open_group.get() == Some(g) {
            "nav-sub open".into()
        } else {
            "nav-sub".into()
        }
    };
    let group_toggle = move |g: AdminGroup| {
        if open_group.get_untracked() == Some(g) {
            set_open_group.set(None);
        } else {
            set_open_group.set(Some(g));
        }
    };

    view! {
        <div class=move || if mode.get() == ShellMode::Admin && has_admin_area { "layout admin-console" } else { "layout" }>
            {move || {
                if mode.get() == ShellMode::Admin && has_admin_area {
                    view! {
                        <aside class="sidebar admin-side">
                            <div class="side-brand admin-brand">
                                <div class="brand-logo small admin-logo">"⚙"</div>
                                <span>"管理控制台"</span>
                            </div>
                            <nav class="nav">
                                <button type="button" class=move || admin_nav_class(AdminPage::Dashboard) on:click=move |_| set_admin_page.set(AdminPage::Dashboard)>
                                    <span class="nav-ico">"🏠"</span>
                                    <span class="nav-group-label">"仪表盘"</span>
                                    <span class="nav-arrow">"›"</span>
                                </button>

                                {can_group_users.then(|| view! {
                                    <div class="nav-group">
                                        <button type="button" class=move || group_button_class(AdminGroup::Users) on:click=move |_| group_toggle(AdminGroup::Users)>
                                            <span class="nav-ico">"👥"</span>
                                            <span class="nav-group-label">"用户与增长"</span>
                                            <span class="nav-chevron">{move || if open_group.get() == Some(AdminGroup::Users) { "⌄" } else { "›" }}</span>
                                        </button>
                                        <div class=move || group_sub_class(AdminGroup::Users)>
                                            {can_users.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Users) on:click=move |_| set_admin_page.set(AdminPage::Users)>
                                                    <span class="nav-ico">"👤"</span>"用户管理"
                                                </button>
                                            })}
                                            {can_roles.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Roles) on:click=move |_| set_admin_page.set(AdminPage::Roles)>
                                                    <span class="nav-ico">"🛡"</span>"角色权限"
                                                </button>
                                            })}
                                        </div>
                                    </div>
                                })}

                                {can_group_media.then(|| view! {
                                    <div class="nav-group">
                                        <button type="button" class=move || group_button_class(AdminGroup::Media) on:click=move |_| group_toggle(AdminGroup::Media)>
                                            <span class="nav-ico">"🎞"</span>
                                            <span class="nav-group-label">"媒体与交付"</span>
                                            <span class="nav-chevron">{move || if open_group.get() == Some(AdminGroup::Media) { "⌄" } else { "›" }}</span>
                                        </button>
                                        <div class=move || group_sub_class(AdminGroup::Media)>
                                            {can_media_admin.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Media) on:click=move |_| set_admin_page.set(AdminPage::Media)>
                                                    <span class="nav-ico">"🎬"</span>"资源管理"
                                                </button>
                                            })}
                                            {can_mount.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Mount) on:click=move |_| set_admin_page.set(AdminPage::Mount)>
                                                    <span class="nav-ico">"🗂"</span>"网盘挂载"
                                                </button>
                                            })}
                                            {can_strm.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Strm) on:click=move |_| set_admin_page.set(AdminPage::Strm)>
                                                    <span class="nav-ico">"🧩"</span>"STRM 同步"
                                                </button>
                                            })}
                                            {can_strm.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Archive) on:click=move |_| set_admin_page.set(AdminPage::Archive)>
                                                    <span class="nav-ico">"📦"</span>"云端整理"
                                                </button>
                                            })}
                                            {can_player_admin.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::PlayerAdmin) on:click=move |_| set_admin_page.set(AdminPage::PlayerAdmin)>
                                                    <span class="nav-ico">"🎛"</span>"播放器对接"
                                                </button>
                                            })}
                                        </div>
                                    </div>
                                })}

                                {can_group_finance.then(|| view! {
                                    <div class="nav-group">
                                        <button type="button" class=move || group_button_class(AdminGroup::Finance) on:click=move |_| group_toggle(AdminGroup::Finance)>
                                            <span class="nav-ico">"💳"</span>
                                            <span class="nav-group-label">"财务中心"</span>
                                            <span class="nav-chevron">{move || if open_group.get() == Some(AdminGroup::Finance) { "⌄" } else { "›" }}</span>
                                        </button>
                                        <div class=move || group_sub_class(AdminGroup::Finance)>
                                            <button type="button" class=move || admin_nav_class(AdminPage::Pay) on:click=move |_| set_admin_page.set(AdminPage::Pay)>
                                                <span class="nav-ico">"🧾"</span>"支付管理"
                                            </button>
                                        </div>
                                    </div>
                                })}

                                {can_group_settings.then(|| view! {
                                    <div class="nav-group">
                                        <button type="button" class=move || group_button_class(AdminGroup::Settings) on:click=move |_| group_toggle(AdminGroup::Settings)>
                                            <span class="nav-ico">"⚙"</span>
                                            <span class="nav-group-label">"平台设置"</span>
                                            <span class="nav-chevron">{move || if open_group.get() == Some(AdminGroup::Settings) { "⌄" } else { "›" }}</span>
                                        </button>
                                        <div class=move || group_sub_class(AdminGroup::Settings)>
                                            {can_settings.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Settings) on:click=move |_| set_admin_page.set(AdminPage::Settings)>
                                                    <span class="nav-ico">"⚙"</span>"系统设置"
                                                </button>
                                            })}
                                            {can_db_admin.then(|| view! {
                                                <button type="button" class=move || admin_nav_class(AdminPage::Db) on:click=move |_| set_admin_page.set(AdminPage::Db)>
                                                    <span class="nav-ico">"🗄"</span>"备份与恢复"
                                                </button>
                                            })}
                                        </div>
                                    </div>
                                })}

                                {can_group_audit.then(|| view! {
                                    <div class="nav-group">
                                        <button type="button" class=move || group_button_class(AdminGroup::Audit) on:click=move |_| group_toggle(AdminGroup::Audit)>
                                            <span class="nav-ico">"📋"</span>
                                            <span class="nav-group-label">"观测与审计"</span>
                                            <span class="nav-chevron">{move || if open_group.get() == Some(AdminGroup::Audit) { "⌄" } else { "›" }}</span>
                                        </button>
                                        <div class=move || group_sub_class(AdminGroup::Audit)>
                                            <button type="button" class=move || admin_nav_class(AdminPage::Audit) on:click=move |_| set_admin_page.set(AdminPage::Audit)>
                                                <span class="nav-ico">"📋"</span>"审计日志"
                                            </button>
                                        </div>
                                    </div>
                                })}
                            </nav>
                            <div class="side-admin-foot">
                                <button type="button" class="nav-item nav-back" on:click=move |_| set_mode.set(ShellMode::Front)>
                                    <span class="nav-ico">"←"</span>"回到前台"
                                </button>
                                <div class="side-user admin-user">
                                    <div class="avatar">{side_admin_avatar.clone()}</div>
                                    <div class="side-user-meta">
                                        <strong>{side_admin_username.clone()}</strong>
                                        <span>{side_admin_email.clone()}</span>
                                    </div>
                                </div>
                            </div>
                        </aside>
                    }.into_view()
                } else {
                    view! {
                        <aside class="sidebar">
                            <div class="side-brand">
                                <div class="brand-logo small">"K"</div>
                                <span>"曲奇"</span>
                            </div>
                            <nav class="nav">
                                <button type="button" class=move || nav_class(Page::Home) on:click=move |_| set_page.set(Page::Home)>
                                    <span class="nav-ico">"🏠"</span>"仪表盘"
                                </button>
                                {can_media.then(|| view! {
                                    <button type="button" class=move || nav_class(Page::Media) on:click=move |_| set_page.set(Page::Media)>
                                        <span class="nav-ico">"🎬"</span>"影视资源"
                                    </button>
                                })}
                                {can_media.then(|| view! {
                                    <button type="button" class=move || nav_class(Page::Players) on:click=move |_| set_page.set(Page::Players)>
                                        <span class="nav-ico">"📺"</span>"播放器 / Emby"
                                    </button>
                                })}
                                <button type="button" class=move || nav_class(Page::Cloud) on:click=move |_| set_page.set(Page::Cloud)>
                                    <span class="nav-ico">"☁"</span>"网盘账号"
                                </button>
                                <button type="button" class=move || nav_class(Page::Pay) on:click=move |_| set_page.set(Page::Pay)>
                                    <span class="nav-ico">"💳"</span>"会员与充值"
                                </button>
                                <button type="button" class=move || nav_class(Page::Profile) on:click=move |_| set_page.set(Page::Profile)>
                                    <span class="nav-ico">"👤"</span>"个人中心"
                                </button>
                                <div class="nav-sep"></div>
                                {has_admin_area.then(|| view! {
                                    <button type="button" class="nav-item nav-entry" on:click=move |_| {
                                        set_admin_page.set(AdminPage::Dashboard);
                                        set_open_group.set(None);
                                        set_mode.set(ShellMode::Admin);
                                    }>
                                        <span class="nav-ico">"⚙"</span>
                                        <span class="nav-group-label">"管理区域"</span>
                                        <span class="nav-arrow">"›"</span>
                                    </button>
                                })}
                            </nav>
                            <div class="side-user">
                                <div class="avatar">{side_front_avatar.clone()}</div>
                                <div class="side-user-meta">
                                    <strong>{side_front_username.clone()}</strong>
                                    <span>{side_front_email.clone()}</span>
                                </div>
                                <button type="button" class="btn btn-ghost small" on:click=move |_| {
                                    spawn_local(async move {
                                        let _ = api::logout().await;
                                        ctx.user.set(None);
                                    });
                                }>"退出"</button>
                            </div>
                        </aside>
                    }.into_view()
                }
            }}
            <main class="main">
                {move || {
                    if mode.get() == ShellMode::Admin && has_admin_area {
                        match admin_page.get() {
                            AdminPage::Dashboard => view! {
                                <div class="page">
                                    <header class="page-head">
                                        <div>
                                            <h2>"管理控制台"</h2>
                                            <p class="muted">"集中管理用户、媒体交付、支付与平台设置"</p>
                                        </div>
                                        <div class="head-actions">
                                            <button type="button" class="btn btn-secondary" on:click=move |_| set_mode.set(ShellMode::Front)>"← 回到前台"</button>
                                        </div>
                                    </header>
                                    <div class="admin-overview">
                                        <div class="stat-card">
                                            <span class="stat-label">"当前管理员"</span>
                                            <strong>{dash_username.clone()}</strong>
                                            <span class="muted small">{dash_email.clone()}</span>
                                        </div>
                                        <div class="stat-card">
                                            <span class="stat-label">"已有权限"</span>
                                            <strong>{format!("{perm_count} 项")}</strong>
                                            <span class="muted small">"仅展示你有权限使用的管理模块"</span>
                                        </div>
                                        <div class="stat-card">
                                            <span class="stat-label">"控制台模式"</span>
                                            <strong>"管理控制台"</strong>
                                            <span class="muted small">"点击左侧分组或下方模块卡片进入"</span>
                                        </div>
                                    </div>
                                    <div class="panel">
                                        <h3>"功能模块"</h3>
                                        <div class="admin-grid">
                                            {can_users.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Users)>
                                                    <span class="module-ico">"👥"</span>
                                                    <span class="module-title">"用户管理"</span>
                                                    <span class="module-desc">"管理账号、状态与角色分配"</span>
                                                </button>
                                            })}
                                            {can_roles.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Roles)>
                                                    <span class="module-ico">"🛡"</span>
                                                    <span class="module-title">"角色权限"</span>
                                                    <span class="module-desc">"配置角色与权限点"</span>
                                                </button>
                                            })}
                                            {can_media_admin.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Media)>
                                                    <span class="module-ico">"🎬"</span>
                                                    <span class="module-title">"资源管理"</span>
                                                    <span class="module-desc">"发布、编辑影视资源与分享"</span>
                                                </button>
                                            })}
                                            {can_mount.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Mount)>
                                                    <span class="module-ico">"🗂"</span>
                                                    <span class="module-title">"网盘挂载"</span>
                                                    <span class="module-desc">"管理 115 / 123 挂载与目录浏览"</span>
                                                </button>
                                            })}
                                            {can_strm.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Strm)>
                                                    <span class="module-ico">"🧩"</span>
                                                    <span class="module-title">"STRM 同步"</span>
                                                    <span class="module-desc">"定时/实时同步、刮削与清理"</span>
                                                </button>
                                            })}
                                            {can_strm.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Archive)>
                                                    <span class="module-ico">"📦"</span>
                                                    <span class="module-title">"云端整理 / 归档"</span>
                                                    <span class="module-desc">"预览后重命名/移动网盘视频并联动 STRM"</span>
                                                </button>
                                            })}
                                            {can_player_admin.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::PlayerAdmin)>
                                                    <span class="module-ico">"🎛"</span>
                                                    <span class="module-title">"播放器对接"</span>
                                                    <span class="module-desc">"Emby 服务器与播放器模板"</span>
                                                </button>
                                            })}
                                            {can_pay_admin.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Pay)>
                                                    <span class="module-ico">"🧾"</span>
                                                    <span class="module-title">"支付管理"</span>
                                                    <span class="module-desc">"套餐、档位、订单与渠道"</span>
                                                </button>
                                            })}
                                            {can_settings.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Settings)>
                                                    <span class="module-ico">"⚙"</span>
                                                    <span class="module-title">"系统设置"</span>
                                                    <span class="module-desc">"TMDB、邮件、支付渠道与安全配置"</span>
                                                </button>
                                            })}
                                            {can_db_admin.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Db)>
                                                    <span class="module-ico">"🗄"</span>
                                                    <span class="module-title">"数据库备份与恢复"</span>
                                                    <span class="module-desc">"整库 JSON 备份下载与恢复（恢复前自动备份）"</span>
                                                </button>
                                            })}
                                            {can_audit.then(|| view! {
                                                <button type="button" class="module-card" on:click=move |_| set_admin_page.set(AdminPage::Audit)>
                                                    <span class="module-ico">"📋"</span>
                                                    <span class="module-title">"审计日志"</span>
                                                    <span class="module-desc">"查看后台操作记录"</span>
                                                </button>
                                            })}
                                        </div>
                                    </div>
                                </div>
                            }.into_view(),
                            AdminPage::Users if can_users => view! { <UsersPage/> }.into_view(),
                            AdminPage::Roles if can_roles => view! { <RolesPage/> }.into_view(),
                            AdminPage::Media if can_media_admin => view! { <MediaAdminPage/> }.into_view(),
                            AdminPage::Mount if can_mount => view! { <MountPage/> }.into_view(),
                            AdminPage::Strm if can_strm => view! { <StrmPage/> }.into_view(),
                            AdminPage::Archive if can_strm => view! { <ArchivePage/> }.into_view(),
                            AdminPage::PlayerAdmin if can_player_admin => view! { <PlayerAdminPage/> }.into_view(),
                            AdminPage::Pay if can_pay_admin => view! { <PayAdminPage/> }.into_view(),
                            AdminPage::Settings if can_settings => view! { <SettingsPage/> }.into_view(),
                            AdminPage::Db if can_db_admin => view! { <DbAdminPage/> }.into_view(),
                            AdminPage::Audit if can_audit => view! { <AuditPage/> }.into_view(),
                            _ => view! {
                                <div class="page">
                                    <div class="alert alert-error">"没有权限访问该管理页面"</div>
                                </div>
                            }.into_view(),
                        }
                    } else {
                        match page.get() {
                            Page::Home => view! {
                                <div class="page">
                                    <header class="page-head">
                                        <div>
                                            <h2>{format!("欢迎回来，{}", home_username.clone())}</h2>
                                            <p class="muted">"这里是你的专属前台：浏览影视资源、使用播放器、绑定网盘账号与会员充值"</p>
                                        </div>
                                    </header>
                                    <div class="hero-card">
                                        <div>
                                            <span class="hero-kicker">"曲奇 · 用户前台"</span>
                                            <h3>"今天想看点什么？"</h3>
                                            <p class="muted">"绑定自己的 115 / 123 网盘 CK 后，可获取资源分享、转存到本人网盘并使用播放器 302 播放。"</p>
                                        </div>
                                        <div class="hero-actions">
                                            {can_media.then(|| view! {
                                                <button type="button" class="btn btn-primary" on:click=move |_| set_page.set(Page::Media)>"浏览影视资源"</button>
                                            })}
                                            <button type="button" class="btn btn-secondary" on:click=move |_| set_page.set(Page::Cloud)>"管理网盘账号"</button>
                                        </div>
                                    </div>
                                    <div class="home-grid">
                                        {can_media.then(|| view! {
                                            <button type="button" class="home-card" on:click=move |_| set_page.set(Page::Media)>
                                                <span class="home-card-ico">"🎬"</span>
                                                <span class="home-card-title">"影视资源"</span>
                                                <span class="home-card-desc">"浏览管理员发布的影视资源，接收、转存与清理"</span>
                                            </button>
                                        })}
                                        {can_media.then(|| view! {
                                            <button type="button" class="home-card" on:click=move |_| set_page.set(Page::Players)>
                                                <span class="home-card-ico">"📺"</span>
                                                <span class="home-card-title">"播放器 / Emby"</span>
                                                <span class="home-card-desc">"查看可用播放器与 Emby 对接入口"</span>
                                            </button>
                                        })}
                                        <button type="button" class="home-card" on:click=move |_| set_page.set(Page::Cloud)>
                                            <span class="home-card-ico">"☁"</span>
                                            <span class="home-card-title">"网盘账号"</span>
                                            <span class="home-card-desc">"绑定与维护自己的 115 / 123 网盘 CK"</span>
                                        </button>
                                        <button type="button" class="home-card" on:click=move |_| set_page.set(Page::Pay)>
                                            <span class="home-card-ico">"💳"</span>
                                            <span class="home-card-title">"会员与充值"</span>
                                            <span class="home-card-desc">"购买 VIP、充值余额与查看订单"</span>
                                        </button>
                                        <button type="button" class="home-card" on:click=move |_| set_page.set(Page::Profile)>
                                            <span class="home-card-ico">"👤"</span>
                                            <span class="home-card-title">"个人中心"</span>
                                            <span class="home-card-desc">"查看账号信息与修改登录密码"</span>
                                        </button>
                                    </div>
                                    {has_admin_area.then(|| view! {
                                        <div class="home-admin-entry">
                                            <div>
                                                <strong>"管理员入口"</strong>
                                                <p class="muted">"进入独立的管理控制台，管理用户、媒体、支付与系统设置。"</p>
                                            </div>
                                            <button type="button" class="btn btn-primary" on:click=move |_| {
                                                set_admin_page.set(AdminPage::Dashboard);
                                                set_open_group.set(None);
                                                set_mode.set(ShellMode::Admin);
                                            }>"管理区域 →"</button>
                                        </div>
                                    })}
                                </div>
                            }.into_view(),
                            Page::Media if can_media => view! { <MediaPage/> }.into_view(),
                            Page::Players if can_media => view! { <PlayersPage/> }.into_view(),
                            Page::Cloud => view! { <CloudPage/> }.into_view(),
                            Page::Pay => view! { <PayPage/> }.into_view(),
                            Page::Profile => view! { <ProfilePage me=me_content.clone()/> }.into_view(),
                            _ => view! { <ProfilePage me=me_content.clone()/> }.into_view(),
                        }
                    }
                }}
            </main>
        </div>
    }
}

// ============================ 用户管理 ============================

#[component]
fn UsersPage() -> impl IntoView {
    let ctx = expect_context::<AuthCtx>();
    let (users, set_users) = create_signal(Vec::<UserDto>::new());
    let (roles, set_roles) = create_signal(Vec::<RoleDto>::new());
    let (q, set_q) = create_signal(String::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);

    let (form_open, set_form_open) = create_signal(false);
    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (f_username, set_f_username) = create_signal(String::new());
    let (f_email, set_f_email) = create_signal(String::new());
    let (f_password, set_f_password) = create_signal(String::new());
    let (f_status, set_f_status) = create_signal("active".to_string());
    let (f_roles, set_f_roles) = create_signal(Vec::<i64>::new());
    let (saving, set_saving) = create_signal(false);

    let can_write = move || {
        ctx.user
            .get()
            .map(|u| u.permissions.iter().any(|p| p == "user:write"))
            .unwrap_or(false)
    };

    let load_roles = move || {
        spawn_local(async move {
            if let Ok(list) = api::list_roles().await {
                set_roles.set(list);
            }
        });
    };
    let reload = move || {
        let query = q.get_untracked().trim().to_string();
        set_loading.set(true);
        spawn_local(async move {
            match api::list_users(&query).await {
                Ok(list) => {
                    set_users.set(list);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };

    load_roles();
    reload();

    let open_create = move || {
        set_edit_id.set(None);
        set_f_username.set(String::new());
        set_f_email.set(String::new());
        set_f_password.set(String::new());
        set_f_status.set("active".into());
        set_f_roles.set(Vec::new());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let open_edit = move |u: UserDto| {
        set_edit_id.set(Some(u.id));
        set_f_username.set(u.username.clone());
        set_f_email.set(u.email.clone());
        set_f_password.set(String::new());
        set_f_status.set(u.status.clone());
        set_f_roles.set(u.roles.iter().map(|r| r.id).collect());
        set_err.set(String::new());
        set_msg.set(String::new());
        set_form_open.set(true);
    };

    let toggle_role = move |rid: i64| {
        let mut cur = f_roles.get_untracked();
        if let Some(pos) = cur.iter().position(|x| *x == rid) {
            cur.remove(pos);
        } else {
            cur.push(rid);
        }
        set_f_roles.set(cur);
    };

    let save = move || {
        let username = f_username.get_untracked().trim().to_string();
        let email = f_email.get_untracked().trim().to_string();
        let password = f_password.get_untracked();
        let status = f_status.get_untracked();
        let role_ids = f_roles.get_untracked();
        let editing = edit_id.get_untracked();
        if username.is_empty() || email.is_empty() {
            set_err.set("用户名和邮箱不能为空".into());
            return;
        }
        if editing.is_none() && password.is_empty() {
            set_err.set("新建用户必须设置初始密码".into());
            return;
        }
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let result: Result<(), String> = match editing {
                None => api::create_user(&username, &email, &password, &status, &role_ids)
                    .await
                    .map(|_| ()),
                Some(id) => {
                    let pw = if password.is_empty() {
                        None
                    } else {
                        Some(password.as_str())
                    };
                    let updated = api::update_user(id, &username, &email, pw, &status).await;
                    match updated {
                        Ok(_) => api::set_user_roles(id, &role_ids).await,
                        Err(e) => Err(e),
                    }
                }
            };
            set_saving.set(false);
            match result {
                Ok(()) => {
                    set_form_open.set(false);
                    set_msg.set(if editing.is_some() {
                        "用户已更新".into()
                    } else {
                        "用户已创建".into()
                    });
                    reload();
                }
                Err(e) => set_err.set(e),
            }
        });
    };

    let remove = move |u: UserDto| {
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!("确定删除用户 {} 吗？该操作不可恢复。", u.username))
                    .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        let id = u.id;
        let username = u.username.clone();
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::delete_user(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除用户 {username}"));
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
                    <h2>"用户管理"</h2>
                    <p class="muted">"管理账号、账号状态与角色分配"</p>
                </div>
                <div class="head-actions">
                    {move || can_write().then(|| view! {
                        <button type="button" class="btn btn-primary" on:click=move |_| open_create()>"+ 新建用户"</button>
                    })}
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || form_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>{move || if edit_id.get().is_some() { "编辑用户" } else { "新建用户" }}</h3>
                    <div class="grid-2">
                        <label class="field">
                            <span>"用户名"</span>
                            <input type="text" placeholder="3-32 位字母、数字、下划线" prop:value=move || f_username.get() on:input=move |ev| set_f_username.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"邮箱"</span>
                            <input type="text" placeholder="user@example.com" prop:value=move || f_email.get() on:input=move |ev| set_f_email.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>{move || if edit_id.get().is_some() { "新密码（留空则不修改）" } else { "初始密码" }}</span>
                            <input type="password" placeholder="至少 8 位，含字母和数字" prop:value=move || f_password.get() on:input=move |ev| set_f_password.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"状态"</span>
                            <select on:change=move |ev| set_f_status.set(event_target_value(&ev))>
                                <option value="active" prop:selected=move || f_status.get() == "active">"启用 (active)"</option>
                                <option value="disabled" prop:selected=move || f_status.get() == "disabled">"禁用 (disabled)"</option>
                            </select>
                        </label>
                    </div>
                    <div class="field">
                        <span>"分配角色"</span>
                        <div class="checks">
                            {move || roles.get().into_iter().map(|r| {
                                let rid = r.id;
                                let rname = r.name.clone();
                                view! {
                                    <label class="check">
                                        <input type="checkbox" prop:checked=move || f_roles.get().contains(&rid) on:change=move |_| toggle_role(rid)/>
                                        <span>{rname}</span>
                                    </label>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| save()>{move || if saving.get() { "保存中…" } else { "保存" }}</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| set_form_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="panel">
                <div class="toolbar">
                    <input class="search" type="text" placeholder="按用户名或邮箱搜索…" prop:value=move || q.get() on:input=move |ev| set_q.set(event_target_value(&ev))/>
                    <button type="button" class="btn btn-secondary" on:click=move |_| reload()>{move || if loading.get() { "加载中…" } else { "搜索 / 刷新" }}</button>
                    <span class="muted small">{move || format!("共 {} 个用户", users.get().len())}</span>
                </div>
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"ID"</th>
                                <th>"用户名"</th>
                                <th>"邮箱"</th>
                                <th>"状态"</th>
                                <th>"角色"</th>
                                <th>"创建时间"</th>
                                <th>"操作"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || users.get().into_iter().map(|u| {
                                let id = u.id;
                                let username = u.username.clone();
                                let email = u.email.clone();
                                let created = fmt_time(&u.created_at);
                                let status_label = if u.status == "active" { "启用" } else { "禁用" };
                                let status_class = if u.status == "active" { "badge badge-ok" } else { "badge badge-off" };
                                let roles_chips = if u.roles.is_empty() {
                                    view! { <span class="muted">"无"</span> }.into_view()
                                } else {
                                    u.roles.iter().map(|r| {
                                        let name = r.name.clone();
                                        view! { <span class="badge badge-role">{name}</span> }
                                    }).collect_view().into_view()
                                };
                                let u_edit = u.clone();
                                let u_del = u.clone();
                                view! {
                                    <tr>
                                        <td class="mono">{id}</td>
                                        <td class="strong">{username}</td>
                                        <td>{email}</td>
                                        <td><span class=status_class>{status_label}</span></td>
                                        <td><div class="chips">{roles_chips}</div></td>
                                        <td class="mono muted">{created}</td>
                                        <td>
                                            {move || {
                                                if can_write() {
                                                    let e = u_edit.clone();
                                                    let d = u_del.clone();
                                                    view! {
                                                        <div class="row-actions">
                                                            <button type="button" class="btn btn-ghost small" on:click=move |_| open_edit(e.clone())>"编辑"</button>
                                                            <button type="button" class="btn btn-danger small" on:click=move |_| remove(d.clone())>"删除"</button>
                                                        </div>
                                                    }.into_view()
                                                } else {
                                                    view! { <span class="muted">"—"</span> }.into_view()
                                                }
                                            }}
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

// ============================ 角色权限 ============================

#[component]
fn RolesPage() -> impl IntoView {
    let (roles, set_roles) = create_signal(Vec::<RoleDto>::new());
    let (all_perms, set_all_perms) = create_signal(Vec::<PermissionDto>::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (saving, set_saving) = create_signal(false);

    let (create_open, set_create_open) = create_signal(false);
    let (c_name, set_c_name) = create_signal(String::new());
    let (c_desc, set_c_desc) = create_signal(String::new());
    let c_perms = create_rw_signal(Vec::<String>::new());

    let (edit_id, set_edit_id) = create_signal::<Option<i64>>(None);
    let (e_desc, set_e_desc) = create_signal(String::new());
    let e_perms = create_rw_signal(Vec::<String>::new());
    let (e_locked, set_e_locked) = create_signal(false);

    let reload = move || {
        spawn_local(async move {
            match api::list_roles().await {
                Ok(list) => set_roles.set(list),
                Err(e) => set_err.set(e),
            }
        });
    };
    let load_perms = move || {
        spawn_local(async move {
            if let Ok(list) = api::list_permissions().await {
                set_all_perms.set(list);
            }
        });
    };
    reload();
    load_perms();

    let toggle_code = move |set: RwSignal<Vec<String>>, code: String| {
        let mut cur = set.get_untracked();
        if let Some(pos) = cur.iter().position(|c| *c == code) {
            cur.remove(pos);
        } else {
            cur.push(code);
        }
        set.set(cur);
    };

    let create = move || {
        let name = c_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_err.set("请输入角色名称".into());
            return;
        }
        let desc = c_desc.get_untracked().trim().to_string();
        let codes = c_perms.get_untracked();
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            match api::create_role(&name, &desc, &codes).await {
                Ok(_) => {
                    set_saving.set(false);
                    set_create_open.set(false);
                    set_c_name.set(String::new());
                    set_c_desc.set(String::new());
                    c_perms.set(Vec::new());
                    set_msg.set(format!("角色 {name} 已创建"));
                    reload();
                }
                Err(e) => {
                    set_saving.set(false);
                    set_err.set(e);
                }
            }
        });
    };

    let open_edit = move |r: RoleDto| {
        set_edit_id.set(Some(r.id));
        set_e_desc.set(r.description.clone());
        e_perms.set(r.permissions.clone());
        set_e_locked.set(r.name == "admin");
        set_err.set(String::new());
        set_msg.set(String::new());
    };

    let save_edit = move || {
        let Some(id) = edit_id.get_untracked() else {
            return;
        };
        let desc = e_desc.get_untracked().trim().to_string();
        let codes = e_perms.get_untracked();
        let locked = e_locked.get_untracked();
        set_saving.set(true);
        set_err.set(String::new());
        set_msg.set(String::new());
        spawn_local(async move {
            let perms = if locked { None } else { Some(codes) };
            match api::update_role(id, &desc, perms).await {
                Ok(_) => {
                    set_saving.set(false);
                    set_edit_id.set(None);
                    set_msg.set("角色已更新".into());
                    reload();
                }
                Err(e) => {
                    set_saving.set(false);
                    set_err.set(e);
                }
            }
        });
    };

    let remove = move |r: RoleDto| {
        if r.is_system {
            return;
        }
        let confirmed = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!("确定删除角色 {} 吗？拥有该角色的用户将失去对应权限。", r.name))
                    .ok()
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
            match api::delete_role(id).await {
                Ok(()) => {
                    set_msg.set(format!("已删除角色 {name}"));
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
                    <h2>"角色权限"</h2>
                    <p class="muted">"角色决定用户能访问的管理功能；内置角色不可重命名或删除，admin 角色的权限已锁定"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-primary" on:click=move |_| { let open = create_open.get_untracked(); set_err.set(String::new()); set_msg.set(String::new()); set_create_open.set(!open); }>"+ 新建角色"</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            {move || create_open.get().then(|| view! {
                <div class="panel form-panel">
                    <h3>"新建角色"</h3>
                    <div class="grid-2">
                        <label class="field">
                            <span>"角色名称"</span>
                            <input type="text" placeholder="如 operator" prop:value=move || c_name.get() on:input=move |ev| set_c_name.set(event_target_value(&ev))/>
                        </label>
                        <label class="field">
                            <span>"描述"</span>
                            <input type="text" placeholder="角色用途说明" prop:value=move || c_desc.get() on:input=move |ev| set_c_desc.set(event_target_value(&ev))/>
                        </label>
                    </div>
                    <div class="field">
                        <span>"权限"</span>
                        <div class="checks">
                            {move || all_perms.get().into_iter().map(|p| {
                                let code = p.code.clone();
                                let code2 = p.code.clone();
                                let label = p.code.clone();
                                let desc = p.description.clone();
                                view! {
                                    <label class="check">
                                        <input type="checkbox" prop:checked=move || c_perms.get().contains(&code2) on:change=move |_| toggle_code(c_perms, code.clone())/>
                                        <span>{label} <em class="muted small">{desc}</em></span>
                                    </label>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                    <div class="form-actions">
                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| create()>"创建"</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| set_create_open.set(false)>"取消"</button>
                    </div>
                </div>
            })}

            <div class="role-grid">
                {move || roles.get().into_iter().map(|r| {
                    let rid = r.id;
                    let rname = r.name.clone();
                    let rdesc = r.description.clone();
                    let is_sys = r.is_system;
                    let perms_chips = r.permissions.iter().map(|c| {
                        let c = c.clone();
                        view! { <span class="badge badge-role">{c}</span> }
                    }).collect_view();
                    let r_edit = r.clone();
                    let r_del = r.clone();
                    let is_admin_role = r.name == "admin";
                    view! {
                        <div class="panel role-card">
                            <div class="role-head">
                                <div>
                                    <h3>
                                        {rname.clone()}
                                        {if is_sys { view! { <span class="badge badge-sys">"内置"</span> }.into_view() } else { ().into_view() }}
                                    </h3>
                                    <p class="muted">{if rdesc.is_empty() { "暂无描述".to_string() } else { rdesc.clone() }}</p>
                                </div>
                                <div class="row-actions">
                                    <button type="button" class="btn btn-ghost small" on:click=move |_| open_edit(r_edit.clone())>"编辑"</button>
                                    {if is_sys { ().into_view() } else { view! { <button type="button" class="btn btn-danger small" on:click=move |_| remove(r_del.clone())>"删除"</button> }.into_view() }}
                                </div>
                            </div>
                            <div class="chips">
                                {if r.permissions.is_empty() { view! { <span class="muted">"未分配任何权限"</span> }.into_view() } else { perms_chips.into_view() }}
                            </div>
                            {move || (edit_id.get() == Some(rid)).then(|| view! {
                                <div class="role-edit">
                                    <label class="field">
                                        <span>"描述"</span>
                                        <input type="text" prop:value=move || e_desc.get() on:input=move |ev| set_e_desc.set(event_target_value(&ev))/>
                                    </label>
                                    <div class="field">
                                        <span>"权限"</span>
                                        <div class="checks">
                                            {move || all_perms.get().into_iter().map(|p| {
                                                let code = p.code.clone();
                                                let code2 = p.code.clone();
                                                let label = p.code.clone();
                                                let desc = p.description.clone();
                                                view! {
                                                    <label class="check">
                                                        <input type="checkbox" prop:checked=move || e_perms.get().contains(&code2) prop:disabled=move || e_locked.get() on:change=move |_| toggle_code(e_perms, code.clone())/>
                                                        <span>{label} <em class="muted small">{desc}</em></span>
                                                    </label>
                                                }
                                            }).collect_view()}
                                        </div>
                                        {move || e_locked.get().then(|| view! { <p class="muted small">"admin 角色的权限已锁定，不可修改"</p> })}
                                    </div>
                                    <div class="form-actions">
                                        <button type="button" class="btn btn-primary" prop:disabled=move || saving.get() on:click=move |_| save_edit()>"保存"</button>
                                        <button type="button" class="btn btn-secondary" on:click=move |_| set_edit_id.set(None)>"取消"</button>
                                    </div>
                                </div>
                            })}
                            <span class="muted small">{if is_admin_role { "系统管理员：拥有全部权限" } else { "" }}</span>
                        </div>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

// ============================ 审计日志 ============================

#[component]
fn AuditPage() -> impl IntoView {
    let (items, set_items) = create_signal(Vec::<AuditItem>::new());
    let (total, set_total) = create_signal(0i64);
    let (page, set_page) = create_signal(1i64);
    let (err, set_err) = create_signal(String::new());
    let (loading, set_loading) = create_signal(false);
    const PAGE_SIZE: i64 = 15;

    let load = move || {
        let p = page.get_untracked();
        set_loading.set(true);
        spawn_local(async move {
            match api::list_audit(p, PAGE_SIZE).await {
                Ok(res) => {
                    set_items.set(res.items);
                    set_total.set(res.total);
                    set_err.set(String::new());
                }
                Err(e) => set_err.set(e),
            }
            set_loading.set(false);
        });
    };
    load();

    let total_pages = move || -> i64 {
        let t = total.get();
        if t <= 0 {
            1
        } else {
            (t + PAGE_SIZE - 1) / PAGE_SIZE
        }
    };

    let go_prev = move |_: web_sys::MouseEvent| {
        let p = page.get_untracked();
        if p > 1 {
            set_page.set(p - 1);
            load();
        }
    };
    let go_next = move |_: web_sys::MouseEvent| {
        let p = page.get_untracked();
        if p < total_pages() {
            set_page.set(p + 1);
            load();
        }
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"审计日志"</h2>
                    <p class="muted">"记录登录、用户管理、角色变更等关键操作"</p>
                </div>
                <div class="head-actions">
                    <button type="button" class="btn btn-secondary" on:click=move |_| load()>{move || if loading.get() { "加载中…" } else { "刷新" }}</button>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}

            <div class="panel">
                <div class="table-wrap">
                    <table class="table">
                        <thead>
                            <tr>
                                <th>"时间"</th>
                                <th>"操作人"</th>
                                <th>"动作"</th>
                                <th>"对象"</th>
                                <th>"详情"</th>
                                <th>"IP"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {move || items.get().into_iter().map(|a| {
                                let time = fmt_time(&a.created_at);
                                let actor = if a.actor_name.is_empty() { "—".to_string() } else { a.actor_name.clone() };
                                let action = a.action.clone();
                                let target = if a.target_type.is_empty() { "—".to_string() } else { format!("{} #{}", a.target_type, a.target_id) };
                                let detail = a.detail.clone();
                                let ip = a.ip.clone();
                                view! {
                                    <tr>
                                        <td class="mono muted">{time}</td>
                                        <td class="strong">{actor}</td>
                                        <td><span class="badge badge-action">{action}</span></td>
                                        <td class="mono">{target}</td>
                                        <td>{detail}</td>
                                        <td class="mono muted">{ip}</td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
                <div class="pager">
                    <button type="button" class="btn btn-secondary small" prop:disabled=move || page.get() <= 1 on:click=go_prev>"上一页"</button>
                    <span class="muted small">{move || format!("第 {} / {} 页 · 共 {} 条", page.get(), total_pages(), total.get())}</span>
                    <button type="button" class="btn btn-secondary small" prop:disabled=move || page.get() >= total_pages() on:click=go_next>"下一页"</button>
                </div>
            </div>
        </div>
    }
}

// ============================ 个人中心 ============================

#[component]
fn ProfilePage(me: Me) -> impl IntoView {
    let (old_pw, set_old_pw) = create_signal(String::new());
    let (new_pw, set_new_pw) = create_signal(String::new());
    let (new_pw2, set_new_pw2) = create_signal(String::new());
    let (err, set_err) = create_signal(String::new());
    let (msg, set_msg) = create_signal(String::new());
    let (saving, set_saving) = create_signal(false);

    let submit = move || {
        let old = old_pw.get_untracked();
        let new1 = new_pw.get_untracked();
        let new2 = new_pw2.get_untracked();
        if old.is_empty() || new1.is_empty() {
            set_err.set("请填写原密码和新密码".into());
            return;
        }
        if new1 != new2 {
            set_err.set("两次输入的新密码不一致".into());
            return;
        }
        set_err.set(String::new());
        set_msg.set(String::new());
        set_saving.set(true);
        spawn_local(async move {
            match api::change_password(&old, &new1).await {
                Ok(()) => {
                    set_saving.set(false);
                    set_old_pw.set(String::new());
                    set_new_pw.set(String::new());
                    set_new_pw2.set(String::new());
                    set_msg.set("密码修改成功，其他设备上的会话已失效".into());
                }
                Err(e) => {
                    set_saving.set(false);
                    set_err.set(e);
                }
            }
        });
    };

    let username = me.username.clone();
    let email = me.email.clone();
    let perms = me.permissions.clone();
    let perm_chips = if perms.is_empty() {
        view! { <span class="muted">"暂无管理权限（普通用户）"</span> }.into_view()
    } else {
        perms
            .iter()
            .map(|p| {
                let p = p.clone();
                view! { <span class="badge badge-role">{p}</span> }
            })
            .collect_view()
            .into_view()
    };

    view! {
        <div class="page">
            <header class="page-head">
                <div>
                    <h2>"个人中心"</h2>
                    <p class="muted">"查看账号信息并修改登录密码"</p>
                </div>
            </header>

            {move || if err.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-error">{move || err.get()}</div> }.into_view() }}
            {move || if msg.get().is_empty() { ().into_view() } else { view! { <div class="alert alert-success">{move || msg.get()}</div> }.into_view() }}

            <div class="panel profile-card">
                <h3>"账号信息"</h3>
                <div class="kv"><span>"用户名"</span><strong>{username}</strong></div>
                <div class="kv"><span>"邮箱"</span><strong>{email}</strong></div>
                <div class="kv"><span>"拥有权限"</span><div class="chips">{perm_chips}</div></div>
            </div>

            <div class="panel form-panel narrow">
                <h3>"修改密码"</h3>
                <form class="form" on:submit=move |ev| { ev.prevent_default(); submit(); }>
                    <label class="field">
                        <span>"原密码"</span>
                        <input type="password" prop:value=move || old_pw.get() on:input=move |ev| set_old_pw.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"新密码"</span>
                        <input type="password" placeholder="至少 8 位，含字母和数字" prop:value=move || new_pw.get() on:input=move |ev| set_new_pw.set(event_target_value(&ev))/>
                    </label>
                    <label class="field">
                        <span>"确认新密码"</span>
                        <input type="password" placeholder="再输入一次新密码" prop:value=move || new_pw2.get() on:input=move |ev| set_new_pw2.set(event_target_value(&ev))/>
                    </label>
                    <button type="submit" class="btn btn-primary" prop:disabled=move || saving.get()>{move || if saving.get() { "提交中…" } else { "修改密码" }}</button>
                </form>
            </div>
        </div>
    }
}
