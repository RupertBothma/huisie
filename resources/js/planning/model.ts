export interface Bill {
    name: string;
    date: string;
    amount: number;
    repeat: 'once' | 'monthly' | 'yearly';
}

export type Income = Omit<Bill, 'repeat'>;

export interface Profile {
    as_of: string;
    balance: number | null;
    next_pay: string | null;
    check_time: string | null;
    income: number;
    incomes?: Income[];
    essentials: number;
    floor: number;
    cushion: number;
    cushion_exceptions: Record<string, number>;
    limit: number | null;
    spent: number;
    bills: Bill[];
}

export interface Rule {
    id: number;
    name: string;
    status: 'idea' | 'active' | 'paused';
    target: number | null;
    deadline: string | null;
    fixed: boolean;
    monthly: number;
    minimum: number;
    cap: number | null;
    after: number | null;
    deposit: number | null;
    deposit_by: string | null;
    travel_start: string | null;
    travel_end: string | null;
}

export const newRule = (name = ''): Rule => ({
    id: 0,
    name,
    status: 'active',
    target: null,
    deadline: null,
    fixed: false,
    monthly: 0,
    minimum: 0,
    cap: null,
    after: null,
    deposit: null,
    deposit_by: null,
    travel_start: null,
    travel_end: null,
});

export interface Card {
    rule: Rule;
    task: string | null;
    owner: string | null;
    actual: number;
    paid: number;
    confirmed: number | null;
}

export type Edit =
    | { kind: 'setup'; profile: Profile }
    | { kind: 'fund'; rule: Rule }
    | { kind: 'order'; ids: number[] }
    | { kind: 'holiday'; rule: Rule; cushion: number | null }
    | { kind: 'hold'; name: string; amount: number }
    | { kind: 'release'; reservation: number; amount: number }
    | { kind: 'replan' };

export type Entry =
    | { kind: 'idea'; name: string; task: string | null }
    | { kind: 'shortlist'; previous: number[]; ids: number[] }
    | { kind: 'option'; label: string; edit: Edit }
    | { kind: 'check_in'; profile: Profile }
    | { kind: 'purchase'; name: string; amount: number; reservation: number | null }
    | { kind: 'refund'; expense: number; amount: number }
    | { kind: 'undo'; expense: number }
    | { kind: 'deposit'; goal: number; amount: number; opening: boolean }
    | { kind: 'payment'; goal: number; amount: number; refund: boolean }
    | { kind: 'skip'; goal: number };

export interface Target {
    id: number;
    version: number;
}

export interface Review extends Target {
    title: string;
    message: string;
    votes: number;
    voted: boolean;
    stale: boolean;
    allowed: boolean;
    expires: number;
    edit: Edit;
}

export interface Option {
    id: number;
    review?: number;
    goal: number;
    label: string;
    author: string;
    created: number;
    edit: Edit;
}

export interface Outcome {
    id: number;
    next: number;
    funded: string | null;
    remaining: number;
    due_gap: number;
    deposit_gap: number;
}

export interface Payday {
    date: string;
    capacity: number;
    amounts: Record<number, number>;
    free: number;
    cushion: number;
}

export interface Forecast {
    low: number | null;
    low_date: string;
    missing: string | null;
    blocked: string | null;
    warning: string | null;
    schedule: Payday[];
    goals: Outcome[];
}

export interface Comparison {
    after: Forecast;
    before: Forecast;
    cards: Card[];
    allowed: boolean;
    suggested_price: number | null;
    suggested_cushion: number | null;
    unchanged_trip: Outcome | null;
}

export interface Purchase {
    amount: number;
    left: number | null;
    low: number | null;
    low_date: string;
    headroom: number | null;
    maximum: number | null;
    fits: boolean | null;
    message: string;
}

export interface Household {
    calendar: boolean;
    telegram: boolean;
    agent: boolean;
    partner: string;
    slot: 'a' | 'b';
    names: { a: string; b: string; version: number };
    available: number | null;
    plan: Forecast;
    planned: Record<number, number>;
    ledger: {
        demo: boolean;
        state: {
            today: string;
            profile: Profile | null;
            cash: number | null;
            spent: number;
            held: number;
            grocery_held: number;
            pending: number;
            cards: Card[];
        };
        revision: string;
        holds: { id: number; purpose: string; outstanding: number }[];
        checked_at: number | null;
        checked_by: string | null;
    };
    options: Option[];
    reviews: Review[];
    history: { date: number; title: string; text: string }[];
    expenses: { id: number; name: string; date: string; amount: number; refunded: number }[];
}

