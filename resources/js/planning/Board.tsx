import { useState } from 'react';
import { Icon, Warning, type SymbolName } from './common';
import { Schedule } from './Forecast';
import { Timeline } from './Timeline';
import { active, date, money, newRule, period, type Card, type Controls, type Household } from './model';

const lanes = ['Ideas', 'Comparing', 'Agreed', 'Saving', 'Funded'] as const;
const empty = [
    'Save a thought, even without a price.',
    'Keep different prices or dates on one card.',
    'Plans you’ve both approved start here.',
    'Record a first contribution to start tracking.',
    'Ready when the full amount is covered.',
];
const views = [
    ['Board', 'goals'],
    ['Funding order', 'order'],
    ['Paydays', 'calendar'],
] as const;

type BoardUI = Pick<Controls, 'open'> & {
    data: Pick<Household, 'options' | 'plan' | 'reviews' | 'planned'> & {
        ledger: Pick<Household['ledger'], 'state' | 'demo'>;
    };
};

function stage(data: BoardUI['data'], c: Card) {
    if (c.rule.status === 'paused') return -1;
    if (c.rule.status === 'idea') return data.options.some((o) => o.goal === c.rule.id) ? 1 : 0;
    if (!c.actual) return 2;
    return c.rule.target && c.actual >= c.rule.target ? 4 : 3;
}

function Tile({ ui, card, onDrag }: { ui: BoardUI; card: Card; onDrag?: (value: Card | null) => void }) {
    const { rule: r, actual } = card;
    const { plan, options, reviews } = ui.data;
    const proposal = reviews.find(({ edit }) =>
        edit.kind === 'order'
            ? edit.ids.includes(r.id)
            : (edit.kind === 'fund' || edit.kind === 'holiday') && edit.rule.id === r.id,
    );
    const saved = options.filter((o) => o.goal === r.id);
    const choice = saved[0]?.edit;
    const trial = choice && (choice.kind === 'fund' || choice.kind === 'holiday') ? choice.rule : null;
    const goal = plan.goals.find((g) => g.id === r.id);
    const done = r.target !== null && actual >= r.target;
    const short = card.confirmed == null ? 0 : (ui.data.planned[r.id] ?? 0) - card.confirmed;
    return (
        <button
            className="tile"
            draggable={!!onDrag}
            onDragStart={(e) => {
                e.dataTransfer.setData('text/plain', String(r.id));
                onDrag?.(card);
            }}
            onDragEnd={() => onDrag?.(null)}
            onClick={() => ui.open({ type: 'card', card })}
        >
            <strong>{r.name}</strong>
            {r.status === 'idea' ? (
                <>
                    {trial?.target || r.target ? (
                        <span>
                            {money(trial?.target ?? r.target)}
                            {(trial?.deadline ?? r.deadline) && ' by ' + date(trial?.deadline ?? r.deadline, true)}
                        </span>
                    ) : null}
                    <small>{card.task || (!trial ? 'Add a price or a next step' : 'Choose a comparison')}</small>
                    {card.owner && <small>{card.owner}</small>}
                </>
            ) : (
                <>
                    <span className="totals">
                        {money(actual)}
                        {r.target ? <small> of {money(r.target)}</small> : <small> saved</small>}
                    </span>
                    {r.target && <progress value={actual} max={r.target} aria-label="Confirmed funding" />}
                    {done ? (
                        <small>
                            {card.paid === actual ? 'Paid in full' : money(actual - card.paid) + ' held in savings'}
                        </small>
                    ) : (
                        <>
                            {card.paid > 0 && (
                                <small>
                                    {money(card.paid)} paid · {money(actual - card.paid)} held
                                </small>
                            )}
                            {short > 0 && <small className="negative">{money(short)} still needed this month</small>}
                            {goal && (
                                <span>
                                    {plan.missing ? (
                                        'Check figures for next pay'
                                    ) : goal.next ? (
                                        <>
                                            <b>{money(goal.next)}</b> next pay
                                        </>
                                    ) : short <= 0 ? (
                                        'No deposit due next pay'
                                    ) : null}
                                </span>
                            )}
                            {goal?.funded && (
                                <small>
                                    {plan.missing || plan.blocked || goal.due_gap || goal.deposit_gap
                                        ? 'Projected '
                                        : 'On track for '}
                                    {date(goal.funded, true)}
                                </small>
                            )}
                            {r.deposit && actual < r.deposit ? (
                                <small>
                                    {money(r.deposit)} due {date(r.deposit_by, true)}
                                </small>
                            ) : (
                                r.deadline && (
                                    <small>
                                        {r.fixed ? 'Due ' : 'Aim for '}
                                        {date(r.deadline, true)}
                                    </small>
                                )
                            )}
                            {r.minimum > 0 && <small>{money(r.minimum)} protected</small>}
                        </>
                    )}
                    {goal && (goal.due_gap > 0 || goal.deposit_gap > 0) && (
                        <span className="negative">At risk · {money(goal.deposit_gap || goal.due_gap)} short</span>
                    )}
                </>
            )}
            {saved.length > 0 && (
                <span className="options">
                    <Icon name="compare" size={16} />
                    {saved.length} {saved.length === 1 ? 'option' : 'options'}
                </span>
            )}
            {proposal && <span className="tag preview">Change proposed</span>}
        </button>
    );
}

