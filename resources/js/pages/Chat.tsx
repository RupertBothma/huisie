import '../../css/chat.css';
import { Head } from '@inertiajs/react';
import { useEffect, useRef, useState } from 'react';
import { prepare, type Media } from '../chatMedia';
import { AccessError, api } from '../planning/api';
import { Icon, Wordmark, type SymbolName } from '../planning/common';
import { money, type Card, type Household } from '../planning/model';

type Slot = Household['slot'];
type Room = Pick<Household, 'names' | 'slot' | 'available'> & {
    expires: number;
    now: number;
    cards: Card[];
    workos: boolean;
    signedIn: boolean;
    loginError?: string;
    voice: boolean;
};
type Option = { text: string; callback_data?: string; url?: string };
type Turn = {
    id: number;
    kind: 'text' | 'button' | 'photo' | 'voice';
    author: string;
    slot: Slot;
    question: string;
    text: string;
    buttons: Option[][];
    at: number;
    chart?: string;
    replyTo?: number;
};
type Outgoing = { text?: string; button?: string; voice?: string; photo?: string; reply_to?: number };
const starters: [SymbolName, string][] = [
    ['wallet', '€55 tickets, €30 sitter, €25 taxi. Can we afford it?'],
    ['calendar', 'Any two hours free this weekend between noon and 4 pm?'],
    ['goal', 'How much more do we need for our home deposit?'],
    ['plane', 'Could we go to Porto?'],
];
const time = (seconds: number) =>
    new Date(seconds * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });

function PlanSummary({ room, cards }: { room: Room; cards: Card[] }) {
    const suggestions = cards
        .filter((c) => c.rule.status === 'idea')
        .reverse()
        .slice(0, 2);
    const active = cards
        .filter((c) => c.rule.status === 'active' && c.rule.target && c.actual < c.rule.target)
        .slice(0, 3);
    return (
        <>
            <a className="allowance" href="/plan#money">
                <span>Personal spending</span>
                <strong>{money(room.available)}</strong>
                <span>left this month</span>
                <svg viewBox="0 0 165 119" fill="none" aria-hidden="true">
                    <circle cx="112" cy="49" r="26" fill="#ffb57d" />
                    <path d="M4 119Q40 51 84 78T175 43V119" fill="#438771" />
                    <path d="M17 119Q64 85 112 102T171 72V119" fill="#316e5c" />
                    <path d="M58 84V60L80 41L102 60V91L58 96Z" fill="#f3edcf" />
                    <path d="M71 91V79A8 8 0 0 1 87 79V92M106 65L80 43L54 65L51 60L80 35L110 60Z" fill="#164e42" />
                    <path d="M18 121Q74 73 175 96V124" fill="#95caaa" />
                    <path
                        d="M37 39q6-3 10 2 3-7 10-7m-26-5q3-1 6 1 2-4 5-4"
                        stroke="#e5f5e9"
                        strokeWidth="1.6"
                        strokeLinecap="round"
                    />
                    <path d="M125 85V69m-8 9 8-7 8 8" stroke="#194d41" strokeWidth="2" />
                    <path d="M125 79C105 85 119 52 125 48C129 48 146 84 125 79" fill="#1e5d4b" />
                </svg>
            </a>
            <div className="side-label">
                Shared goals{' '}
                <a href="/plan">
                    View board <Icon name="next" size={14} />
                </a>
            </div>
            <nav aria-label="Shared goals">
                {[...suggestions, ...active].map(({ rule, actual }) => (
                    <a className="goal-line" href={'/plan#goal-' + rule.id} key={rule.id}>
                        <span className={'goal-icon ' + (rule.travel_start ? 'trip' : rule.id === 2 ? 'car' : '')}>
                            <Icon
                                size={20}
                                name={
                                    rule.travel_start
                                        ? 'plane'
                                        : rule.id === 2
                                          ? 'car'
                                          : rule.id === 3
                                            ? 'home'
                                            : 'goal'
                                }
                            />
                        </span>
                        <span>
                            <b>{rule.name}</b>
                            {rule.status === 'idea' ? (
                                <small>Idea {rule.target !== null && ' · ' + money(rule.target)}</small>
                            ) : (
                                <>
                                    <small>
                                        {money(actual)} of {money(rule.target)}
                                    </small>
                                    <progress aria-label={rule.name} value={actual} max={rule.target ?? 1} />
                                </>
                            )}
                        </span>
                        <Icon name="next" size={15} />
                    </a>
                ))}
            </nav>
            <nav className="links" aria-label="Explore the household">
                <a href="/plan#calendar">
                    <Icon name="calendar" size={20} /> Shared calendar
                </a>
                <a href="/plan#decisions">
                    <Icon name="reviews" size={20} /> Decisions
                </a>
            </nav>
        </>
    );
}

