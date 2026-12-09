import { describe, it, expect } from 'vitest';
import { Client, scope, type Scheduler } from './client';
import { conversation as target } from './conversation';
import type { Transport } from './transport';
import type { Request } from './generated/Request';
import type { Response } from './generated/Response';
import type { PreparedUpload } from './generated/PreparedUpload';
import type { Message } from './generated/Message';

function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: Error) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
// Drain the transport codec and follow-up command continuations without advancing timers.
async function microtasks() { for (let i = 0; i < 8; i++) await Promise.resolve(); }
const message = (id: number, text = `message ${id}`): Message => ({ id, text, summary: text, spans: [], links: [], sender: 'Synthetic', timestamp: 1, outgoing: false, attachment: null, photo: false, dimensions: null, avatar: null, thumbnail: null, playback: null, audio: null, spoiler: false, spoiler_token: null, revealed_thumbnail: null, ephemeral: false, reply_to: null, reply_preview: null, edited: false, pinned: false, forwarded: false, reactions: [], can_edit: false, can_delete: false, can_reply: true, can_forward: true, topic: null, album: null });
const page = (chat: string, ids: number[], older = false): Extract<Response, { kind: 'history_window' }> => ({ kind: 'history_window', account: 'demo', chat: target(chat), messages: ids.map((id) => message(id)), has_older: older, has_newer: false, anchor: null, read: { revision: '1', cursor: 0, unread: 0, marked: false }, topic_state: null });
class ManualScheduler implements Scheduler {
  next = 0;
  jobs = new Map<number, { work: () => Promise<void>; delay: number }>();
  set(work: () => Promise<void>, delay: number) { const id = ++this.next; this.jobs.set(id, { work, delay }); return id; }
  clear(handle: unknown) { this.jobs.delete(handle as number); }
  fire() { const entry = this.jobs.entries().next().value; if (!entry) throw new Error('No retry scheduled'); this.jobs.delete(entry[0]); return entry[1].work(); }
  get delay() { return this.jobs.values().next().value?.delay; }
}
function setup(autoCleanup = true) {
  const pending: { request: Request; connection?: string; result: ReturnType<typeof deferred<Response>> }[] = [];
  const transport: Transport = { call(request, connection) { const result = deferred<Response>(); pending.push({ request, connection, result }); if (autoCleanup && (request.kind === 'release_uploads' || request.kind === 'cancel_upload_preparation')) result.resolve({ kind: 'done' }); return result.promise; } };
  let nonce = 41n; const clock = new ManualScheduler(); const client = new Client(transport, () => `${++nonce}`, clock); client.value.account = 'demo';
  return { client, pending, clock };
}

describe('account and conversation ownership', () => {
  it('routes an old history response to its original chat after a switch', async () => {
    const { client, pending } = setup();
    const a = client.selectChat('1'); const b = client.selectChat('2');
    pending[1].result.resolve(page('2', [20])); await b;
    pending[0].result.resolve(page('1', [10])); await a;
    expect(client.value.chat).toBe('2');
    expect([...client.history('demo', '2').messages.keys()]).toEqual([20]);
    expect([...client.history('demo', '1').messages.keys()]).toEqual([10]);
  });
  it('rejects a response stamped with another account or chat', async () => {
    const { client, pending } = setup(); const load = client.selectChat('1');
    pending[0].result.resolve({ ...page('1', [12]), account: 'other' } as Response); await load;
    expect(client.history('demo', '1').messages.size).toBe(0);
  });
  it('drops obsolete pagination after a newer snapshot and deduplicates overlaps', async () => {
    const { client, pending } = setup();
    const initial = client.selectChat('1'); pending[0].result.resolve(page('1', [40, 41], true)); await initial;
    const older = client.load('demo', '1', true);
    const fresh = client.load('demo', '1');
    pending[2].result.resolve(page('1', [41, 42], true)); await fresh;
    pending[1].result.resolve(page('1', [39, 40], true)); await older;
    expect([...client.history('demo', '1').messages.keys()]).toEqual([40, 41, 42]);
    const next = client.load('demo', '1', true); pending[3].result.resolve(page('1', [39, 40], false)); await next;
    expect(client.history('demo', '1').messages.size).toBe(4);
  });
  it('retains a newer draft and puts a late send in its original chat exactly once', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.setDraft('send this');
    const send = client.send(); client.setDraft('new draft');
    client.value.chat = '2'; client.setDraft('other chat draft');
    pending[0].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(99)] }); await send;
    expect(client.history('demo', '1').draft).toBe('new draft');
    expect(client.history('demo', '2').draft).toBe('other chat draft');
    expect(client.history('demo', '2').messages.size).toBe(0);
    expect(client.history('demo', '1').messages.size).toBe(1);
  });
  it('keeps the send identity on an uncertain delivery and prevents double submission', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.setDraft('retry');
    const first = client.send(); await client.send(); expect(pending).toHaveLength(1);
    pending[0].result.reject(new Error('uncertain delivery')); await first;
    const retry = client.send();
    expect(pending[1].request).toEqual(pending[0].request);
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(99)] }); await retry;
    expect(client.history('demo', '1').draft).toBe('');
  });
  it('does not lose a completed send when an older snapshot arrives afterwards', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.history('demo', '1').messages.set(10, message(10));
    const load = client.load('demo', '1'); client.setDraft('new'); const send = client.send();
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(11)] }); await send;
    pending[0].result.resolve(page('1', [10])); await load;
    expect([...client.history('demo', '1').messages.keys()].sort()).toEqual([10, 11]);
  });
  it('removes a deleted latest message on refresh and resets disjoint old pages', async () => {
    const { client, pending } = setup(); const history = client.history('demo', '1');
    history.messages = new Map([1, 40, 41].map((id) => [id, message(id)]));
    const refresh = client.load('demo', '1'); pending[0].result.resolve(page('1', [40])); await refresh;
    expect([...history.messages.keys()]).toEqual([40]);
    const next = client.load('demo', '1'); pending[1].result.resolve(page('1', [90, 91], true)); await next;
    expect([...history.messages.keys()]).toEqual([90, 91]);
  });
});

const upload = (token: string, identity = token): PreparedUpload => ({ token, identity, name: `${identity}.txt`, size: 16, upload_kind: 'file' });
const prepared = (files: PreparedUpload[], cancelled = false): Response => ({ kind: 'prepared', account: 'demo', chat: target('1'), files, cancelled });

describe('immutable attachment drafts and retries', () => {
  it('routes late picker results to the original account/chat', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    const choosing = client.chooseUploads('file');
    client.value.account = 'demo-work'; client.value.chat = '2';
    pending[0].result.resolve(prepared([upload('a')])); await choosing;
    expect(client.history('demo', '1').uploads.map((file) => file.token)).toEqual(['a']);
    expect(client.history('demo-work', '2').uploads).toEqual([]);
  });
  it('keeps the existing attachment draft when the native picker is cancelled', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.history('demo', '1').uploads = [upload('old')];
    const choosing = client.chooseUploads('photo'); pending[0].result.resolve(prepared([], true)); await choosing;
    expect(client.history('demo', '1').uploads.map((file) => file.token)).toEqual(['old']);
  });
  it('releases cancelled preparation results without replacing a newer preparation', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    const old = client.chooseUploads('file'); client.cancelPreparation();
    const current = client.chooseUploads('file');
    pending[0].result.resolve(prepared([upload('obsolete')])); await old;
    expect(client.history('demo', '1').preparing).toBe(true);
    expect(pending.some((item) => item.request.kind === 'release_uploads' && item.request.tokens.includes('obsolete'))).toBe(true);
    pending[2].result.resolve(prepared([upload('new')])); await current;
    expect(client.history('demo', '1').uploads.map((file) => file.token)).toEqual(['new']);
  });
  it('retains album IDs for identical bytes reselected through new IPC tokens', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.setDraft('caption');
    client.history('demo', '1').uploads = [upload('old-a', 'bytes-a'), upload('old-b', 'bytes-b')];
    const first = client.send(); pending[0].result.reject(new Error('uncertain delivery')); await first;
    const choosing = client.chooseUploads('file'); pending[1].result.resolve(prepared([upload('new-a', 'bytes-a'), upload('new-b', 'bytes-b')])); await choosing;
    const second = client.send();
    const firstRequest = pending[0].request; const secondRequest = pending[3].request;
    expect(firstRequest.kind).toBe('send'); expect(secondRequest.kind).toBe('send');
    if (firstRequest.kind !== 'send' || secondRequest.kind !== 'send') throw new Error('Unexpected request');
    expect(secondRequest.submission.nonces).toEqual(firstRequest.submission.nonces);
    expect(secondRequest.submission.uploads).toEqual(['new-a', 'new-b']);
    expect(new Set(secondRequest.submission.nonces).size).toBe(2);
    pending[3].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(100), message(101)] }); await second;
    expect(client.history('demo', '1').uploads).toEqual([]);
  });
  it('changes IDs when attachment order changes after uncertain delivery', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    client.history('demo', '1').uploads = [upload('a'), upload('b')];
    const first = client.send(); pending[0].result.reject(new Error('uncertain')); await first;
    client.moveUpload(0, 1); const second = client.send();
    const firstRequest = pending[0].request; const secondRequest = pending[1].request;
    if (firstRequest.kind !== 'send' || secondRequest.kind !== 'send') throw new Error('Unexpected request');
    expect(secondRequest.submission.nonces).not.toEqual(firstRequest.submission.nonces);
    expect(secondRequest.submission.uploads).toEqual(['b', 'a']);
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(102), message(103)] }); await second;
  });
  it('keeps a newer caption and attachment selection after an old send completes', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.setDraft('old caption'); client.history('demo', '1').uploads = [upload('old')];
    const send = client.send(); client.setDraft('new caption'); const choosing = client.chooseUploads('file');
    pending[1].result.resolve(prepared([upload('new')])); await choosing;
    pending[0].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(100)] }); await send;
    expect(client.history('demo', '1').draft).toBe('new caption');
    expect(client.history('demo', '1').uploads.map((file) => file.token)).toEqual(['new']);
  });
});


