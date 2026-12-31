import { useState } from 'react';
import { Amount, Fields, Icon, PayDetails, Warning } from './common';
import {
    date,
    money,
    period,
    timestamp,
    type Bill,
    type Controls,
    type Household,
    type Income,
    type Profile,
    type Purchase,
} from './model';

const fresh: Profile = {
    as_of: '',
    balance: null,
    next_pay: null,
    check_time: null,
    income: 0,
    essentials: 0,
    floor: 0,
    cushion: 0,
    cushion_exceptions: {},
    limit: null,
    spent: 0,
    bills: [],
};

export function SnapshotForm({ ui, original, facts = false }: { ui: Controls; original?: Profile; facts?: boolean }) {
    const { state } = ui.data.ledger;
    const [p, set] = useState<Profile>(() => {
        const base = original ?? state.profile ?? fresh;
        return {
            ...base,
            as_of: state.today,
            balance: original ? original.balance : state.cash,
            spent: original ? original.spent : state.spent,
            bills: base.bills.map((b) => ({ ...b })),
        };
    });
    const incomes = p.incomes ?? [];
    function changePay(i: number, patch: Partial<Income>) {
        set({ ...p, incomes: incomes.map((pay, j) => (i === j ? { ...pay, ...patch } : pay)) });
    }
    function update(i: number, values: Partial<Bill>) {
        set({ ...p, bills: p.bills.map((b, j) => (j === i ? { ...b, ...values } : b)) });
    }
    function submit() {
        if (facts) {
            ui.open({
                type: 'confirm',
                title: 'Confirm this check-in',
                detail:
                    'Use the balances and bills you entered as of ' +
                    date(p.as_of, true) +
                    '. Earlier spending and deposits are already reflected. Shared limits and the agreed schedule stay in place.',
                action: { action: 'save', entry: { kind: 'check_in', profile: p } },
            });
        } else void ui.preview({ kind: 'setup', profile: p });
    }
    return (
        <Fields busy={ui.busy}>
            <p>
                As of {date(p.as_of, true)}.{' '}
                {facts
                    ? 'Check what actually happened since the last payday.'
                    : 'Review this together before it becomes your shared plan.'}
            </p>
            <h3>Today’s money</h3>
            <div className="pair">
                <Amount
                    label="Current account balance"
                    optional
                    negative
                    value={p.balance}
                    onChange={(balance) => set({ ...p, balance })}
                />
                <Amount
                    label="Keep in the account"
                    value={p.floor}
                    disabled={facts}
                    onChange={(v) => set({ ...p, floor: v ?? 0 })}
                />
            </div>
            <p className="hint">
                Exclude money already moved to savings. Include unspent reservations. Leave the balance blank if you
                only know your spending limit.
            </p>
            <div className="pair">
                <Amount
                    label="Personal spending limit"
                    optional
                    disabled={facts}
                    value={p.limit}
                    onChange={(limit) => set({ ...p, limit })}
                />
                <Amount
                    label="Already spent this month"
                    value={p.spent}
                    onChange={(v) => set({ ...p, spent: v ?? 0 })}
                />
            </div>
            <h3>Monthly pay</h3>
            <div className="pair">
                <label>
                    Next payday
                    <input
                        type="date"
                        min={state.today}
                        required={p.income > 0 || incomes.length > 0}
                        value={p.next_pay ?? ''}
                        onChange={(e) => set({ ...p, next_pay: e.target.value || null })}
                    />
                </label>
                <Amount label="Net income" value={p.income} onChange={(v) => set({ ...p, income: v ?? 0 })} />
                <Amount
                    label="Regular spending"
                    value={p.essentials}
                    onChange={(v) => set({ ...p, essentials: v ?? 0 })}
                />
                <Amount
                    label="Leave unallocated"
                    disabled={facts}
                    value={p.cushion}
                    onChange={(v) =>
                        set({
                            ...p,
                            cushion: v ?? 0,
                            cushion_exceptions:
                                state.profile && state.profile.cushion === (v ?? 0)
                                    ? state.profile.cushion_exceptions
                                    : {},
                        })
                    }
                    hint={
                        !facts && Object.keys(state.profile?.cushion_exceptions ?? {}).length
                            ? 'Changing the usual cushion replaces the temporary amounts.'
                            : undefined
                    }
                />
            </div>
            <p className="hint">
                On this payday each month, set aside regular spending and fund your goals. Include living costs and your
                usual spending allowance. Count each bill once.
            </p>
            {incomes.map((pay, i) => (
                <div className="bill" key={'income-' + i + '-' + incomes.length}>
                    <label>
                        Income name
                        <input
                            required
                            maxLength={80}
                            value={pay.name}
                            onChange={(e) => changePay(i, { name: e.target.value })}
                        />
                    </label>
                    <div className="pair">
                        <label>
                            Next deposit
                            <input
                                type="date"
                                min={state.today}
                                required
                                value={pay.date}
                                onChange={(e) => changePay(i, { date: e.target.value })}
                            />
                        </label>
                        <Amount
                            label="Net amount"
                            value={pay.amount}
                            onChange={(v) => changePay(i, { amount: v ?? 0 })}
                        />
                    </div>
                    <button
                        className="text-button"
                        onClick={() => set({ ...p, incomes: incomes.filter((_, j) => i !== j) })}
                    >
                        Remove income
                    </button>
                </div>
            ))}
            {incomes.length < 8 && (
                <button
                    className="secondary"
                    onClick={() => set({ ...p, incomes: [...incomes, { name: '', amount: 0, date: '' }] })}
                >
                    <Icon name="plus" />
                    Add monthly income
                </button>
            )}
            <p className="hint">
                Use the next date each payment will arrive. Skip any deposit already in today’s balance.
            </p>
            {(!ui.home || ui.data.telegram) && (
                <label>
                    Payday check-in time (optional)
                    <input
                        type="time"
                        min="07:00"
                        max="21:59"
                        value={p.check_time ?? ''}
                        disabled={facts}
                        onChange={(e) => set({ ...p, check_time: e.target.value || null })}
                    />
                    <small>
                        One Telegram message on payday between 07:00 and 21:59 Amsterdam time. Each person must also opt
                        in with /notifications. Leave blank for no prompt.
                    </small>
                </label>
            )}
            <h3>Upcoming bills</h3>
            <p className="hint">
                Add anything still to come out before payday, including remaining living costs. Use the next unpaid date
                for recurring bills.
            </p>
            {p.bills.map((bill, i) => (
                <div className="bill" key={i + '-' + p.bills.length}>
                    <div className="pair">
                        <label>
                            Name
                            <input
                                value={bill.name}
                                required
                                maxLength={80}
                                onChange={(e) => update(i, { name: e.target.value })}
                            />
                        </label>
                        <Amount label="Amount" value={bill.amount} onChange={(v) => update(i, { amount: v ?? 0 })} />
                        <label>
                            Due
                            <input
                                value={bill.date}
                                min={state.today}
                                required
                                type="date"
                                onChange={(e) => update(i, { date: e.target.value })}
                            />
                        </label>
                        <label>
                            Repeat
                            <select
                                value={bill.repeat}
                                onChange={(e) => update(i, { repeat: e.target.value as Bill['repeat'] })}
                            >
                                <option value="once">Once</option>
                                <option value="monthly">Monthly</option>
                                <option value="yearly">Yearly</option>
                            </select>
                        </label>
                    </div>
                    <button
                        className="text-button"
                        onClick={() => set({ ...p, bills: p.bills.filter((_, j) => i !== j) })}
                    >
                        Remove bill
                    </button>
                </div>
            ))}
            <button
                className="secondary"
                onClick={() => set({ ...p, bills: [...p.bills, { name: '', amount: 0, date: '', repeat: 'once' }] })}
            >
                <Icon name="plus" />
                Add bill
            </button>
            <div className="foot">
                <button className="primary" data-validate onClick={submit}>
                    {facts ? 'Check the figures' : 'Preview snapshot'}
                    <Icon name="next" />
                </button>
            </div>
        </Fields>
    );
}