export function Kanban({ ui }: { ui: BoardUI }) {
    const { data, open } = ui;
    const { cards } = data.ledger.state;
    const [drag, setDrag] = useState<Card | null>(null);
    const [over, setOver] = useState<number | null>(null);
    const paused = cards.filter((c) => c.rule.status === 'paused');
    function drop(i: number) {
        setOver(null);
        setDrag(null);
        if (!drag || stage(data, drag) === i) return;
        if (drag.rule.status === 'idea' && i === 1) {
            open({ type: 'goal', rule: drag.rule, trip: false });
        } else if (!data.ledger.demo && drag.rule.status !== 'idea' && i >= 3) open({ type: 'record', card: drag });
        else open({ type: 'card', card: drag });
    }
    return (
        <>
            <div className="lanes">
                {lanes.map((name, i) => {
                    const items = cards.filter((c) => stage(data, c) === i);
                    return (
                        <section
                            className={'lane stage-' + i + (drag && over === i ? ' over' : '')}
                            key={name}
                            onDragOver={(e) => {
                                if (drag) {
                                    e.preventDefault();
                                    setOver(i);
                                }
                            }}
                            onDrop={() => drop(i)}
                        >
                            <h2>
                                {name}
                                <span>{items.length}</span>
                                {i === 0 && !data.ledger.demo && (
                                    <button
                                        className="icon-button"
                                        aria-label="New idea"
                                        onClick={() => open({ type: 'idea' })}
                                    >
                                        <Icon name="plus" />
                                    </button>
                                )}
                            </h2>
                            {items.map((c) => (
                                <Tile key={c.rule.id} card={c} ui={ui} onDrag={setDrag} />
                            ))}
                            {!items.length && <p className="empty">{empty[i]}</p>}
                        </section>
                    );
                })}
            </div>
            {!!paused.length && (
                <section className="paused">
                    <h2>Paused</h2>
                    <div>
                        {paused.map((c) => (
                            <Tile key={c.rule.id} ui={ui} card={c} />
                        ))}
                    </div>
                </section>
            )}
        </>
    );
}

