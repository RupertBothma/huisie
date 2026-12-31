import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import '../resources/css/plan.css';
import './tour.css';
import { Icon, Sheet, Wordmark } from '../resources/js/planning/common';
import { Timeline } from '../resources/js/planning/Timeline';
import { Kanban } from '../resources/js/planning/Board';
import { date, money, type Forecast, type Household, type Purchase, type Rule } from '../resources/js/planning/model';
import figures from './generated/forecast.json?raw';
import first from './generated/quote-1.png';
import second from './generated/quote-2.png';
import answer from './generated/quote-1.txt?raw';
import followUp from './generated/quote-2.txt?raw';

type Trip = { rule: Rule; plan: Forecast; allowed: boolean; ceiling: number | null };
const {
    state,
    base,
    trips,
    checks,
    orders,
    recovery,
}: {
    state: Household['ledger']['state'];
    base: Forecast;
    trips: Trip[];
    checks: Purchase[];
    orders: Forecast[];
    recovery: { before: Forecast; after: Forecast };
} = JSON.parse(figures);

const repo = 'https://github.com/RupertBothma/huisie';
const live = import.meta.env.VITE_HUISIE_LIVE_CHAT as string | undefined;
if (live && !/^https:\/\/huisie-demo-[a-z0-9-]+\.sprites\.app\/?$/.test(live)) {
    throw new Error('Use the dedicated Huisie demo Sprite URL.');
}
const films = [
    ['watch', 'huisie', 'After dinner', 'Our Hack-mas film'],
    ['telegram', 'telegram', 'The follow-up', 'Telegram and Porto'],
    ['purchase', 'purchase', 'The headphones', 'Budget vs. cash'],
    ['priorities', 'priorities', 'When costs rise', 'Priorities and approvals'],
];
const pages = [
    ['chat', 'Telegram'],
    ['board', 'Board'],
    ['porto', 'Trip'],
    ['money', 'Money'],
    ['goals', 'Goals'],
    ['review', 'Review'],
];
const routes = [...pages, ...films];
function current() {
    return routes.find(([id]) => id === location.hash.slice(1))?.[0] ?? 'chat';
}

function Next({ to, children }: { to: string; children: string }) {
    return (
        <a className="next-link" href={'#' + to}>
            {children}
            <Icon name="next" />
        </a>
    );
}
function Choice({
    label,
    items,
    index,
    select,
}: {
    label: string;
    items: string[];
    index: number;
    select: (i: number) => void;
}) {
    return (
        <div className="picker" role="group" aria-label={label}>
            {items.map((item, i) => (
                <button key={item} aria-pressed={i === index} onClick={() => select(i)}>
                    {item}
                </button>
            ))}
        </div>
    );
}
function Face({ mo = false }: { mo?: boolean }) {
    return <span aria-hidden="true" className={'face' + (mo ? ' mo' : '')} />;
}
function Chat({ revised, setRevised }: { revised: boolean; setRevised: (v: boolean) => void }) {
    const [zoom, setZoom] = useState(false);
    const chart = revised ? second : first;
    const caption = revised ? followUp : answer;
    const alt = revised
        ? '€375 for Porto, €75 for the car. Car now due in July.'
        : '€300 for Porto, €150 for the car. Car still due in June.';
    return (
        <section className="spread opening">
            <div className="copy">
                <div className="kicker">
                    <Icon name="send" />
                    Telegram replay
                </div>
                <h1>
                    Porto in May.
                    <br />
                    <em>Car in June?</em>
                </h1>
                <p className="lede">
                    Pip and Mo keep putting off the same conversation. Huisie checks their shared calendar and shows how
                    a week away would affect their savings.
                </p>
                <div className="story" aria-live="polite">
                    {revised ? (
                        <>
                            <h2>Same trip, €300 more.</h2>
                            <p>
                                Mo only changed the price. Huisie kept the dates and deposit. An extra €75 per payday
                                comes out of the car fund.
                            </p>
                            <Next to="porto">Explore the timeline</Next>
                            <button className="text-button" onClick={() => setRevised(false)}>
                                <Icon name="back" />
                                Back to €1,200
                            </button>
                        </>
                    ) : (
                        <>
                            <h2>Now it costs €1,500.</h2>
                            <p>Try Mo’s follow-up without repeating the dates or the destination.</p>
                            <button className="primary" onClick={() => setRevised(true)}>
                                Ask about €1,500 <Icon name="send" />
                            </button>
                        </>
                    )}
                </div>
                <a className="watch-link" href="#watch">
                    <span aria-hidden="true">▶</span> Watch the 57-second film
                </a>
                <a className="watch-link idea-link" href="#board">
                    <Icon name="goals" /> See Porto on the board
                </a>
            </div>
            <div className="chat-window">
                <div className="chat-title">
                    <Face />
                    <Face mo />
                    <div>
                        <strong>Pip &amp; Mo</strong>
                        <small>3 members including Huisie</small>
                    </div>
                    <span>Telegram</span>
                </div>
                <div className="messages">
                    <div className="question">
                        <b>{revised ? 'Mo' : 'Pip'}</b>
                        {revised ? 'What if the trip costs €1,500 instead?' : 'Can we go to Porto?'}
                    </div>
                    <div className="bubble">
                        <b>Huisie</b>
                        <button
                            className="chart-btn"
                            aria-label="Enlarge the Telegram chart"
                            onClick={() => setZoom(true)}
                        >
                            <img src={chart} alt={alt} />
                        </button>
                        <div className="chat-caption">{caption.replace('Demo · fictional finances\n\n', '')}</div>
                    </div>
                    {revised ? (
                        <a href="#porto" className="inline-action">
                            Explore timeline <Icon name="next" size={16} />
                        </a>
                    ) : (
                        <button className="inline-action" onClick={() => setRevised(true)}>
                            What if the trip costs €1,500 instead? <Icon name="send" size={16} />
                        </button>
                    )}
                </div>
            </div>
            {zoom && (
                <Sheet title="Telegram forecast" close={() => setZoom(false)}>
                    <img src={chart} alt={alt} />
                    <p>Current means the plan without Porto. The timeline also compares both trip prices directly.</p>
                </Sheet>
            )}
        </section>
    );
}