describe('reply drafts and confirmed deletion', () => {
  it('preserves a newer reply and routes a late acknowledgement to its original chat', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    client.replyTo(message(10)); client.setDraft('reply body');
    const sending = client.send();
    const request = pending[0].request; if (request.kind !== 'send') throw new Error('Unexpected request');
    expect(request.submission.reply_to).toBe(10);
    client.replyTo(message(11)); client.setDraft('new reply body');
    client.value.chat = '2'; client.replyTo(message(20));
    pending[0].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [{ ...message(100), reply_to: 10 }] }); await sending;
    expect(client.history('demo', '1').reply?.id).toBe(11);
    expect(client.history('demo', '1').draft).toBe('new reply body');
    expect(client.history('demo', '2').reply?.id).toBe(20);
    expect(client.history('demo', '2').messages.size).toBe(0);
  });
  it('retains IDs on a reply retry and changes them when its source changes', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.replyTo(message(10)); client.setDraft('reply');
    const first = client.send(); pending[0].result.reject(new Error('uncertain')); await first;
    const retry = client.send(); expect(pending[1].request).toEqual(pending[0].request);
    pending[1].result.reject(new Error('uncertain')); await retry;
    client.replyTo(message(11)); const changed = client.send();
    const a = pending[1].request; const b = pending[2].request;
    if (a.kind !== 'send' || b.kind !== 'send') throw new Error('Unexpected request');
    expect(b.submission.nonces).not.toEqual(a.submission.nonces);
    expect(b.submission.reply_to).toBe(11);
    pending[2].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(100)] }); await changed;
    expect(client.history('demo', '1').reply).toBeNull();
  });
  it('does not resurrect a confirmed deletion through late history, pagination or send responses', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; const history = client.history('demo', '1');
    history.messages = new Map([10, 11].map((id) => [id, message(id)])); history.hasOlder = true;
    client.replyTo(message(10)); client.setDraft('still here');
    const loading = client.load('demo', '1');
    const removing = client.deleteMessage('demo', '1', 10);
    client.value.account = 'demo-work'; client.value.chat = '2';
    pending[1].result.resolve({ kind: 'deleted', account: 'demo', chat: target('1'), message: 10 }); expect(await removing).toBe(true);
    pending[0].result.resolve(page('1', [10, 11], true)); await loading;
    expect(history.messages.has(10)).toBe(false); expect(history.reply).toBeNull(); expect(history.draft).toBe('still here');
    const older = client.load('demo', '1', true); pending[2].result.resolve(page('1', [9, 10], false)); await older;
    expect([...history.messages.keys()].sort((a, b) => a - b)).toEqual([9, 11]);
    expect(client.history('demo-work', '2').deleted.size).toBe(0);
    client.value.account = 'demo'; client.value.chat = '1';
    const sending = client.send(); pending[3].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(10)] }); await sending;
    expect(history.messages.has(10)).toBe(false);
  });
  it('rejects mismatched deletion acknowledgements and prevents duplicate requests', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; const history = client.history('demo', '1'); history.messages.set(10, message(10));
    client.replyTo(message(10)); client.setDraft('kept');
    const removing = client.deleteMessage('demo', '1', 10);
    expect(await client.deleteMessage('demo', '1', 10)).toBe(false); expect(pending).toHaveLength(1);
    pending[0].result.resolve({ kind: 'deleted', account: 'other', chat: target('1'), message: 10 }); expect(await removing).toBe(false);
    expect(history.messages.has(10)).toBe(true); expect(history.reply?.id).toBe(10); expect(history.draft).toBe('kept'); expect(history.deleted.size).toBe(0);
    const failed = client.deleteMessage('demo', '1', 10); pending[1].result.reject(new Error('permission changed')); expect(await failed).toBe(false);
    expect(history.deleting.size).toBe(0); expect(history.messages.has(10)).toBe(true);
  });
});


describe('scoped photo previews', () => {
  it('does not open a late photo after changing chats and returning', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    const preview = client.preview(message(10));
    const other = client.selectChat('2'); pending[1].result.resolve(page('2', [20])); await other;
    const back = client.selectChat('1'); pending[2].result.resolve(page('1', [10])); await back;
    pending[0].result.resolve({ kind: 'preview', token: 'obsolete' }); await preview;
    expect(client.value.photo).toBeNull(); expect(client.value.photoLoading).toBe(false);
  });
  it('keeps the newest preview and ignores a late failure from the previous request', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    const first = client.preview(message(10)); const second = client.preview(message(11));
    pending[1].result.resolve({ kind: 'preview', token: 'current' }); await second;
    pending[0].result.reject(new Error('obsolete failure')); await first;
    expect(client.value.photo?.token).toBe('current'); expect(client.history('demo', '1').error).toBe('');
  });
  it('lets Escape or account switching invalidate an outstanding preview', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    const preview = client.preview(message(10)); client.closePhoto();
    pending[0].result.resolve({ kind: 'preview', token: 'cancelled' }); await preview;
    expect(client.value.photo).toBeNull();
    const next = client.preview(message(10)); const connecting = client.connect('demo-work');
    pending[2].result.resolve({ kind: 'connection', account: 'demo-work', connection: '1', step: 'phone' }); await connecting;
    pending[1].result.resolve({ kind: 'preview', token: 'other-account' }); await next;
    expect(client.value.photo).toBeNull(); expect(client.value.photoLoading).toBe(false);
  });
});


describe('formatted drafts and acknowledged edits', () => {
  it('uses canonical formatting in retry IDs and preserves newer formatting after an acknowledgement', async () => {
    const { client, pending } = setup(); client.value.chat = '1';
    client.setFormattedDraft({ text: 'styled', spans: [{ start: 0, end: 6, style: 'bold' }] });
    const first = client.send(); pending[0].result.reject(new Error('uncertain')); await first;
    client.setFormattedDraft({ text: 'styled', spans: [{ start: 0, end: 3, style: 'bold' }, { start: 3, end: 6, style: 'bold' }] });
    const same = client.send(); expect(pending[1].request).toEqual(pending[0].request); pending[1].result.reject(new Error('uncertain')); await same;
    client.setFormattedDraft({ text: 'styled', spans: [{ start: 0, end: 6, style: 'italic' }] }); const changed = client.send();
    const a = pending[0].request; const b = pending[2].request;
    if (a.kind !== 'send' || b.kind !== 'send') throw new Error('Unexpected request');
    expect(b.submission.nonces).not.toEqual(a.submission.nonces);
    client.setFormattedDraft({ text: 'new draft', spans: [{ start: 0, end: 3, style: 'code' }] });
    pending[2].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(100)] }); await changed;
    expect(client.history('demo', '1').styles).toEqual([{ start: 0, end: 3, style: 'code' }]);
  });
  it('keeps an edit against older history but accepts a later fresh server update', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; const history = client.history('demo', '1'); history.messages.set(10, message(10, 'old'));
    const old = client.load('demo', '1'); const edit = client.editMessage('demo', '1', 10, { text: 'edited', spans: [] });
    client.value.account = 'demo-work'; client.value.chat = '2';
    pending[1].result.resolve({ kind: 'edited', account: 'demo', chat: target('1'), message: message(10, 'edited') }); expect(await edit).toBe(true);
    pending[0].result.resolve(page('1', [10])); await old;
    expect(history.messages.get(10)?.text).toBe('edited'); expect(client.history('demo-work', '2').messages.size).toBe(0);
    const fresh = client.load('demo', '1'); pending[2].result.resolve({ ...page('1', []), messages: [message(10, 'newer from server')] }); await fresh;
    expect(history.messages.get(10)?.text).toBe('newer from server');
  });
  it('protects an edited message from a delayed duplicate-send response even across refresh', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.setDraft('uncertain old submission');
    const sending = client.send(); const editing = client.editMessage('demo', '1', 10, { text: 'edited', spans: [] });
    pending[1].result.resolve({ kind: 'edited', account: 'demo', chat: target('1'), message: message(10, 'edited') }); await editing;
    const refresh = client.load('demo', '1'); pending[2].result.resolve({ ...page('1', []), messages: [message(10, 'latest server text')] }); await refresh;
    pending[0].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(10, 'old cached send')] }); await sending;
    expect(client.history('demo', '1').messages.get(10)?.text).toBe('latest server text');
  });
  it('does not resurrect a deletion with a late edit and rejects an unrelated acknowledgement', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; const history = client.history('demo', '1'); history.messages.set(10, message(10));
    const editing = client.editMessage('demo', '1', 10, { text: 'edited', spans: [] }); const deleting = client.deleteMessage('demo', '1', 10);
    pending[1].result.resolve({ kind: 'deleted', account: 'demo', chat: target('1'), message: 10 }); await deleting;
    pending[0].result.resolve({ kind: 'edited', account: 'demo', chat: target('1'), message: message(10, 'late') }); await editing;
    expect(history.messages.has(10)).toBe(false); expect(history.changes.has(10)).toBe(false);
    const wrong = client.editMessage('demo', '1', 11, { text: 'kept', spans: [] });
    pending[2].result.resolve({ kind: 'edited', account: 'other', chat: target('1'), message: message(11, 'wrong') }); expect(await wrong).toBe(false);
    expect(history.messages.has(11)).toBe(false); expect(history.editing.size).toBe(0);
  });
});


const connection = (id: string, step: 'authorized' | 'phone' = 'authorized'): Response => ({ kind: 'connection', account: 'demo', connection: id, step });
const chatsResponse: Response = { kind: 'dialogs', account: 'demo', snapshot:{revision:'1',folders:[],folder_error:null,chats: [{ id: '1', title: 'Synthetic', preview: '', avatar: null, thumbnail: null, unread: 0, unread_mark: false, last_message_id: 0, archived: false, can_write: true, forum: false, pinned: false, muted:false,saved_messages:false,last_activity:1,chat_kind:'group',read_revision:'0' }] } };
const failure = (id: string) => ({ account: 'demo', connection: id, failed: true, reconnecting: false, revision: '0', error: 'synthetic disconnect' });

describe('connection generations and bounded automatic retries', () => {
  it('recovers without a login and preserves selected chat, formatted draft, reply and immutable files', async () => {
    const { client, pending, clock } = setup();
    const initial = client.connect('demo'); pending[0].result.resolve(connection('1')); await microtasks(); pending[1].result.resolve(chatsResponse); await initial;
    client.value.chat = '1'; client.setFormattedDraft({ text: 'keep body', spans: [{ start: 0, end: 4, style: 'bold' }] }); client.replyTo(message(10)); const history = client.history('demo', '1'); history.uploads = [upload('snapshot')];
    await client.update(failure('1')); expect(clock.delay).toBe(1000); expect(client.value.accountStates.get('demo')?.failed).toBe(true);
    await client.update({ ...failure('1'), failed: false, error: null }); expect(client.value.accountStates.get('demo')?.failed).toBe(true);
    const retry = clock.fire(); pending[2].result.resolve(connection('2')); await microtasks();
    expect(pending[3].connection).toBe('2'); pending[3].result.resolve(chatsResponse); await microtasks(); await microtasks();
    pending[4].result.resolve(page('1', [10])); await retry;
    expect(client.value.chat).toBe('1'); expect(history.draft).toBe('keep body'); expect(history.styles[0].style).toBe('bold'); expect(history.reply?.id).toBe(10); expect(history.uploads[0].token).toBe('snapshot');
    expect(client.value.accountStates.get('demo')?.connection).toBe('2'); expect(client.value.accountStates.get('demo')?.failed).toBe(false); expect(clock.jobs.size).toBe(0);
    const send = client.send(); expect(pending[5].connection).toBe('2'); pending[5].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(101)] }); await send;
  });
  it('uses one retry timer with bounded delay and stops it on account switch or disposal', async () => {
    const { client, pending, clock } = setup();
    let attempt = client.connect('demo'); pending[0].result.reject(new Error('offline')); await attempt;
    for (const [index, delay] of [1000, 2000, 4000, 8000, 16000, 30000, 30000].entries()) {
      expect(clock.jobs.size).toBe(1); expect(clock.delay).toBe(delay);
      attempt = clock.fire(); pending[index + 1].result.reject(new Error('offline')); await attempt;
    }
    const switched = client.connect('demo-work'); expect(clock.jobs.size).toBe(0);
    pending.at(-1)!.result.resolve({ kind: 'connection', account: 'demo-work', connection: '9', step: 'phone' }); await switched;
    const failed = client.connect('demo'); pending.at(-1)!.result.reject(new Error('offline')); await failed;
    expect(clock.jobs.size).toBe(1); client.dispose(); expect(clock.jobs.size).toBe(0);
    const count = pending.length; await client.connect('demo'); expect(pending).toHaveLength(count);
  });
  it('does not let a late authorized response resurrect a worker that failed before connect returned', async () => {
    const { client, pending, clock } = setup(); const opening = client.connect('demo');
    await client.update(failure('1')); pending[0].result.resolve(connection('1')); await opening;
    expect(client.value.accountStates.get('demo')?.failed).toBe(true); expect(clock.jobs.size).toBe(1); expect(pending).toHaveLength(1);
    const retry = clock.fire(); pending[1].result.resolve(connection('2', 'phone')); await retry;
    expect(client.value.accountStates.get('demo')?.step).toBe('phone'); expect(clock.jobs.size).toBe(0);
    await client.update(failure('1')); expect(client.value.accountStates.get('demo')?.failed).toBe(false); expect(clock.jobs.size).toBe(0);
  });
  it('clears an expired authentication realm and discards its late history/send results', async () => {
    const { client, pending, clock } = setup(); const opening = client.connect('demo'); pending[0].result.resolve(connection('1')); await microtasks(); pending[1].result.resolve(chatsResponse); await opening;
    client.value.chat = '1'; client.setDraft('old account draft'); const history = client.history('demo', '1');
    const loading = client.load('demo', '1'); const sending = client.send();
    const renewing = client.reconnect(); pending[4].result.resolve(connection('2', 'phone')); await renewing;
    expect(client.value.histories.has('["demo","1"]')).toBe(false); expect(client.value.chat).toBe(''); expect(client.value.accountStates.get('demo')?.realm).toBe(1);
    pending[2].result.resolve(page('1', [10])); pending[3].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(100)] }); await Promise.all([loading, sending]);
    expect(client.value.histories.has('["demo","1"]')).toBe(false); expect(history.draft).toBe('old account draft');
    const login = client.login('synthetic'); expect(pending[5].connection).toBe('2'); pending[5].result.reject(new Error('invalid synthetic code')); await login;
    expect(clock.jobs.size).toBe(0); // Credentials are never automatically resubmitted.
  });
});