export function PurchaseForm({
    ui,
    initialName = '',
    amount,
}: {
    ui: Controls;
    initialName?: string;
    amount?: number;
}) {
    const { data } = ui;
    const [name, setName] = useState(initialName);
    const [value, setValue] = useState<number | null>(amount ?? null);
    const [hold, setHold] = useState<number | null>(null);
    const [answer, setAnswer] = useState<Purchase | null>(null);
    const clear = () => setAnswer(null);
    const chosen = data.ledger.holds.find((h) => h.id === hold);
    const purchase = {
        kind: 'purchase' as const,
        name: name.trim() || 'Purchase',
        amount: value ?? 0,
        reservation: hold,
    };
    return (
        <Fields busy={ui.busy}>
            <p>
                Personal spending · {period(data.ledger.state.today)} · {money(data.available)} left
            </p>
            <label>
                What are you considering?
                <input
                    placeholder="Headphones"
                    maxLength={80}
                    value={name}
                    onChange={(e) => {
                        setName(e.target.value);
                        clear();
                    }}
                />
            </label>
            <Amount
                label="Price today"
                value={value}
                onChange={(v) => {
                    setValue(v);
                    clear();
                }}
            />
            {data.ledger.holds.length > 0 && (
                <label>
                    Use a reservation
                    <select
                        value={hold ?? ''}
                        onChange={(e) => {
                            setHold(Number(e.target.value) || null);
                            clear();
                        }}
                    >
                        <option value="">No reservation</option>
                        {data.ledger.holds.map((h) => (
                            <option key={h.id} value={h.id}>
                                {h.purpose} · {money(h.outstanding)}
                            </option>
                        ))}
                    </select>
                </label>
            )}
            <button
                data-validate
                className="primary"
                disabled={!value}
                onClick={async () => {
                    const result = await ui.query({ action: 'check', amount: value, reservation: hold });
                    if (result) setAnswer(result.purchase);
                }}
            >
                Check affordability
            </button>
            {answer && (
                <section aria-live="polite">
                    <h3>{answer.fits == null ? 'Check the figures' : answer.fits ? 'Fits the plan' : 'I’d wait'}</h3>
                    <p>{answer.message}</p>
                    <dl className="details">
                        <div>
                            <dt>Left this month</dt>
                            <dd>{money(answer.left)}</dd>
                        </div>
                        <div>
                            <dt>Cash low · {date(answer.low_date)}</dt>
                            <dd>{money(answer.low)}</dd>
                        </div>
                        <div>
                            <dt>Above cash minimum</dt>
                            <dd>{money(answer.headroom)}</dd>
                        </div>
                        <div>
                            <dt>Maximum today</dt>
                            <dd>{money(answer.maximum)}</dd>
                        </div>
                    </dl>
                    <p className="hint">
                        {data.ledger.demo
                            ? 'Try another price using the same demo budget.'
                            : 'Nothing recorded. Try another price or confirm what happened.'}
                    </p>
                    {!data.ledger.demo && hold == null && answer.fits && (
                        <button
                            className="secondary"
                            onClick={() =>
                                void ui.preview({ kind: 'hold', name: purchase.name, amount: purchase.amount })
                            }
                        >
                            Set aside for both of us
                        </button>
                    )}
                </section>
            )}
            {!data.ledger.demo && (
                <div className="foot">
                    <button
                        className="secondary"
                        data-validate
                        disabled={!value}
                        onClick={() =>
                            ui.open({
                                type: 'confirm',
                                title: 'Record a purchase',
                                detail:
                                    purchase.name +
                                    ' · ' +
                                    money(value) +
                                    ' on ' +
                                    date(data.ledger.state.today, true) +
                                    (chosen ? ' using ' + chosen.purpose : '') +
                                    '. This updates both partners’ spending.',
                                action: { action: 'save', entry: purchase },
                            })
                        }
                    >
                        I bought it
                    </button>
                </div>
            )}
        </Fields>
    );
}

