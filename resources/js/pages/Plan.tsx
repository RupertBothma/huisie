import '../../css/plan.css';
import { Head } from '@inertiajs/react';
import { useEffect, useRef, useState } from 'react';
import { AccessError, api } from '../planning/api';
import { Board } from '../planning/Board';
import { Icon, Sheet, Wordmark } from '../planning/common';
import { Decisions, ReviewPanel, Trial } from '../planning/Forecast';
import { CardDetail, GoalEditor, Idea, Record } from '../planning/Goals';
import { BoardShortcut, HouseholdSettings, SharedCalendar } from '../planning/Household';
import {
    editTitle,
    type Action,
    type Controls,
    type Edit,
    type Household,
    type Panel,
    type PreviewResponse,
    type Target,
} from '../planning/model';
import { Money, PurchaseForm, RefundForm, SnapshotForm } from '../planning/Money';

type Page = 'Goals' | 'Money' | 'Decisions';
type Notice = { text: string; error?: boolean };

function title(panel: Panel) {
    switch (panel.type) {
        case 'household':
            return 'Your household';
        case 'calendar':
            return 'Shared calendar';
        case 'idea':
            return 'Add an idea';
        case 'money':
            return panel.facts ? 'Check in' : 'Household finances';
        case 'purchase':
            return 'Check a purchase';
        case 'refund':
            return 'Record a refund';
        case 'card':
            return panel.card.rule.name;
        case 'goal':
            return panel.trip ? 'Plan a holiday' : 'Plan contributions';
        case 'record':
            return 'Update savings';
        case 'trial':
            return editTitle(panel.edit);
        case 'confirm':
            return panel.title;
        case 'review':
            return panel.review.title;
    }
}

function Content({ ui, panel, replaces }: { ui: Controls; panel: Panel; replaces?: Target }) {
    switch (panel.type) {
        case 'household':
            return <HouseholdSettings ui={ui} />;
        case 'calendar':
            return <SharedCalendar ui={ui} />;
        case 'idea':
            return <Idea ui={ui} />;
        case 'money':
            return <SnapshotForm ui={ui} original={panel.profile} facts={panel.facts} />;
        case 'purchase':
            return <PurchaseForm ui={ui} initialName={panel.name} amount={panel.amount} />;
        case 'refund':
            return <RefundForm ui={ui} expense={panel.expense} />;
        case 'goal':
            return <GoalEditor ui={ui} original={panel.rule} trip={panel.trip} cushion={panel.cushion} />;
        case 'card':
            return <CardDetail ui={ui} card={panel.card} />;
        case 'record':
            return <Record ui={ui} card={panel.card} />;
        case 'trial':
            return <Trial ui={ui} panel={panel} replaces={replaces} />;
        case 'review':
            return <ReviewPanel ui={ui} review={panel.review} />;
        case 'confirm':
            return (
                <div className="fields">
                    <p>{panel.detail}</p>
                    <div className="foot">
                        <button className="secondary" disabled={ui.busy} onClick={ui.back}>
                            Cancel
                        </button>
                        <button className="primary" disabled={ui.busy} onClick={() => void ui.save(panel.action)}>
                            Confirm
                        </button>
                    </div>
                </div>
            );
    }
}

function Feedback({ notice, clear }: { notice: Notice | null; clear: () => void }) {
    if (!notice) return null;
    return (
        <div className={'notice feedback' + (notice.error ? '' : ' success')} role={notice.error ? 'alert' : 'status'}>
            <Icon name={notice.error ? 'warn' : 'check'} />
            <span>{notice.text}</span>
            <button aria-label="Dismiss" className="icon-button" onClick={clear}>
                <Icon name="close" />
            </button>
        </div>
    );
}

