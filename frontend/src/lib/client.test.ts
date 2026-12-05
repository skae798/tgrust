import { describe, it, expect } from 'vitest';
import { Client } from './client';
import type { Transport } from './transport';
import type { Request } from './generated/Request';
import type { Response } from './generated/Response';
import type { Message } from './generated/Message';

function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: Error) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
const message = (id: number, text = `message ${id}`): Message => ({ id, text, sender: 'Synthetic', timestamp: 1, outgoing: false, attachment: null, photo: false, spoiler: false, ephemeral: false, reply_to: null, edited: false, pinned: false, can_edit: false, can_delete: false, can_reply: true, can_forward: true, topic: null });
const page = (chat: string, ids: number[], older = false): Response => ({ kind: 'history', account: 'demo', chat, messages: ids.map((id) => message(id)), has_older: older, revision: '0' });
function setup() {
  const pending: { request: Request; result: ReturnType<typeof deferred<Response>> }[] = [];
  const transport: Transport = { call(request) { const result = deferred<Response>(); pending.push({ request, result }); return result.promise; } };
  const client = new Client(transport, () => '42'); client.value.account = 'demo';
  return { client, pending };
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
    pending[0].result.resolve({ kind: 'sent', account: 'demo', chat: '1', messages: [message(99)] }); await send;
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
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: '1', messages: [message(99)] }); await retry;
    expect(client.history('demo', '1').draft).toBe('');
  });
  it('does not lose a completed send when an older snapshot arrives afterwards', async () => {
    const { client, pending } = setup(); client.value.chat = '1'; client.history('demo', '1').messages.set(10, message(10));
    const load = client.load('demo', '1'); client.setDraft('new'); const send = client.send();
    pending[1].result.resolve({ kind: 'sent', account: 'demo', chat: '1', messages: [message(11)] }); await send;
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