export type Action =
    | { action: 'demo'; enabled: boolean }
    | { action: 'save'; entry: Entry }
    | { action: 'submit'; edit: Edit; replaces?: Target }
    | { action: 'vote'; target: Target; approve: boolean }
    | { action: 'discuss'; option: number };

export type Panel =
    | { type: 'household' }
    | { type: 'calendar' }
    | { type: 'idea' }
    | { type: 'money'; profile?: Profile; facts?: boolean }
    | { type: 'refund'; expense: Household['expenses'][number] }
    | { type: 'purchase'; name?: string; amount?: number }
    | { type: 'card'; card: Card }
    | { type: 'goal'; rule: Rule; trip: boolean; cushion?: number | null }
    | { type: 'record'; card: Card }
    | {
          type: 'trial';
          edit: Edit;
          result: Comparison;
          revision: string;
          discard?: () => void;
          earlier?: Comparison | null;
      }
    | { type: 'confirm'; title: string; detail: string; action: Action }
    | { type: 'review'; review: Review };

export interface PreviewResponse {
    revision: string;
    comparison: Comparison;
    alongside: Comparison | null;
    purchase: Purchase;
    availability: string;
    event: { text: string; url?: string };
    ceiling: number | null;
}

export interface Controls {
    playground?: boolean;
    home: boolean;
    signOut: (everywhere: boolean) => void;
    data: Household;
    open: (panel: Panel) => void;
    close: () => void;
    back: () => void;
    preview: (edit: Edit, discard?: () => void) => Promise<void>;
    query: (request: object) => Promise<PreviewResponse | null>;
    save: (action: Action, revision?: string) => Promise<void>;
    rename: (names: Household['names']) => Promise<void>;
    busy: boolean;
}

const euros = new Intl.NumberFormat('en-IE', {
    style: 'currency',
    currency: 'EUR',
    minimumFractionDigits: 0,
    maximumFractionDigits: 2,
});
export function money(value: number | null | undefined) {
    return value == null ? 'Unknown' : euros.format(value / 100);
}

export function asInput(cents: number | null | undefined) {
    return cents == null ? '' : String(cents / 100);
}

export function cents(value: string) {
    const [whole, fraction = ''] = value.replace(',', '.').replace('-', '').split('.');
    return (value.startsWith('-') ? -1 : 1) * (Number(whole) * 100 + Number(fraction.padEnd(2, '0')));
}

export function date(value: string | null | undefined, year = false) {
    return value
        ? new Date(value + 'T12:00:00Z').toLocaleDateString('en-GB', {
              timeZone: 'UTC',
              day: 'numeric',
              month: 'short',
              year: year ? 'numeric' : undefined,
          })
        : 'No date';
}

export function timestamp(seconds: number) {
    return new Date(seconds * 1000).toLocaleString('en-GB', {
        dateStyle: 'medium',
        timeStyle: 'short',
        timeZone: 'Europe/Amsterdam',
    });
}

export function period(value: string) {
    return new Date(value + 'T12:00:00Z').toLocaleDateString('en-GB', {
        month: 'long',
        year: 'numeric',
        timeZone: 'UTC',
    });
}

export function editTitle(edit: Edit) {
    switch (edit.kind) {
        case 'setup':
            return 'Household snapshot';
        case 'hold':
            return 'Reserve for ' + edit.name;
        case 'release':
            return 'Release ' + money(edit.amount);
        case 'replan':
            return 'Revised contributions';
        case 'order':
            return 'New funding order';
        default:
            return edit.rule.name;
    }
}

export function active(cards: Card[]) {
    return cards.filter(({ rule }) => rule.status === 'active');
}

export function editPanel(edit: Edit): Panel | null {
    switch (edit.kind) {
        case 'setup':
            return { type: 'money', profile: edit.profile };
        case 'holiday':
            return { type: 'goal', trip: true, rule: edit.rule, cushion: edit.cushion };
        case 'fund':
            return { type: 'goal', trip: false, rule: edit.rule };
        case 'hold':
            return { type: 'purchase', name: edit.name, amount: edit.amount };
        default:
            return null;
    }
}
