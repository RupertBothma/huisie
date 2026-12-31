import { useEffect, useRef, useState } from 'react';
import { Amount, CheckDates, Fields, Icon } from './common';
import { Timeline } from './Timeline';
import {
    date,
    money,
    timestamp,
    type Card,
    type Controls,
    type Edit,
    type Entry,
    type Rule,
    type Option,
    type Comparison,
} from './model';

export function Idea({ ui }: { ui: Controls }) {
    const [name, setName] = useState('');
    const [task, setTask] = useState('');
    return (
        <Fields busy={ui.busy}>
            <p>Save something to explore together. An idea doesn’t use any of your budget.</p>
            <label>
                What do you have in mind?
                <input
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="A week by the sea"
                    maxLength={80}
                    required
                />
            </label>
            <label>
                Next step (optional)
                <input
                    value={task}
                    onChange={(e) => setTask(e.target.value)}
                    placeholder="Ask about deposit dates"
                    maxLength={80}
                />
            </label>
            <div className="foot">
                <button
                    className="primary"
                    data-validate
                    disabled={!name.trim()}
                    onClick={() =>
                        void ui.save({
                            action: 'save',
                            entry: { kind: 'idea', name: name.trim(), task: task.trim() || null },
                        })
                    }
                >
                    Save for both of us
                </button>
            </div>
        </Fields>
    );
}

function Ceiling({ ui, rule, cushion }: { ui: Controls; rule: Rule; cushion: number | null }) {
    const [maximum, setMaximum] = useState<number | null>();
    return (
        <section>
            <button
                className="secondary"
                disabled={!rule.deadline || !rule.name.trim()}
                onClick={async () => {
                    const result = await ui.query({ action: 'ceiling', rule, cushion });
                    if (result) setMaximum(result.ceiling);
                }}
            >
                Find our maximum budget
            </button>
            {maximum === undefined ? (
                <p className="hint">
                    A name and final payment date are enough to test a ceiling before you have a quote.
                </p>
            ) : maximum == null ? (
                <p role="status">
                    No budget fits those payment terms while keeping current goal dates. Try a later deadline or a
                    smaller deposit.
                </p>
            ) : (
                <div role="status">
                    <p>
                        Up to <strong>{money(maximum)}</strong> by {date(rule.deadline, true)} with current goal dates
                        and {money(cushion ?? ui.data.ledger.state.profile?.cushion)} free each month. This assumes
                        future pay arrives as planned.
                    </p>
                    <button
                        className="text-button"
                        onClick={() =>
                            void ui.preview({ kind: 'holiday', rule: { ...rule, target: maximum }, cushion })
                        }
                    >
                        See that schedule
                        <Icon name="next" />
                    </button>
                </div>
            )}
        </section>
    );
}

