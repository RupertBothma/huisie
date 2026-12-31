import { useState } from 'react';
import { Icon } from './common';
import { date, money, period, type Card, type Forecast, type Outcome } from './model';

export function finish(goal: Outcome | undefined, card: Card, year = true) {
    if (!goal) return '—';
    if (!card.rule.target) return 'Ongoing';
    if (card.actual >= card.rule.target) return 'Funded';
    return goal.funded ? date(goal.funded, year) : 'Beyond forecast';
}

export function movement(a: Outcome | undefined, b: Outcome | undefined) {
    if (!a) return 'New';
    if (!b) return 'Paused';
    if (!a.funded || !b.funded) return a.funded === b.funded ? '' : b.funded ? 'Now in reach' : 'Beyond forecast';
    if (a.funded === b.funded) return 'Same date';
    const month = (value: string) => Number(value.slice(0, 4)) * 12 + Number(value.slice(5, 7));
    const delta = month(b.funded) - month(a.funded);
    if (!delta) return 'Same month';
    return Math.abs(delta) + (Math.abs(delta) === 1 ? ' month ' : ' months ') + (delta > 0 ? 'later' : 'earlier');
}

export function timelineImpact(cards: Card[], before: Forecast, after: Forecast) {
    const moved = cards.flatMap(({ rule }) => {
        const a = before.goals.find((g) => g.id === rule.id);
        const b = after.goals.find((g) => g.id === rule.id);
        if (!rule.target || !a?.funded || !b || a.funded === b.funded) return [];
        return [{ name: rule.name, later: !b.funded || b.funded > a.funded, change: movement(a, b) }];
    });
    const delays = moved.filter((m) => m.later);
    const focus = delays.length ? delays : moved;
    if (!focus.length) return null;
    if (focus.length === 1) return focus[0].name + ' · ' + focus[0].change;
    return focus.length + (delays.length ? ' goals finish later' : ' goals finish earlier');
}

function Allocation({ label, before, after }: { label: string; before?: number; after: number }) {
    const change = after - (before ?? after);
    return (
        <tr>
            <th scope="row">{label}</th>
            {before !== undefined && <td>{money(before)}</td>}
            <td>
                <b>{money(after)}</b>
            </td>
            {before !== undefined && <td>{change === 0 ? '—' : (change > 0 ? '+' : '') + money(change)}</td>}
        </tr>
    );
}