function Holiday() {
    const [price, setPrice] = useState(1);
    const [week, setWeek] = useState(0);
    const trip = trips[week * 4 + price];
    const { rule, plan } = trip;
    const earlier = price ? trips[week * 4].plan : base;
    const car = plan.goals.find((g) => g.id === 2);
    const payment = plan.schedule[0].amounts[5];
    return (
        <section className="spread">
            <div className="copy">
                <div className="kicker">
                    <Icon name="plane" />
                    Porto · 7 nights
                </div>
                <h1>
                    What changes
                    <br />
                    <em>on payday?</em>
                </h1>
                <h3>Trip total</h3>
                <Choice
                    label="Trip total"
                    items={trips.slice(0, 4).map((t) => money(t.rule.target))}
                    index={price}
                    select={setPrice}
                />
                <h3>Travel dates in 2027</h3>
                <Choice
                    label="Travel week"
                    items={['8–15 May', '15–22 May', '8–15 Jul']}
                    index={week}
                    select={setWeek}
                />
                <p className="detail">
                    <Icon name="calendar" />
                    {week === 0
                        ? 'Busy on 9 May. Try the following week.'
                        : week === 1
                          ? 'The sample calendar is clear. Recheck the quote.'
                          : 'Extra paydays if final payment moves to June. Check availability.'}
                </p>
                <p>
                    {money(rule.deposit)} by {date(rule.deposit_by)}, included in the total due by {date(rule.deadline)}
                    .
                </p>
                <div className={'verdict' + (trip.allowed ? '' : ' caution')} aria-live="polite">
                    <small>{trip.allowed ? 'Next payday · 25 Jan' : 'Over budget'}</small>
                    <h2>
                        {trip.allowed
                            ? money(payment) + ' for Porto'
                            : money(plan.goals.find((g) => g.id === 5)?.due_gap) + ' short by ' + date(rule.deadline)}
                    </h2>
                    <p>
                        {trip.allowed
                            ? 'The car is ready on ' + date(car?.funded) + '. The €100 cushion holds.'
                            : 'Try a lower quote or a later deadline. €1,200 keeps the car in June.'}
                    </p>
                </div>
                <Next to="money">Check a smaller purchase</Next>
            </div>
            <div className="paper">
                <Timeline
                    cards={state.cards}
                    plan={plan}
                    before={earlier}
                    focus={5}
                    labels={[price ? '€1,200' : 'No trip', money(rule.target)]}
                />
            </div>
        </section>
    );
}

