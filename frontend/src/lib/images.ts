import type { Response } from './generated/Response';
export interface ImageContext { connection: string; realm: number }
type Entry = { account: string; reference: string; context: ImageContext; listeners: Set<(token: string | null) => void>; active: boolean; complete: boolean; token: string | null };
const valid = (reference: string) => /^[0-9a-f]{48}$/.test(reference);
/** Only visible components subscribe. Coalesce requests and bound both queue and cache. */
export class Images {
  private entries = new Map<string, Entry>();
  private active = 0;
  private disposed = false;
  constructor(private call: (account: string, connection: string, reference: string) => Promise<Response>, private context: (account: string) => ImageContext | null) {}
  private current(entry: Entry) { const context = this.context(entry.account); return !this.disposed && context?.connection === entry.context.connection && context.realm === entry.context.realm; }
  watch(account: string, reference: string, receive: (token: string | null) => void): () => void {
    receive(null); const context = this.context(account);
    if (this.disposed || !context || !valid(reference)) return () => {};
    const key = JSON.stringify([account, context.connection, context.realm, reference]);
    let entry = this.entries.get(key);
    if (!entry) {
      this.trim(); if (this.entries.size >= 256) return () => {};
      entry = {account,reference,context,listeners:new Set(),active:false,complete:false,token:null}; this.entries.set(key,entry);
    } else { this.entries.delete(key); this.entries.set(key,entry); }
    const current = entry; current.listeners.add(receive);
    if (current.complete) receive(current.token); else this.pump();
    return () => { current.listeners.delete(receive); if (!current.listeners.size && !current.complete && !current.active) this.entries.delete(key); this.trim(); };
  }
  private trim() {
    for (const [key,entry] of this.entries) {
      if (!entry.listeners.size && !entry.active && (this.entries.size >= 128 || !entry.complete)) this.entries.delete(key);
    }
  }
  private pump() {
    for (const [key,entry] of this.entries) {
      if (this.active >= 3) break;
      if (entry.active || entry.complete || !entry.listeners.size) continue;
      if (!this.current(entry)) { this.entries.delete(key); continue; }
      entry.active = true; this.active++;
      void this.call(entry.account, entry.context.connection, entry.reference).then(response => {
        if (this.entries.get(key) !== entry || !this.current(entry)) return;
        if (response.kind === 'image_loaded' && response.account === entry.account && response.reference === entry.reference) entry.token = entry.reference;
      }).catch(() => {}).finally(() => {
        this.active--; entry.active=false; entry.complete=true;
        if (this.entries.get(key) === entry) {
          if (this.current(entry)) for(const receive of entry.listeners) receive(entry.token);
          else this.entries.delete(key);
        }
        this.trim(); this.pump();
      });
    }
  }
  missing(account: string, reference: string) {
    for(const entry of this.entries.values()) if(entry.account===account && entry.reference===reference && entry.complete) {
      entry.complete=false; entry.token=null; for(const receive of entry.listeners) receive(null);
    }
    this.pump();
  }
  invalidate(account: string) { for(const [key,entry] of this.entries) if(entry.account===account) { this.entries.delete(key); for(const receive of entry.listeners) receive(null); } }
  dispose() { this.disposed=true; for(const entry of this.entries.values()) for(const receive of entry.listeners) receive(null); this.entries.clear(); }
}
