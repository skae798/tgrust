import { expect, it } from 'vitest';
import { Player, validPlayback, type PlaybackContext } from './playback';
import { decode, conversation, type LocalRequest } from './conversation';
import type { Response } from './generated/Response';
import type { Message } from './generated/Message';
import type { Scheduler } from './client';
function deferred() { let resolve!: (value: Response) => void; let reject!: (error: Error) => void; const promise = new Promise<Response>((a,b) => { resolve=a; reject=b; }); return { promise, resolve, reject }; }
async function drain() { for(let i=0;i<10;i++) await Promise.resolve(); }
const source = (char = 'a') => ({ streaming: true, token: char.repeat(48), url: `http://127.0.0.1:32222/play/${char.repeat(48)}`, kind: 'audio' as const, mime: 'audio/wav', size: 32 });
const message = { id: 1, attachment: 'fictional.wav', playback: 'audio', ephemeral: false } as Message;
function scene() {
  let context: PlaybackContext | null = { account: 'fictional', chat: '14:100', connection: '1', realm: 0 }; let nonce=0;
  const calls: { request: LocalRequest; result: ReturnType<typeof deferred> }[] = [];
  const jobs = new Map<number, () => Promise<void>>(); let index=0;
  const scheduler: Scheduler = { set(work) { const key=++index; jobs.set(key,work); return key; }, clear(key) { jobs.delete(key as number); } };
  const player = new Player((request) => { const result=deferred(); calls.push({ request, result }); return result.promise.then(decode); }, () => context, () => {}, () => `p${++nonce}`, scheduler);
  const ready = (request='p1', char='a'): Response => ({ kind:'playback',account:'fictional',chat:conversation('14:100'),message:1,request,playback:source(char) });
  return {player,calls,jobs,ready,setContext:(value:PlaybackContext|null)=>{context=value;}};
}
it('decodes the typed playback response and releases its capability on close', async () => {
  const {player,calls,jobs,ready}=scene(); const open=player.open(message);
  calls[1].result.resolve({kind:'playback_progress',account:'fictional',chat:conversation('14:100'),request:'p1',progress:{received:2,total:32}}); await drain(); expect(jobs.size).toBe(1);
  calls[0].result.resolve(ready()); await open; expect(player.value?.source).toEqual(source()); expect(jobs.size).toBe(0);
  player.close(); expect(player.value).toBe(null); expect(calls[2].request).toEqual({kind:'release_playback',account:'fictional',chat:'14:100',token:'a'.repeat(48)}); calls[2].result.resolve({kind:'done'}); await drain(); expect(jobs.size).toBe(0);
});
it('cancels a pending load, discards its late response and leaves a new attempt intact', async () => {
  const {player,calls,ready}=scene(); const old=player.open(message); player.close(); calls[2].result.resolve({kind:'done'}); await drain();
  const next=player.open(message,true); const current=player.value;
  calls[1].result.resolve({kind:'playback_progress',account:'fictional',chat:conversation('14:100'),request:'p1',progress:{received:32,total:32}});
  calls[0].result.resolve(ready()); await old; expect(player.value).toBe(current); expect(player.value?.progress).toBe(null);
  expect(calls[5].request.kind).toBe('release_playback'); calls[5].result.resolve({kind:'done'}); await drain();
  calls[4].result.resolve({kind:'playback_progress',account:'fictional',chat:conversation('14:100'),request:'p2',progress:null}); calls[3].result.resolve(ready('p2','b')); await next;
  expect(player.value?.source).toEqual(source('b')); expect(player.value?.whole).toBe(true); player.close();
});
it('rejects a wrong source stamp and never opens file, remote, credentialed or mismatched URLs', async () => {
  const {player,calls,ready}=scene(); const open=player.open(message); const response=ready(); if(response.kind==='playback') response.account='another'; calls[0].result.resolve(response); await open;
  expect(player.value?.source).toBe(null); expect(player.value?.error).toContain('Некорректный источник');
  expect(calls[2].request.kind).toBe('release_playback'); calls[2].result.resolve({kind:'done'});
  for(const url of ['file:///etc/passwd','http://example.org/play/'+ 'a'.repeat(48),'http://name@127.0.0.1:32222/play/'+ 'a'.repeat(48),source().url+'?path=/etc/passwd',source().url+'#x',source().url.replace('/play/','/etc/'),source().url.replace('a'.repeat(48),'b'.repeat(48))]) expect(validPlayback({...source(),url})).toBe(false);
  expect(validPlayback(source())).toBe(true);
});
it('retains cleanup under overload and rejects a response from an older connection', async () => {
  const {player,calls,jobs,ready,setContext}=scene(); const open=player.open(message);
  setContext({account:'fictional',chat:'14:100',connection:'2',realm:0}); player.close(); calls[2].result.reject(new Error('Synthetic cleanup overload')); await drain();
  calls[0].result.resolve(ready()); await open; expect(player.value).toBe(null); await drain();
  // Late success queues release after the refused cancel; each safe cleanup is retried.
  calls[3].result.resolve({kind:'done'}); await drain(); calls[4].result.resolve({kind:'done'}); await drain();
  expect(calls.slice(2).map(c=>c.request.kind)).toEqual(['cancel_playback','cancel_playback','release_playback']);
  for(const job of [...jobs.values()]) await job(); expect(player.value).toBe(null);
});
it('never prepares timed media and clears timers on disposal', async () => {
  const {player,calls,jobs}=scene(); await player.open({...message,ephemeral:true}); expect(calls).toHaveLength(0);
  void player.open(message); player.dispose(); expect(player.value).toBe(null); expect(calls[2].request.kind).toBe('cancel_playback'); calls[2].result.resolve({kind:'done'}); await drain(); expect(jobs.size).toBe(0);
});