export function GoalEditor({
    ui,
    original,
    trip,
    cushion,
}: {
    ui: Controls;
    original: Rule;
    trip: boolean;
    cushion?: number | null;
}) {
    const { state } = ui.data.ledger;
    const [r, set] = useState<Rule>({ ...original, status: 'active', fixed: trip || original.fixed });
    const [spare, setSpare] = useState<number | null>(cushion ?? null);
    const edit: Edit = trip ? { kind: 'holiday', rule: r, cushion: spare } : { kind: 'fund', rule: r };
    const [recurring, toggle] = useState(
        !trip && original.target == null && original.status === 'active' && original.id !== 0,
    );
    return (
        <Fields busy={ui.busy}>
            <p>
                {trip
                    ? 'Include travel, accommodation and spending money. The first payment is part of the total.'
                    : 'Preview the new schedule alongside your existing goals. Both partners will review any change.'}
            </p>
            <label>
                {trip ? 'Holiday' : 'Goal'} name
                <input
                    required
                    value={r.name}
                    onChange={(e) => set({ ...r, name: e.target.value })}
                    maxLength={80}
                    placeholder={trip ? 'Summer holiday' : 'New bicycle'}
                />
            </label>
            {!trip && (
                <label className="toggle">
                    <input
                        type="checkbox"
                        checked={recurring}
                        onChange={(e) => {
                            toggle(e.target.checked);
                            set({ ...r, target: null, fixed: false, deadline: null });
                        }}
                    />
                    Ongoing savings without a finish date
                </label>
            )}
            {!recurring && (
                <div className="pair">
                    <Amount
                        label={trip ? 'All-in budget' : 'Target'}
                        value={r.target}
                        onChange={(target) => set({ ...r, target })}
                    />
                    <label>
                        {trip ? 'Final payment by' : 'Aim to finish by'}
                        <input
                            type="date"
                            required={trip || r.fixed}
                            value={r.deadline ?? ''}
                            min={state.today}
                            onChange={(e) => set({ ...r, deadline: e.target.value || null })}
                        />
                    </label>
                </div>
            )}
            {trip ? (
                <>
                    <div className="pair">
                        <Amount
                            label="Deposit"
                            optional={!r.deposit_by}
                            value={r.deposit}
                            onChange={(deposit) => set({ ...r, deposit })}
                        />
                        <label>
                            Deposit by
                            <input
                                type="date"
                                required={!!r.deposit}
                                value={r.deposit_by ?? ''}
                                min={state.today}
                                max={r.deadline ?? undefined}
                                onChange={(e) => set({ ...r, deposit_by: e.target.value || null })}
                            />
                        </label>
                    </div>
                    <h3>Travel dates</h3>
                    <div className="pair">
                        <label>
                            Leave
                            <input
                                type="date"
                                required={!!r.travel_end}
                                value={r.travel_start ?? ''}
                                min={r.deadline ?? state.today}
                                onChange={(e) => set({ ...r, travel_start: e.target.value || null })}
                            />
                        </label>
                        <label>
                            Return
                            <input
                                type="date"
                                required={!!r.travel_start}
                                value={r.travel_end ?? ''}
                                min={r.travel_start ?? state.today}
                                onChange={(e) => set({ ...r, travel_end: e.target.value || null })}
                            />
                        </label>
                    </div>
                    {r.travel_start && r.travel_end && (
                        <CheckDates
                            key={r.travel_start + r.travel_end}
                            start={r.travel_start}
                            end={r.travel_end}
                            ui={ui}
                        />
                    )}
                    <Amount
                        label="Try a different monthly cushion"
                        optional
                        value={spare}
                        onChange={setSpare}
                        hint={
                            'Keep blank to use ' +
                            money(state.profile?.cushion) +
                            '. A lower amount applies only on paydays that need it. A higher amount sets a new monthly minimum.'
                        }
                    />
                    <Ceiling ui={ui} rule={r} cushion={spare} key={JSON.stringify([r, spare])} />
                </>
            ) : (
                <>
                    {!recurring && (
                        <label className="toggle">
                            <input
                                type="checkbox"
                                checked={r.fixed}
                                onChange={(e) => set({ ...r, fixed: e.target.checked })}
                            />
                            Treat this date as a firm deadline
                        </label>
                    )}
                    <Amount
                        label="Usual monthly contribution"
                        value={r.monthly}
                        onChange={(v) => set({ ...r, monthly: v ?? 0 })}
                    />
                    <div className="pair">
                        <Amount
                            label="Protected minimum"
                            value={r.minimum}
                            onChange={(v) => set({ ...r, minimum: v ?? 0 })}
                        />
                        <Amount label="Monthly cap" value={r.cap} optional onChange={(cap) => set({ ...r, cap })} />
                    </div>
                    <p className="hint">
                        A protected minimum keeps a goal moving when priorities change. Leave the cap blank if catch-up
                        payments can be larger.
                    </p>
                    <label>
                        Start saving
                        <select
                            value={r.after ?? ''}
                            onChange={(e) => set({ ...r, after: Number(e.target.value) || null })}
                        >
                            <option value="">From next payday</option>
                            {state.cards
                                .filter((c) => c.rule.id !== r.id && c.rule.target && c.rule.status === 'active')
                                .map((c) => (
                                    <option value={c.rule.id} key={c.rule.id}>
                                        After {c.rule.name} is funded
                                    </option>
                                ))}
                        </select>
                    </label>
                </>
            )}
            <div className="foot">
                <button
                    className="primary"
                    disabled={!r.name.trim()}
                    data-validate
                    onClick={() => void ui.preview({ ...edit, rule: { ...r, name: r.name.trim() } })}
                >
                    Compare with our plan
                    <Icon name="next" />
                </button>
            </div>
        </Fields>
    );
}