describe('local attachment cleanup during connection failure', () => {
  it('coalesces releases, retries a refused cleanup and revokes only the original draft tokens', async () => {
    const { client, pending, clock } = setup(false); client.value.chat = '1';
    client.history('demo', '1').uploads = [upload('a'), upload('b')];
    client.removeUpload(0); client.removeUpload(0);
    expect(pending).toHaveLength(1); expect(pending[0].connection).toBeUndefined();
    client.value.chat = '2'; client.history('demo', '2').uploads = [upload('c')]; client.removeUpload(0);
    pending[0].result.reject(new Error('data slots busy'));
    await microtasks(); await microtasks(); await microtasks();
    expect(clock.jobs.size).toBe(1); expect(clock.delay).toBe(1000);
    const retry = clock.fire();
    expect(pending[1].request).toEqual({ kind: 'release_uploads', account: 'demo', chat: target('1'), tokens: ['a', 'b'] });
    pending[1].result.resolve({ kind: 'done' }); await microtasks();
    expect(pending[2].request).toEqual({ kind: 'release_uploads', account: 'demo', chat: target('2'), tokens: ['c'] });
    pending[2].result.resolve({ kind: 'done' }); await retry;
    expect(clock.jobs.size).toBe(0); expect(client.history('demo', '1').uploads).toEqual([]);
    expect(client.history('demo', '2').error).toBe('');
  });
  it('drains a release enqueued while the previous cleanup promise is settling and stops on disposal', async () => {
    const { client, pending, clock } = setup(false); client.value.chat = '1';
    const history = client.history('demo', '1'); history.uploads = [upload('a'), upload('b')];
    client.removeUpload(0);
    pending[0].result.resolve({ kind: 'done' });
    // Drain the worker, but enqueue before its outer finally clears cleanup.
    await microtasks(); client.removeUpload(0);
    await microtasks(); await microtasks();
    if (pending.length === 1) {
      expect(clock.jobs.size).toBe(1); const retry = clock.fire();
      pending[1].result.reject(new Error('still busy')); await retry;
    } else {
      pending[1].result.reject(new Error('still busy')); await microtasks(); await microtasks(); await microtasks();
    }
    expect(clock.jobs.size).toBe(1); client.dispose(); expect(clock.jobs.size).toBe(0);
    const count = pending.length; client.removeUpload(0); expect(pending).toHaveLength(count);
  });
});


describe('independent pin/reaction acknowledgements', () => {
  const pinned = (value: boolean): Response => ({ kind: 'message_pinned', account: 'demo', chat: target('1'), message: 10, pinned: value });
  const reacted = (): Response => ({ kind: 'reactions', account: 'demo', chat: target('1'), message: 10, reactions: [{ emoji: '👍', count: 1, chosen: true }] });
  it('keeps pin/reactions through a late edit and old history without losing newer text', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; const history = client.history('demo', '1'); history.messages.set(10, message(10, 'old'));
    const loading = client.load('demo', '1'); const editing = client.editMessage('demo', '1', 10, { text: 'edited', spans: [] });
    const pin = client.markMessage('demo', '1', 10, { pinned: true }); pending[2].result.resolve(pinned(true)); await pin;
    const reaction = client.markMessage('demo', '1', 10, { emoji: '👍' }); pending[3].result.resolve(reacted()); await reaction;
    pending[1].result.resolve({ kind: 'edited', account: 'demo', chat: target('1'), message: { ...message(10, 'edited'), edited: true } }); await editing;
    pending[0].result.resolve(page('1', [10])); await loading;
    expect(history.messages.get(10)).toMatchObject({ text: 'edited', pinned: true, reactions: [{ emoji: '👍', chosen: true }] });
    client.setDraft('uncertain submission'); const sending = client.send();
    const fresh = client.load('demo', '1'); pending[5].result.resolve({ ...page('1', []), messages: [{ ...message(10, 'server newer'), pinned: false, forwarded: false, reactions: [{ emoji: '❤️', count: 2, chosen: false }] }] }); await fresh;
    pending[4].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [message(10, 'stale send')] }); await sending;
    expect(history.messages.get(10)).toMatchObject({ text: 'server newer', pinned: false, forwarded: false, reactions: [{ emoji: '❤️', count: 2 }] });
  });
  it('merges only acknowledged fields into the original chat and prevents duplicate toggles or automatic retries', async () => {
    const { client, pending, clock } = setup(); client.value.chat = '1'; const history = client.history('demo', '1'); history.messages.set(10, message(10));
    const reaction = client.markMessage('demo', '1', 10, { emoji: '👍' });
    expect(await client.markMessage('demo', '1', 10, { emoji: '👍' })).toBe(false); expect(pending).toHaveLength(1);
    const editing = client.editMessage('demo', '1', 10, { text: 'new text', spans: [] }); pending[1].result.resolve({ kind: 'edited', account: 'demo', chat: target('1'), message: message(10, 'new text') }); await editing;
    client.value.account = 'demo-work'; client.value.chat = '2'; pending[0].result.resolve(reacted()); await reaction;
    expect(history.messages.get(10)?.text).toBe('new text'); expect(history.messages.get(10)?.reactions[0].chosen).toBe(true); expect(client.history('demo-work', '2').messages.size).toBe(0);
    const uncertain = client.markMessage('demo', '1', 10, { emoji: '👍' }); pending[2].result.reject(new Error('uncertain delivery')); expect(await uncertain).toBe(false);
    expect(clock.jobs.size).toBe(0); expect(history.marking.size).toBe(0); expect(history.messages.get(10)?.reactions[0].chosen).toBe(true);
  });
  it('does not resurrect deletion or accept unrelated action responses', async () => {
    const { client, pending } = setup(); const history = client.history('demo', '1'); history.messages.set(10, message(10));
    const pin = client.markMessage('demo', '1', 10, { pinned: true }); const deleting = client.deleteMessage('demo', '1', 10);
    pending[1].result.resolve({ kind: 'deleted', account: 'demo', chat: target('1'), message: 10 }); await deleting;
    pending[0].result.resolve(pinned(true)); await pin; expect(history.messages.has(10)).toBe(false); expect(history.changes.has(10)).toBe(false);
    const wrong = client.markMessage('demo', '1', 11, { pinned: true }); pending[2].result.resolve(pinned(true)); expect(await wrong).toBe(false); expect(history.changes.has(11)).toBe(false);
  });
});


async function forwardSetup() {
  const env = setup(); const opening = env.client.connect('demo'); env.pending[0].result.resolve(connection('1')); await microtasks();
  const base = chatsResponse.kind === 'dialogs' ? chatsResponse.snapshot.chats[0] : (() => { throw new Error(); })();
  env.pending[1].result.resolve({ kind: 'dialogs', account: 'demo', snapshot:{revision:'1',folders:[],folder_error:null,chats: [base, { ...base, id: '2' }, { ...base, id: '3' }, { ...base, id: '4', can_write: false }, { ...base, id: '5', forum: true }] } }); await opening;
  env.pending.length = 0; env.client.value.chat = '1'; env.client.history('demo', '1').messages.set(10, message(10, 'source'));
  const choose = (destination = '2') => { env.client.beginForward(message(10, 'source')); env.client.value.forward!.destination = destination; };
  return { ...env, choose };
}
const forwarded = (request: Request, id = 100): Extract<Response, { kind: 'forwarded' }> => {
  if (request.kind !== 'forward_message') throw new Error('Unexpected forwarding request');
  return { kind: 'forwarded', account: request.account, source: request.source, original: request.message, destination: request.destination, nonce: request.nonce, message: { ...message(id, 'source'), forwarded: true } };
};
describe('scoped forwarding and uncertain retries', () => {
  it('routes a late acknowledgement to its captured destination without changing drafts or an older history result', async () => {
    const { client, pending, choose } = await forwardSetup(); const target = client.history('demo', '2');
    target.draft = 'destination draft'; target.styles = [{ start: 0, end: 3, style: 'bold' }]; target.reply = message(20); target.uploads = [upload('keep')];
    const loading = client.load('demo', '2'); choose(); const delivery = client.forwardTo();
    client.closeForward(); client.value.account = 'demo-work'; client.value.chat = '9';
    pending[1].result.resolve(forwarded(pending[1].request)); expect(await delivery).toBe(true);
    pending[0].result.resolve(page('2', [])); await loading;
    expect([...target.messages.keys()]).toEqual([100]); expect(target.messages.get(100)?.forwarded).toBe(true);
    expect(target.draft).toBe('destination draft'); expect(target.styles[0].style).toBe('bold'); expect(target.reply?.id).toBe(20); expect(target.uploads[0].token).toBe('keep');
    expect(client.history('demo', '1').messages.size).toBe(1); expect(client.history('demo-work', '9').messages.size).toBe(0); expect(client.value.account).toBe('demo-work'); expect(target.sending).toBe(false);
  });
  it('retains retry IDs across dialog/account changes and destination changes, and never retries automatically', async () => {
    const { client, pending, clock, choose } = await forwardSetup(); choose(); const first = client.forwardTo();
    expect(await client.forwardTo()).toBe(false); expect(pending).toHaveLength(1); pending[0].result.reject(new Error('uncertain')); await first;
    client.closeForward(); client.value.account = 'demo-work'; client.value.chat = '9'; client.value.account = 'demo'; client.value.chat = '1'; choose();
    const retry = client.forwardTo(); expect(pending[1].request).toEqual(pending[0].request); pending[1].result.reject(new Error('uncertain')); await retry;
    choose('3'); const other = client.forwardTo(); const a = pending[0].request; const b = pending[2].request;
    if (a.kind !== 'forward_message' || b.kind !== 'forward_message') throw new Error(); expect(b.nonce).not.toBe(a.nonce);
    pending[2].result.resolve(forwarded(b)); await other;
    choose(); const back = client.forwardTo(); expect(pending[3].request).toEqual(a); pending[3].result.resolve(forwarded(a)); await back;
    expect(clock.jobs.size).toBe(0); expect(client.value.forward).toBeNull();
    choose(); const intentional = client.forwardTo(); expect(pending[4].request).not.toEqual(a); pending[4].result.resolve(forwarded(pending[4].request, 101)); await intentional;
  });
  it('does not resurrect a destination deletion or accept a mismatched receipt and blocks unavailable destinations', async () => {
    const { client, pending, choose } = await forwardSetup();
    for (const id of ['4', '5', 'missing']) { choose(id); expect(await client.forwardTo()).toBe(false); } expect(pending).toHaveLength(0);
    choose(); const bad = client.forwardTo(); const response = forwarded(pending[0].request); if (response.kind !== 'forwarded') throw new Error();
    pending[0].result.resolve({ ...response, destination: target('3') }); expect(await bad).toBe(false); expect(client.history('demo', '2').messages.size).toBe(0);
    choose(); const retry = client.forwardTo(); client.history('demo', '2').deleted.add(100); pending[1].result.resolve(forwarded(pending[1].request)); await retry;
    expect(client.history('demo', '2').messages.has(100)).toBe(false);
    client.beginForward({ ...message(10), ephemeral: true }); expect(client.value.forward).toBeNull();
  });
  it('discards late receipts after authorization expiry and clears the prior retry identity', async () => {
    const { client, pending, choose } = await forwardSetup(); choose(); const delivery = client.forwardTo();
    const expiry = client.reconnect(); pending[1].result.resolve(connection('2', 'phone')); await expiry;
    expect(client.value.forward).toBeNull(); expect(client.value.histories.size).toBe(0);
    pending[0].result.resolve(forwarded(pending[0].request)); expect(await delivery).toBe(false); expect(client.value.histories.size).toBe(0);
  });
});