function Budget() {
    const [index, select] = useState(2);
    const check = checks[index];
    const p = state.profile!;
    const pay = p.income + (p.incomes ?? []).reduce((n, i) => n + i.amount, 0);
    const bills = p.bills.reduce((n, b) => n + b.amount, 0);
    const room = (p.limit ?? 0) - p.spent;
    return (
        <section className="spread">
            <div className="copy">
                <div className="kicker">
                    <Icon name="wallet" />
                    Purchase preview
                </div>
                <h1>
                    Can we get
                    <br />
                    <em>the headphones?</em>
                </h1>
                <p className="lede">
                    There’s {money(room)} left in January’s spending budget. But can they still cover every bill before
                    payday?
                </p>
                <h3>Try a price</h3>
                <Choice
                    label="Headphones price"
                    items={checks.map((c) => money(c.amount))}
                    index={index}
                    select={select}
                />
                <div className={'verdict' + (check.fits ? '' : ' caution')} aria-live="polite">
                    <small>{check.fits ? 'Fits the plan' : 'I’d wait'}</small>
                    <h2>
                        {check.headroom === 0
                            ? 'Right at the cash minimum'
                            : money(Math.abs(check.headroom ?? 0)) +
                              ((check.headroom ?? 0) < 0 ? ' below' : ' above') +
                              ' the cash minimum'}
                    </h2>
                    <p>
                        {check.fits
                            ? 'The savings dates hold. Nothing has been logged.'
                            : 'Try ' + money(check.maximum) + ' or less, or check again after payday.'}
                    </p>
                </div>
                <Next to="goals">Reorder savings goals</Next>
            </div>
            <div className="paper sheet-paper">
                <div className="kicker">Fictional household · {date(state.today, true)}</div>
                <h2>Two limits to check</h2>
                {[
                    [room, check.left, 'Monthly budget'],
                    [base.low, check.low, 'Lowest cash before payday'],
                ].map(([initial, left, name]) => (
                    <div key={name} className="balance">
                        <div className="between">
                            <b>{name}</b>
                            <strong>{money(Number(left))}</strong>
                        </div>
                        <div className="meter">
                            <div style={{ width: Math.max(0, (Number(left) / Number(initial)) * 100) + '%' }} />
                            {initial === base.low && <span style={{ left: (p.floor / Number(initial)) * 100 + '%' }} />}
                        </div>
                        <div className="between">
                            <small>{money(Number(initial))} before</small>
                            <small>{initial === base.low ? money(p.floor) + ' minimum' : 'After headphones'}</small>
                        </div>
                    </div>
                ))}
                <hr />
                <h3>Where the money goes each month</h3>
                <dl>
                    {[
                        ['Net pay', pay],
                        ['Bills', -bills],
                        ['Regular spending', -p.essentials],
                        ['Available for goals and cushion', pay - bills - p.essentials],
                    ].map(([key, value]) => (
                        <div key={key} className="between">
                            <dt>{key}</dt>
                            <dd>{money(Number(value))}</dd>
                        </div>
                    ))}
                </dl>
                <details>
                    <summary>See the {p.bills.length} bills</summary>
                    {p.bills.map((b) => (
                        <div key={b.name} className="between">
                            <span>{b.name}</span>
                            <b>{money(b.amount)}</b>
                        </div>
                    ))}
                </details>
            </div>
        </section>
    );
}
function Savings({ review }: { review: boolean }) {
    const [priority, setPriority] = useState(0);
    const [votes, setVotes] = useState<string[]>([]);
    const [edited, setEdited] = useState(false);
    const plan = review ? recovery.after : orders[priority];
    const car = date(plan.goals.find((g) => g.id === 2)?.funded);
    const house = date(plan.goals.find((g) => g.id === 3)?.funded, true);
    function choose(index: number) {
        setPriority(index);
        setEdited(votes.length > 0);
        setVotes([]);
    }
    return (
        <section className="spread">
            <div className="copy">
                {review ? (
                    <>
                        <div className="kicker">
                            <Icon name="reviews" />
                            Shared review
                        </div>
                        <h1>
                            When costs
                            <br />
                            <em>go up.</em>
                        </h1>
                        <p className="lede">
                            Back on the original plan, essentials rise by €150 a month. The old savings amounts would
                            eat into the cushion.
                        </p>
                        <div className="verdict">
                            <small>Revised plan</small>
                            <h2>Keep €100 in reserve.</h2>
                            <p>
                                Save €250 a month for the home instead of €400. The home deposit moves to {house}. The
                                car stays in June.
                            </p>
                        </div>
                        <Votes votes={votes} update={setVotes} changed={edited} />
                        <button className="text-button" onClick={() => choose(0)}>
                            <Icon name="refresh" />
                            Reset this review
                        </button>
                        <Next to="watch">Watch the demos</Next>
                    </>
                ) : (
                    <>
                        <div className="kicker">
                            <Icon name="goals" />
                            Funding order
                        </div>
                        <h1>
                            Two goals,
                            <br />
                            <em>one payday.</em>
                        </h1>
                        <p className="lede">
                            Set Porto aside. Which should Pip and Mo prioritise? They keep saving for both and protect
                            €150 for emergencies each month.
                        </p>
                        <Choice
                            label="First priority"
                            items={['Car first', 'Home first']}
                            index={priority}
                            select={(i) => {
                                if (i !== priority) choose(i);
                            }}
                        />
                        <div className="verdict" aria-live="polite">
                            <small>Projected finish dates</small>
                            <h2>Car by {car}</h2>
                            <p>Home deposit by {house}.</p>
                        </div>
                        <Votes votes={votes} update={setVotes} changed={edited} />
                        <Next to="review">What if costs rise?</Next>
                    </>
                )}
            </div>
            <div className="paper">
                <Timeline
                    plan={plan}
                    before={review ? recovery.before : base}
                    cards={state.cards}
                    focus={review ? 3 : priority === 0 ? 2 : 3}
                    labels={
                        review ? ['Old amounts', 'Revised'] : ['Original', priority === 0 ? 'Car first' : 'Home first']
                    }
                />
            </div>
        </section>
    );
}