function Order({ ui, ideas = false }: { ui: Controls; ideas?: boolean }) {
    const { cards } = ui.data.ledger.state;
    const agreed = ideas ? cards.filter((c) => c.rule.status === 'idea') : active(cards);
    const ids = (list: Card[]) => list.map((c) => c.rule.id);
    const [trial, setTrial] = useState<Card[] | null>(null);
    const [drag, setDrag] = useState<number | null>(null);
    const goals = trial ?? agreed;
    const preview = (list: Card[]) => ui.preview({ kind: 'order', ids: ids(list) }, () => setTrial(null));
    function move(from: number, to: number) {
        if (from === to || from < 0 || to < 0 || to >= goals.length) return;
        const next = goals.slice();
        next.splice(to, 0, ...next.splice(from, 1));
        setTrial(next);
        if (!ideas) void preview(next);
    }
    if (ideas && goals.length < 2) return null;
    return (
        <section className="order-list">
            <h2>
                {trial && 'Preview · '}
                {ideas ? 'Ideas shortlist' : 'Funding order'}
            </h2>
            {ideas ? (
                <p>Choose what to explore next. Reordering ideas leaves the agreed contributions alone.</p>
            ) : (
                <p>
                    Move a goal to see how dates change. Protected amounts and firm deadlines come first. The remaining
                    money goes to the first unfinished goal, then the next.
                </p>
            )}
            {!goals.length && <p>Agree on a savings goal to start setting priorities.</p>}
            {goals.map((card, i) => {
                const { rule } = card;
                return (
                    <div
                        key={rule.id}
                        className="order-line"
                        draggable={!ui.busy}
                        onDragStart={(e) => {
                            setDrag(i);
                            e.dataTransfer.setData('text/plain', String(rule.id));
                        }}
                        onDragOver={(e) => {
                            if (drag != null) e.preventDefault();
                        }}
                        onDragEnd={() => setDrag(null)}
                        onDrop={() => {
                            if (drag != null) move(drag, i);
                        }}
                    >
                        <Icon name="drag" />
                        <b>{i + 1}</b>
                        <span>
                            <strong>{rule.name}</strong>
                            {ideas ? (
                                <small>{card.task ?? 'No money allocated'}</small>
                            ) : (
                                <small>
                                    {money(card.actual)}
                                    {rule.target ? ' of ' + money(rule.target) : ' saved'} · {money(rule.minimum)}{' '}
                                    protected
                                    {rule.fixed && ' · Due ' + date(rule.deadline, true)}
                                </small>
                            )}
                        </span>
                        <button
                            className="icon-button"
                            disabled={ui.busy || i === 0}
                            aria-label={'Move ' + rule.name + ' up'}
                            onClick={() => move(i, i - 1)}
                        >
                            <Icon name="up" />
                        </button>
                        <button
                            className="icon-button"
                            disabled={ui.busy || i === goals.length - 1}
                            aria-label={'Move ' + rule.name + ' down'}
                            onClick={() => move(i, i + 1)}
                        >
                            <Icon name="down" />
                        </button>
                    </div>
                );
            })}
            {!!goals.length && (
                <div className="actions">
                    {trial && (
                        <button className="secondary" onClick={() => setTrial(null)}>
                            Undo moves
                        </button>
                    )}
                    {ideas ? (
                        <button
                            className="secondary"
                            disabled={!trial || ui.busy}
                            onClick={() =>
                                void ui.save({
                                    action: 'save',
                                    entry: { kind: 'shortlist', previous: ids(agreed), ids: ids(goals) },
                                })
                            }
                        >
                            Save shortlist
                        </button>
                    ) : (
                        <button className="primary" onClick={() => void preview(goals)}>
                            Preview funding order
                        </button>
                    )}
                </div>
            )}
        </section>
    );
}

function Paydays({ ui }: { ui: Controls }) {
    const { data, open } = ui;
    const { state } = data.ledger;
    const list = active(state.cards);
    return (
        <section className="paydays">
            <div className="heading">
                <h2>{period(state.today)}</h2>
                <div className="actions">
                    {!data.ledger.demo && (
                        <button className="secondary" onClick={() => open({ type: 'money', facts: !!state.profile })}>
                            Check in
                        </button>
                    )}
                    <button
                        className="primary"
                        disabled={!list.length}
                        onClick={() => void ui.preview({ kind: 'replan' })}
                    >
                        Preview a new schedule
                    </button>
                </div>
            </div>
            {!data.ledger.demo && (
                <p>
                    Report what you put aside this month. A partial or skipped deposit replaces the estimate. Record a
                    top-up separately, or check your balance and try a new schedule.
                </p>
            )}
            {list.length > 0 && (
                <div className="scroll-table" role="region" aria-label="Contributions this month" tabIndex={0}>
                    <table>
                        <thead>
                            <tr>
                                <th>Goal</th>
                                <th>Planned</th>
                                <th>Confirmed</th>
                                <th>Still needed</th>
                                {!data.ledger.demo && <th>Update</th>}
                            </tr>
                        </thead>
                        <tbody>
                            {list.map((card) => {
                                const r = card.rule;
                                const entry = card.confirmed;
                                const planned = data.planned[r.id];
                                return (
                                    <tr key={r.id}>
                                        <th>{r.name}</th>
                                        <td>{money(planned)}</td>
                                        <td>
                                            {entry == null
                                                ? planned
                                                    ? 'Unconfirmed'
                                                    : 'None due'
                                                : entry
                                                  ? money(entry)
                                                  : 'Skipped'}
                                        </td>
                                        <td>{money(Math.max(0, planned - (entry ?? 0)))}</td>
                                        {!data.ledger.demo && (
                                            <td>
                                                <button
                                                    className="text-button"
                                                    aria-label={'Record an update for ' + r.name}
                                                    onClick={() => open({ type: 'record', card })}
                                                >
                                                    Record
                                                </button>
                                            </td>
                                        )}
                                    </tr>
                                );
                            })}
                        </tbody>
                    </table>
                </div>
            )}
            <Timeline plan={data.plan} cards={state.cards} />
            <Schedule plan={data.plan} cards={state.cards} />
        </section>
    );
}

