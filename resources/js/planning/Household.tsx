import { useState } from 'react';
import { CheckDates, Fields, Icon } from './common';
import type { Controls, PreviewResponse } from './model';

export function BoardShortcut({ home = false }: { home?: boolean }) {
    const [status, setStatus] = useState('');
    const url = new URL('/plan', window.location.origin).href;
    if (home && location.hostname.endsWith('.test'))
        return (
            <p className="hint">This address works on this Mac only. Use the hosted address for a phone shortcut.</p>
        );
    async function copy() {
        try {
            await navigator.clipboard.writeText(url);
            setStatus('Board link copied.');
        } catch {
            setStatus('Select the link and copy it from your browser.');
        }
    }
    return (
        <details className="shortcut" onToggle={() => setStatus('')}>
            <summary>
                <Icon name="phone" />
                Save to home screen
                <Icon name="expand" size={16} />
            </summary>
            <div>
                <p>Open the board in your phone’s browser. If you’re in Telegram, copy this link first.</p>
                <div className="board-link">
                    <span dir="ltr">{url}</span>
                    <button className="secondary" onClick={() => void copy()} aria-label="Copy board link">
                        <Icon name="copy" size={16} />
                        Copy
                    </button>
                </div>
                {status && <small role="status">{status}</small>}
                <p>
                    <b>iPhone</b> · In Safari, tap Share → Add to Home Screen → Add.
                </p>
                <p>
                    <b>Android</b> · In Chrome, tap ⋮ and choose Add to Home screen or Install and create shortcut.
                </p>
                <small>
                    Open the Huisie icon and sign in with your own passkey when prompted. The shortcut keeps your usual
                    sign-in limits.
                </small>
            </div>
        </details>
    );
}

export function HouseholdSettings({ ui }: { ui: Controls }) {
    const { names, slot } = ui.data;
    const [revoke, setRevoke] = useState(false);
    function download() {
        if (
            !window.confirm(
                'Save the current board as a readable JSON file? It contains your shared finances. Keep it private.',
            )
        )
            return;
        const file = new Blob([JSON.stringify(ui.data, null, 2)], { type: 'application/json' });
        const link = document.createElement('a');
        link.href = URL.createObjectURL(file);
        link.download = 'huisie-' + ui.data.ledger.state.today + '.json';
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    }
    const [a, setA] = useState(names.a);
    const [b, setB] = useState(names.b);
    const duplicate = a.trim().toLowerCase() === b.trim().toLowerCase();
    const changed = a.trim() !== names.a || b.trim() !== names.b;
    return (
        <Fields busy={ui.busy}>
            <div>
                <h3>Partner names</h3>
                <p>
                    These names appear on your shared board
                    {(!ui.home || ui.data.agent) && ' and in Huisie’s Telegram replies'}. Each account keeps its own
                    approvals.
                </p>
            </div>
            <div className="pair">
                <label>
                    Partner A{slot === 'a' && ' (you)'}
                    <input
                        required
                        autoComplete="off"
                        maxLength={32}
                        value={a}
                        onChange={(e) => setA(e.target.value)}
                    />
                </label>
                <label>
                    Partner B{slot === 'b' && ' (you)'}
                    <input
                        required
                        autoComplete="off"
                        maxLength={32}
                        value={b}
                        onChange={(e) => setB(e.target.value)}
                    />
                </label>
            </div>
            {duplicate && (
                <p role="alert" className="negative">
                    Use a different name for each person.
                </p>
            )}
            {!ui.playground && <BoardShortcut home={ui.home} />}
            {ui.home && !ui.playground && (
                <section>
                    <h3>Privacy & access</h3>
                    <p>You’re signed in as {ui.data.partner} with your WorkOS passkey.</p>
                    <p>Shared calendar · {ui.data.calendar ? 'Read only' : 'Not connected'}</p>
                    <p>
                        Telegram ·{' '}
                        {ui.data.agent
                            ? 'Planning assistant'
                            : ui.data.telegram
                              ? 'Private alerts only'
                              : 'Not connected'}
                    </p>
                    {ui.data.agent && (
                        <p className="hint">
                            Huisie follows your private group and can help after a pause. Both of you see replies.
                            OpenAI can read ordinary messages, photos and voice transcripts even when Huisie stays
                            quiet. Deepgram transcribes voice notes. Use /start for the menu. Confirm spending and
                            funding here.
                        </p>
                    )}
                    {ui.data.telegram && (
                        <p className="hint">
                            Both send /notifications in your private group for review and payday alerts. Either person
                            can send /stop. Use /board for a sign-in link.
                        </p>
                    )}
                    <button className="secondary" onClick={download}>
                        Download current board
                    </button>
                    <p className="hint">
                        Huisie signs you out after two hours of inactivity or one day at most. If you lose a device,
                        sign out of Huisie everywhere and remove its passkey in WorkOS.
                    </p>
                    {revoke ? (
                        <>
                            <p>Sign out on all your devices, including this one? Your partner stays signed in.</p>
                            <div className="actions">
                                <button className="secondary" onClick={() => setRevoke(false)}>
                                    Cancel
                                </button>
                                <button className="primary" onClick={() => ui.signOut(true)}>
                                    Sign out everywhere
                                </button>
                            </div>
                        </>
                    ) : (
                        <button className="secondary" onClick={() => setRevoke(true)}>
                            Sign out my devices
                        </button>
                    )}
                </section>
            )}
            <div className="foot">
                <button className="secondary" onClick={ui.close}>
                    Close
                </button>
                <button
                    className="primary"
                    data-validate
                    disabled={!changed || !a.trim() || !b.trim() || duplicate}
                    onClick={() => void ui.rename({ a: a.trim(), b: b.trim(), version: names.version })}
                >
                    Save names
                </button>
            </div>
        </Fields>
    );
}

export function SharedCalendar({ ui }: { ui: Controls }) {
    const [event, setEvent] = useState<PreviewResponse['event']>();
    const today = ui.data.ledger.state.today;
    const [start, setStart] = useState(today);
    const [end, setEnd] = useState(today);
    return (
        <Fields busy={ui.busy}>
            <p>
                {ui.playground
                    ? 'Sample events and public Dutch holidays from Google Calendar · Amsterdam time'
                    : 'Read only · Shared Google Calendar · Amsterdam time'}
            </p>
            <button className="secondary" onClick={async () => setEvent((await ui.query({ action: 'next' }))?.event)}>
                <Icon name="calendar" /> Show next event
            </button>
            {event && (
                <div role="status">
                    <p style={{ whiteSpace: 'pre-line' }}>{event.text}</p>
                    {event.url && (
                        <a className="text-button" href={event.url} target="_blank" rel="noopener noreferrer">
                            Open in Google Calendar
                        </a>
                    )}
                </div>
            )}
            <h3>Check dates together</h3>
            <div className="pair">
                <label>
                    From
                    <input
                        type="date"
                        min={today}
                        value={start}
                        onChange={(e) => {
                            const value = e.target.value;
                            setStart(value);
                            if (end < value) setEnd(value);
                        }}
                    />
                </label>
                <label>
                    Through
                    <input type="date" min={start} value={end} onChange={(e) => setEnd(e.target.value)} />
                </label>
            </div>
            {start >= today && end >= start && <CheckDates key={start + end} start={start} end={end} ui={ui} />}
            <p className="hint">Both dates count. For a clash, Huisie also checks one and two weeks later.</p>
        </Fields>
    );
}