const topic = (id: number, closed = false) => ({ id, title: `Synthetic topic ${id}`, unread: 0, closed, hidden: false, pinned: id === 1, mine: false });
const topicPage = (ids: number[], next: Extract<Response, { kind: 'topics' }>['next'] = null): Extract<Response, { kind: 'topics' }> => ({ kind: 'topics', account: 'demo', forum: '5', cursor: null, topics: ids.map((id) => topic(id)), next, permissions: { create: true, manage: true, delete_messages: true } });
const topicHistory = (key: string, ids: number[]): Extract<Response, { kind: 'history_window' }> => ({ ...page(key, ids), topic_state: topic(target(key).topic!), messages: ids.map((id) => ({ ...message(id), topic: target(key).topic })) });

describe('forum conversation ownership', () => {
  it('opens a topic list with explicit General and routes late histories and drafts to distinct topics', async () => {
    const { client, pending } = await forwardSetup();
    const root = client.selectChat('5'); expect(pending[0].request.kind).toBe('topics'); pending[0].result.resolve(topicPage([1, 100, 200])); await root;
    const general = client.selectTopic(1); client.setDraft('General draft');
    const other = client.selectChat('5:100'); client.setDraft('Other draft');
    expect(pending[1].request).toEqual({ kind: 'history_window', account: 'demo', chat: target('5:1'), query: { kind: 'open' } });
    pending[2].result.resolve(topicHistory('5:100', [1001])); await other;
    pending[1].result.resolve(topicHistory('5:1', [1002])); await general;
    expect(client.value.chat).toBe('5:100'); expect(client.history('demo', '5:100').draft).toBe('Other draft');
    expect([...client.history('demo', '5:1').messages.keys()]).toEqual([1002]); expect(client.history('demo', '5:1').draft).toBe('General draft');
    const back = client.back(); expect(client.value.chat).toBe('5'); expect(pending[3].request.kind).toBe('topics'); pending[3].result.resolve(topicPage([1, 100])); await back;
  });
  it('rejects history for another topic before mutating messages or metadata', async () => {
    const { client, pending } = setup(); const load = client.selectChat('5:100');
    pending[0].result.resolve({ ...topicHistory('5:100', [10]), messages: [{ ...message(10), topic: 200 }] }); await load;
    expect(client.history('demo', '5:100').messages.size).toBe(0); expect(client.history('demo', '5:100').topic).toBeNull(); expect(client.history('demo', '5:100').error).toContain('тем');
  });
  it('ignores an obsolete topic page, deduplicates IDs and stops a repeated cursor regardless of JSON field order', async () => {
    const { client, pending } = setup(); const cursor = { date: 0, message: 0, topic: 100 };
    const old = client.loadTopics('demo', '5'); const fresh = client.loadTopics('demo', '5');
    pending[1].result.resolve(topicPage([1, 100], cursor)); await fresh;
    pending[0].result.resolve(topicPage([200])); await old; expect([...client.forum('demo', '5').items.keys()]).toEqual([1, 100]);
    const next = client.loadTopics('demo', '5', true);
    pending[2].result.resolve({ ...topicPage([100, 200], { topic: 100, message: 0, date: 0 }), cursor: { topic: 100, date: 0, message: 0 } }); await next;
    expect([...client.forum('demo', '5').items.keys()]).toEqual([1, 100, 200]); expect(client.forum('demo', '5').next).toBeNull(); expect(client.forum('demo', '5').error).toBe('');
  });
  it('binds uncertain forwarding retries and late acknowledgements to a destination topic', async () => {
    const { client, pending, choose } = await forwardSetup();
    client.forum('demo', '5').items = new Map([1, 100, 300].map((id) => [id, topic(id, id === 300)]));
    choose('5'); expect(await client.forwardTo()).toBe(false); choose('5:300'); expect(await client.forwardTo()).toBe(false);
    choose('5:1'); const first = client.forwardTo(); pending[0].result.reject(new Error('uncertain')); await first; const a = pending[0].request;
    choose('5:100'); const other = client.forwardTo(); const b = pending[1].request; expect(b).not.toEqual(a); pending[1].result.resolve({ ...forwarded(b), message: { ...message(102), forwarded: true, topic: 100 } }); await other;
    choose('5:1'); const retry = client.forwardTo(); expect(pending[2].request).toEqual(a); client.value.chat = '5:100';
    pending[2].result.resolve({ ...forwarded(a), message: { ...message(103), forwarded: true, topic: 1 } }); await retry;
    expect(client.value.chat).toBe('5:100'); expect([...client.history('demo', '5:1').messages.keys()]).toEqual([103]); expect([...client.history('demo', '5:100').messages.keys()]).toEqual([102]);
  });
});

describe('topic upload and authorization races', () => {
  it('keeps late preparation and send completion in General after selecting another topic', async () => {
    const { client, pending } = setup(); client.value.chat = '5:1'; client.setDraft('General caption');
    const preparation = client.chooseUploads('file'); expect(pending[0].request.kind).toBe('choose_uploads');
    client.value.chat = '5:100'; client.setDraft('Infrastructure draft');
    pending[0].result.resolve({ kind: 'prepared', account: 'demo', chat: target('5:1'), cancelled: false, files: [upload('general-file')] }); await preparation;
    expect(client.history('demo', '5:100').uploads).toHaveLength(0); expect(client.history('demo', '5:1').uploads[0].token).toBe('general-file');
    client.value.chat = '5:1'; const send = client.send(); client.value.chat = '5:100';
    expect(pending[1].request).toMatchObject({ kind: 'send', chat: target('5:1'), submission: { uploads: ['general-file'] } });
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('5:1'), messages: [{ ...message(110), topic: 1 }] }); await send;
    expect(client.value.chat).toBe('5:100'); expect(client.history('demo', '5:100').draft).toBe('Infrastructure draft'); expect(client.history('demo', '5:100').messages.size).toBe(0);
    expect(client.history('demo', '5:1').draft).toBe(''); expect(client.history('demo', '5:1').messages.has(110)).toBe(true);
    expect(pending[2].request).toEqual({ kind: 'release_uploads', account: 'demo', chat: target('5:1'), tokens: ['general-file'] });
  });
  it('discards a pending topic page after authentication expires and never recreates the old realm', async () => {
    const { client, pending } = await forwardSetup(); const loading = client.loadTopics('demo', '5');
    const connect = client.connect('demo'); pending[1].result.resolve(connection('2', 'phone')); await connect;
    expect(client.value.forums.size).toBe(0);
    pending[0].result.resolve(topicPage([1, 100])); await loading;
    expect(client.value.forums.size).toBe(0); expect(client.value.chat).toBe('');
  });
});

const manager = { create: true, manage: true, delete_messages: true };
function writableForum(client: Client) { const state = client.forum('demo', '5'); state.permissions = manager; state.items = new Map([1, 100, 200].map((id) => [id, topic(id)])); return state; }
function topicReceipt(request: Request, result: Extract<Response, { kind: 'topic_written' }>['result']): Extract<Response, { kind: 'topic_written' }> {
  if (request.kind !== 'write_topic') throw new Error('Expected topic write'); return { kind: 'topic_written', account: request.account, forum: request.forum, write: request.write, result };
}
describe('forum writes and uncertain creation', () => {
  it('retains create IDs across failures, other titles and account switches without retrying automatically', async () => {
    const { client, pending, clock } = setup(); const state = writableForum(client);
    const first = client.createTopic('demo', '5', ' Synthetic '); const a = pending[0].request;
    expect(await client.createTopic('demo', '5', 'Synthetic')).toBeNull(); expect(pending).toHaveLength(1);
    pending[0].result.reject(new Error('Lost receipt')); await first; expect(clock.jobs.size).toBe(0);
    const other = client.createTopic('demo', '5', 'Other'); expect(pending[1].request).not.toEqual(a);
    pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'created', topic: { ...topic(1001), title: 'Other' } })); await other;
    client.value.account = 'demo-work'; const retry = client.createTopic('demo', '5', 'Synthetic'); expect(pending[2].request).toEqual(a);
    pending[2].result.resolve(topicReceipt(a, { kind: 'unconfirmed' })); await retry; expect(state.error).toContain('пока не подтверждено');
    const confirmed = client.createTopic('demo', '5', 'Synthetic'); expect(pending[3].request).toEqual(a);
    pending[3].result.resolve(topicReceipt(a, { kind: 'created', topic: { ...topic(1000), title: 'Synthetic' } })); await confirmed;
    expect(client.value.account).toBe('demo-work'); expect(state.items.get(1000)?.title).toBe('Synthetic');
    const intentional = client.createTopic('demo', '5', 'Synthetic'); expect(pending[4].request).not.toEqual(a); pending[4].result.reject(new Error('Stop')); await intentional;
  });
  it('blocks stale pages after changes and updates only the captured topic without clearing drafts', async () => {
    const { client, pending } = setup(); const state = writableForum(client); const h = client.history('demo', '5:100'); h.topic = topic(100); h.draft = 'Keep draft';
    const old = client.loadTopics('demo', '5'); const change = client.changeTopic('demo', '5', topic(100), { kind: 'closed', closed: true }); client.value.chat = '5:200';
    pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'updated', topic: { ...topic(100), closed: true } })); await change;
    pending[0].result.resolve(topicPage([100])); await old;
    expect(state.items.get(100)?.closed).toBe(true); expect(h.topic?.closed).toBe(true); expect(h.draft).toBe('Keep draft'); expect(client.value.chat).toBe('5:200');
  });
  it('tombstones a deleted topic, revokes its local files, ignores late history and preserves another topic', async () => {
    const { client, pending } = setup(); const state = writableForum(client); client.value.chat = '5:100';
    const h = client.history('demo', '5:100'); h.uploads = [upload('deleted-topic-file')]; client.history('demo', '5:200').draft = 'Other topic';
    const old = client.load('demo', '5:100'); const change = client.changeTopic('demo', '5', topic(100), { kind: 'delete' });
    pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'deleted', topic: 100 })); await change;
    pending[0].result.resolve(topicHistory('5:100', [101])); await old;
    expect(client.value.chat).toBe('5'); expect(client.value.histories.has(scope('demo', '5:100'))).toBe(false);
    expect(pending[2].request).toEqual({ kind: 'release_uploads', account: 'demo', chat: target('5:100'), tokens: ['deleted-topic-file'] });
    expect(client.history('demo', '5:200').draft).toBe('Other topic');
    const refresh = client.loadTopics('demo', '5'); pending[3].result.resolve(topicPage([1, 100, 200])); await refresh;
    expect(state.items.has(100)).toBe(false);
  });
  it('rejects missing rights and malformed confirmations, and drops old-realm mutation replies', async () => {
    const { client, pending } = await forwardSetup(); const state = writableForum(client);
    state.permissions = null; expect(await client.createTopic('demo', '5', 'Synthetic')).toBeNull(); expect(await client.changeTopic('demo', '5', topic(1), { kind: 'delete' })).toBeNull(); expect(pending).toHaveLength(0);
    state.permissions = manager; const wrong = client.changeTopic('demo', '5', topic(100), { kind: 'closed', closed: true }); pending[0].result.resolve(topicReceipt(pending[0].request, { kind: 'updated', topic: topic(100) })); expect(await wrong).toBeNull(); expect(state.items.get(100)?.closed).toBe(false);
    const late = client.createTopic('demo', '5', 'Synthetic'); const connect = client.connect('demo'); pending[2].result.resolve(connection('2', 'phone')); await connect;
    pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'created', topic: { ...topic(1000), title: 'Synthetic' } })); await late;
    expect(client.value.forums.size).toBe(0);
  });
});