function Summary({ ui }: { ui: Controls }) {
    const { data, open } = ui;
    const { state } = data.ledger;
    const p = state.profile;
    if (!p)
        return (
            <div className="start">
                <div>
                    <h2>Start with this month</h2>
                    <p>Add your balance, payday and bills to see what you can afford. You can save ideas any time.</p>
                </div>
                <button className="primary" onClick={() => open({ type: 'money' })}>
                    Set up finances
                    <Icon name="next" />
                </button>
            </div>
        );
    const upcoming = p.bills.toSorted((a, b) => a.date.localeCompare(b.date))[0];
    return (
        <>
            <div className="balance-bar">
                <div>
                    <small>Personal budget left</small>
                    <strong>{money(data.available)}</strong>
                </div>
                <div>
                    <small>Cash low · {date(data.plan.low_date)}</small>
                    <strong>{money(data.plan.low)}</strong>
                </div>
                <div>
                    <small>Next payday</small>
                    <strong>{date(p.next_pay, true)}</strong>
                </div>
                <div>
                    <small>{upcoming ? 'Next bill · ' + date(upcoming.date) : 'Monthly cushion'}</small>
                    <strong>{money(upcoming?.amount ?? p.cushion)}</strong>
                </div>
                <button className="secondary" onClick={() => open({ type: 'purchase' })}>
                    <Icon name="wallet" />
                    Check a purchase
                </button>
            </div>
            <Warning forecast={data.plan} />
            {(data.plan.missing || data.plan.blocked || data.plan.warning) && (
                <div className="actions">
                    <button className="text-button" onClick={() => open({ type: 'money', facts: true })}>
                        Update figures
                    </button>
                    {!data.plan.missing && (
                        <button className="text-button" onClick={() => void ui.preview({ kind: 'replan' })}>
                            Try a new schedule
                        </button>
                    )}
                </div>
            )}
        </>
    );
}

export function Board({ ui, view, setView }: { ui: Controls; view: number; setView: (index: number) => void }) {
    const start = (icon: SymbolName, label: string, action: () => void, primary = false) => (
        <button className={primary ? 'primary' : 'secondary'} onClick={action}>
            <Icon name={icon} />
            {label}
        </button>
    );
    return (
        <section>
            <div className="heading">
                <div>
                    <h1>Our goals</h1>
                    <p className="household-names">
                        <bdi>{ui.data.names.a}</bdi> &amp; <bdi>{ui.data.names.b}</bdi>
                    </p>
                </div>
                <div className="actions">
                    {start(
                        'plane',
                        'Plan a holiday',
                        () => ui.open({ type: 'goal', rule: newRule(), trip: true }),
                        ui.data.ledger.demo,
                    )}
                    {!ui.data.ledger.demo && start('plus', 'Add idea', () => ui.open({ type: 'idea' }), true)}
                </div>
            </div>
            <Summary ui={ui} />
            <div className="switcher" role="group" aria-label="View">
                {views.map(([label, icon], i) => (
                    <button key={i} aria-pressed={i === view} onClick={() => setView(i)}>
                        <Icon name={icon} size={16} />
                        {label}
                    </button>
                ))}
            </div>
            {view === 0 ? (
                <Kanban ui={ui} />
            ) : view === 1 ? (
                <>
                    <Order key={ui.data.ledger.revision} ui={ui} />
                    <Order
                        ideas
                        key={ui.data.ledger.state.cards
                            .filter((c) => c.rule.status === 'idea')
                            .map((c) => c.rule.id)
                            .join('-')}
                        ui={ui}
                    />
                </>
            ) : (
                <Paydays ui={ui} />
            )}
        </section>
    );
}