function Votes({ votes, update, changed }: { votes: string[]; update: (v: string[]) => void; changed: boolean }) {
    return (
        <div className="votes">
            <h3>Try both sides of the decision</h3>
            <div className="pair">
                {['Pip', 'Mo'].map((person) => {
                    const done = votes.includes(person);
                    return (
                        <button
                            className="secondary"
                            key={person}
                            disabled={done}
                            onClick={() => update([...votes, person])}
                        >
                            <Face mo={person === 'Mo'} />
                            {done ? person + ' agreed' : 'Approve as ' + person}
                            {done && <Icon name="check" size={16} />}
                        </button>
                    );
                })}
            </div>
            <p aria-live="polite">
                {votes.length === 2
                    ? 'Both agreed in this example. No money moved.'
                    : votes.length === 1
                      ? 'One vote in. The original plan still stands.'
                      : changed
                        ? 'The plan changed. Both partners vote again.'
                        : 'Simulated approvals. In Huisie, each partner signs in separately.'}
            </p>
        </div>
    );
}

function Cinema({ page }: { page: string }) {
    const [, file, title, description] = films.find(([id]) => id === page)!;
    return (
        <section className="cinema">
            <div className="screen">
                <video
                    key={file}
                    controls
                    playsInline
                    preload="metadata"
                    poster={'./media/' + file + '.jpg'}
                    aria-label={title}
                    src={'./media/' + file + '.mp4'}
                >
                    <track
                        default={false}
                        src={'./media/' + file + '.vtt'}
                        kind="captions"
                        srcLang="en"
                        label="English"
                    />
                </video>
                <div className="between">
                    <div>
                        <h1>{title}</h1>
                        <p>{description}</p>
                    </div>
                    <a href={'./media/' + file + '.mp4'}>Open film ↗</a>
                </div>
            </div>
            <div className="playlist">
                <div className="kicker">Video guide</div>
                {films.map(([id, slug, name, note]) => (
                    <a href={'#' + id} key={id} aria-current={page === id ? 'page' : undefined}>
                        <img src={'./media/' + slug + '.jpg'} alt="" />
                        <span>
                            <b>{name}</b>
                            <small>{note}</small>
                        </span>
                    </a>
                ))}
                <Next to="chat">Try the conversation</Next>
            </div>
        </section>
    );
}

