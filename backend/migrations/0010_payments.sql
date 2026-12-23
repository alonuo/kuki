-- 支付与会员：用户余额 / VIP 到期、套餐、订单、余额流水
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS balance_cents BIGINT NOT NULL DEFAULT 0 CHECK (balance_cents >= 0),
    ADD COLUMN IF NOT EXISTS vip_expires_at TIMESTAMPTZ;

CREATE TABLE IF NOT EXISTS vip_packages (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    days INT NOT NULL CHECK (days BETWEEN 1 AND 3650),
    price_cents BIGINT NOT NULL CHECK (price_cents BETWEEN 1 AND 100000000),
    description TEXT NOT NULL DEFAULT '',
    enabled BOOLEAN NOT NULL DEFAULT true,
    sort INT NOT NULL DEFAULT 100,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS topup_packages (
    id BIGSERIAL PRIMARY KEY,
    label TEXT NOT NULL,
    amount_cents BIGINT NOT NULL CHECK (amount_cents BETWEEN 1 AND 100000000),
    bonus_cents BIGINT NOT NULL DEFAULT 0 CHECK (bonus_cents BETWEEN 0 AND 100000000),
    enabled BOOLEAN NOT NULL DEFAULT true,
    sort INT NOT NULL DEFAULT 100,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS pay_orders (
    id BIGSERIAL PRIMARY KEY,
    order_no TEXT NOT NULL UNIQUE,
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    username TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('vip', 'topup')),
    package_id BIGINT,
    package_name TEXT NOT NULL,
    amount_cents BIGINT NOT NULL CHECK (amount_cents > 0),
    bonus_cents BIGINT NOT NULL DEFAULT 0,
    credit_days INT NOT NULL DEFAULT 0,
    channel TEXT NOT NULL CHECK (channel IN ('alipay_f2f', 'epay', 'balance', 'mock')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'paid', 'closed')),
    pay_url TEXT NOT NULL DEFAULT '',
    trade_no TEXT NOT NULL DEFAULT '',
    expires_at TIMESTAMPTZ NOT NULL,
    paid_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_pay_orders_user ON pay_orders (user_id, id DESC);
CREATE INDEX IF NOT EXISTS idx_pay_orders_status ON pay_orders (status, id DESC);

CREATE TABLE IF NOT EXISTS balance_ledger (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    delta_cents BIGINT NOT NULL,
    balance_after_cents BIGINT NOT NULL,
    reason TEXT NOT NULL,
    order_no TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_balance_ledger_user ON balance_ledger (user_id, id DESC);

INSERT INTO permissions (code, description) VALUES
    ('pay:manage', '管理支付与会员（VIP 套餐、充值档位、订单查询）');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'pay:manage';

-- 可编辑的默认套餐（管理员可在「支付管理」中修改或删除）
INSERT INTO vip_packages (name, days, price_cents, description, sort) VALUES
    ('月卡', 30, 1500, '30 天 VIP 会员', 10),
    ('季卡', 90, 4000, '90 天 VIP 会员', 20),
    ('年卡', 365, 12800, '365 天 VIP 会员', 30);

INSERT INTO topup_packages (label, amount_cents, bonus_cents, sort) VALUES
    ('充值 10 元', 1000, 0, 10),
    ('充值 30 元', 3000, 100, 20),
    ('充值 50 元', 5000, 300, 30),
    ('充值 100 元', 10000, 800, 40);
