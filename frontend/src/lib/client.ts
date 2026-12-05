import { writable } from 'svelte/store';
import type { Account } from './generated/Account';
import type { Chat } from './generated/Chat';
import type { Message } from './generated/Message';
import type { LoginStep } from './generated/LoginStep';
import type { PreparedUpload } from './generated/PreparedUpload';
import type { UploadKind } from './generated/UploadKind';
import type { TextSpan } from './generated/TextSpan';
import type { FormattedText } from './generated/FormattedText';
import { adjustSpans, normalizeSpans } from './text';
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
  actionVersion: number;
  changes: Map<number, { version: number; message: Message }>;
  editing: Set<number>;
  draft: string;
  styles: TextSpan[];
  draftVersion: number;
  reply: Message | null;
  replyVersion: number;
  deleted: Set<number>;
  deleting: Set<number>;
  sending: boolean;
  uploads: PreparedUpload[];
  uploadVersion: number;
  uploadGeneration: number;
  preparing: boolean;
  preparation?: string;
  attempt?: { identity: string; nonces: string[] };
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
  photo: { token: string; name: string } | null;
  photoLoading: boolean;
}

export class Client {
  readonly value: View = { demo: false, accounts: [], account: '', chat: '', accountStates: new Map(), histories: new Map(), connecting: false, initialized: false, error: '', hasCredentials: false, photo: null, photoLoading: false };
  readonly store = writable(this.value);
  private selection = 0;
  private previewGeneration = 0;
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
      history = { messages: new Map(), hasOlder: false, loading: false, paging: false, refresh: 0, sendVersion: 0, actionVersion: 0, changes: new Map(), editing: new Set(), draft: '', styles: [], draftVersion: 0, reply: null, replyVersion: 0, deleted: new Set(), deleting: new Set(), sending: false, uploads: [], uploadVersion: 0, uploadGeneration: 0, preparing: false, error: '' };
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
    this.closePhoto();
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
    this.closePhoto();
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
    const actionVersion = history.actionVersion;
    const through = history.messages.size ? Math.max(...history.messages.keys()) : null;
    if (older) history.paging = true; else history.loading = true;
    history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'history', account, chat, before });
      if (response.kind !== 'history' || response.account !== account || response.chat !== chat || generation !== history.refresh) return;
      if (older) {
        for (const message of response.messages) if (!history.deleted.has(message.id) && !history.messages.has(message.id)) history.messages.set(message.id, message);
      } else {
        const oldest = response.messages[0]?.id;
        const newest = response.messages.at(-1)?.id;
        const keepOlder = response.has_older && oldest !== undefined && through !== null && oldest <= through;
        const retained = new Map([...history.messages].filter(([id]) =>
          (keepOlder && oldest !== undefined && id < oldest) ||
          (history.sendVersion !== sendVersion && (through === null || id > through) && (newest === undefined || id > newest))));
        for (const message of response.messages) if (!history.deleted.has(message.id)) retained.set(message.id, message);
        history.messages = retained;
      }
      for (const [id, change] of history.changes) {
        if (change.version > actionVersion) {
          if (!history.deleted.has(id) && history.messages.has(id)) history.messages.set(id, change.message);
        } else if (!older) {
          if (history.sending) { const current = history.messages.get(id); if (current) change.message = current; }
          else history.changes.delete(id);
        }
      }
      history.hasOlder = response.has_older;
    } catch (error) { if (generation === history.refresh) history.error = String(error); }
    finally { if (older) history.paging = false; else if (generation === history.refresh) history.loading = false; this.notify(); }
  }
  setDraft(text: string) {
    const history = this.history(this.value.account, this.value.chat);
    this.setFormattedDraft({ text, spans: adjustSpans(history.draft, text, history.styles) });
  }
  setFormattedDraft(body: FormattedText) {
    const history = this.history(this.value.account, this.value.chat);
    history.draft = body.text; history.styles = normalizeSpans(body.text, body.spans); history.draftVersion++; this.notify();
  }
  closePhoto() {
    this.previewGeneration++; this.value.photo = null; this.value.photoLoading = false; this.notify();
  }
  async preview(message: Message) {
    const { account, chat } = this.value;
    const generation = ++this.previewGeneration;
    this.value.photoLoading = true; this.notify();
    try {
      const response = await this.transport.call({ kind: 'preview', account, chat, message: message.id });
      if (response.kind !== 'preview') throw new Error('Некорректный ответ предпросмотра');
      if (generation === this.previewGeneration && this.value.account === account && this.value.chat === chat) {
        this.value.photo = { token: response.token, name: message.attachment ?? 'Фото' };
      }
    } catch (error) {
      if (generation === this.previewGeneration && this.value.account === account && this.value.chat === chat) this.history(account, chat).error = String(error);
    } finally { if (generation === this.previewGeneration) this.value.photoLoading = false; this.notify(); }
  }
  replyTo(message: Message | null) {
    const history = this.history(this.value.account, this.value.chat);
    if (message && (!message.can_reply || history.deleted.has(message.id))) return;
    history.reply = message; history.replyVersion++; this.notify();
  }
  async editMessage(account: string, chat: string, id: number, body: FormattedText) {
    const history = this.history(account, chat);
    if (history.editing.has(id) || history.deleted.has(id)) return false;
    history.editing.add(id); history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'edit_message', account, chat, message: id, body: { text: body.text, spans: normalizeSpans(body.text, body.spans) } });
      if (response.kind !== 'edited' || response.account !== account || response.chat !== chat || response.message.id !== id) throw new Error('Некорректный ответ редактирования');
      if (!history.deleted.has(id)) {
        history.messages.set(id, response.message);
        history.changes.set(id, { version: ++history.actionVersion, message: response.message });
      }
      return true;
    } catch (error) { history.error = String(error); return false; }
    finally { history.editing.delete(id); this.notify(); }
  }
  async deleteMessage(account: string, chat: string, id: number) {
    const history = this.history(account, chat);
    if (history.deleting.has(id)) return false;
    history.deleting.add(id); history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'delete_message', account, chat, message: id });
      if (response.kind !== 'deleted' || response.account !== account || response.chat !== chat || response.message !== id) throw new Error('Некорректный ответ удаления');
      history.deleted.add(id); history.messages.delete(id); history.changes.delete(id);
      if (history.reply?.id === id) { history.reply = null; history.replyVersion++; }
      return true;
    } catch (error) { history.error = String(error); return false; }
    finally { history.deleting.delete(id); this.notify(); }
  }
  private async releaseUploads(account: string, chat: string, tokens: string[]) {
    if (!tokens.length) return;
    try { await this.transport.call({ kind: 'release_uploads', account, chat, tokens }); }
    catch { this.history(account, chat).error = 'Не удалось освободить локальные вложения. Повторите выбор позже.'; this.notify(); }
  }
  async chooseUploads(uploadKind: UploadKind) {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    if (history.preparing || !account || !chat) return;
    const generation = ++history.uploadGeneration;
    const request = `${this.nonce()}:${generation}`;
    history.preparing = true; history.preparation = request; history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'choose_uploads', account, chat, request, upload_kind: uploadKind });
      if (response.kind !== 'prepared' || response.account !== account || response.chat !== chat) throw new Error('Некорректный ответ выбора вложений');
      if (generation !== history.uploadGeneration) { await this.releaseUploads(account, chat, response.files.map((file) => file.token)); return; }
      if (!response.cancelled) {
        const previous = history.uploads;
        history.uploads = response.files; history.uploadVersion++;
        this.notify();
        await this.releaseUploads(account, chat, previous.filter((file) => !response.files.some((current) => current.token === file.token)).map((file) => file.token));
      }
    } catch (error) { if (generation === history.uploadGeneration) history.error = String(error); }
    finally { if (generation === history.uploadGeneration) { history.preparing = false; history.preparation = undefined; } this.notify(); }
  }
  cancelPreparation() {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    const request = history.preparation;
    history.uploadGeneration++; history.preparing = false; history.preparation = undefined;
    if (request) void this.transport.call({ kind: 'cancel_upload_preparation', account, chat, request }).catch(() => {});
    this.notify();
  }
  removeUpload(index: number) {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    const file = history.uploads[index]; if (!file) return;
    history.uploads = history.uploads.filter((_, current) => current !== index);
    history.uploadVersion++; this.notify(); void this.releaseUploads(account, chat, [file.token]);
  }
  moveUpload(index: number, direction: number) {
    const history = this.history(this.value.account, this.value.chat);
    const target = index + direction;
    if (target < 0 || target >= history.uploads.length) return;
    const files = [...history.uploads]; [files[index], files[target]] = [files[target], files[index]];
    history.uploads = files; history.uploadVersion++; this.notify();
  }
  async send() {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    if (history.sending || history.preparing || (!history.draft.trim() && !history.uploads.length)) return;
    const text = history.draft;
    const spans = normalizeSpans(text, history.styles);
    const draftVersion = history.draftVersion;
    const reply = history.reply; const replyVersion = history.replyVersion;
    const uploadVersion = history.uploadVersion;
    const files = [...history.uploads];
    const identity = JSON.stringify([text, spans, files.map((file) => file.identity), reply?.id ?? null]);
    let attempt = history.attempt?.identity === identity ? history.attempt : undefined;
    if (!attempt) {
      const nonces: string[] = [];
      for (let tries = 0; nonces.length < Math.max(1, files.length) && tries < 128; tries++) { const nonce = this.nonce(); if (!nonces.includes(nonce)) nonces.push(nonce); }
      if (nonces.length !== Math.max(1, files.length)) { history.error = 'Не удалось создать идентификаторы отправки'; this.notify(); return; }
      attempt = { identity, nonces };
    }
    history.attempt = attempt; history.sending = true; history.error = ''; this.notify();
    try {
      const response = await this.transport.call({ kind: 'send', account, chat, submission: { text, spans, nonces: attempt.nonces, uploads: files.map((file) => file.token), reply_to: reply?.id ?? null } });
      if (response.kind !== 'sent' || response.account !== account || response.chat !== chat) throw new Error('Некорректный ответ отправки');
      for (const message of response.messages) if (!history.deleted.has(message.id)) history.messages.set(message.id, history.changes.get(message.id)?.message ?? message);
      history.sendVersion++;
      if (history.draftVersion === draftVersion) { history.draft = ''; history.styles = []; history.draftVersion++; }
      if (history.uploadVersion === uploadVersion) { history.uploads = []; history.uploadVersion++; }
      if (history.replyVersion === replyVersion) { history.reply = null; history.replyVersion++; }
      history.attempt = undefined;
      await this.releaseUploads(account, chat, files.filter((file) => !history.uploads.some((current) => current.token === file.token)).map((file) => file.token));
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