export function CardDetail({ ui, card }: { ui: Controls; card: Card }) {
    const { rule: r, actual, paid } = card;
    const { data, open } = ui;
    const projected = data.plan.goals.find((g) => g.id === r.id);
    const options = data.options.filter((o) => o.goal === r.id);
    const trip = !!(r.travel_start || r.deposit || (r.fixed && r.monthly === 0));
    const done = r.target !== null && actual >= r.target;
    return (
        <Fields busy={ui.busy}>
            {card.task && (
                <p>
                    {card.owner && card.owner + ' · '}
                    {card.task}
                </p>
            )}
            {r.status === 'idea' && (r.target || r.deadline || r.deposit || r.travel_start) && (
                <p>
                    {r.target ? 'Estimate ' + money(r.target) : 'Cost to confirm'}
                    {r.deadline && ' · Due ' + date(r.deadline, true)}
                    {r.deposit && ' · Deposit ' + money(r.deposit)}
                    {r.deposit_by && ' by ' + date(r.deposit_by, true)}
                    {r.travel_start && ' · Leave ' + date(r.travel_start, true)}
                </p>
            )}
            {r.status !== 'idea' && (
                <>
                    <dl className="details">
                        <div>
                            <dt>Target</dt>
                            <dd>{r.target ? money(r.target) : 'Ongoing'}</dd>
                        </div>
                        <div>
                            <dt>Confirmed contributions</dt>
                            <dd>{money(actual)}</dd>
                        </div>
                        <div>
                            <dt>Paid from savings</dt>
                            <dd>{money(paid)}</dd>
                        </div>
                        <div>
                            <dt>Still held</dt>
                            <dd>{money(actual - paid)}</dd>
                        </div>
                        {r.target !== null && (
                            <div>
                                <dt>Still to save</dt>
                                <dd>{money(Math.max(0, r.target - actual))}</dd>
                            </div>
                        )}
                        {r.deposit !== null && (
                            <div>
                                <dt>Deposit by {date(r.deposit_by, true)}</dt>
                                <dd>{money(r.deposit)}</dd>
                            </div>
                        )}
                        {r.deadline && (
                            <div>
                                <dt>{r.fixed ? 'Payment deadline' : 'Preferred date'}</dt>
                                <dd>{date(r.deadline, true)}</dd>
                            </div>
                        )}
                        {projected && (
                            <>
                                <div>
                                    <dt>Next contribution</dt>
                                    <dd>{money(projected.next)}</dd>
                                </div>
                                <div>
                                    <dt>Protected each payday</dt>
                                    <dd>{money(r.minimum)}</dd>
                                </div>
                                <div>
                                    <dt>Projected finish</dt>
                                    <dd>
                                        {done
                                            ? 'Funded'
                                            : projected.funded
                                              ? date(projected.funded, true)
                                              : r.target
                                                ? 'Beyond forecast'
                                                : 'Ongoing'}
                                    </dd>
                                </div>
                            </>
                        )}
                    </dl>
                    {r.travel_start && r.travel_end && <CheckDates start={r.travel_start} end={r.travel_end} ui={ui} />}
                    {!ui.data.ledger.demo && (
                        <button className="primary" onClick={() => open({ type: 'record', card })}>
                            Record a deposit or payment
                        </button>
                    )}
                </>
            )}
            {options.length > 0 && (
                <>
                    <h3>Saved comparisons</h3>
                    {options.length > 1 && <SideBySide ui={ui} options={options} />}

                    {options.map((o) => (
                        <div key={o.id} className="option-line">
                            <button className="text-button" onClick={() => void ui.preview(o.edit)}>
                                {o.label}
                                <Icon name="next" />
                            </button>
                            <span>
                                {o.author} · {timestamp(o.created)}
                            </span>
                            {!ui.home && (
                                <button
                                    className="secondary"
                                    onClick={() => void ui.save({ action: 'discuss', option: o.id })}
                                >
                                    <Icon name="send" />
                                    Discuss in Telegram
                                </button>
                            )}
                        </div>
                    ))}
                </>
            )}
            {!done && (
                <>
                    {(!trip || r.status === 'idea') && (
                        <button className="secondary" onClick={() => open({ type: 'goal', rule: r, trip: false })}>
                            {r.status === 'idea' ? 'Price & fund this goal' : 'Edit contributions'}
                        </button>
                    )}
                    {(trip || r.status === 'idea') && (
                        <button className="secondary" onClick={() => open({ type: 'goal', rule: r, trip: true })}>
                            Compare holiday costs
                        </button>
                    )}
                    {r.status !== 'idea' && (
                        <button
                            className="text-button"
                            onClick={() =>
                                void ui.preview(
                                    trip && r.status === 'paused'
                                        ? { kind: 'holiday', rule: { ...r, status: 'active' }, cushion: null }
                                        : {
                                              kind: 'fund',
                                              rule: { ...r, status: r.status === 'active' ? 'paused' : 'active' },
                                          },
                                )
                            }
                        >
                            {r.status === 'active' ? 'Preview a pause' : 'Preview resuming'}
                        </button>
                    )}
                </>
            )}
            {!ui.data.ledger.demo && (
                <p className="hint">
                    Recording savings changes the forecast. Huisie never makes a transfer or a booking.
                </p>
            )}
        </Fields>
    );
}