export function Money({ ui }: { ui: Controls }) {
    const { data, open } = ui;
    const { state, checked_by, checked_at, holds } = data.ledger;
    const p = state.profile;
    const payday = data.plan.schedule[0];
    return (
        <section className="money">
            <div className="heading">
                <h1>Household money</h1>
                {!data.ledger.demo && (
                    <div className="actions">
                        {ui.home && !p && !state.cards.length && !data.reviews.length && !data.expenses.length && (
                            <button
                                className="secondary"
                                disabled={ui.busy}
                                onClick={() => void ui.save({ action: 'demo', enabled: true })}
                            >
                                Try demo figures
                            </button>
                        )}
                        {p && (
                            <button className="secondary" onClick={() => open({ type: 'money' })}>
                                Edit shared limits
                            </button>
                        )}
                        <button className="primary" onClick={() => open({ type: 'money', facts: !!p })}>
                            {p ? 'Check in' : 'Set up finances'}
                        </button>
                    </div>
                )}
            </div>
            {p && <Warning forecast={data.plan} />}
            {checked_at && (
                <p>
                    Last confirmed by {checked_by} · {timestamp(checked_at)}
                </p>
            )}
            <div className="money-grid">
                <section>
                    <h2>This month</h2>
                    <dl className="details">
                        <div>
                            <dt>Personal spending limit</dt>
                            <dd>{money(p?.limit)}</dd>
                        </div>
                        <div>
                            <dt>Spent</dt>
                            <dd>{money(state.spent)}</dd>
                        </div>
                        <div>
                            <dt>Reserved</dt>
                            <dd>{money(state.held)}</dd>
                        </div>
                        <div>
                            <dt>Left to spend</dt>
                            <dd>{money(data.available)}</dd>
                        </div>
                    </dl>
                    <button className="secondary" onClick={() => open({ type: 'purchase' })}>
                        Check a purchase
                    </button>
                    {state.pending > 0 && (
                        <p className="notice">{state.pending} pending receipt(s). Confirm in Telegram.</p>
                    )}
                    {holds.length > 0 && (
                        <>
                            <h3>Set aside</h3>
                            <p className="hint">
                                Unused amounts expire at month-end. For longer plans, use a savings goal.
                            </p>
                        </>
                    )}
                    {holds.map((h) => (
                        <div className="row" key={h.id}>
                            <span>
                                {h.purpose} · {money(h.outstanding)}
                            </span>
                            <button
                                className="text-button"
                                onClick={() =>
                                    void ui.preview({ kind: 'release', reservation: h.id, amount: h.outstanding })
                                }
                            >
                                Release
                            </button>
                        </div>
                    ))}
                    {data.ledger.demo && payday ? (
                        <>
                            <h3>Monthly savings plan</h3>
                            <dl className="details">
                                <div>
                                    <dt>After bills and regular spending</dt>
                                    <dd>{money(payday.capacity)}</dd>
                                </div>
                                {state.cards
                                    .filter((c) => payday.amounts[c.rule.id] > 0)
                                    .map((c) => (
                                        <div key={c.rule.id}>
                                            <dt>{c.rule.name}</dt>
                                            <dd>{money(payday.amounts[c.rule.id])}</dd>
                                        </div>
                                    ))}
                                <div>
                                    <dt>Left unallocated</dt>
                                    <dd>{money(payday.free)}</dd>
                                </div>
                            </dl>
                        </>
                    ) : (
                        <>
                            <h3>Personal purchases</h3>
                            <p className="hint">This month and last month. Use check-in for earlier purchases.</p>
                            {data.expenses.length === 0 && <p>No recent personal purchases.</p>}
                        </>
                    )}
                    {data.expenses.map((e) => (
                        <div className="row" key={e.id}>
                            <div>
                                {e.name}
                                <small>
                                    {date(e.date)} · {money(e.amount)}
                                </small>
                                {e.refunded > 0 && <small>{money(e.refunded)} refunded</small>}
                            </div>
                            {e.amount > e.refunded && (
                                <button className="text-button" onClick={() => open({ type: 'refund', expense: e })}>
                                    Refund
                                </button>
                            )}
                            {e.refunded === 0 && e.date.startsWith(state.today.slice(0, 7)) && (
                                <button
                                    className="text-button"
                                    onClick={() =>
                                        open({
                                            type: 'confirm',
                                            title: 'Undo purchase',
                                            detail:
                                                'Reverse ' +
                                                e.name +
                                                ' for ' +
                                                money(e.amount) +
                                                ' and restore any linked active reservation?',
                                            action: { action: 'save', entry: { kind: 'undo', expense: e.id } },
                                        })
                                    }
                                >
                                    Undo
                                </button>
                            )}
                        </div>
                    ))}
                </section>
                <section>
                    <h2>Cash flow</h2>
                    <dl className="details">
                        <div>
                            <dt>Tracked cash</dt>
                            <dd>{money(state.cash)}</dd>
                        </div>
                        <div>
                            <dt>Grocery reservations</dt>
                            <dd>{money(state.grocery_held)}</dd>
                        </div>
                        <div>
                            <dt>Cash minimum</dt>
                            <dd>{money(p?.floor)}</dd>
                        </div>
                        <PayDetails profile={p} />
                        {data.ledger.demo && p && (
                            <div>
                                <dt>Monthly bills</dt>
                                <dd>{money(p.bills.reduce((total, bill) => total + bill.amount, 0))}</dd>
                            </div>
                        )}
                        <div>
                            <dt>Regular spending</dt>
                            <dd>{money(p?.essentials)}</dd>
                        </div>
                        <div>
                            <dt>Usual monthly cushion</dt>
                            <dd>{money(p?.cushion)}</dd>
                        </div>
                        <div>
                            <dt>Protected next payday</dt>
                            <dd>{money(data.plan.schedule[0]?.cushion)}</dd>
                        </div>
                        <div>
                            <dt>Payday check-in</dt>
                            <dd>{p?.check_time ? p.check_time + ' Amsterdam' : 'Off'}</dd>
                        </div>
                    </dl>
                    <h3>Bills</h3>
                    {p?.bills.map((b, i) => (
                        <div className="row" key={i}>
                            <div>
                                {b.name}
                                <small>
                                    {date(b.date, true)} · {b.repeat}
                                </small>
                            </div>
                            <b>{money(b.amount)}</b>
                        </div>
                    ))}
                    {!p?.bills.length && <p>No separate bills listed.</p>}
                    <p className="hint">
                        {data.ledger.demo
                            ? 'Regular spending includes the personal allowance. The demo updates bill and payday dates automatically.'
                            : 'Huisie uses the figures you confirm and purchases logged since then. Check in after payday to keep the forecast current.'}
                    </p>
                </section>
            </div>
        </section>
    );
}

