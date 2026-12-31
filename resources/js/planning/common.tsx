import { type ReactNode, useEffect, useRef, useState } from 'react';
import { asInput, cents, date, money, type Controls, type Forecast, type Profile } from './model';

export function PayDetails({ profile }: { profile?: Profile | null }) {
    const extra = profile?.incomes ?? [];
    return (
        <>
            <div>
                <dt>Net pay · {date(profile?.next_pay, true)}</dt>
                <dd>{money(profile?.income)}</dd>
            </div>
            {extra.map((pay, i) => (
                <div key={i}>
                    <dt>
                        {pay.name} · {date(pay.date, true)}
                    </dt>
                    <dd>{money(pay.amount)}</dd>
                </div>
            ))}
            {profile && extra.length > 0 && (
                <div>
                    <dt>Monthly net income</dt>
                    <dd>{money(extra.reduce((sum, pay) => sum + pay.amount, profile.income))}</dd>
                </div>
            )}
        </>
    );
}

const icons = {
    mic: 'M9 5a3 3 0 1 1 6 0v7a3 3 0 1 1-6 0ZM5 11v1a7 7 0 0 0 14 0v-1M12 19v3m-3 0h6',
    clip: 'M20 11 11 20a6 6 0 1 1-8-9l8-8a4.5 4.5 0 0 1 6.4 6.4l-8.5 8.5a2.5 2.5 0 1 1-3.5-3.5l8-8',
    reply: 'M9 5 2 12l7 7v-4c7 0 10 1 13 5 0-8-4-11-13-11Z',
    car: 'M3 11 6 5h12l3 6M3 11h18v7H3zM5 18v2m14-2v2M6 14h2m8 0h2',
    clock: 'M12 2a10 10 0 1 0 .01 0M12 6v6l4 2',
    chats: 'M20 11a9 8 0 0 1-9 8 9 8 0 0 1-4-1l-5 2 1.6-5a9 8 0 1 1 16.4-4M7 11h.3m3.7 0h.3m3.7 0h.3',
    people: 'M15 20v-1a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v1M8.5 4a3.5 3.5 0 1 0 .01 0M16 5a3 3 0 0 1 0 6m2 3a5 5 0 0 1 4 5v1',
    phone: 'M7 2h10a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1ZM11 18h2',
    copy: 'M9 8h11v13H9zM15 5V3H4v13h2',
    expand: 'm6 9 6 6 6-6',
    home: 'M3 11 12 3l9 8v9a1 1 0 0 1-1 1h-5v-6a3 3 0 0 0-6 0v6H4a1 1 0 0 1-1-1Z',
    goals: 'M3 4h18v16H3z M9 4v16M15 4v16M6 8v4M12 8v8M18 8v2',
    wallet: 'M20 8H5a2 2 0 0 1-.4-4L17 2v6 M3 6v12a2 2 0 0 0 2 2h15V8 M21 12h-5v4h5Z',
    check: 'm5 12 5 5L20 6',
    reviews: 'M4 4h16v13H9l-5 4zm4 6 3 3 5-6',
    plus: 'M12 5v14M5 12h14',
    close: 'm6 6 12 12M6 18 18 6',
    plane: 'm3 13 7 1 5 7 2-1-2-8 5-5c2-2 0-4-2-3l-6 5-8-2-1 2 6 4m-6 8 4-4',
    goal: 'M12 2a10 10 0 1 0 .1 0 M12 7a5 5 0 1 0 .1 0M12 12h.1',
    calendar: 'M4 5h16v16H4zm0 5h16M8 3v4m8-4v4m-8 7h3m2 0h3m-8 3h3',
    up: 'M5 12l7-7 7 7m-7-7v14',
    down: 'M5 12l7 7 7-7m-7 7V5',
    next: 'M9 6l6 6-6 6',
    back: 'm15 6-6 6 6 6',
    refresh: 'M20 10a8 8 0 1 0-1 7M20 4v6h-6',
    order: 'M9 6h12M9 12h12M9 18h12M3 6h1M3 12h1M3 18h1',
    drag: 'M8 5h.3M16 5h.3M8 12h.3M16 12h.3M8 19h.3M16 19h.3',
    leave: 'M10 4H4v16h6m-1-8h12m-5-5 5 5-5 5',
    warn: 'M12 3 2 21h20ZM12 10v4m0 3v.1',
    compare: 'M3 8h17l-5-5m6 13H4l5 5',
    idea: 'M9 17c0-4-4-4-4-8a7 7 0 0 1 14 0c0 4-4 4-4 8ZM10 21h4',
    send: 'M3 11 21 3l-6 18-4-7zm8 3L21 3',
};
export type SymbolName = keyof typeof icons;
export function Icon({ name, size = 18 }: { name: SymbolName; size?: number }) {
    return (
        <svg
            aria-hidden="true"
            width={size}
            height={size}
            fill="none"
            stroke="currentColor"
            strokeWidth={name === 'drag' ? 3 : 1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            viewBox="0 0 24 24"
        >
            <path d={icons[name]} />
        </svg>
    );
}

export function Wordmark({ home = false }: { home?: boolean }) {
    return (
        <div className="wordmark">
            <svg width="35" height="35" viewBox="0 0 36 36" aria-hidden="true">
                <path fill="currentColor" d="M3 14 17 2q1-1 2 0l14 12v15q0 4-4 4h-7V22a4 4 0 0 0-8 0v11H7q-4 0-4-4Z" />
                <circle cx="27" cy="8" r="5" fill="#ef8456" stroke="var(--paper)" strokeWidth="2" />
            </svg>
            <div>huisie{home && <span className="private-mark">Private home</span>}</div>
        </div>
    );
}

export function Sheet({
    title,
    back,
    close,
    children,
}: {
    title: string;
    back?: () => void;
    close: () => void;
    children: ReactNode;
}) {
    const ref = useRef<HTMLDialogElement>(null);
    useEffect(() => {
        const el = ref.current;
        el?.showModal();
        return () => el?.close();
    }, []);
    return (
        <dialog
            className="sheet"
            ref={ref}
            aria-labelledby="sheet-title"
            onCancel={(e) => {
                e.preventDefault();
                close();
            }}
            onClick={(e) => {
                if (e.target === e.currentTarget) close();
            }}
        >
            <div className="sheet-inner">
                <div className="sheet-title" tabIndex={-1}>
                    {back && (
                        <button className="icon-button" aria-label="Back" onClick={back}>
                            <Icon name="back" />
                        </button>
                    )}
                    <h2 id="sheet-title">{title}</h2>
                    <button className="icon-button" aria-label="Close" onClick={close}>
                        <Icon name="close" />
                    </button>
                </div>
                {children}
            </div>
        </dialog>
    );
}

export function Amount({
    label,
    value,
    onChange,
    optional = false,
    negative = false,
    disabled = false,
    hint,
}: {
    label: string;
    value: number | null;
    onChange: (v: number | null) => void;
    optional?: boolean;
    negative?: boolean;
    disabled?: boolean;
    hint?: string;
}) {
    const [input, setInput] = useState(asInput(value));
    const valid = negative ? /^-?\d{1,9}([,.]\d{0,2})?$/ : /^\d{1,9}([,.]\d{0,2})?$/;
    return (
        <label>
            {label}
            <span className="amount">
                <span>€</span>
                <input
                    required={!optional}
                    disabled={disabled}
                    inputMode="decimal"
                    value={input}
                    placeholder={optional ? 'Optional' : '0.00'}
                    onChange={(e) => {
                        const v = e.currentTarget.value;
                        const correct = valid.test(v);
                        e.currentTarget.setCustomValidity(
                            !v || correct ? '' : 'Enter euros with up to two decimal places.',
                        );
                        setInput(v);
                        onChange(correct ? cents(v) : null);
                    }}
                />
            </span>
            {hint && <small>{hint}</small>}
        </label>
    );
}

export function Fields({ children, busy = false }: { children: ReactNode; busy?: boolean }) {
    return (
        <fieldset
            className="fields"
            disabled={busy}
            onClickCapture={(e) => {
                if ((e.target as HTMLElement).closest('[data-validate]')) {
                    const fields = e.currentTarget.querySelectorAll<HTMLInputElement | HTMLSelectElement>(
                        'input,select',
                    );
                    for (const input of fields) {
                        if (!input.reportValidity()) {
                            e.preventDefault();
                            e.stopPropagation();
                            break;
                        }
                    }
                }
            }}
        >
            {children}
        </fieldset>
    );
}

export function Warning({ forecast }: { forecast: Forecast }) {
    const messages = [forecast.missing, forecast.blocked, forecast.warning].filter(Boolean);
    return messages.length ? (
        <div className="notice" role="status">
            <Icon name="warn" />
            <div>
                {messages.map((text) => (
                    <p key={text}>{text}</p>
                ))}
            </div>
        </div>
    ) : null;
}

export function CheckDates({ start, end, ui }: { start: string; end: string; ui: Controls }) {
    const [message, setMessage] = useState('');
    if (!ui.data.calendar) return <p className="hint">Calendar disconnected. Check these dates separately.</p>;
    return (
        <div className="check-dates">
            <button
                className="secondary"
                onClick={async () => {
                    const result = await ui.query({ action: 'dates', start, end });
                    setMessage(result?.availability ?? 'Dates unknown. Try again.');
                }}
            >
                <Icon name="calendar" />
                Check family calendar
            </button>
            {message && <p role="status">{message}</p>}
        </div>
    );
}