describe('bounded forum intents and late deleted-topic preparation', () => {
  it('bounds unconfirmed creation attempts while allowing an existing intent to retry at capacity', async () => {
    const { client, pending } = setup(); writableForum(client);
    for (let i = 0; i < 80; i++) { const create = client.createTopic('demo', '5', `Synthetic ${i}`); pending[i].result.reject(new Error('Unconfirmed')); await create; }
    expect(await client.createTopic('demo', '5', 'Over capacity')).toBeNull(); expect(pending).toHaveLength(80);
    const retry = client.createTopic('demo', '5', 'Synthetic 0'); expect(pending[80].request).toEqual(pending[0].request); pending[80].result.reject(new Error('Still unconfirmed')); await retry;
  });
  it('cancels a deleted topic preparation and releases its late files under the original account and topic', async () => {
    const { client, pending } = setup(); writableForum(client); client.value.chat = '5:100';
    const prepare = client.chooseUploads('file'); const remove = client.changeTopic('demo', '5', topic(100), { kind: 'delete' });
    pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'deleted', topic: 100 })); await remove;
    expect(pending[2].request).toMatchObject({ kind: 'cancel_upload_preparation', account: 'demo', chat: target('5:100') });
    client.value.account = 'demo-work';
    pending[0].result.resolve({ kind: 'prepared', account: 'demo', chat: target('5:100'), cancelled: false, files: [upload('late-deleted-topic')] }); await prepare;
    expect(pending[3].request).toEqual({ kind: 'release_uploads', account: 'demo', chat: target('5:100'), tokens: ['late-deleted-topic'] });
    expect(client.value.histories.has(scope('demo', '5:100'))).toBe(false); expect(client.value.account).toBe('demo-work');
  });
});

it('preserves independently refreshed topic metadata when a late rename acknowledgement arrives', async () => {
  const { client, pending } = setup(); const state = writableForum(client);
  const rename = client.changeTopic('demo', '5', topic(100), { kind: 'rename', title: 'Renamed synthetic' });
  const refresh = client.loadTopics('demo', '5');
  pending[1].result.resolve({ ...topicPage([100]), topics: [{ ...topic(100), unread: 5, pinned: true }] }); await refresh;
  pending[0].result.resolve(topicReceipt(pending[0].request, { kind: 'updated', topic: { ...topic(100), title: 'Renamed synthetic' } })); await rename;
  expect(state.items.get(100)).toMatchObject({ title: 'Renamed synthetic', unread: 5, pinned: true });
});

it('keeps a confirmed close through a late history page, then accepts a later fresh snapshot', async () => {
  const { client, pending } = setup(); writableForum(client); const history = client.history('demo', '5:100'); history.topic = topic(100);
  const old = client.load('demo', '5:100'); const close = client.changeTopic('demo', '5', topic(100), { kind: 'closed', closed: true });
  pending[1].result.resolve(topicReceipt(pending[1].request, { kind: 'updated', topic: { ...topic(100), closed: true } })); await close;
  pending[0].result.resolve(topicHistory('5:100', [101])); await old;
  expect(history.messages.has(101)).toBe(true); expect(history.topic?.closed).toBe(true);
  const fresh = client.load('demo', '5:100'); pending[2].result.resolve(topicHistory('5:100', [101])); await fresh;
  expect(history.topic?.closed).toBe(false);
});

const readPage = (ids: number[], more = false): Extract<Response, { kind: 'history_window' }> => ({ ...page('1', ids), has_newer: more, anchor: 10, read: { revision: '1', cursor: 10, unread: 90, marked: false } });
const readReceipt = (revision: string, cursor: number, unread: number, marked = false): Extract<Response, { kind: 'read_updated' }> => ({ kind: 'read_updated', account: 'demo', chat: target('1'), read: { revision, cursor, unread, marked }, accepted: true, dialog_unread: unread, marked });
describe('unread windows and visible receipt ownership', () => {
  it('opens at the unread boundary without an implicit receipt and preserves forward-page continuity when sending', async () => {
    const { client, pending } = setup(); const opening = client.selectChat('1');
    expect(pending[0].request).toEqual({ kind: 'history_window', account: 'demo', chat: target('1'), query: { kind: 'open' } });
    pending[0].result.resolve(readPage(Array.from({ length: 60 }, (_, i) => i + 1), true)); await opening;
    expect(pending).toHaveLength(1); expect(client.history('demo', '1').anchor).toBe(10);
    client.setDraft('Synthetic outgoing beyond the gap'); const send = client.send();
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [{ ...message(10001), outgoing: true }] }); await send;
    const history = client.history('demo', '1'); expect(history.messages.has(10001)).toBe(false); expect(history.pendingTail.has(10001)).toBe(true);
    const next = client.loadNewer('demo', '1'); expect(pending[2].request).toMatchObject({ kind: 'history_window', query: { kind: 'after', after: 60 } });
    pending[2].result.resolve({ ...readPage(Array.from({ length: 40 }, (_, i) => i + 61)), anchor: null }); await next;
    expect(history.messages.size).toBe(100); expect(history.messages.has(10001)).toBe(false); expect(history.pendingTail.size).toBe(1); expect(history.hasNewer).toBe(true);
    const final = client.loadNewer('demo', '1'); expect(pending[3].request).toMatchObject({ query: { kind: 'after', after: 100 } });
    pending[3].result.resolve({ ...readPage([101, 102, 10001]), anchor: null }); await final;
    expect(history.messages.has(10001)).toBe(true); expect(history.pendingTail.size).toBe(0); expect(history.hasNewer).toBe(false);
  });
  it('keeps refreshes within the loaded window and discards obsolete forward pages after an explicit jump', async () => {
    const { client, pending } = setup(); const opening = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11, 12], true)); await opening;
    const refresh = client.load('demo', '1'); expect(pending[1].request).toMatchObject({ kind: 'history_window', query: { kind: 'refresh', after: 9, through: 12 } }); pending[1].result.resolve(readPage([10, 11, 12, 13], true)); await refresh;
    const next = client.loadNewer('demo', '1'); const jump = client.latest('demo', '1'); expect(pending[3].request).toMatchObject({ query: { kind: 'latest' } });
    pending[3].result.resolve({ ...page('1', [99, 100]), anchor: null }); await jump;
    pending[2].result.resolve(readPage([14, 15], true)); await next;
    expect([...client.history('demo', '1').messages.keys()]).toEqual([99, 100]); expect(client.history('demo', '1').hasNewer).toBe(false);
  });
  it('rejects outgoing/unowned ranges and binds an in-flight visible receipt to its original conversation', async () => {
    const { client, pending } = setup(); const opening = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11])); await opening;
    const history = client.history('demo', '1'); history.messages.set(12, { ...message(12), outgoing: true });
    await client.readVisible('demo', '1', 12); await client.readVisible('demo', '1', 13); await client.readVisible('demo-work', '1', 11); expect(pending).toHaveLength(1);
    const receipt = client.readVisible('demo', '1', 11); await client.readVisible('demo', '1', 11); expect(pending).toHaveLength(2);
    client.value.chat = '2'; pending[1].result.resolve(readReceipt('1', 11, 89)); await receipt;
    expect(history.read?.cursor).toBe(11); expect(client.value.chat).toBe('2'); expect(client.history('demo', '2').read).toBeNull();
  });
  it('preserves a manual unread marker through an older visible receipt and resumes only on explicit reopening', async () => {
    const { client, pending } = await forwardSetup(); const opening = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11])); await opening;
    const receipt = client.readVisible('demo', '1', 11); const marker = client.markUnread('demo', '1', true);
    pending[2].result.resolve(readReceipt('2', 10, 90, true)); expect(await marker).toBe(true);
    pending[1].result.resolve(readReceipt('1', 11, 89)); await receipt;
    expect(client.value.accountStates.get('demo')?.chats.find((c) => c.id === '1')?.unread_mark).toBe(true);
    await client.readVisible('demo', '1', 11); expect(pending).toHaveLength(3);
    const reopened = client.selectChat('1'); pending[3].result.resolve({ ...readPage([10, 11]), read: { revision: '3', cursor: 10, unread: 90, marked: true } }); await reopened;
    const clear = client.readVisible('demo', '1', 11); expect(pending[4].request).toMatchObject({ kind: 'read_visible', clear_mark: true, revision: '3' }); pending[4].result.resolve(readReceipt('3', 11, 89)); await clear;
    expect(client.history('demo', '1').read?.marked).toBe(false);
  });
});

it('reveals an acknowledged own send at the known tail while keeping a gapped unread window anchored', async () => {
  const { client, pending } = setup(); const open = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11], false)); await open;
  const history = client.history('demo', '1'); const position = history.position; client.setDraft('Synthetic reply at the tail'); const send = client.send();
  pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [{ ...message(10001), outgoing: true }] }); await send;
  expect(history.position).toBeGreaterThan(position); expect(history.anchor).toBeNull();
  history.hasNewer = true; history.anchor = 10; const anchored = history.position; client.setDraft('Synthetic send with unread gap'); const gap = client.send();
  pending[2].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [{ ...message(10002), outgoing: true }] }); await gap;
  expect(history.position).toBe(anchored); expect(history.anchor).toBe(10); expect(history.pendingTail.has(10002)).toBe(true);
});