function Composer({
    send,
    busy,
    voice,
    quoting,
    cancel,
    error,
}: {
    send: (data: Outgoing, label: string) => Promise<boolean>;
    busy: boolean;
    voice: boolean;
    quoting?: Turn;
    cancel: () => void;
    error: (message: string) => void;
}) {
    const [text, setText] = useState('');
    const [media, setMedia] = useState<Media>();
    const [reading, setReading] = useState(false);
    const [recording, setRecording] = useState(false);
    const recorder = useRef<MediaRecorder | null>(null);
    const file = useRef<HTMLInputElement>(null);
    const entry = useRef<HTMLTextAreaElement>(null);
    const audio = media && 'voice' in media;
    const ready = !!(media || text.trim());
    useEffect(() => {
        if (quoting) entry.current?.focus();
    }, [quoting]);
    useEffect(
        () => () => {
            const r = recorder.current;
            if (r) {
                r.onstop = null;
                r.stream.getTracks().forEach((t) => t.stop());
            }
        },
        [],
    );
    async function attach(blob: Blob) {
        setReading(true);
        try {
            setMedia(await prepare(blob));
        } catch (e) {
            error(
                e instanceof Error && !(e instanceof DOMException)
                    ? e.message
                    : 'Couldn’t read this file. Try another one.',
            );
        } finally {
            setReading(false);
        }
    }
    function stop(discard = false) {
        const r = recorder.current;
        if (!r) return;
        if (discard) r.onstop = null;
        if (r.state !== 'inactive') r.stop();
        r.stream.getTracks().forEach((t) => t.stop());
        recorder.current = null;
        setRecording(false);
    }
    async function record() {
        let stream: MediaStream | undefined;
        setReading(true);
        try {
            stream = await navigator.mediaDevices.getUserMedia({ audio: true });
            if (!entry.current) {
                stream.getTracks().forEach((t) => t.stop());
                return;
            }
            const r = new MediaRecorder(stream);
            const chunks: Blob[] = [];
            r.ondataavailable = (e) => chunks.push(e.data);
            r.onstop = () => void attach(new Blob(chunks, { type: r.mimeType || chunks[0]?.type }));
            r.start();
            recorder.current = r;
            setRecording(true);
            window.setTimeout(() => {
                if (recorder.current === r) stop();
            }, 30000);
        } catch {
            stream?.getTracks().forEach((t) => t.stop());
            error('Allow microphone access or attach a short audio file.');
        } finally {
            setReading(false);
        }
    }
    async function submit() {
        if (busy || reading || recording || !ready) return;
        const body: Outgoing = media && 'voice' in media ? { voice: media.voice } : { text: text.trim(), ...media };
        if (await send({ ...body, reply_to: quoting?.id }, audio ? 'Voice note' : text.trim() || 'Screenshot')) {
            if (!audio) setText('');
            setMedia(undefined);
            entry.current?.focus();
        }
    }
    return (
        <form
            className="chat-input"
            onSubmit={(e) => {
                e.preventDefault();
                void submit();
            }}
        >
            {quoting && (
                <div className="quoted">
                    <Icon name="reply" />
                    <span>{quoting.text}</span>
                    <button type="button" aria-label="Cancel reply" onClick={cancel}>
                        <Icon name="close" />
                    </button>
                </div>
            )}
            {media && (
                <div className="quoted">
                    {'photo' in media ? (
                        <img alt="Screenshot to send" src={'data:image/jpeg;base64,' + media.photo} />
                    ) : (
                        <Icon name="mic" />
                    )}
                    <span>
                        {'voice' in media ? 'Voice note · ' + media.seconds + 's · Ready to send' : 'Screenshot ready'}
                    </span>
                    <button
                        type="button"
                        aria-label="Remove attachment"
                        disabled={busy}
                        onClick={() => {
                            setMedia(undefined);
                            error('');
                            entry.current?.focus();
                        }}
                    >
                        <Icon name="close" />
                    </button>
                </div>
            )}
            <div className="input-row">
                <input
                    ref={file}
                    type="file"
                    hidden
                    accept={'image/jpeg,image/png,image/webp' + (voice ? ',audio/*' : '')}
                    onChange={(e) => {
                        const selected = e.target.files?.[0];
                        if (selected) void attach(selected);
                        e.target.value = '';
                    }}
                />
                {recording ? (
                    <>
                        <button type="button" aria-label="Discard voice note" onClick={() => stop(true)}>
                            <Icon name="close" />
                        </button>
                        <span role="status" className="recording">
                            Recording · 30s max
                        </span>
                        <button type="button" className="stop" onClick={() => stop()}>
                            Stop
                        </button>
                    </>
                ) : (
                    <>
                        <button
                            type="button"
                            title="Attach a screenshot or voice note"
                            aria-label="Attach file"
                            disabled={busy || reading || !!media}
                            onClick={() => file.current?.click()}
                        >
                            <Icon size={22} name="clip" />
                        </button>
                        <textarea
                            rows={1}
                            placeholder={
                                reading ? 'Getting ready…' : audio ? 'Send your voice note' : 'Message Huisie…'
                            }
                            aria-label="Message Huisie"
                            ref={entry}
                            maxLength={1200}
                            readOnly={busy || reading || !!audio}
                            value={audio ? '' : text}
                            onChange={(e) => setText(e.target.value)}
                            onKeyDown={(e) => {
                                if (
                                    e.key === 'Enter' &&
                                    !e.shiftKey &&
                                    !e.nativeEvent.isComposing &&
                                    !matchMedia('(pointer:coarse)').matches
                                ) {
                                    e.preventDefault();
                                    void submit();
                                }
                            }}
                        />
                        {voice && !media && (
                            <button
                                type="button"
                                disabled={reading || busy}
                                title="Record a voice note with Deepgram"
                                aria-label="Record a voice note"
                                onClick={() => void record()}
                            >
                                <Icon name="mic" size={23} />
                            </button>
                        )}
                        <button
                            className="send"
                            disabled={busy || reading || !ready}
                            aria-label="Send message"
                            type="submit"
                        >
                            <Icon name="send" size={21} />
                        </button>
                    </>
                )}
            </div>
        </form>
    );
}

