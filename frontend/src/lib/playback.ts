import type { Message } from './generated/Message';
import type { Playback } from './generated/Playback';
import type { PlaybackProgress } from './generated/PlaybackProgress';
import type { LocalRequest, LocalResponse } from './conversation';
import type { Scheduler } from './client';
export interface PlaybackContext { account: string; chat: string; connection: string; realm: number }
export interface PlayerView extends PlaybackContext { message: Message; request: string; loading: boolean; source: Playback | null; progress: PlaybackProgress | null; error: string; whole: boolean }
export function validPlayback(source: Playback): boolean {
  if (typeof source.streaming !== 'boolean' || !/^[0-9a-f]{48}$/.test(source.token) || !Number.isFinite(source.size) || source.size < 1 || source.size > 4 * 1024 ** 3 || !['audio', 'voice', 'video'].includes(source.kind)) return false;
  try { const url = new URL(source.url); return url.protocol === 'http:' && url.hostname === '127.0.0.1' && Number(url.port) > 0 && Number(url.port) <= 65535 && !url.username && !url.password && !url.search && !url.hash && url.pathname === `/play/${source.token}`; } catch { return false; }
}
export class Player {
  value: PlayerView | null = null;
  private timer: unknown;
  private cleanupTimer: unknown;
  private queued = new Map<string, LocalRequest>();
  private flushing: Promise<void> | undefined;
  private disposed = false;
  constructor(private call: (request: LocalRequest) => Promise<LocalResponse>, private context: () => PlaybackContext | null, private change: () => void, private nonce: () => string, private scheduler: Scheduler) {}
  private current(view: PlayerView) { const context = this.context(); return !this.disposed && this.value === view && context?.account === view.account && context.chat === view.chat && context.connection === view.connection && context.realm === view.realm; }
  private clearTimer() { if (this.timer !== undefined) this.scheduler.clear(this.timer); this.timer = undefined; }
  private cleanup(request: LocalRequest) {
    this.queued.set(JSON.stringify(request), request); void this.flush();
  }
  private async flush() {
    if (this.flushing) return this.flushing;
    this.flushing = (async () => {
      for (const [key, request] of this.queued) {
        try { const result = await this.call(request); if (result.kind !== 'done') throw new Error('Некорректная очистка медиа'); this.queued.delete(key); } catch { break; }
      }
    })();
    await this.flushing; this.flushing = undefined;
    if (this.queued.size && !this.disposed && this.cleanupTimer === undefined) this.cleanupTimer = this.scheduler.set(async () => { this.cleanupTimer = undefined; await this.flush(); }, 500);
  }
  close() {
    const view = this.value; this.value = null; this.clearTimer();
    if (view) {
      if (view.loading) this.cleanup({ kind: 'cancel_playback', account: view.account, chat: view.chat, request: view.request });
      if (view.source) this.cleanup({ kind: 'release_playback', account: view.account, chat: view.chat, token: view.source.token });
      this.change();
    }
  }
  dispose() { this.close(); this.disposed = true; if (this.cleanupTimer !== undefined) this.scheduler.clear(this.cleanupTimer); this.cleanupTimer = undefined; }
  async open(message: Message, whole = false) {
    this.close(); const context = this.context();
    if (this.disposed || !context || !message.playback || message.ephemeral) return;
    const view: PlayerView = { ...context, message, request: this.nonce(), loading: true, source: null, progress: null, error: '', whole };
    this.value = view; this.change();
    if (this.queued.size >= 56) { view.loading = false; view.error = 'Завершается очистка прежних медиа. Повторите позже.'; this.change(); return; }
    const work = this.call({ kind: 'prepare_playback', account: view.account, chat: view.chat, message: message.id, request: view.request, whole });
    void this.poll(view);
    try {
      const response = await work;
      if (response.kind !== 'playback') throw new Error('Некорректный ответ медиа');
      const stamped = response.account === view.account && response.chat === view.chat && response.message === message.id && response.request === view.request;
      if (!this.current(view) || !stamped || !validPlayback(response.playback) || response.playback.kind !== message.playback) {
        if (/^[0-9a-f]{48}$/.test(response.playback.token)) this.cleanup({ kind: 'release_playback', account: view.account, chat: view.chat, token: response.playback.token });
        if (this.current(view)) throw new Error('Некорректный источник медиа');
        return;
      }
      view.source = response.playback;
    } catch (error) { if (this.current(view)) view.error = String(error); }
    finally { if (this.value === view) { this.clearTimer(); view.loading = false; this.change(); } }
  }
  private async poll(view: PlayerView) {
    if (!this.current(view) || !view.loading) return;
    try {
      const result = await this.call({ kind: 'playback_status', account: view.account, chat: view.chat, request: view.request });
      if (this.current(view) && view.loading && result.kind === 'playback_progress' && result.account === view.account && result.chat === view.chat && result.request === view.request) view.progress = result.progress;
    } catch { /* Progress is optional; preparation remains authoritative. */ }
    finally { if (this.current(view) && view.loading) { this.timer = this.scheduler.set(() => this.poll(view), 1000); this.change(); } }
  }
}