it('preserves scroll positioning on a routine tail refresh and resets it only for an explicit jump', async () => {
  const { client, pending } = setup(); const open = client.selectChat('1'); pending[0].result.resolve(page('1', [10, 11])); await open;
  const history = client.history('demo', '1'); const position = history.position;
  const refresh = client.load('demo', '1'); pending[1].result.resolve(page('1', [10, 11, 12])); await refresh; expect(history.position).toBe(position);
  const jump = client.latest('demo', '1'); pending[2].result.resolve(page('1', [10, 11, 12])); await jump; expect(history.position).toBeGreaterThan(position);
});

it('keeps a known unread gap when an old tail page does not yet include a confirmed pending send', async () => {
  const { client, pending } = setup(); const open = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11], true)); await open;
  client.setDraft('Synthetic send after snapshot'); const send = client.send(); pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: target('1'), messages: [{ ...message(10001), outgoing: true }] }); await send;
  const next = client.loadNewer('demo', '1'); pending[2].result.resolve(readPage([12, 13], false)); await next;
  const history = client.history('demo', '1'); expect(history.hasNewer).toBe(true); expect(history.messages.has(10001)).toBe(false); expect(history.pendingTail.has(10001)).toBe(true);
});

it('accepts reset backend read revisions after reconnect and fences the old receipt and its cleanup', async () => {
  const { client, pending } = await forwardSetup(); const open = client.selectChat('1'); pending[0].result.resolve({ ...readPage([10, 11]), read: { revision: '99', cursor: 10, unread: 2, marked: false } }); await open;
  const old = client.readVisible('demo', '1', 11); const reconnect = client.connect('demo', true, true); pending[2].result.resolve(connection('2')); await microtasks(); pending[3].result.resolve(chatsResponse); await microtasks(); await microtasks();
  pending[4].result.resolve({ ...readPage([10, 11]), read: { revision: '0', cursor: 10, unread: 2, marked: false } }); await reconnect;
  const history = client.history('demo', '1'); expect(history.read?.revision).toBe('0');
  const fresh = client.readVisible('demo', '1', 11); expect(pending[5].request).toMatchObject({ kind: 'read_visible', revision: '0' });
  pending[1].result.resolve(readReceipt('99', 11, 0)); await old; expect(history.read?.revision).toBe('0'); expect(history.reading).toBe(true);
  pending[5].result.resolve(readReceipt('0', 11, 1)); await fresh; expect(history.read?.cursor).toBe(11); expect(history.read?.revision).toBe('0');
});

it('preserves manual intent through reconnect while rejecting the old manual reply and cleanup', async () => {
  const { client, pending } = await forwardSetup(); const open = client.selectChat('1'); pending[0].result.resolve({ ...readPage([10, 11]), read: { revision: '98', cursor: 10, unread: 2, marked: false } }); await open;
  const old = client.markUnread('demo', '1', true); const reconnect = client.connect('demo', true, true); pending[2].result.resolve(connection('2')); await microtasks(); pending[3].result.resolve(chatsResponse); await microtasks(); await microtasks();
  pending[4].result.resolve({ ...readPage([10, 11]), read: { revision: '0', cursor: 10, unread: 2, marked: false } }); await reconnect;
  await client.readVisible('demo', '1', 11); expect(pending).toHaveLength(5);
  const fresh = client.markUnread('demo', '1', true); expect(pending[5].request).toMatchObject({ kind: 'mark_unread' });
  pending[1].result.resolve(readReceipt('99', 10, 2, true)); expect(await old).toBe(false); expect(client.history('demo', '1').read?.revision).toBe('0');
  expect(await client.markUnread('demo', '1', true)).toBe(false); expect(pending).toHaveLength(6);
  pending[5].result.resolve(readReceipt('1', 10, 2, true)); expect(await fresh).toBe(true); expect(client.history('demo', '1').read?.marked).toBe(true);
});

it('does not roll back a forum badge with a rejected or superseded receipt from another topic', async () => {
  for (const accepted of [false, true]) {
    const { client, pending } = await forwardSetup();
    const open = client.selectChat('5:100'); pending[0].result.resolve({ ...topicHistory('5:100', [101]), read: { revision: '1', cursor: 100, unread: 5, marked: false } }); await open;
    const old = client.readVisible('demo', '5:100', 101);
    const other = client.selectChat('5:200'); pending[2].result.resolve({ ...topicHistory('5:200', [201]), read: { revision: '2', cursor: 200, unread: 1, marked: false } }); await other;
    const current = client.readVisible('demo', '5:200', 201); pending[3].result.resolve({ ...readReceipt('2', 201, 0), chat: target('5:200') }); await current;
    pending[1].result.resolve({ ...readReceipt('2', 101, 7), chat: target('5:100'), accepted }); await old;
    expect(client.value.accountStates.get('demo')?.chats.find((chat) => chat.id === '5')?.unread).toBe(0);
  }
});

it('publishes receipt busy state and isolates a failed read from an uncertain outgoing message', async () => {
  const { client, pending } = setup(); const open = client.selectChat('1'); pending[0].result.resolve(readPage([10, 11])); await open;
  const history = client.history('demo', '1'); history.error = 'Synthetic unconfirmed send'; const states: boolean[] = [];
  const unsubscribe = client.store.subscribe(() => states.push(history.reading));
  const reading = client.readVisible('demo', '1', 11); expect(states).toContain(true);
  pending[1].result.reject(new Error('Synthetic failed read')); await reading;
  expect(history.error).toBe('Synthetic unconfirmed send'); expect(history.readError).toContain('Synthetic failed read');
  await client.readVisible('demo', '1', 11); expect(pending).toHaveLength(2);
  const refresh = client.load('demo', '1'); pending[2].result.resolve(readPage([10, 11])); await refresh;
  const retry = client.readVisible('demo', '1', 11); pending[3].result.resolve(readReceipt('1', 11, 89)); await retry;
  expect(history.readError).toBe(''); expect(states.at(-1)).toBe(false); unsubscribe();
});

async function qrSetup() {
  const result = setup(); const connect = result.client.connect('demo');
  result.pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'phone' }); await connect;
  result.pending.length = 0; return result;
}
const qrCode = () => ({ size: 29, rows: Array.from({ length: 29 }, () => '0'.repeat(29)) });

it('keeps one QR attempt and waits for cancellation before returning to phone', async () => {
  const { client, pending, clock } = await qrSetup(); const login = client.startQr();
  const attempt = client.value.qr!.attempt; expect(pending[0].connection).toBe('1');
  pending[1].result.resolve({ kind: 'qr', account: 'demo', attempt, code: qrCode() }); await microtasks();
  expect(client.value.qr?.code?.size).toBe(29); expect(clock.jobs.size).toBe(1);
  await client.startQr(); expect(pending).toHaveLength(2);
  const cancel = client.cancelQr(); expect(client.value.qr?.code).toBe(null); expect(client.value.qr?.cancelling).toBe(true); expect(clock.jobs.size).toBe(0);
  pending[2].result.resolve({ kind: 'done' }); await microtasks(); expect(client.value.qr).not.toBe(null);
  pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'phone' }); await login; await cancel;
  expect(client.value.qr).toBe(null); expect(clock.jobs.size).toBe(0);
});

it('ignores late QR images and login completions after dismissal and a new attempt', async () => {
  const { client, pending, clock } = await qrSetup(); const first = client.startQr(); const old = client.value.qr!;
  client.dismissQr(); const second = client.startQr(); const current = client.value.qr!; expect(current.attempt).not.toBe(old.attempt);
  pending[2].result.resolve({ kind: 'done' });
  pending[4].result.resolve({ kind: 'qr', account: 'demo', attempt: current.attempt, code: qrCode() }); await microtasks();
  pending[1].result.resolve({ kind: 'qr', account: 'demo', attempt: old.attempt, code: null });
  pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'password' }); await first;
  expect(client.value.qr).toBe(current); expect(current.code?.size).toBe(29); expect(client.value.accountStates.get('demo')?.step).toBe('phone'); expect(clock.jobs.size).toBe(1);
  pending[3].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'password' }); await second;
  expect(client.value.qr).toBe(null); expect(client.value.accountStates.get('demo')?.step).toBe('password'); expect(clock.jobs.size).toBe(0);
});

it('drops QR ownership when switching accounts and stamps cancellation with the old connection', async () => {
  const { client, pending } = await qrSetup(); const first = client.startQr(); const old = client.value.qr!;
  const connect = client.connect('demo-work'); expect(pending[2].request).toEqual({ kind: 'cancel_qr', account: 'demo', attempt: old.attempt }); expect(pending[2].connection).toBe('1');
  pending[2].result.resolve({ kind: 'done' }); pending[3].result.resolve({ kind: 'connection', account: 'demo-work', connection: '2', step: 'phone' }); await connect;
  pending[1].result.resolve({ kind: 'qr', account: 'demo', attempt: old.attempt, code: qrCode() }); pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'password' }); await first;
  expect(client.value.account).toBe('demo-work'); expect(client.value.qr).toBe(null); expect(client.value.accountStates.get('demo')?.step).toBe('phone');
});

it('fences a QR attempt across replacement of the same account connection', async () => {
  const { client, pending, clock } = await qrSetup(); const oldLogin = client.startQr(); const old = client.value.qr!;
  await client.update({ account: 'demo', connection: '2', failed: false, revision: '0', reconnecting: false, error: null });
  expect(client.value.qr).toBe(null); pending[2].result.resolve({ kind: 'done' });
  const newLogin = client.startQr(); const current = client.value.qr!; expect(pending[3].connection).toBe('2');
  pending[1].result.resolve({ kind: 'qr', account: 'demo', attempt: old.attempt, code: qrCode() });
  pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'password' }); await oldLogin;
  expect(client.value.qr).toBe(current); expect(client.value.accountStates.get('demo')?.step).toBe('phone');
  pending[4].result.resolve({ kind: 'qr', account: 'demo', attempt: current.attempt, code: qrCode() }); await microtasks(); expect(clock.jobs.size).toBe(1);
  pending[3].result.resolve({ kind: 'connection', account: 'demo', connection: '2', step: 'password' }); await newLogin;
  expect(client.value.qr).toBe(null); expect(clock.jobs.size).toBe(0);
});

it('keeps the QR attempt cancellable after a refused cancellation and rejects a wrong status stamp', async () => {
  const { client, pending } = await qrSetup(); const login = client.startQr();
  pending[1].result.resolve({ kind: 'qr', account: 'demo-work', attempt: 'wrong', code: qrCode() }); await microtasks();
  expect(client.value.qr?.code).toBe(null); expect(client.value.qr?.error).toContain('Некорректный ответ');
  const cancel = client.cancelQr(); pending[2].result.reject(new Error('Synthetic cleanup overload')); await cancel;
  expect(client.value.qr?.cancelling).toBe(false); expect(client.value.qr?.busy).toBe(true); expect(client.value.qr?.error).toContain('Synthetic cleanup overload');
  const retry = client.cancelQr(); pending[3].result.resolve({ kind: 'done' });
  pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'phone' }); await login; await retry;
  expect(client.value.qr).toBe(null);
});

