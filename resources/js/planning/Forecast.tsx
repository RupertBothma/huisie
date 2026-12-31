import { useState } from 'react';
import { CheckDates, Fields, Icon, PayDetails, Warning } from './common';
import {
    active,
    date,
    editPanel,
    editTitle,
    money,
    timestamp,
    type Card,
    type Comparison,
    type Controls,
    type Forecast,
    type Panel,
    type Review,
    type Target,
} from './model';

import { Timeline, finish, movement, timelineImpact } from './Timeline';

export function Schedule({ plan, cards }: { plan: Forecast; cards: Card[] }) {
    const [expanded, setExpanded] = useState(false);
    const goals = active(cards).filter((c) => !c.rule.target || c.actual < c.rule.target);
    if (!plan.schedule.length) return null;
    return (
        <section className="schedule">
            <h3>Payday breakdown</h3>
            <p className="hint">
                Forecast after bills and regular spending. Free includes the monthly cushion. Amounts are per payday.
            </p>
            <div className="scroll-table" role="region" aria-label="Payday forecast" tabIndex={0}>
                <table>
                    <thead>
                        <tr>
                            <th scope="col">Payday</th>
                            <th scope="col">Available</th>
                            {goals.map(({ rule }) => (
                                <th key={rule.id} scope="col">
                                    {rule.name}
                                </th>
                            ))}
                            <th scope="col">Free</th>
                            <th scope="col">Cushion</th>
                        </tr>
                    </thead>
                    <tbody>
                        {plan.schedule.slice(0, expanded ? undefined : 12).map((row) => (
                            <tr key={row.date}>
                                <th scope="row">{date(row.date, true)}</th>
                                <td>{money(row.capacity)}</td>
                                {goals.map(({ rule }) => (
                                    <td key={rule.id}>{money(row.amounts[rule.id])}</td>
                                ))}
                                <td className={row.free < row.cushion ? 'negative' : ''}>{money(row.free)}</td>
                                <td>{money(row.cushion)}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
            </div>
            {plan.schedule.length > 12 && (
                <button className="text-button" onClick={() => setExpanded(!expanded)}>
                    {expanded ? 'Show first year' : 'Show all ' + plan.schedule.length + ' paydays'}
                </button>
            )}
        </section>
    );
}

function Differences({ result }: { result: Comparison }) {
    const { before, after, cards } = result;
    return (
        <section>
            <h3>What changes</h3>
            <p>
                Lowest projected cash · {money(before.low)} → {money(after.low)}{' '}
                {after.low != null && 'on ' + date(after.low_date, true)}
            </p>
            {cards.map((card) => {
                const { rule } = card;
                const a = before.goals.find((g) => g.id === rule.id);
                const b = after.goals.find((g) => g.id === rule.id);
                if (!a && !b) return null;
                return (
                    <div key={rule.id} className="difference">
                        <div className="row">
                            <strong>{rule.name}</strong>
                            <span>{movement(a, b)}</span>
                        </div>
                        <small>
                            {money(card.actual)} confirmed{rule.target && ' of ' + money(rule.target)}
                            {rule.deadline && ' · ' + (rule.fixed ? 'Due ' : 'Aim for ') + date(rule.deadline, true)}
                            {rule.minimum > 0 && ' · ' + money(rule.minimum) + ' protected'}
                        </small>
                        <div className="delta">
                            <span>Next pay</span>
                            <span>{money(a?.next ?? 0)}</span>→<b>{money(b?.next ?? 0)}</b>
                        </div>
                        {rule.target && (
                            <div className="delta">
                                <span>Finish</span>
                                <span>{finish(a, card)}</span>→<b>{finish(b, card)}</b>
                            </div>
                        )}
                        {b && b.deposit_gap > 0 && (
                            <p className="negative">
                                {money(b.deposit_gap)} short on {date(rule.deposit_by, true)} for the deposit.
                            </p>
                        )}
                        {b && b.due_gap > 0 && (
                            <p className="negative">
                                {money(b.due_gap)} short by {date(rule.deadline, true)}.
                            </p>
                        )}
                    </div>
                );
            })}
        </section>
    );
}

export function Trial({
    ui,
    panel,
    replaces,
}: {
    ui: Controls;
    panel: Extract<Panel, { type: 'trial' }>;
    replaces?: Target;
}) {
    const { edit, result, revision, earlier } = panel;
    const saved = ui.data.options.find((option) => option.edit === edit);
    const viewing = ui.data.reviews.some((r) => r.id === replaces?.id && r.edit === edit && !r.stale);
    const {
        after,
        allowed,
        cards,
        unchanged_trip: unchanged,
        suggested_price: price,
        suggested_cushion: cushion,
    } = result;
    const { profile } = ui.data.ledger.state;
    const update = editPanel(edit);
    const tighter = after.schedule.filter((row) => row.cushion < (profile?.cushion ?? 0));
    const goal = edit.kind === 'holiday' || edit.kind === 'fund' ? edit.rule : null;
    const [label, setLabel] = useState(
        goal
            ? [
                  goal.target ? money(goal.target) : money(goal.monthly) + ' monthly',
                  goal.deadline && 'by ' + date(goal.deadline, true),
                  goal.travel_start && 'leave ' + date(goal.travel_start),
              ]
                  .filter(Boolean)
                  .join(' · ')
            : '',
    );
    const fact = edit.kind === 'setup' || edit.kind === 'release';
    const showTimeline = !after.missing && (goal || edit.kind === 'order' || edit.kind === 'replan');
    const [compareQuote, setCompareQuote] = useState(false);
    const old = earlier?.cards.find((card) => card.rule.id === goal?.id)?.rule;
    const quote = compareQuote && old && earlier;
    const baseline = quote ? quote.after : result.before;
    const impact = showTimeline && timelineImpact(cards, baseline, after);
    return (
        <Fields busy={ui.busy}>
            <div>
                <span className="tag preview">{saved ? 'Saved by ' + saved.author : 'Preview'}</span>
                <h3 className="lead">
                    {fact
                        ? editTitle(edit)
                        : after.missing
                          ? 'Need one more detail'
                          : allowed
                            ? impact || (after.warning ? 'Fits if a goal can wait' : 'Fits with these changes')
                            : 'Doesn’t fit the plan'}
                </h3>
                <p>Your agreed plan is unchanged.</p>
            </div>
            <Warning forecast={after} />
            {showTimeline && (
                <>
                    {goal?.target && (
                        <p>
                            <strong>{money(goal.target)}</strong> for {goal.name}
                            {goal.deadline && ' by ' + date(goal.deadline, true)}
                            {goal.deposit && (
                                <small>
                                    Includes {money(goal.deposit)} by {date(goal.deposit_by, true)}
                                </small>
                            )}
                        </p>
                    )}
                    {old && earlier && !earlier.after.missing && (
                        <div>
                            <small>Compare with</small>
                            <div className="switcher" role="group" aria-label="Compare with">
                                <button aria-pressed={!quote} onClick={() => setCompareQuote(false)}>
                                    Agreed plan
                                </button>
                                <button aria-pressed={!!quote} onClick={() => setCompareQuote(true)}>
                                    Earlier {money(old.target)} quote
                                </button>
                            </div>
                            {quote &&
                                (!quote.allowed ||
                                    old.deadline !== goal?.deadline ||
                                    old.travel_start !== goal?.travel_start ||
                                    old.travel_end !== goal?.travel_end) && (
                                    <small>
                                        Earlier quote due {date(old.deadline, true)}
                                        {old.travel_start &&
                                            ' · travel ' +
                                                date(old.travel_start, true) +
                                                ' – ' +
                                                date(old.travel_end, true)}
                                        {!quote.allowed && ' · didn’t fit the plan'}
                                    </small>
                                )}
                        </div>
                    )}
                    <Timeline
                        plan={after}
                        cards={cards}
                        before={baseline}
                        focus={goal?.id}
                        labels={
                            quote
                                ? old.target !== goal?.target
                                    ? [money(old.target), money(goal?.target)]
                                    : ['Earlier', 'New']
                                : undefined
                        }
                    />
                    <p className="hint">
                        Lowest projected cash · {money(baseline.low)} → {money(after.low)}
                        {after.low != null && ' on ' + date(after.low_date, true)}
                    </p>
                </>
            )}
            {edit.kind === 'setup' && (
                <dl className="details">
                    <div>
                        <dt>Balance</dt>
                        <dd>{money(edit.profile.balance)}</dd>
                    </div>
                    <div>
                        <dt>Keep in cash</dt>
                        <dd>{money(edit.profile.floor)}</dd>
                    </div>
                    <div>
                        <dt>Monthly cushion</dt>
                        <dd>{money(edit.profile.cushion)}</dd>
                    </div>
                    <div>
                        <dt>Payday check-in</dt>
                        <dd>{edit.profile.check_time ? edit.profile.check_time + ' Amsterdam' : 'Off'}</dd>
                    </div>
                    <div>
                        <dt>Personal limit</dt>
                        <dd>{money(edit.profile.limit)}</dd>
                    </div>
                    <div>
                        <dt>Already spent</dt>
                        <dd>{money(edit.profile.spent)}</dd>
                    </div>
                    <PayDetails profile={edit.profile} />
                    <div>
                        <dt>Regular spending</dt>
                        <dd>{money(edit.profile.essentials)}</dd>
                    </div>
                    {edit.profile.bills.map((bill, i) => (
                        <div key={i}>
                            <dt>
                                {bill.name} · {date(bill.date)} · {bill.repeat}
                            </dt>
                            <dd>{money(bill.amount)}</dd>
                        </div>
                    ))}
                </dl>
            )}
            {(edit.kind === 'hold' || edit.kind === 'release') && (
                <p>
                    Available this month · {money(ui.data.available)} →{' '}
                    {money(
                        ui.data.available == null
                            ? null
                            : ui.data.available + (edit.kind === 'hold' ? -edit.amount : edit.amount),
                    )}
                </p>
            )}
            {edit.kind === 'holiday' && (
                <section>
                    {!showTimeline && (
                        <h3>
                            {money(edit.rule.target)} by {date(edit.rule.deadline, true)}
                        </h3>
                    )}
                    {!showTimeline && edit.rule.deposit && (
                        <p>
                            Includes {money(edit.rule.deposit)} due {date(edit.rule.deposit_by, true)}.
                        </p>
                    )}
                    {unchanged && !after.missing && (
                        <p>
                            With no cushion and other contributions unchanged,{' '}
                            {unchanged.deposit_gap > 0
                                ? money(unchanged.deposit_gap) + ' short for the deposit and '
                                : ''}
                            {unchanged.due_gap > 0
                                ? money(unchanged.due_gap) + ' short at the final payment'
                                : 'the full price is covered by the final payment date'}
                            .
                        </p>
                    )}
                    {tighter.length ? (
                        <p>
                            Keep {money(tighter[0].cushion)} free on {tighter.length}{' '}
                            {tighter.length === 1 ? 'payday' : 'paydays'}, last on {date(tighter.at(-1)?.date, true)}.
                            Protect {money(profile?.cushion)} on the other paydays.
                        </p>
                    ) : profile ? (
                        <p>
                            Monthly cushion · {money(profile?.cushion)} →{' '}
                            {money(Math.max(edit.cushion ?? 0, profile.cushion))}
                        </p>
                    ) : null}
                    {price != null && (
                        <button
                            className="secondary"
                            onClick={() => void ui.preview({ ...edit, rule: { ...edit.rule, target: price } })}
                        >
                            Try {money(price)} with the same cushion
                        </button>
                    )}
                    {cushion != null && (
                        <button className="secondary" onClick={() => void ui.preview({ ...edit, cushion })}>
                            Try {money(cushion)} on tighter paydays
                        </button>
                    )}
                    {edit.rule.travel_start && edit.rule.travel_end ? (
                        <>
                            <p>
                                Travel · {date(edit.rule.travel_start, true)} – {date(edit.rule.travel_end, true)}
                            </p>
                            <CheckDates start={edit.rule.travel_start} end={edit.rule.travel_end} ui={ui} />
                        </>
                    ) : (
                        <p className="hint">Add travel dates to check the family calendar separately.</p>
                    )}
                </section>
            )}
            {showTimeline ? (
                <details>
                    <summary>Compare with the agreed plan and see all paydays</summary>
                    <Differences result={result} />
                    <Schedule plan={after} cards={cards} />
                </details>
            ) : (
                <>
                    <Differences result={result} />
                    <Schedule plan={after} cards={cards} />
                </>
            )}
            {update && (
                <button className="secondary" onClick={() => ui.open(update)}>
                    Change the figures
                </button>
            )}
            {goal && !saved && !ui.data.ledger.demo && (
                <section>
                    <label>
                        Option name
                        <input value={label} maxLength={80} onChange={(e) => setLabel(e.target.value)} />
                    </label>
                    <button
                        className="secondary"
                        disabled={!label.trim()}
                        onClick={() =>
                            void ui.save(
                                { action: 'save', entry: { kind: 'option', label: label.trim(), edit } },
                                revision,
                            )
                        }
                    >
                        Save option
                    </button>
                    <p className="hint">Save this version to the card for both of you to compare later.</p>
                </section>
            )}
            {ui.data.ledger.demo ? (
                <button className="primary" onClick={ui.close}>
                    Close preview
                </button>
            ) : viewing ? (
                <button className="primary" onClick={ui.back}>
                    Back to review
                </button>
            ) : (
                <div className="foot">
                    <button
                        className="text-button"
                        onClick={() => {
                            panel.discard?.();
                            ui.close();
                        }}
                    >
                        {saved ? 'Close' : 'Discard'}
                    </button>
                    <button
                        className="primary"
                        disabled={!allowed}
                        onClick={() => void ui.save({ action: 'submit', edit, replaces }, revision)}
                    >
                        {replaces ? 'Replace for review' : 'Send for review'}
                        <Icon name="send" />
                    </button>
                </div>
            )}
        </Fields>
    );
}

export function ReviewPanel({ ui, review: r }: { ui: Controls; review: Review }) {
    const { checked_by, checked_at } = ui.data.ledger;
    const partner = ui.data.names[ui.data.slot === 'a' ? 'b' : 'a'];
    const target = { id: r.id, version: r.version };
    const update = editPanel(r.edit);
    return (
        <Fields busy={ui.busy}>
            <div>
                <b>
                    {r.votes} of 2 approvals · Version {r.version}
                </b>
                <p>
                    {r.voted
                        ? `You approved. Waiting for ${partner}.`
                        : r.votes
                          ? `${partner} approved.`
                          : 'Both partners need to approve.'}
                </p>
                <small>Expires {timestamp(r.expires)} · Amsterdam</small>
                {checked_at && (
                    <small>
                        Figures checked by {checked_by} · {timestamp(checked_at)}
                    </small>
                )}
            </div>
            {(r.stale || !r.allowed) && (
                <p className="notice">
                    The figures need a fresh review. Check the latest comparison before continuing.
                </p>
            )}
            <p className="summary">{r.message}</p>
            <button className="secondary" onClick={() => void ui.preview(r.edit)}>
                See full comparison
            </button>
            {update && (
                <button className="secondary" onClick={() => ui.open(update)}>
                    Suggest a change
                </button>
            )}
            <p className="hint">
                A new version will clear both approvals. Agreeing never moves money, makes a booking or adds a calendar
                event.
            </p>
            <div className="foot">
                <button
                    className="text-button"
                    onClick={() =>
                        ui.open({
                            type: 'confirm',
                            title: 'Decline this version',
                            detail: 'Close this review for both of you and keep your agreed plan?',
                            action: { action: 'vote', target, approve: false },
                        })
                    }
                >
                    Decline
                </button>
                <button
                    className="primary"
                    disabled={r.voted || r.stale || !r.allowed}
                    onClick={() => void ui.save({ action: 'vote', target, approve: true })}
                >
                    {r.voted ? 'Approved' : 'Approve this plan'}
                    <Icon name="check" />
                </button>
            </div>
        </Fields>
    );
}

export function Decisions({ ui }: { ui: Controls }) {
    const { reviews, history } = ui.data;
    return (
        <section className="decisions">
            <div className="heading">
                <h1>Decisions</h1>
            </div>
            <h2>For review</h2>
            {!reviews.length && <p>Nothing waiting for approval. Shared changes will appear here.</p>}
            {reviews.map((r) => (
                <button className="review-row" key={r.id} onClick={() => ui.open({ type: 'review', review: r })}>
                    <span>
                        <strong>{r.title}</strong>
                        <small>
                            Version {r.version} · Expires {timestamp(r.expires)}
                        </small>
                    </span>
                    <span>
                        {r.stale
                            ? 'Needs review'
                            : r.voted
                              ? 'Waiting for partner'
                              : r.votes
                                ? 'Your turn'
                                : 'Awaiting both'}{' '}
                        · {r.votes}/2
                    </span>
                    <Icon name="next" />
                </button>
            ))}
            <h2>Recent agreements</h2>
            {!history.length && <p>Both partners’ approvals are needed to change the plan.</p>}
            {history.map((item, i) => (
                <details key={i}>
                    <summary>
                        {timestamp(item.date)} · {item.title}
                    </summary>
                    <p className="summary">{item.text}</p>
                </details>
            ))}
        </section>
    );
}