export function Timeline({
    plan,
    cards,
    before,
    focus,
    labels = ['Current', 'Proposed'],
}: {
    plan: Forecast;
    cards: Card[];
    before?: Forecast;
    focus?: number;
    labels?: [string, string];
}) {
    const [selected, select] = useState(0);
    const pay = plan.schedule[selected];
    if (plan.missing || !pay) return null;
    const start = Math.floor(selected / 12) * 12;
    const months = plan.schedule.slice(start, start + 12);
    const previous = before?.schedule[selected];
    const goals = cards
        .map((card) => ({
            card,
            a: before?.goals.find((g) => g.id === card.rule.id),
            b: plan.goals.find((g) => g.id === card.rule.id),
        }))
        .filter(
            ({ card, a, b }) =>
                (a || b) &&
                (focus === card.rule.id ||
                    !card.rule.target ||
                    card.actual < card.rule.target ||
                    (before && a?.funded !== b?.funded)),
        )
        .sort((x, y) => {
            const priority = ({ card, a, b }: typeof x) => {
                if (card.rule.id === focus) return 0;
                if (before && a?.funded !== b?.funded) return 1;
                return card.rule.target ? 2 : 3;
            };
            return priority(x) - priority(y);
        });
    if (!goals.length) return null;
    const first = period(months[0].date);
    const last = period(months[months.length - 1].date);
    const range =
        first.slice(-4) === last.slice(-4)
            ? first.slice(-4)
            : first.slice(0, 3) + ' ' + first.slice(-4) + ' – ' + last.slice(0, 3) + ' ' + last.slice(-4);
    return (
        <section className="timeline" aria-label="Savings timeline">
            <div className="time-heading">
                <h3>Savings timeline</h3>
                <div>
                    <button
                        className="icon-button"
                        aria-label="Previous 12 paydays"
                        disabled={start === 0}
                        onClick={() => select(selected - 12)}
                    >
                        <Icon name="back" />
                    </button>
                    <b>{range}</b>
                    <button
                        className="icon-button"
                        aria-label="Next 12 paydays"
                        disabled={start + 12 >= plan.schedule.length}
                        onClick={() => select(Math.min(selected + 12, plan.schedule.length - 1))}
                    >
                        <Icon name="next" />
                    </button>
                </div>
            </div>
            {previous && (
                <div className="time-key">
                    <span>
                        <i className="original" />
                        {labels[0]}
                    </span>
                    <span>
                        <i className="proposal" />
                        {labels[1]}
                    </span>
                    <span>
                        <i className="later" />
                        Extra time
                    </span>
                </div>
            )}
            <p className="hint">Bars mark contributions. Pick a month for amounts.</p>
            <div className="time-axis" role="group" aria-label="Choose a payday to see its budget">
                {months.map((p, i) => {
                    const month = period(p.date).slice(0, 3);
                    return (
                        <button
                            key={p.date}
                            type="button"
                            aria-pressed={p.date === pay.date}
                            aria-label={date(p.date, true)}
                            title={date(p.date, true)}
                            onClick={() => select(start + i)}
                        >
                            {month[0]}
                            <span>{month.slice(1)}</span>
                        </button>
                    );
                })}
            </div>
            <div className="time-rows">
                {goals.map(({ card, a, b }) => {
                    const { id, name, target } = card.rule;
                    const delayed = target && a?.funded && b && (!b.funded || b.funded > a.funded);
                    const year =
                        range !== b?.funded?.slice(0, 4) || (a?.funded != null && range !== a.funded.slice(0, 4));
                    return (
                        <div key={id} className="time-goal">
                            <div>
                                <strong>
                                    {name} {previous && !a && <small className="tag preview">New</small>}
                                </strong>
                                <span className={delayed ? 'negative' : undefined}>
                                    {b?.funded &&
                                        target &&
                                        card.actual < target &&
                                        (!a?.funded || a.funded === b.funded) &&
                                        'Ready '}
                                    {target && a?.funded && b && a.funded !== b.funded && date(a.funded, year) + ' → '}
                                    {b ? finish(b, card, year) : 'Paused'}
                                </span>
                            </div>
                            <div className="time-bars" aria-hidden="true">
                                {months.map((p, i) => (
                                    <span key={p.date} className={pay.date === p.date ? 'selected' : undefined}>
                                        {before && (
                                            <i
                                                className={
                                                    before.schedule[start + i]?.amounts[id] > 0 ? 'original' : undefined
                                                }
                                            />
                                        )}
                                        <i
                                            className={
                                                p.amounts[id] > 0
                                                    ? target && a?.funded && p.date > a.funded
                                                        ? 'later'
                                                        : 'proposal'
                                                    : undefined
                                            }
                                        />
                                    </span>
                                ))}
                            </div>
                            {target && a && b && a.funded !== b.funded && (
                                <small className={delayed ? 'negative' : undefined}>{movement(a, b)}</small>
                            )}
                        </div>
                    );
                })}
            </div>
            <div className="time-heading">
                <h3>Payday budget</h3>
                <div>
                    <button
                        className="icon-button"
                        aria-label="Previous payday"
                        disabled={selected === 0}
                        onClick={() => select(selected - 1)}
                    >
                        <Icon name="back" />
                    </button>
                    <b aria-live="polite">{date(pay.date, true)}</b>
                    <button
                        className="icon-button"
                        aria-label="Next payday"
                        disabled={selected === plan.schedule.length - 1}
                        onClick={() => select(selected + 1)}
                    >
                        <Icon name="next" />
                    </button>
                </div>
            </div>
            <div className="time-budget">
                <p>
                    <b>{money(pay.capacity)}</b> after bills and regular spending
                </p>
                <div className="allocation">
                    <table aria-label={'Funding on ' + date(pay.date, true)}>
                        <thead>
                            <tr>
                                <th scope="col">Goal</th>
                                {previous && <th scope="col">{labels[0]}</th>}
                                <th scope="col">{previous ? labels[1] : 'Planned'}</th>
                                {previous && <th scope="col">Change</th>}
                            </tr>
                        </thead>
                        <tbody>
                            {goals.map(({ card: { rule } }) => (
                                <Allocation
                                    key={rule.id}
                                    label={rule.name}
                                    before={previous && (previous.amounts[rule.id] ?? 0)}
                                    after={pay.amounts[rule.id] ?? 0}
                                />
                            ))}
                        </tbody>
                        <tfoot className={pay.free < pay.cushion ? 'negative' : undefined}>
                            <Allocation label="Left over" before={previous?.free} after={pay.free} />
                        </tfoot>
                    </table>
                </div>
                {previous && previous.cushion !== pay.cushion && (
                    <small className={pay.cushion < previous.cushion ? 'negative' : undefined}>
                        Cushion · {money(previous.cushion)} → {money(pay.cushion)}
                    </small>
                )}
                {pay.free < pay.cushion ? (
                    <small className="negative">
                        {money(pay.cushion - pay.free)} short of the {money(pay.cushion)} cushion.
                    </small>
                ) : (
                    <small>
                        {pay.cushion > 0 ? money(pay.cushion) + ' kept as a cushion.' : 'No cushion set.'}
                        {pay.free > pay.cushion && ' ' + money(pay.free - pay.cushion) + ' above it.'}
                    </small>
                )}
            </div>
        </section>
    );
}