it('refreshes QR grids with one timer and accepts a direct authorized QR result without 2FA', async () => {
  const { client, pending, clock } = await qrSetup(); const login = client.startQr(); const attempt = client.value.qr!.attempt;
  pending[1].result.resolve({ kind: 'qr', account: 'demo', attempt, code: qrCode() }); await microtasks();
  const poll = clock.fire(); const updated = qrCode(); updated.rows[4] = '00001' + '0'.repeat(24);
  pending[2].result.resolve({ kind: 'qr', account: 'demo', attempt, code: updated }); await poll;
  expect(client.value.qr?.code).toEqual(updated); expect(clock.jobs.size).toBe(1);
  const latePoll = clock.fire();
  pending[0].result.resolve({ kind: 'connection', account: 'demo', connection: '1', step: 'authorized' }); await microtasks();
  pending[3].result.resolve({ kind: 'qr', account: 'demo', attempt, code: qrCode() }); await latePoll;
  pending[4].result.resolve({kind:'dialogs',account:'demo',snapshot:{revision:'1',folders:[],folder_error:null,chats:[]}}); await login;
  expect(client.value.qr).toBe(null); expect(client.value.accountStates.get('demo')?.step).toBe('authorized'); expect(clock.jobs.size).toBe(0);
});

it('releases a late media capability after disposing the client without reopening its UI', async () => {
  const {client,pending}=setup(); const connected=client.connect('demo');
  pending[0].result.resolve({kind:'connection',account:'demo',connection:'1',step:'authorized'}); await microtasks();
  pending[1].result.resolve({kind:'dialogs',account:'demo',snapshot:{revision:'1',folders:[],folder_error:null,chats:[]}}); await connected; pending.length=0;
  client.value.chat='1'; const playing=client.play({...message(1),attachment:'fictional.wav',playback:'audio'}); const request=pending[0].request;
  expect(request.kind).toBe('prepare_playback'); client.dispose(); pending[2].result.resolve({kind:'done'}); await microtasks();
  const token='a'.repeat(48); const nonce=request.kind==='prepare_playback'?request.request:'';
  pending[0].result.resolve({kind:'playback',account:'demo',chat:target('1'),message:1,request:nonce,playback:{streaming:true,token,url:`http://127.0.0.1:32222/play/${token}`,kind:'audio',mime:'audio/wav',size:32}}); await playing;
  expect(client.value.playback).toBe(null); expect(pending[3].request.kind).toBe('release_playback'); pending[3].result.resolve({kind:'done'});
});

it('binds each album photo to its own message and rejects an older member response', async()=>{
  const {client,pending}=setup();client.value.chat='1';
  const first=client.preview({...message(1),photo:true,attachment:'one.png'});
  const second=client.preview({...message(2),photo:true,attachment:'two.png'});
  pending[1].result.resolve({kind:'preview',token:'second'});await second;
  pending[0].result.resolve({kind:'preview',token:'first'});await first;
  expect(client.value.photo).toMatchObject({message:2,account:'demo',chat:'1',name:'two.png',token:'second'});
});
it('discards photo results after deletion, connection or authorization changes and disposal',async()=>{
  for(const action of ['deleted','connection','realm','dispose']) {
    const {client,pending}=setup();client.value.chat='1';
    client.value.accountStates.set('demo',{chats:[],step:'authorized',connection:'1',realm:0,failed:false,reconnecting:false});
    const photo=client.preview({...message(1),photo:true});
    if(action==='deleted')client.history('demo','1').deleted.add(1);
    if(action==='connection')client.value.accountStates.get('demo')!.connection='2';
    if(action==='realm')client.value.accountStates.get('demo')!.realm++;
    if(action==='dispose')client.dispose();
    pending[0].result.resolve({kind:'preview',token:'obsolete'});await photo;
    expect(client.value.photo).toBeNull();expect(client.value.photoLoading).toBe(false);
  }
});
it('closes an album photo when a refreshed model removes its item',async()=>{
  const {client,pending}=setup();client.value.chat='1';
  const photo=client.preview({...message(1),photo:true});pending[0].result.resolve({kind:'preview',token:'current'});await photo;
  const refresh=client.load('demo','1');pending[1].result.resolve(page('1',[]));await refresh;expect(client.value.photo).toBeNull();
});


it('copies the opened photo capability once and saves its captured message without sending bytes or paths',async()=>{
  const {client,pending}=setup();client.value.chat='1';
  const open=client.preview({...message(7),photo:true});pending[0].result.resolve({kind:'preview',token:'opaque-photo'});await open;
  const copy=client.photoAction('copy');expect(await client.photoAction('copy')).toBe(false);
  expect(pending[1].request).toEqual({kind:'copy_photo',account:'demo',chat:target('1'),message:7,token:'opaque-photo'});
  pending[1].result.resolve({kind:'done'});expect(await copy).toBe(true);
  expect(client.value.photo).toMatchObject({busy:null,error:'',feedback:'Изображение скопировано'});
  const save=client.photoAction('save');expect(pending[2].request).toEqual({kind:'save',account:'demo',chat:target('1'),message:7});
  pending[2].result.resolve({kind:'saved',saved:false});expect(await save).toBe(false);expect(client.value.photo?.feedback).toBe('');
  const saved=client.photoAction('save');pending[3].result.resolve({kind:'saved',saved:true});expect(await saved).toBe(true);expect(client.value.photo?.feedback).toBe('Вложение сохранено');
});
it('keeps photo action failures in the originating viewer and permits an explicit retry',async()=>{
  const {client,pending}=setup();client.value.chat='1';
  const open=client.preview({...message(7),photo:true});pending[0].result.resolve({kind:'preview',token:'opaque-photo'});await open;
  const copy=client.photoAction('copy');pending[1].result.reject(new Error('Synthetic unavailable clipboard'));expect(await copy).toBe(false);
  expect(client.value.photo?.error).toContain('Synthetic unavailable clipboard');expect(client.value.photo?.busy).toBeNull();
  const retry=client.photoAction('copy');pending[2].result.resolve({kind:'done'});expect(await retry).toBe(true);expect(client.value.photo?.error).toBe('');
});
it('discards late copy and save results after replacing or closing a photo',async()=>{
  for(const action of ['copy','save'] as const)for(const failure of [false,true]) {
    const {client,pending}=setup();client.value.chat='1';
    const open=client.preview({...message(7),photo:true});pending[0].result.resolve({kind:'preview',token:'old-photo'});await open;
    const operation=client.photoAction(action);client.closePhoto();
    const next=client.preview({...message(8),photo:true});pending[2].result.resolve({kind:'preview',token:'new-photo'});await next;
    if(failure)pending[1].result.reject(new Error('Synthetic old failure'));else pending[1].result.resolve(action==='copy'?{kind:'done'}:{kind:'saved',saved:true});
    expect(await operation).toBe(false);expect(client.value.photo).toMatchObject({message:8,token:'new-photo',busy:null,feedback:'',error:''});
    client.dispose();expect(await client.photoAction(action)).toBe(false);
  }
});


function concealedSetup() {
  const setupValue=setup(),{client}=setupValue;
  client.value.chat='1';client.value.accountStates.set('demo',{chats:[],step:'authorized',connection:'1',realm:0,failed:false,reconnecting:false});
  const hidden={...message(9),photo:true,attachment:'synthetic-hidden.png',spoiler:true,spoiler_token:'sealed-a'};
  const history=client.history('demo','1');history.messages.set(9,hidden);
  return {...setupValue,hidden,history};
}
const revealedResponse=(reference='sealed-a'):Extract<Response,{kind:'media_revealed'}>=>({kind:'media_revealed',account:'demo',chat:target('1'),message:9,reference,thumbnail:'revealed-image'});
it('reveals only the captured media reference and preserves it across unchanged history refreshes',async()=>{
  const {client,pending,hidden,history}=concealedSetup();
  const revealing=client.revealMedia(hidden);expect(await client.revealMedia(hidden)).toBe(false);expect(pending).toHaveLength(1);
  expect(pending[0].request).toEqual({kind:'reveal_media',account:'demo',chat:target('1'),message:9,reference:'sealed-a'});expect(pending[0].connection).toBe('1');
  pending[0].result.resolve(revealedResponse());expect(await revealing).toBe(true);
  const state=history.reveals.get(9);expect(state).toMatchObject({revealed:true,pending:false,thumbnail:'revealed-image'});
  expect(await client.revealMedia(hidden)).toBe(true);expect(pending).toHaveLength(1);
  const refresh=client.load('demo','1'),same=page('1',[]);same.messages=[hidden];pending[1].result.resolve(same);await refresh;
  expect(history.reveals.get(9)).toBe(state);
  const replace=client.load('demo','1'),changed=page('1',[]);changed.messages=[{...hidden,spoiler_token:'sealed-b'}];pending[2].result.resolve(changed);await replace;
  expect(history.reveals.size).toBe(0);
});
it('does not accept a reveal after source, account, connection, authorization, deletion or lifetime changes',async()=>{
  for(const action of ['replacement','timed','deleted','account','connection','realm','failed','dispose']) {
    const {client,pending,hidden,history}=concealedSetup();const operation=client.revealMedia(hidden);
    if(action==='replacement')history.messages.set(9,{...hidden,spoiler_token:'sealed-b'});
    if(action==='timed')history.messages.set(9,{...hidden,ephemeral:true,spoiler_token:null});
    if(action==='deleted'){history.deleted.add(9);history.messages.delete(9);}
    if(action==='account')client.value.account='demo-work';
    if(action==='connection')client.value.accountStates.get('demo')!.connection='2';
    if(action==='realm')client.value.accountStates.get('demo')!.realm++;
    if(action==='failed')client.value.accountStates.get('demo')!.failed=true;
    if(action==='dispose')client.dispose();
    pending[0].result.resolve(revealedResponse());expect(await operation).toBe(false);expect(history.reveals.size).toBe(0);expect(client.value.photo).toBeNull();expect(client.value.playback).toBeNull();
  }
});
it('an old reveal cannot uncover a new visit or clear that visits pending gesture',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const old=client.revealMedia(hidden);
  await client.back();const returning=client.selectChat('1'),response=page('1',[]);response.messages=[hidden];pending[1].result.resolve(response);await returning;
  const current=client.revealMedia(hidden);pending[0].result.resolve(revealedResponse());expect(await old).toBe(false);expect(history.reveals.get(9)?.pending).toBe(true);
  pending[2].result.resolve(revealedResponse());expect(await current).toBe(true);
});
it('rejects mismatched reveal acknowledgements and retries only after another gesture',async()=>{
  for(const change of [{kind:'done'},{account:'other'},{chat:target('2')},{message:10},{reference:'old'}]) {
    const {client,pending,hidden,history}=concealedSetup();const first=client.revealMedia(hidden);
    pending[0].result.resolve({...revealedResponse(),...change} as Response);expect(await first).toBe(false);
    expect(history.reveals.get(9)).toMatchObject({revealed:false,pending:false});expect(history.reveals.get(9)?.error).toContain('Некорректный');expect(pending).toHaveLength(1);
    const retry=client.revealMedia(hidden);pending[1].result.resolve(revealedResponse());expect(await retry).toBe(true);
  }
});
it('a stale revealed row cannot open replacement media that is still concealed in the current model',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const first=client.revealMedia(hidden);pending[0].result.resolve(revealedResponse());await first;
  history.messages.set(9,{...hidden,spoiler_token:'sealed-b'});
  const preview=client.preview(hidden);await microtasks();expect(pending).toHaveLength(1);
  await preview;await client.play({...hidden,playback:'video'});expect(pending).toHaveLength(1);
});

