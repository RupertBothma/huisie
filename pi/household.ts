import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';
import { createConnection } from 'node:net';
import { Type } from 'typebox';

const limit = 64 * 1024;
const period = Type.String({ pattern: '^[0-9]{4}-[0-9]{2}$' });
const ref = Type.String({ minLength: 2, maxLength: 8 });
const tools = {
    find_notes: [
        'Find sources for the requested topic',
        {
            terms: Type.Array(Type.String({ maxLength: 128 }), { minItems: 1, maxItems: 12 }),
        },
    ],
    read_budget: [
        'Read confirmed spending and remaining grocery money',
        {
            period,
            category: Type.Literal('groceries'),
        },
    ],
    read_goals: ['Read current savings and effective plans', { period }],
    find_slots: [
        'Check the requested time and a same-day alternative',
        {
            day: Type.String({ pattern: '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' }),
            minutes: Type.Integer({ minimum: 1, maximum: 1440 }),
        },
    ],
    simulate: [
        'Calculate a hold or a savings projection from an issued reference',
        {
            base: ref,
            kind: Type.Union([Type.Literal('hold'), Type.Literal('trip')]),
            cents: Type.Integer({ minimum: 1 }),
            months: Type.Optional(Type.Integer({ minimum: 1, maximum: 13 })),
        },
    ],
    propose: [
        'Suggest a candidate for human review from the required evidence',
        {
            kind: Type.Union(['hold', 'meeting', 'prep', 'allocation'].map((kind) => Type.Literal(kind))),
            basis: Type.Array(ref, { minItems: 1, maxItems: 2 }),
        },
    ],
} as const;

async function exchange(request: object, signal?: AbortSignal) {
    const frame = Buffer.from(JSON.stringify(request) + '\n');
    const path = process.env.HUISIE_TOOL_SOCKET;
    if (!path || frame.length > limit) throw new Error('Invalid tool request');
    signal?.throwIfAborted();
    const socket = createConnection({ path, signal });
    try {
        socket.end(frame);
        const chunks: Buffer[] = [];
        let size = 0;
        for await (const chunk of socket) {
            size += chunk.length;
            if (size > limit) throw new Error('Tool reply too large');
            chunks.push(chunk);
            const end = chunk.indexOf(0x0a);
            if (end === -1) continue;
            if (end !== chunk.length - 1) throw new Error('Multiple tool replies');
            const text = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks).subarray(0, -1));
            const reply = JSON.parse(text);
            if (!reply || typeof reply !== 'object' || Array.isArray(reply)) throw new Error('Invalid tool reply');
            return text;
        }
        throw new Error('Incomplete tool reply');
    } finally {
        socket.destroy();
    }
}

export default function (pi: ExtensionAPI) {
    for (const [name, [description, fields]] of Object.entries(tools)) {
        pi.registerTool({
            name,
            label: name,
            description,
            parameters: Type.Object(fields, { additionalProperties: false }),
            executionMode: 'sequential',
            async execute(toolCallId, params, signal) {
                const text = await exchange({ toolCallId, name, params }, signal);
                return { content: [{ type: 'text', text }], details: {} };
            },
        });
    }
}
