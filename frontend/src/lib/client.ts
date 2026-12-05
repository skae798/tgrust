import { writable } from 'svelte/store';
import type { Account } from './generated/Account';
import type { Chat } from './generated/Chat';
import type { Message } from './generated/Message';
import type { LoginStep } from './generated/LoginStep';
import type { CoreEvent } from './generated/CoreEvent';
import type { Transport } from './transport';

export const scope = (account: string, chat: string) => JSON.stringify([account, chat]);
export interface History {
  messages: Map<number, Message>;
  hasOlder: boolean;
  loading: boolean;
  paging: boolean;
  refresh: number;
  sendVersion: number;
  draft: string;
  draftVersion: number;
  sending: boolean;
  attempt?: { nonce: string; text: string };
  error: string;
}
interface AccountState { chats: Chat[]; step: LoginStep; reconnecting: boolean }
export interface View {
  demo: boolean;
  accounts: Account[];
  account: string;
  chat: string;
  accountStates: Map<string, AccountState>;
  histories: Map<string, History>;
  connecting: boolean;
  initialized: boolean;
  error: string;
  hasCredentials: boolean;
}

export class Client {
  readonly value: View = { demo: false, accounts: [], account: '', chat: '', accountStates: new Map(), histories: new Map(), connecting: false, initialized: false, error: '', hasCredentials: false };
  readonly store = writable(this.value);
  private selection = 0;
  private refreshing = new Set<string>();
  private dirty = new Set<string>();
  constructor(readonly transport: Transport, readonly nonce = () => {
    const array = crypto.getRandomValues(new BigInt64Array(1));
    return (array[0] || 1n).toString();
  }) {}
  notify() { this.store.set(this.value); }
  history(account: string, chat: string): History {
    const key = scope(account, chat);
    let history = this.value.histories.get(key);
    if (!history) {
      history = { messages: new Map(), hasOlder: false, loading: false, paging: false, refresh: 0, sendVersion: 0, draft: '', draftVersion: 0, sending: false, error: '' };
      this.value.histories.set(key, history);
    }
    return history;
  }
  async startup() {
    try {
      const response = await this.transport.call({ kind: 'startup' });
      if (response.kind !== 'startup') throw new Error('Некорректный ответ запуска');
      this.value.demo = response.demo;
      this.value.accounts = response.accounts;
      this.value.hasCredentials = response.has_credentials;
      this.value.initialized = true; this.value.error = ''; this.notify();
      if (response.auto_connect) await this.connect(response.auto_connect);
    } catch (error) { this.value.initialized = true; this.value.error = String(error); this.notify(); }
  }
  async connect(account: string) {
    const selected = ++this.selection;
    this.value.account = account; this.value.chat = ''; this.value.connecting = true; this.value.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'connect', account });
      if (response.kind !== 'connection' || response.account !== account) throw new Error('Некорректный аккаунт');
      this.value.accountStates.set(account, { chats: [], step: response.step, reconnecting: false });
      if (response.step === 'authorized') await this.refreshChats(account);
    } catch (error) { if (selected === this.selection) this.value.error = String(error); }
    finally { if (selected === this.selection) this.value.connecting = false; this.notify(); }
  }
  async login(value: string, restart = false) {
    const account = this.value.account;
    this.value.connecting = true; this.value.error = ''; this.notify();
    try {
      const response = await this.transport.call(restart ? { kind: 'restart_login', account } : { kind: 'login', account, value });
      if (response.kind === 'connection' && response.account === account) {
        const state = this.value.accountStates.get(account);
        if (state) state.step = response.step;
        if (response.step === 'authorized') await this.refreshChats(account);
      }
    } catch (error) { if (this.value.account === account) this.value.error = String(error); }
    finally { this.value.connecting = false; this.notify(); }
  }
  async refreshChats(account: string) {
    const response = await this.transport.call({ kind: 'chats', account });
    if (response.kind === 'chats' && response.account === account) {
      const state = this.value.accountStates.get(account);
      if (state) state.chats = response.chats;
      this.notify();
    }
  }
  async selectChat(chat: string) {
    this.value.chat = chat; this.notify();
    await this.load(this.value.account, chat);
  }
  async load(account: string, chat: string, older = false) {
    const history = this.history(account, chat);
    if (older && (history.paging || !history.hasOlder || history.loading)) return;
    const before = older ? Math.min(...history.messages.keys()) : null;
    const generation = older ? history.refresh : ++history.refresh;
    // Preserve sends that finish while the latest page request is in flight.
    const sendVersion = history.sendVersion;
    const through = history.messages.size ? Math.max(...history.messages.keys()) : null;
    if (older) history.paging = true; else history.loading = true;
    history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'history', account, chat, before });
      if (response.kind !== 'history' || response.account !== account || response.chat !== chat || generation !== history.refresh) return;
      if (older) {
        for (const message of response.messages) if (!history.messages.has(message.id)) history.messages.set(message.id, message);
      } else {
        const oldest = response.messages[0]?.id;
        const newest = response.messages.at(-1)?.id;
        const keepOlder = response.has_older && oldest !== undefined && through !== null && oldest <= through;
        const retained = new Map([...history.messages].filter(([id]) =>
          (keepOlder && oldest !== undefined && id < oldest) ||
          (history.sendVersion !== sendVersion && (through === null || id > through) && (newest === undefined || id > newest))));
        for (const message of response.messages) retained.set(message.id, message);
        history.messages = retained;
      }
      history.hasOlder = response.has_older;
    } catch (error) { if (generation === history.refresh) history.error = String(error); }
    finally { if (older) history.paging = false; else if (generation === history.refresh) history.loading = false; this.notify(); }
  }
  setDraft(text: string) {
    const history = this.history(this.value.account, this.value.chat);
    history.draft = text; history.draftVersion++; this.notify();
  }
  async send() {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    if (history.sending || !history.draft.trim()) return;
    const text = history.draft;
    const draftVersion = history.draftVersion;
    const attempt = history.attempt?.text === text ? history.attempt : { text, nonce: this.nonce() };
    history.attempt = attempt; history.sending = true; history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'send', account, chat, text, nonce: attempt.nonce, reply_to: null });
      if (response.kind !== 'sent' || response.account !== account || response.chat !== chat) throw new Error('Некорректный ответ отправки');
      for (const message of response.messages) history.messages.set(message.id, message);
      history.sendVersion++;
      if (history.draftVersion === draftVersion) { history.draft = ''; history.draftVersion++; }
      history.attempt = undefined;
    } catch (error) { history.error = String(error); }
    finally { history.sending = false; this.notify(); }
  }
  async update(event: CoreEvent) {
    const account = this.value.account;
    if (event.account !== '*' && event.account !== account) return;
    const state = this.value.accountStates.get(account);
    if (state) state.reconnecting = event.reconnecting;
    if (event.error) this.value.error = event.error;
    this.notify();
    // Coalesce bursts, retaining one refresh when another update arrives in flight.
    if (this.refreshing.has(account)) { this.dirty.add(account); return; }
    this.refreshing.add(account);
    try {
      do {
        this.dirty.delete(account);
        await this.refreshChats(account);
        const chat = this.value.account === account ? this.value.chat : '';
        if (chat) await this.load(account, chat);
      } while (this.dirty.has(account));
    } catch (error) { if (this.value.account === account) this.value.error = String(error); }
    finally { this.refreshing.delete(account); this.notify(); }
  }
}