export function Record({ ui, card }: { ui: Controls; card: Card }) {
    const [kind, setKind] = useState('deposit');
    const [amount, setAmount] = useState<number | null>(null);
    const id = card.rule.id;
    function confirm() {
        let entry: Entry;
        if (kind === 'skip') entry = { kind: 'skip', goal: id };
        else if (kind === 'payment' || kind === 'refund')
            entry = { kind: 'payment', goal: id, amount: amount ?? 0, refund: kind === 'refund' };
        else entry = { kind: 'deposit', goal: id, amount: amount ?? 0, opening: kind === 'opening' };
        ui.open({
            type: 'confirm',
            title: 'Confirm ' + kind,
            detail:
                card.rule.name +
                ' · ' +
                (entry.kind === 'skip' ? 'No deposit this month' : money(amount)) +
                ' · ' +
                date(ui.data.ledger.state.today, true) +
                '. ' +
                help[kind],
            action: { action: 'save', entry },
        });
    }
    const help: Record<string, string> = {
        deposit: 'Deduct from tracked cash and add to confirmed savings. This replaces the estimate for this month.',
        opening: 'Already excluded from the current balance. Tracked cash stays the same.',
        payment: 'Pay from money already set aside. Total contributions stay the same.',
        refund: 'Return a supplier payment to this goal’s savings.',
        skip: 'Mark this month’s deposit as skipped. Check your balance and preview a new schedule.',
    };
    return (
        <Fields busy={ui.busy}>
            <p>
                {card.rule.name} · {money(card.actual - card.paid)} currently held.
            </p>
            <label>
                What happened?
                <select value={kind} onChange={(e) => setKind(e.target.value)}>
                    <option value="deposit">I added to savings</option>
                    <option value="opening">I had savings before setup</option>
                    <option value="payment">I paid from savings</option>
                    <option value="refund">I received a refund</option>
                    <option value="skip">I skipped this deposit</option>
                </select>
            </label>
            {kind !== 'skip' && <Amount label="Amount" value={amount} onChange={setAmount} />}
            <p>{help[kind]}</p>
            <div className="foot">
                <button className="primary" disabled={kind !== 'skip' && !amount} data-validate onClick={confirm}>
                    Review entry
                </button>
            </div>
        </Fields>
    );
}