export function RefundForm({ ui, expense }: { ui: Controls; expense: Household['expenses'][number] }) {
    const [amount, setAmount] = useState<number | null>(null);
    const remaining = expense.amount - expense.refunded;
    const current = expense.date.startsWith(ui.data.ledger.state.today.slice(0, 7));
    return (
        <Fields busy={ui.busy}>
            <p>
                {expense.name} · {date(expense.date, true)} · Up to {money(remaining)}
            </p>
            <Amount label="Refund received" value={amount} onChange={setAmount} />
            <p>
                Only enter money returned to your account since your last check-in.{' '}
                {current
                    ? 'This restores cash and this month’s spending allowance.'
                    : 'This restores cash. This month’s spending allowance stays the same.'}{' '}
                A refund leaves any reservation as it is.
            </p>
            <div className="foot">
                <button
                    className="primary"
                    data-validate
                    disabled={!amount || amount <= 0 || amount > remaining}
                    onClick={() =>
                        amount &&
                        ui.open({
                            type: 'confirm',
                            title: 'Confirm refund',
                            detail: 'Add ' + money(amount) + ' back to your account for ' + expense.name + '?',
                            action: { action: 'save', entry: { kind: 'refund', expense: expense.id, amount } },
                        })
                    }
                >
                    Check refund
                </button>
            </div>
        </Fields>
    );
}