function ExampleBoard({ saved, save }: { saved: boolean; save: (value: boolean) => void }) {
    const [card, select] = useState<Household['ledger']['state']['cards'][number]>();
    const options: Household['options'] = saved
        ? trips.slice(0, 2).map(({ rule }, i) => ({
              id: i + 1,
              goal: rule.id,
              label: money(rule.target),
              author: i ? 'Mo' : 'Pip',
              created: Date.UTC(2027, 0, 20) / 1000,
              edit: { kind: 'holiday', rule, cushion: null },
          }))
        : [];
    return (
        <section className="board-tour">
            <div className="between">
                <div>
                    <h1>Pip &amp; Mo’s goals</h1>
                    <p aria-live="polite">
                        {saved
                            ? 'Both prices are on the same card. Nothing has been funded.'
                            : 'Porto is still an idea. Save the two quotes or open a goal.'}
                    </p>
                </div>
                <div className="tools">
                    <button className="secondary" onClick={() => save(!saved)}>
                        {saved ? 'Reset example' : 'Save both quotes'}
                    </button>
                    <Next to="porto">Compare prices</Next>
                </div>
            </div>
            <Kanban
                ui={{
                    data: { plan: base, ledger: { demo: true, state }, planned: {}, reviews: [], options },
                    open(panel) {
                        if (panel.type === 'card') select(panel.card);
                        if (panel.type === 'goal') save(true);
                    },
                }}
            />
            {card && (
                <Sheet title={card.rule.name} close={() => select(undefined)}>
                    {card.rule.status === 'idea' ? (
                        <>
                            <p>{card.task} The €300 deposit is part of the total.</p>
                            {!saved && (
                                <button className="secondary" onClick={() => save(true)}>
                                    Save both quotes
                                </button>
                            )}
                            {options.map((o) => (
                                <p key={o.id}>
                                    {o.author} · {o.label} by 30 Apr
                                </p>
                            ))}
                            <Next to="porto">Explore the timeline</Next>
                        </>
                    ) : (
                        <>
                            <h3>
                                {money(card.actual)} saved{card.rule.target ? ' of ' + money(card.rule.target) : ''}
                            </h3>
                            <Timeline plan={base} cards={state.cards} focus={card.rule.id} />
                            <Next to="goals">Reorder savings goals</Next>
                        </>
                    )}
                </Sheet>
            )}
        </section>
    );
}

function Tour() {
    const [page, setPage] = useState(current);
    const [saved, save] = useState(false);
    const [revised, setRevised] = useState(false);
    useEffect(() => {
        function go() {
            setPage(current());
            window.scrollTo(0, 0);
            document.querySelector('main')?.focus({ preventScroll: true });
        }
        window.addEventListener('hashchange', go);
        return () => window.removeEventListener('hashchange', go);
    }, []);
    return (
        <div className="huisie tour">
            <div className="wrap">
                <header className="tour-head">
                    <a href="#chat" aria-label="Huisie home">
                        <Wordmark />
                    </a>
                    <nav aria-label="Walkthrough">
                        {pages.map(([id, name]) => (
                            <a key={id} href={'#' + id} aria-current={page === id ? 'page' : undefined}>
                                {name}
                            </a>
                        ))}
                    </nav>
                    <div className="tools">
                        <a href="#watch" className="film">
                            <span aria-hidden="true">▶</span> Films
                        </a>
                        <a href={repo}>GitHub ↗</a>
                    </div>
                </header>
                <div className="demo-flag">
                    <span>Guided replay</span>
                    <span>Fictional household</span>
                    {live && <a href={live}>Chat with Huisie ↗</a>}
                </div>
                <main tabIndex={-1}>
                    {page === 'chat' ? (
                        <Chat revised={revised} setRevised={setRevised} />
                    ) : page === 'board' ? (
                        <ExampleBoard saved={saved} save={save} />
                    ) : page === 'porto' ? (
                        <Holiday />
                    ) : page === 'money' ? (
                        <Budget />
                    ) : page === 'goals' || page === 'review' ? (
                        <Savings key={page} review={page === 'review'} />
                    ) : (
                        <Cinema page={page} />
                    )}
                </main>
                <footer>
                    <span>Hack-mas 2026 · Fly.io Sprites</span>
                    <span>Rust forecasts · Sample calendar · Changes stay in this tab</span>
                    <a href={repo + '#how-it-works'}>How it works ↗</a>
                </footer>
            </div>
        </div>
    );
}
if (live && !location.hash) {
    location.replace(live);
} else {
    createRoot(document.getElementById('root')!).render(<Tour />);
}
