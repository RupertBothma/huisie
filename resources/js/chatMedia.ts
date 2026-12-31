export type Media = { voice: string; seconds: number } | { photo: string };

export async function prepare(file: Blob): Promise<Media> {
    if (!file.size || file.size > 10 * 1024 * 1024) throw new Error('Choose a file up to 10 MB.');
    if (['image/jpeg', 'image/png', 'image/webp'].includes(file.type)) {
        const image = await createImageBitmap(file);
        try {
            const canvas = document.createElement('canvas');
            const scale = Math.min(1, 1280 / Math.max(image.width, image.height));
            canvas.width = Math.max(1, Math.round(image.width * scale));
            canvas.height = Math.max(1, Math.round(image.height * scale));
            const ctx = canvas.getContext('2d')!;
            ctx.fillStyle = 'white';
            ctx.fillRect(0, 0, canvas.width, canvas.height);
            ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
            const photo = canvas.toDataURL('image/jpeg', 0.78).split(',')[1];
            if (!photo || photo.length > 1266000) throw new Error('Crop the screenshot and try again.');
            return { photo };
        } finally {
            image.close();
        }
    }
    if (!file.type.startsWith('audio/')) throw new Error('Choose a voice note, JPEG, PNG or WebP.');
    // Decode the browser's own recording format before sending mono PCM to Deepgram.
    const decoded = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(await file.arrayBuffer());
    if (decoded.duration > 31 || decoded.duration < 0.1) throw new Error('Choose a voice note up to 30 seconds.');
    const length = Math.min(480000, decoded.length);
    const context = new OfflineAudioContext(1, length, 16000);
    const source = context.createBufferSource();
    source.buffer = decoded;
    source.connect(context.destination);
    source.start();
    const samples = (await context.startRendering()).getChannelData(0);
    const data = new Uint8Array(length * 2);
    const view = new DataView(data.buffer);
    for (let i = 0; i < length; i++)
        view.setInt16(i * 2, Math.round(Math.max(-1, Math.min(1, samples[i])) * 32767), true);
    let bytes = '';
    for (let i = 0; i < data.length; i += 8192) bytes += String.fromCharCode(...data.subarray(i, i + 8192));
    return { voice: btoa(bytes), seconds: Math.ceil(length / 16000) };
}