function SideBySide({ ui, options }: { ui: Controls; options: Option[] }) {
    const [indices, setIndices] = useState([0, 1]);
    const [plans, setPlans] = useState<Comparison[]>();
    const comparison = useRef<HTMLDivElement>(null);
    useEffect(() => {
        if (plans) {
            comparison.current?.focus({ preventScroll: true });
            comparison.current?.scrollIntoView({ block: 'start' });
        }
    }, [plans]);
    const selected = indices.map((i) => options[i]);
    async function compare() {
        const response = await ui.query({ action: 'compare', edit: selected[0].edit, alongside: selected[1].edit });
        if (response?.alongside) setPlans([response.comparison, response.alongside]);
    }
    const rules = selected.map((o) => ('rule' in o.edit ? o.edit.rule : null));
    return (
        <section>
            <div className="pair">
                {indices.map((index, column) => (
                    <label key={column}>
                        Option {column + 1}
                        <select
                            value={index}
                            onChange={(e) => {
                                setIndices(indices.map((v, i) => (column === i ? Number(e.target.value) : v)));
                                setPlans(undefined);
                            }}
                        >
                            {options.map((o, i) => (
                                <option value={i} key={o.id}>
                                    {o.label} · {o.author}
                                </option>
                            ))}
                        </select>
                    </label>
                ))}
            </div>
            <button className="secondary" disabled={indices[0] === indices[1]} onClick={() => void compare()}>
                <Icon name="compare" />
                Compare side by side
            </button>
            {plans && (
                <div
                    ref={comparison}
                    role="region"
                    aria-label="Two options"
                    tabIndex={0}
                    style={{ scrollMarginTop: '5rem' }}
                >
                    <p className="hint">
                        Both options use the same figures. Each goal shows the next contribution and projected finish.
                    </p>
                    {rules[0] && rules[1] && rules[0].id === rules[1].id && !plans[0].after.missing && (
                        <Timeline
                            cards={plans[1].cards}
                            focus={rules[1].id}
                            plan={plans[1].after}
                            before={plans[0].after}
                            labels={
                                rules[0].target !== rules[1].target
                                    ? [money(rules[0].target), money(rules[1].target)]
                                    : ['Option 1', 'Option 2']
                            }
                        />
                    )}
                    <div className="scroll-table" role="region" aria-label="Option details" tabIndex={0}>
                        <table>
                            <thead>
                                <tr>
                                    <th>Impact</th>
                                    {rules.map((r, i) => (
                                        <th key={i}>{r?.target ? money(r.target) : 'Option ' + (i + 1)}</th>
                                    ))}
                                </tr>
                            </thead>
                            <tbody>
                                <tr>
                                    <th>Result</th>
                                    {plans.map((p, i) => (
                                        <td key={i}>
                                            {p.after.missing
                                                ? 'Missing figures'
                                                : p.allowed
                                                  ? p.after.warning
                                                      ? 'Date slips'
                                                      : 'Fits'
                                                  : 'Shortfall'}
                                        </td>
                                    ))}
                                </tr>
                                <tr>
                                    <th>Due</th>
                                    {rules.map((r, i) => (
                                        <td key={i}>{date(r?.deadline, true)}</td>
                                    ))}
                                </tr>
                                {rules.some((r) => r?.travel_start) && (
                                    <tr>
                                        <th>Leave</th>
                                        {rules.map((r, i) => (
                                            <td key={i}>{date(r?.travel_start, true)}</td>
                                        ))}
                                    </tr>
                                )}
                                <tr>
                                    <th>Free next pay</th>
                                    {plans.map((p, i) => (
                                        <td key={i}>{money(p.after.schedule[0]?.free)}</td>
                                    ))}
                                </tr>
                                {plans[0].cards
                                    .filter((c) => c.rule.status !== 'idea')
                                    .map(({ rule: r }) => (
                                        <tr key={r.id}>
                                            <th>{r.name}</th>
                                            {plans.map((p, i) => {
                                                const g = p.after.goals.find((o) => o.id === r.id);
                                                const card = p.cards.find((c) => c.rule.id === r.id);
                                                if (card?.rule.target && card.actual >= card.rule.target)
                                                    return <td key={i}>Funded</td>;
                                                return (
                                                    <td key={i}>
                                                        {p.after.missing ? 'Unknown' : g ? money(g.next) : 'Paused'}
                                                        <small>{g?.funded && date(g.funded, true)}</small>
                                                        {g && (g.deposit_gap || g.due_gap) > 0 && (
                                                            <small className="negative">
                                                                {money(g.deposit_gap || g.due_gap)} short
                                                            </small>
                                                        )}
                                                    </td>
                                                );
                                            })}
                                        </tr>
                                    ))}
                                <tr>
                                    <th>Details</th>
                                    {selected.map((o, i) => (
                                        <td key={i}>
                                            <button className="text-button" onClick={() => void ui.preview(o.edit)}>
                                                Open {i + 1}
                                                <Icon name="next" />
                                            </button>
                                        </td>
                                    ))}
                                </tr>
                            </tbody>
                        </table>
                    </div>
                </div>
            )}
        </section>
    );
}
