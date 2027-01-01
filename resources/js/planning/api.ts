export class AccessError extends Error {}

export async function api<T>(path: string, body?: object, method = body ? 'POST' : 'GET'): Promise<T> {
    const token = document.cookie
        .split('; ')
        .find((s) => s.startsWith('XSRF-TOKEN='))
        ?.slice(11);
    const response = await fetch(path.startsWith('/') ? path : '/plan/' + path, {
        method,
        cache: 'no-store',
        credentials: 'same-origin',
        headers: {
            Accept: 'application/json',
            'Content-Type': 'application/json',
            'X-XSRF-TOKEN': decodeURIComponent(token ?? ''),
        },
        body: body ? JSON.stringify(body) : undefined,
    });
    if (path === '/chat') {
        if (response.status === 410) throw new Error('That preview expired. Ask a fresh question.');
        if (response.status === 422) throw new Error('Check the message or file and try again.');
        if (response.status === 502 && body && 'voice' in body)
            throw new Error('I couldn’t transcribe that note. Tap Send to try again, or remove it to type.');
        if (response.status === 502 || response.status === 503)
            throw new Error('I couldn’t check that just now. Try again in a moment.');
        if (response.status === 429) throw new Error('Chat limit reached. Try again later or explore the board.');
    }
    if (response.status === 429) throw new Error('Too many requests. Wait a minute and try again.');
    if ([401, 403, 419].includes(response.status))
        throw new AccessError('Your session has ended. Sign in again to continue.');
    if (path === 'household' && response.status === 409)
        throw new Error('The names changed on another device. Close and refresh to see them before editing.');
    if (path === 'household' && response.status === 422)
        throw new Error(
            'Use two different names with letters, spaces, numbers, apostrophes, full stops or hyphens. Keep each partner’s own label.',
        );
    if (!response.ok)
        throw new Error(
            response.status === 422
                ? 'Check the amounts, names and dates.'
                : 'Huisie could not finish that request. Refresh to check your plan.',
        );
    const result = await response.json();
    if (result.error) throw new Error(result.error);
    return result;
}