export default function Chat({ room, messages }: { room: Room; messages: Turn[] }) {
    const [turns, setTurns] = useState(messages);
    const [slot, setSlot] = useState(room.slot);
    const [cards, setCards] = useState(room.cards);
    const [pending, setPending] = useState('');
    const [busy, setBusy] = useState(false);
    const [notice, setNotice] = useState(room.loginError ?? '');
    const [quote, setQuote] = useState<Turn>();
    const [until] = useState(() => Date.now() + (room.expires - room.now) * 1000);
    const [remaining, setRemaining] = useState(room.expires - room.now);
    const log = useRef<HTMLDivElement>(null);
    const zoom = useRef<HTMLDialogElement>(null);
    const [image, setImage] = useState('');
    const last = turns.at(-1);
    const name = room.names[slot];
    const other = room.names[slot === 'a' ? 'b' : 'a'];
    useEffect(() => {
        const update = () => setRemaining(Math.ceil((until - Date.now()) / 1000));
        const timer = window.setInterval(update, 1000);
        const restore = (event: PageTransitionEvent) => {
            if (event.persisted) location.reload();
        };
        window.addEventListener('pageshow', restore);
        return () => {
            window.clearInterval(timer);
            window.removeEventListener('pageshow', restore);
        };
    }, [until]);
    useEffect(() => {
        if (log.current) log.current.scrollTop = log.current.scrollHeight;
    }, [last, pending, quote]);
    function failed(e: unknown) {
        if (e instanceof AccessError) setRemaining(0);
        else
            setNotice(
                e instanceof Error && !(e instanceof TypeError)
                    ? e.message
                    : 'Connection interrupted. Refresh to see the last message.',
            );
    }
    async function send(data: Outgoing, label: string) {
        if (busy) return false;
        setBusy(true);
        setNotice('');
        setPending(label);
        try {
            const reply = await api<Turn>('/chat', data);
            setTurns((items) => [...items, reply]);
            setQuote(undefined);
            if (data.button?.startsWith('h:save') || data.text?.startsWith('/idea ')) {
                const board = await api<Household>('household');
                setCards(board.ledger.state.cards);
            }
            return true;
        } catch (e) {
            failed(e);
            return false;
        } finally {
            setBusy(false);
            setPending('');
        }
    }
    async function swap() {
        setBusy(true);
        try {
            setSlot((await api<{ slot: Slot }>('/chat/partner', {})).slot);
        } catch (e) {
            failed(e);
        } finally {
            setBusy(false);
        }
    }
    async function reset() {
        if (!confirm('Clear this chat and all changes to the demo board?')) return;
        setBusy(true);
        try {
            const result = await api<{ logout: string }>('session', {}, 'DELETE');
            location.replace(result.logout);
        } catch (e) {
            failed(e);
            setBusy(false);
        }
    }
    function option(item: Option, id: number) {
        if (item.url) {
            const url = new URL(item.url, location.origin);
            return url.pathname === '/plan' ? (
                <a key={item.text} href={'/plan' + url.hash}>
                    {item.text}
                    <Icon name="next" size={14} />
                </a>
            ) : null;
        }
        return (
            <button
                key={item.text}
                type="button"
                disabled={busy}
                onClick={() => void send({ button: item.callback_data, reply_to: id }, item.text)}
            >
                {item.text}
            </button>
        );
    }
    const timer = Math.floor(remaining / 60) + ':' + String(remaining % 60).padStart(2, '0');
    if (remaining <= 0)
        return (
            <main className="chat-app expired">
                <Wordmark />
                <h1>Your demo session has ended</h1>
                <p>Start again with a fresh chat and a new copy of the household plan.</p>
                <a className="cta" href="/">
                    Start a new session
                </a>
            </main>
        );
    return (
        <main className="chat-app">
            <Head title="Huisie · Household chat" />
            <aside>
                <div className="brand-line">
                    <Wordmark />
                    <span>Live demo</span>
                </div>
                <PlanSummary room={room} cards={cards} />
                <div className="session">
                    <div>
                        <Icon name="clock" size={17} /> {timer} left{' '}
                        <button type="button" disabled={busy} onClick={() => void reset()}>
                            <Icon name="refresh" size={15} /> Reset
                        </button>
                    </div>
                    <p>Your chat and board reset after 30 minutes. Other visitors get their own plan.</p>
                </div>
            </aside>
            <section className="chat-pane" aria-label="Household chat">
                <header>
                    <span className="group-icon">
                        <Icon name="people" size={24} />
                    </span>
                    <div className="group-name">
                        <h1>Our household</h1>
                        <p>{pending ? 'Huisie is typing…' : room.names.a + ', ' + room.names.b + ' & Huisie'}</p>
                    </div>
                    {room.workos && !room.signedIn && (
                        <a
                            className="login"
                            href="/auth/workos"
                            onClick={(e) => {
                                if (
                                    !confirm(
                                        'Signing in starts a fresh demo. WorkOS keeps your account after the chat resets. Continue?',
                                    )
                                )
                                    e.preventDefault();
                            }}
                        >
                            Sign in <span>with WorkOS</span>
                        </a>
                    )}
                    {room.signedIn && (
                        <span className="login">
                            <Icon name="check" size={14} /> WorkOS
                        </span>
                    )}
                    <a className="cta" href="/plan">
                        <Icon name="goals" /> <span>Open board</span>
                        <span className="mini">Board</span>
                    </a>
                </header>
                <div className="chat-scroll" ref={log}>
                    <div className="history" role="log" aria-live="polite">
                        <div className="date-chip">Live demo · Fictional household</div>
                        <div className="mobile-summary">
                            <a href="/plan#money">
                                <Icon name="wallet" size={16} /> {money(room.available)} left this month
                            </a>
                            <a href="/plan#calendar">
                                <Icon name="calendar" size={16} /> Calendar
                            </a>
                        </div>
                        <article className="incoming welcome-note">
                            <span className="avatar">
                                <Wordmark />
                            </span>
                            <div>
                                <div className="bubble">
                                    <b>Huisie</b>
                                    <p>
                                        Hi {room.names.a} and {room.names.b}! 👋
                                    </p>
                                    <p>
                                        Tell me what you’re planning. I’ll check your calendar, budget and savings
                                        goals. Try the night out, then switch partners and ask “What if we walk home
                                        instead?”
                                    </p>
                                </div>
                                <div className="options starters">
                                    {starters.map(([icon, prompt]) => (
                                        <button
                                            type="button"
                                            disabled={busy}
                                            key={prompt}
                                            onClick={() => void send({ text: prompt }, prompt)}
                                        >
                                            <Icon name={icon} size={19} />
                                            {prompt}
                                            <Icon name="send" size={16} />
                                        </button>
                                    ))}
                                </div>
                            </div>
                        </article>
                        {turns.map((turn) => (
                            <div key={turn.id} className="exchange">
                                <article className={'outgoing ' + turn.slot}>
                                    <div className="bubble">
                                        <b>{turn.author}</b>
                                        {turn.replyTo && turn.kind !== 'button' && (
                                            <blockquote>{turns.find((t) => t.id === turn.replyTo)?.text}</blockquote>
                                        )}
                                        {turn.kind === 'voice' && (
                                            <small>
                                                <Icon name="mic" size={14} /> Voice note · Deepgram
                                            </small>
                                        )}
                                        {turn.kind === 'photo' && (
                                            <small>
                                                <Icon name="clip" size={14} /> Screenshot
                                            </small>
                                        )}
                                        {turn.question}
                                        <time>
                                            {time(turn.at)} <Icon name="check" size={14} />
                                        </time>
                                    </div>
                                </article>
                                <article className="incoming">
                                    <span className="avatar">
                                        <Wordmark />
                                    </span>
                                    <div>
                                        <div className="bubble">
                                            <button
                                                title="Reply to this message"
                                                type="button"
                                                className="quote"
                                                aria-label="Reply to this message"
                                                onClick={() => setQuote(turn)}
                                            >
                                                <Icon name="reply" size={17} />
                                            </button>
                                            <b>Huisie</b>
                                            {turn.chart && (
                                                <button
                                                    className="timeline-img"
                                                    aria-label="Enlarge timeline"
                                                    onClick={() => {
                                                        setImage(turn.chart!);
                                                        zoom.current?.showModal();
                                                    }}
                                                >
                                                    <img
                                                        src={'data:image/png;base64,' + turn.chart}
                                                        alt="Forecast timeline. Changes are summarised below."
                                                        onLoad={() => {
                                                            if (turn === last && log.current)
                                                                log.current.scrollTop = log.current.scrollHeight;
                                                        }}
                                                    />
                                                </button>
                                            )}
                                            {turn.text}
                                            <time>{time(turn.at)}</time>
                                        </div>
                                        <div className="options">
                                            {turn.buttons.map((row, i) => (
                                                <div key={i}>{row.map((item) => option(item, turn.id))}</div>
                                            ))}
                                        </div>
                                    </div>
                                </article>
                            </div>
                        ))}
                        {pending && (
                            <>
                                <article className={'outgoing ' + slot}>
                                    <div className="bubble">
                                        <b>{name}</b>
                                        {pending}
                                    </div>
                                </article>
                                <article className="incoming">
                                    <span className="avatar">
                                        <Wordmark />
                                    </span>
                                    <div className="bubble dots" role="status" aria-label="Huisie is typing">
                                        <i />
                                        <i />
                                        <i />
                                    </div>
                                </article>
                            </>
                        )}
                    </div>
                </div>
                <footer>
                    <div className="controls">
                        {notice && (
                            <div role="alert">
                                {notice}
                                <button type="button" aria-label="Dismiss" onClick={() => setNotice('')}>
                                    <Icon name="close" />
                                </button>
                            </div>
                        )}
                        <div className="sender">
                            <button
                                disabled={busy}
                                type="button"
                                onClick={() => void swap()}
                                title={'Switch to ' + other}
                                aria-label={'Chatting as ' + name + '. Switch to ' + other}
                            >
                                <span className={'person ' + slot}>{name.slice(0, 1)}</span> Chat as <b>{name}</b>{' '}
                                <Icon name="compare" size={16} />
                            </button>
                            <span className="desktop-note">Private session · Use fictional details</span>
                            <button className="mini" onClick={() => void reset()} disabled={busy}>
                                <Icon name="refresh" size={14} /> Reset · {timer}
                            </button>
                        </div>
                        <Composer
                            send={send}
                            voice={room.voice}
                            busy={busy}
                            quoting={quote}
                            cancel={() => setQuote(undefined)}
                            error={setNotice}
                        />
                        <p className="privacy">
                            OpenAI reads messages and screenshots. {room.voice && 'Deepgram transcribes voice notes.'}{' '}
                            <span>Use sample details only.</span>
                        </p>
                    </div>
                </footer>
            </section>
            <dialog ref={zoom} aria-label="Timeline" onClick={() => zoom.current?.close()}>
                <button type="button" aria-label="Close timeline">
                    <Icon name="close" />
                </button>
                {image && <img alt="Expanded comparison of your goals" src={'data:image/png;base64,' + image} />}
            </dialog>
        </main>
    );
}