it('a late photo response cannot uncover a replacement when both concealed thumbnails are null',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const reveal=client.revealMedia(hidden);pending[0].result.resolve(revealedResponse());await reveal;
  const photo=client.preview(hidden);history.messages.set(9,{...hidden,spoiler_token:'sealed-b'});
  pending[1].result.resolve({kind:'preview',token:'obsolete-photo'});await photo;expect(client.value.photo).toBeNull();
});
it('refreshing a different concealed source closes its previously opened photo',async()=>{
  const {client,pending,hidden}=concealedSetup();const reveal=client.revealMedia(hidden);pending[0].result.resolve(revealedResponse());await reveal;
  const photo=client.preview(hidden);pending[1].result.resolve({kind:'preview',token:'opened-photo'});await photo;expect(client.value.photo?.message).toBe(9);
  const refresh=client.load('demo','1'),changed=page('1',[]);changed.messages=[{...hidden,spoiler_token:'sealed-b'}];pending[2].result.resolve(changed);await refresh;expect(client.value.photo).toBeNull();
});

it('source replacement cancels pending video preparation and releases its late capability',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const video={...hidden,photo:false,attachment:'fictional.mp4',playback:'video' as const};history.messages.set(9,video);
  const revealing=client.revealMedia(video);pending[0].result.resolve(revealedResponse());await revealing;pending.length=0;
  const opening=client.play(video);const request=pending[0].request;if(request.kind!=='prepare_playback')throw new Error('Missing preparation');
  pending[1].result.resolve({kind:'playback_progress',account:'demo',chat:target('1'),request:request.request,progress:{received:0,total:32}});await microtasks();
  const refresh=client.load('demo','1'),changed=page('1',[]);changed.messages=[{...video,spoiler_token:'sealed-b'}];pending[2].result.resolve(changed);await refresh;
  expect(client.value.playback).toBeNull();expect(pending[3].request.kind).toBe('cancel_playback');pending[3].result.resolve({kind:'done'});await microtasks();
  const token='b'.repeat(48);pending[0].result.resolve({kind:'playback',account:'demo',chat:target('1'),message:9,request:request.request,playback:{streaming:true,token,url:`http://127.0.0.1:32222/play/${token}`,kind:'video',mime:'video/mp4',size:32}});await opening;
  expect(client.value.playback).toBeNull();expect(pending[4].request.kind).toBe('release_playback');pending[4].result.resolve({kind:'done'});await microtasks();
});

it('adopts late thumbnails after consent without sending another reveal and keeps a known image across an older empty offer',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const initial=client.revealMedia(hidden);pending[0].result.resolve({...revealedResponse(),thumbnail:null});await initial;
  const refresh=client.load('demo','1'),late=page('1',[]);late.messages=[{...hidden,revealed_thumbnail:'late-image'}];pending[1].result.resolve(late);await refresh;
  expect(history.reveals.get(9)).toMatchObject({revealed:true,thumbnail:'late-image'});expect(pending).toHaveLength(2);
  const older=client.load('demo','1'),empty=page('1',[]);empty.messages=[hidden];pending[2].result.resolve(empty);await older;expect(history.reveals.get(9)?.thumbnail).toBe('late-image');
});
it('an offered thumbnail stays concealed until its matching pending gesture is acknowledged',async()=>{
  const {client,pending,hidden,history}=concealedSetup();const operation=client.revealMedia(hidden);
  const refresh=client.load('demo','1'),late=page('1',[]);late.messages=[{...hidden,revealed_thumbnail:'late-image'}];pending[1].result.resolve(late);await refresh;
  expect(history.reveals.get(9)).toMatchObject({revealed:false,thumbnail:null,pending:true});
  pending[0].result.resolve({...revealedResponse(),thumbnail:null});expect(await operation).toBe(true);expect(history.reveals.get(9)?.thumbnail).toBe('late-image');
});

describe('reply navigation',()=>{
  async function fixture() {
    const state=setup(), source={...message(340),reply_to:20}, other={...message(341),reply_to:21};
    const open=state.client.selectChat('1');state.pending[0].result.resolve({...page('1',[]),messages:[source,other]});await open;
    const history=state.client.history('demo','1');history.draft='Synthetic draft';history.reply=message(888);history.styles=[{start:0,end:9,style:'bold'}];
    return {...state,source,other,history};
  }
  const resolved=(id=340,reply=20,destination='1'):Response=>({kind:'reply_target',account:'demo',source:target('1'),message:id,reply,destination:target(destination)});
  it('an original window replaces unrelated cached ranges rather than presenting a hidden gap',async()=>{
    const {client,pending,source,history}=await fixture();history.messages.set(1,message(1));history.messages.set(2,message(2));
    const work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();pending[2].result.resolve({...page('1',[19,20,21],true),has_newer:true});
    expect(await work).toBe(true);expect([...history.messages.keys()]).toEqual([19,20,21]);expect(history.hasOlder).toBe(true);expect(history.hasNewer).toBe(true);
  });
  it('a send completed during original-window loading stays behind the newer-page boundary',async()=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();
    history.reply=null;const send=client.send();expect(pending[3].request.kind).toBe('send');pending[3].result.resolve({kind:'sent',account:'demo',chat:target('1'),messages:[message(400)]});await send;
    pending[2].result.resolve({...page('1',[19,20,21],true),has_newer:true});expect(await work).toBe(true);
    expect([...history.messages.keys()]).toEqual([19,20,21]);expect(history.pendingTail.has(400)).toBe(true);expect(history.hasNewer).toBe(true);
  });
  it('an already loaded original remains locally navigable during transport recovery',async()=>{
    const {client,pending,source,history}=await fixture();history.messages.set(20,message(20));client.value.accountStates.get('demo')!.failed=true;
    expect(await client.openReply(source)).toBe(true);expect(pending).toHaveLength(1);expect(history.jump).toEqual({message:20,focus:true});expect(history.draft).toBe('Synthetic draft');expect(history.reply?.id).toBe(888);
  });
  it('a loaded original cannot cross topics but can locate an available timed message without IPC',async()=>{
    const {client,pending,source,history}=await fixture();client.value.accountStates.get('demo')!.failed=true;
    history.messages.set(20,{...message(20),topic:200});expect(await client.openReply(source)).toBe(false);
    history.messages.set(20,{...message(20),ephemeral:true});expect(await client.openReply(source)).toBe(true);expect(pending).toHaveLength(1);expect(history.jump?.message).toBe(20);
  });
  it('loads the exact original window without changing drafts or starting duplicate requests',async()=>{
    const {client,pending,source,history}=await fixture();const position=history.position;
    const work=client.openReply(source);expect(await client.openReply(source)).toBe(false);expect(pending).toHaveLength(2);
    pending[1].result.resolve(resolved());await microtasks();
    expect(pending[2].request).toMatchObject({kind:'history_window',query:{kind:'around',message:20}});
    client.setDraft('Synthetic newer draft');pending[2].result.resolve(page('1',[19,20,21]));expect(await work).toBe(true);
    expect(history.jump).toEqual({message:20,focus:true});expect(history.position).toBe(position+1);expect(client.value.chat).toBe('1');
    expect(history.draft).toBe('Synthetic newer draft');expect(history.reply?.id).toBe(888);expect(history.openingReply).toBeNull();
  });
  it.each(['account','source','message','reply','destination'] as const)('rejects a mismatched %s without changing the selected window',async(field)=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);
    const response=resolved() as Extract<Response,{kind:'reply_target'}>;
    if(field==='account')response.account='other';if(field==='source')response.source=target('2');if(field==='message')response.message=341;if(field==='reply')response.reply=21;if(field==='destination')response.destination=target('2');
    pending[1].result.resolve(response);expect(await work).toBe(false);expect(pending).toHaveLength(2);expect(history.messages.has(340)).toBe(true);expect(history.replyError).toBeTruthy();expect(history.draft).toBe('Synthetic draft');
  });
  it('rejects a window missing its original and permits an explicit retry',async()=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();pending[2].result.resolve(page('1',[21]));expect(await work).toBe(false);
    expect(history.messages.has(340)).toBe(true);expect(history.replyError).toContain('недоступно');
    const retry=client.openReply(source,()=>false);pending[3].result.resolve(resolved());await microtasks();pending[4].result.resolve(page('1',[20]));expect(await retry).toBe(true);expect(history.jump).toEqual({message:20,focus:false});
  });
  it('a reply from an old visit cannot navigate or clear the newer visit request',async()=>{
    const {client,pending,source,history}=await fixture();const old=client.openReply(source);await client.back();
    const reopen=client.selectChat('1');pending[2].result.resolve({...page('1',[]),messages:[source]});await reopen;const current=client.openReply(source);
    pending[1].result.resolve(resolved());expect(await old).toBe(false);expect(history.openingReply).toBe(340);expect(pending).toHaveLength(4);
    pending[3].result.resolve(resolved());await microtasks();pending[4].result.resolve(page('1',[20]));expect(await current).toBe(true);
  });
  it('leaving during the window load does not replace history on a later visit',async()=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();await client.back();
    const reopen=client.selectChat('1');pending[3].result.resolve({...page('1',[]),messages:[source]});await reopen;
    pending[2].result.resolve(page('1',[20]));expect(await work).toBe(false);expect(history.messages.has(340)).toBe(true);expect(history.messages.has(20)).toBe(false);expect(history.jump).toBeNull();
  });
  it('keeps navigation when the source and available target become timed without preparing media',async()=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();
    history.messages.set(340,{...source,ephemeral:true});pending[2].result.resolve({...page('1',[20]),messages:[{...message(20),ephemeral:true}]});
    expect(await work).toBe(true);expect(history.jump?.message).toBe(20);expect(history.draft).toBe('Synthetic draft');
    const count=pending.length;await client.play(history.messages.get(20)!);await client.preview(history.messages.get(20)!);expect(pending).toHaveLength(count);
  });
  it.each(['connection','realm','failure','changed','deleted','dispose'] as const)('drops a pending window after %s',async(action)=>{
    const {client,pending,source,history}=await fixture(),work=client.openReply(source);pending[1].result.resolve(resolved());await microtasks();
    const account=client.value.accountStates.get('demo')!;
    if(action==='connection')account.connection='replacement';if(action==='realm')account.realm++;if(action==='failure')account.failed=true;
    if(action==='changed')history.messages.set(340,{...source,reply_to:21});if(action==='deleted')history.deleted.add(340);if(action==='dispose')client.dispose();
    pending[2].result.resolve(page('1',[20]));expect(await work).toBe(false);expect(history.messages.has(20)).toBe(false);expect(history.jump).toBeNull();expect(history.openingReply).toBeNull();
  });
  it('a newer quote wins without being cancelled by the older result',async()=>{
    const {client,pending,source,other,history}=await fixture(),old=client.openReply(source),next=client.openReply(other);
    pending[1].result.resolve(resolved());expect(await old).toBe(false);expect(history.openingReply).toBe(341);expect(pending).toHaveLength(3);
    pending[2].result.resolve(resolved(341,21));await microtasks();pending[3].result.resolve(page('1',[21]));expect(await next).toBe(true);expect(history.jump?.message).toBe(21);
  });
  it('opens the actual forum topic only after its isolated history arrives',async()=>{
    const {client,pending,source,history}=await fixture(),destination=client.history('demo','1:200');destination.draft='Synthetic topic draft';const work=client.openReply(source);
    pending[1].result.resolve(resolved(340,20,'1:200'));await microtasks();expect(client.value.chat).toBe('1');
    pending[2].result.resolve({...page('1:200',[]),messages:[{...message(20),topic:200}],topic_state:{id:200} as never});
    expect(await work).toBe(true);expect(client.value.chat).toBe('1:200');expect(destination.draft).toBe('Synthetic topic draft');expect(history.draft).toBe('Synthetic draft');expect(destination.jump?.message).toBe(20);
  });
});