export default function Plan({
    configured,
    home,
    rehearsal,
    playground,
    remaining,
    login_error,
}: {
    configured: boolean;
    home: boolean;
    rehearsal: boolean;
    playground: boolean;
    remaining: number | null;
    login_error: string | null;
}) {
    const [page, setPage] = useState<Page>('Goals');
    const [guestEnd] = useState(() => Date.now() + (remaining ?? 0) * 1000);
    const [view, setView] = useState(0);
    const [stack, setStack] = useState<Panel[]>([]);
    const [data, setData] = useState<Household | null>(null);
    const [loading, setLoading] = useState(configured);
    const [notice, setNotice] = useState<Notice | null>(login_error ? { error: true, text: login_error } : null);
    const [busy, setBusy] = useState(false);
    const pending = useRef(false);
    const uncertain = useRef<{ body: string; id: string } | null>(null);
    const current = stack.at(-1);
    const previous = stack.find((p) => p.type === 'review')?.review;
    const clear = () => setNotice(null);
    const open = (p: Panel) => {
        clear();
        setStack((s) => [...s, p]);
    };
    const back = () => {
        if (!pending.current) {
            clear();
            setStack((s) => s.slice(0, -1));
        }
    };
    const close = () => {
        if (!pending.current) {
            clear();
            setStack([]);
        }
    };
    const forget = () => {
        setData(null);
        setStack([]);
        setPage('Goals');
        setView(0);
        uncertain.current = null;
    };

    async function run<T>(task: () => Promise<T>): Promise<T | null> {
        if (pending.current) return null;
        pending.current = true;
        setBusy(true);
        try {
            return await task();
        } catch (error) {
            if (error instanceof AccessError) forget();
            setNotice({
                error: true,
                text:
                    error instanceof Error && !(error instanceof TypeError)
                        ? error.message
                        : 'Connection interrupted. Refresh to check what was saved.',
            });
            return null;
        } finally {
            pending.current = false;
            setBusy(false);
            setLoading(false);
        }
    }

    async function readBoard(initial = false) {
        let snapshot: Household;
        try {
            snapshot = await api<Household>('household');
        } catch (error) {
            if (initial && error instanceof AccessError) {
                forget();
                return;
            }
            throw error;
        }
        if (current && data?.ledger.demo !== snapshot.ledger.demo) {
            setStack([]);
            clear();
        } else if (current) {
            if (current.type !== 'idea' && snapshot.ledger.revision !== data?.ledger.revision)
                setNotice({ error: true, text: 'Figures changed. Close this comparison and refresh before saving.' });
            return;
        }
        setData(snapshot);
        const link = location.hash;
        if (!link) return;
        history.replaceState(history.state, '', location.pathname);
        clear();
        if (link === '#calendar' && snapshot.calendar) {
            open({ type: 'calendar' });
            return;
        }
        if (link === '#money') {
            setPage('Money');
            return;
        }
        if (link === '#decisions') {
            setPage('Decisions');
            return;
        }
        const purchase = link.match(/^#purchase-(\d+)$/);
        if (purchase && snapshot.agent) {
            setPage('Money');
            const { draft } = await api<{ draft: { name: string; amount: number } | null }>('previews', {
                request: { action: 'purchase_draft', reference: purchase[1] },
            });
            if (draft) open({ type: 'purchase', ...draft });
            else setNotice({ text: 'That chat preview expired. Check the price again before recording a purchase.' });
            return;
        }
        const decision = link.match(/^#review-(\d+)-(\d+)$/);
        if (decision) {
            setPage('Decisions');
            const review = snapshot.reviews.find((r) => r.id === Number(decision[1]));
            if (!review) {
                setNotice({ text: 'This review has closed. Check the latest agreements below.' });
                return;
            }
            open({ type: 'review', review });
            if (review.version !== Number(decision[2]))
                setNotice({
                    text: 'The proposal changed. This is the latest version. Check the new figures before voting.',
                });
            return;
        }
        setPage('Goals');
        setView(link === '#paydays' ? 2 : 0);
        const timeline = link.match(/^#timeline-(\d+)$/);
        if (timeline && snapshot.agent) {
            const result = await api<PreviewResponse & { edit: Edit }>('previews', {
                request: { action: 'timeline', reference: timeline[1] },
            });
            if (result.revision !== snapshot.ledger.revision)
                throw new Error('The plan changed. Ask Huisie for a fresh timeline.');
            open({
                type: 'trial',
                edit: result.edit,
                result: result.comparison,
                revision: result.revision,
                earlier: result.alongside,
            });
            return;
        }
        const idea = link.match(/^#goal-(\d+)$/);
        if (idea) {
            const card = snapshot.ledger.state.cards.find((c) => c.rule.id === Number(idea[1]));
            if (!card) throw new Error('That goal is no longer available.');
            open({ type: 'card', card });
        }
        const fragment = link.match(/^#option-(\d+)$/);
        if (fragment) {
            const option = snapshot.options.find((o) => o.id === Number(fragment[1]));
            if (!option) throw new Error('That option is no longer available.');
            const review = snapshot.reviews.find((r) => r.id === option.review);
            if (review) {
                setPage('Decisions');
                open({ type: 'review', review });
                return;
            }
            const result = await api<PreviewResponse>('previews', {
                request: { action: 'compare', edit: option.edit },
            });
            if (result.revision !== snapshot.ledger.revision)
                throw new Error('The plan changed. Refresh and open the saved comparison again.');
            open({ type: 'trial', edit: option.edit, result: result.comparison, revision: result.revision });
        }
    }

    useEffect(() => {
        if (configured) void run(() => readBoard(true));
    }, [configured]);

    useEffect(() => {
        if (!data) return;
        function refresh() {
            if (document.visibilityState === 'visible') void run(() => readBoard());
        }
        function restore(e: PageTransitionEvent) {
            if (home && e.persisted) location.reload();
        }
        function followLink() {
            if (current) {
                setNotice({ text: 'Close this view and refresh to open the link.' });
            } else void run(() => readBoard());
        }
        document.addEventListener('visibilitychange', refresh);
        window.addEventListener('hashchange', followLink);
        window.addEventListener('pageshow', restore);
        return () => {
            document.removeEventListener('visibilitychange', refresh);
            window.removeEventListener('hashchange', followLink);
            window.removeEventListener('pageshow', restore);
        };
    }, [data, current, home]);

    useEffect(() => {
        if (!home || !data || busy) return;
        const timer = window.setTimeout(
            () => {
                forget();
                setNotice({
                    text: playground
                        ? 'This demo has ended. Return to chat for a new plan.'
                        : 'Your session has ended. Sign in again to continue.',
                });
            },
            playground ? Math.max(0, guestEnd - Date.now()) : 120 * 60 * 1000,
        );
        return () => window.clearTimeout(timer);
    }, [busy, data, home, playground, guestEnd]);

    useEffect(() => {
        if (!current) return;
        const el = document.querySelector<HTMLElement>('.sheet-title');
        el?.focus({ preventScroll: true });
        el?.closest('dialog')?.scrollTo(0, 0);
    }, [current]);

    async function query(request: object) {
        clear();
        return run(async () => {
            const result = await api<PreviewResponse>('previews', { request });
            if (result.revision && result.revision !== data?.ledger.revision)
                throw new Error('Your plan has changed. Close this view and refresh for new figures.');
            return result;
        });
    }
    async function preview(edit: Edit, discard?: () => void) {
        const result = await query({ action: 'compare', edit });
        if (!result) return;
        const last = stack.findLast((panel) => panel.type === 'trial');
        const earlier =
            last?.revision === result.revision &&
            edit.kind === 'holiday' &&
            last.edit.kind === 'holiday' &&
            last.edit.rule.id === edit.rule.id &&
            last.edit.rule.name === edit.rule.name
                ? last.result
                : undefined;
        open({ type: 'trial', edit, result: result.comparison, revision: result.revision, discard, earlier });
    }
    async function save(request: Action, revision = data?.ledger.revision) {
        await run(async () => {
            const body = JSON.stringify({ revision, request });
            const request_id = uncertain.current?.body === body ? uncertain.current.id : crypto.randomUUID();
            uncertain.current = { body, id: request_id };
            const response = await api<{ message: string }>('actions', { request_id, revision, request });
            setStack([]);
            setNotice(request.action === 'demo' && request.enabled ? null : { text: response.message });
            if (request.action === 'demo') {
                setPage(request.enabled ? 'Goals' : 'Money');
                setView(0);
            }
            if (request.action === 'submit') setPage('Decisions');
            if (request.action === 'save' && (request.entry.kind === 'idea' || request.entry.kind === 'option')) {
                setPage('Goals');
                setView(0);
            }
            try {
                setData(await api<Household>('household'));
                uncertain.current = null;
            } catch (error) {
                forget();
                throw error;
            }
        });
    }

    async function rename(names: Household['names']) {
        await run(async () => {
            const updated = await api<Household>('household', names, 'PUT');
            setData(updated);
            setStack([]);
            setNotice({ text: 'Partner names saved.' });
        });
    }
    const feedback = <Feedback notice={notice} clear={clear} />;
    function signOut(everywhere: boolean) {
        void run(async () => {
            const result = await api<{ logout: string }>(everywhere ? 'session/all' : 'session', {}, 'DELETE');
            forget();
            location.replace(result.logout);
        });
    }
    const ui = data ? { data, busy, open, close, back, query, preview, save, rename, home, playground, signOut } : null;
    function signIn(enroll: boolean) {
        const url = new URL('/auth/workos', location.origin);
        if (enroll) url.searchParams.set('enroll', 'true');
        if (location.hash) url.searchParams.set('target', location.hash.slice(1));
        location.assign(url);
    }
    return (
        <div className="huisie" aria-busy={busy}>
            <Head title={rehearsal ? 'Huisie · Rehearsal' : 'Huisie · Household plan'} />
            {playground && (
                <div className="guest-nav">
                    <a href="/">
                        <Icon name="back" size={16} /> Chat
                    </a>
                    <span>Fictional household</span>
                    {data && (
                        <button
                            type="button"
                            disabled={busy || !!current}
                            onClick={() =>
                                void run(async () => {
                                    await api('/chat/partner', {});
                                    await readBoard();
                                })
                            }
                        >
                            <Icon name="compare" size={16} /> Switch to {data.names[data.slot === 'a' ? 'b' : 'a']}
                        </button>
                    )}
                </div>
            )}
            {rehearsal && !playground && <div className="rehearsal">Rehearsal · Use fictional figures only</div>}
            {data && ui ? (
                <>
                    <header>
                        <div className="bar">
                            <Wordmark home={home && !playground} />
                            <nav aria-label="Household">
                                {(['Goals', 'Money', 'Decisions'] as const).map((item) => (
                                    <button
                                        key={item}
                                        aria-current={page === item ? 'page' : undefined}
                                        onClick={() => {
                                            clear();
                                            setPage(item);
                                        }}
                                    >
                                        <Icon
                                            name={item === 'Goals' ? 'goals' : item === 'Money' ? 'wallet' : 'reviews'}
                                        />
                                        {item}
                                        {item === 'Decisions' && data.reviews.length > 0 && (
                                            <b>{data.reviews.length}</b>
                                        )}
                                    </button>
                                ))}
                            </nav>
                            <div className="profile">
                                {home && data.calendar && (
                                    <button
                                        className="icon-button"
                                        disabled={busy}
                                        aria-label="Shared calendar"
                                        title="Shared calendar"
                                        aria-haspopup="dialog"
                                        onClick={() => open({ type: 'calendar' })}
                                    >
                                        <Icon name="calendar" />
                                    </button>
                                )}
                                <button
                                    className="icon-button"
                                    aria-label="Refresh"
                                    disabled={busy}
                                    onClick={() => {
                                        clear();
                                        void run(() => readBoard());
                                    }}
                                >
                                    <Icon name="refresh" />
                                </button>
                                <button
                                    className="account"
                                    aria-label={`Household settings · ${data.partner}`}
                                    title="Household settings"
                                    aria-haspopup="dialog"
                                    onClick={() => open({ type: 'household' })}
                                >
                                    <Icon name="people" />
                                    <span dir="auto">{data.partner}</span>
                                    <Icon name="expand" size={15} />
                                </button>
                                <button
                                    className="icon-button"
                                    aria-label={playground ? 'Reset demo' : 'Sign out'}
                                    title={playground ? 'Reset demo' : 'Sign out'}
                                    disabled={busy}
                                    onClick={() => {
                                        if (!playground || confirm('Clear this demo chat and board?')) signOut(false);
                                    }}
                                >
                                    <Icon name="leave" />
                                </button>
                            </div>
                        </div>
                    </header>
                    <main>
                        {data.ledger.demo && (
                            <div className="notice feedback">
                                <p>
                                    <strong>Demo · Fictional finances</strong>
                                    <br />
                                    Preview only.{data.calendar && ' Calendar is live.'}
                                </p>
                                <button
                                    className="secondary"
                                    disabled={busy}
                                    onClick={() => void save({ action: 'demo', enabled: false })}
                                >
                                    End demo
                                </button>
                            </div>
                        )}
                        {!current && feedback}
                        {page === 'Goals' ? (
                            <Board ui={ui} view={view} setView={setView} />
                        ) : page === 'Money' ? (
                            <Money ui={ui} />
                        ) : (
                            <Decisions ui={ui} />
                        )}
                    </main>
                    {current && (
                        <Sheet
                            title={
                                data.ledger.demo && current.type !== 'household' && current.type !== 'calendar'
                                    ? 'Demo · ' + title(current)
                                    : title(current)
                            }
                            close={close}
                            back={stack.length > 1 ? back : undefined}
                        >
                            {feedback}
                            {stack.map((panel, i) => (
                                <div hidden={i !== stack.length - 1} key={i}>
                                    <Content
                                        ui={ui}
                                        panel={panel}
                                        replaces={previous && { id: previous.id, version: previous.version }}
                                    />
                                </div>
                            ))}
                        </Sheet>
                    )}
                </>
            ) : (
                <main className="connect">
                    <Wordmark home={home && !playground} />
                    {loading ? (
                        <p role="status">Checking your household…</p>
                    ) : playground ? (
                        <>
                            {feedback}
                            <a className="text-button" href="/">
                                Return to the demo chat
                            </a>
                        </>
                    ) : (
                        <>
                            <h1>Our household plan</h1>
                            {feedback}
                            {configured ? (
                                <>
                                    <p>
                                        Use your own passkey to open the shared board. Each partner approves changes
                                        separately.
                                    </p>
                                    <button className="primary" disabled={busy} onClick={() => signIn(false)}>
                                        Sign in with a passkey
                                        <Icon name="next" />
                                    </button>
                                    <section className="enroll">
                                        <h2>First time here?</h2>
                                        <p>
                                            WorkOS will verify your email with a one-time code and help you set up a
                                            passkey.
                                        </p>
                                        <button className="secondary" disabled={busy} onClick={() => signIn(true)}>
                                            Set up my passkey
                                        </button>
                                    </section>
                                    <BoardShortcut home={home} />
                                </>
                            ) : (
                                <p>WorkOS sign-in is unavailable. Check this board’s household settings.</p>
                            )}
                        </>
                    )}
                </main>
            )}
        </div>
    );
}
