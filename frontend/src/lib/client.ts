import { Images } from './images';
import {dialogState,folderContains,sameDialogChange,type DialogState} from './dialogs';
import type {DialogChange} from './generated/DialogChange';
import type {DialogSnapshot} from './generated/DialogSnapshot';
import {Profiles,type ProfileView} from './profiles';
import {OwnEditor,type OwnView} from './ownProfile';
import {Privacy,type PrivacyView} from './privacy';
import {Devices,type DevicesView} from './devices';
import type {OwnProfile} from './generated/OwnProfile';
import type {SearchOwner} from './search';
import type {ProfileSource} from './generated/ProfileSource';
import {Contacts,type ContactView} from './contacts';
import type {Contact} from './generated/Contact';
import {MessageSearch,type SearchView} from './search';
import type {SearchHit} from './generated/SearchHit';
import { mediaPresentation, pruneReveals, type MediaReveal } from './reveals';
import { writable } from 'svelte/store';
import { Player, type PlayerView } from './playback';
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
import type { Topic } from './generated/Topic';
import type { LoginQr } from './generated/LoginQr';
import { qrPath } from './qr';
import type { ReadState } from './generated/ReadState';
import type { WindowQuery } from './generated/WindowQuery';
import type { TopicCursor } from './generated/TopicCursor';
import type { TopicPermissions } from './generated/TopicPermissions';
import type { TopicWrite } from './generated/TopicWrite';
import type { TopicChange } from './generated/TopicChange';
import type { TopicResult } from './generated/TopicResult';
import { topicAllows, topicTitle, topicWriteKey, topicPatch, type TopicField } from './topics';
import { encode, decode, conversation, conversationKey, parentChat, type LocalRequest, type LocalResponse } from './conversation';
import type { Transport } from './transport';

const cursorKey = (cursor: TopicCursor | null) => cursor ? JSON.stringify([cursor.date, cursor.message, cursor.topic]) : 'null';
export const scope = (account: string, chat: string) => JSON.stringify([account, chat]);
type ChangeField = 'text' | 'pin' | 'reactions';
type Changes = Partial<Record<ChangeField, { version: number; value: Partial<Message> }>>;
const textFields = (message: Message): Partial<Message> => ({ text: message.text, summary: message.summary, spans: message.spans, links: message.links, edited: message.edited });
function overlay(message: Message, changes?: Changes, since = -1): Message {
  let result = message;
  for (const patch of Object.values(changes ?? {})) if (patch.version > since) result = { ...result, ...patch.value };
  return result;
}
export interface TopicList { permissions: TopicPermissions | null; writing: boolean; deleted: Set<number>; items: Map<number, Topic>; next: TopicCursor | null; loading: boolean; paging: boolean; generation: number; seen: Set<string>; error: string }
export interface History {
  jump: {message:number; focus:boolean} | null;
  openingReply: number | null;
  replyError: string;
  reveals: Map<number, MediaReveal>;
  topic: Topic | null;
  topicVersion: number;
  topicChanges: Partial<Record<TopicField, { version: number; value: string | boolean }>>;
  messages: Map<number, Message>;
  pendingTail: Map<number, Message>;
  hasOlder: boolean;
  hasNewer: boolean;
  loaded: boolean;
  anchor: number | null;
  position: number;
  read: ReadState | null;
  reading: boolean;
  readGeneration: number;
  failedRead?: string;
  readError?: string;
  loading: boolean;
  paging: boolean;
  refresh: number;
  sendVersion: number;
  actionVersion: number;
  changes: Map<number, Changes>;
  marking: Set<number>;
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
interface AccountState { chats: Chat[]; step: LoginStep | null; reconnecting: boolean; failed: boolean; connection: string; realm: number }
export interface Scheduler { set(work: () => Promise<void>, delay: number): unknown; clear(handle: unknown): void }
const timers: Scheduler = { set: (work, delay) => setTimeout(() => { void work(); }, delay), clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>) };
function sequence(value: string): bigint | undefined { if (!/^(0|[1-9][0-9]{0,19})$/.test(value)) return; const result = BigInt(value); return result <= 18446744073709551615n ? result : undefined; }
export interface ForwardDraft { account: string; source: string; message: Message; destination: string; busy: boolean; error: string }
export interface QrAttempt { account: string; connection: string; realm: number; attempt: string; code: LoginQr | null; cancelling: boolean; busy: boolean; error: string }
export interface PhotoView {
  token: string; name: string; account: string; chat: string; message: number; spoilerReference: string | null;
  busy: 'copy' | 'save' | null; error: string; feedback: string;
}
export interface View {
  privacy:PrivacyView|null;
  devices:DevicesView|null;
  ownProfile:OwnView|null;
  profiles:ProfileView|null;
  contacts:ContactView|null;
  search:SearchView|null;
  dialogs:Map<string,DialogState>;
  playback: PlayerView | null;
  qr: QrAttempt | null;
  demo: boolean;
  accounts: Account[];
  account: string;
  chat: string;
  accountStates: Map<string, AccountState>;
  histories: Map<string, History>;
  forums: Map<string, TopicList>;
  connecting: boolean;
  retrying: boolean;
  initialized: boolean;
  error: string;
  hasCredentials: boolean;
  commonReactions: string[];
  photo: PhotoView | null;
  photoLoading: boolean;
  forward: ForwardDraft | null;
}

export class Client {
  readonly value: View = { devices:null, privacy:null, ownProfile:null, profiles:null, contacts:null, search:null, dialogs:new Map(), playback: null, qr: null, demo: false, accounts: [], account: '', chat: '', accountStates: new Map(), histories: new Map(), forums: new Map(), connecting: false, retrying: false, initialized: false, error: '', hasCredentials: false, commonReactions: [], photo: null, photoLoading: false, forward: null };
  readonly store = writable(this.value);
  readonly player: Player;
  readonly messageSearch:MessageSearch;
  readonly contacts:Contacts;
  readonly profiles:Profiles;
  readonly ownEditor:OwnEditor;
  readonly privacy:Privacy;
  readonly devices:Devices;
  private ownVersions=new Map<string,{connection:string;realm:number;revision:bigint;profile:OwnProfile}>();
  private selection = 0;
  private replyJob?: {account:string; chat:string; history:History; message:number; reply:number};
  private qrTimer: unknown;
  private qrWork?: Promise<void>;
  private previewGeneration = 0;
  private refreshing = new Set<string>();
  private dirty = new Set<string>();
  private retryHandle: unknown;
  private retryAttempt = 0;
  private disposed = false;
  private cleanupHandle: unknown;
  private cleanup: Promise<void> | undefined;
  private releases = new Map<string, { account: string; chat: string; tokens: Set<string> }>();
  private readVersions = new Map<string, bigint>();
  private dialogReadSerial=0n;
  private dialogReads=new Map<string,{revision:bigint;serial:bigint;unread:number;marked:boolean}>();
  private manualReads = new Set<string>();
  private manualBusy = new Map<string, symbol>();
  private topicAttempts = new Map<string, { account: string; nonce: string }>();
  private forwardAttempts = new Map<string, { account: string; nonce: string; busy: boolean }>();
  private resyncing = false;
  private resyncAgain = false;
  readonly images: Images;
  constructor(readonly transport: Transport, readonly nonce = () => {
    const array = crypto.getRandomValues(new BigInt64Array(1));
    return (array[0] || 1n).toString();
  }, readonly scheduler: Scheduler = timers) {
    this.images = new Images((account, connection, reference) => this.transport.call({kind:'load_image',account,reference},connection), account => {
      const state=this.value.accountStates.get(account);
      return !this.disposed && state?.step === 'authorized' && !state.failed ? {connection:state.connection,realm:state.realm} : null;
    });
    this.player = new Player((request) => this.call(request), () => {
      const { account, chat } = this.value; const state = this.value.accountStates.get(account);
      return !this.disposed && chat && state?.step === 'authorized' && !state.failed ? { account, chat, connection: state.connection, realm: state.realm } : null;
    }, () => { this.value.playback = this.player.value; this.notify(); }, this.nonce, this.scheduler);
    this.messageSearch=new MessageSearch((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed ? {account,connection:state.connection,realm:state.realm}:null;
    },(hit,current,complete,mayFocus)=>this.showSearchHit(hit,current,complete,mayFocus),()=>{this.value.search=this.messageSearch.value;this.notify();});
    this.contacts=new Contacts((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed?{account,connection:state.connection,realm:state.realm}:null;
    },(contact,current,complete)=>this.showContact(contact,current,complete),()=>{this.value.contacts=this.contacts.value;this.notify();});
    this.profiles=new Profiles((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed?{account,connection:state.connection,realm:state.realm}:null;
    },()=>{this.value.profiles=this.profiles.value;this.notify();});
    this.ownEditor=new OwnEditor((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed?{account,connection:state.connection,realm:state.realm}:null;
    },()=>{this.value.ownProfile=this.ownEditor.value;this.notify();},(owner,profile,revision)=>this.rememberOwn(owner,profile,revision));
    this.devices=new Devices((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed?{account,connection:state.connection,realm:state.realm}:null;
    },()=>{this.value.devices=this.devices.value;this.notify();});
    this.privacy=new Privacy((request,connection)=>this.transport.call(request,connection),()=>{
      const account=this.value.account,state=this.value.accountStates.get(account);
      return !this.disposed && state?.step==='authorized' && !state.failed?{account,connection:state.connection,realm:state.realm}:null;
    },()=>{this.value.privacy=this.privacy.value;this.notify();});
  }
  private rememberOwn(owner:SearchOwner,profile:OwnProfile,value:string){
    const state=this.value.accountStates.get(owner.account),revision=sequence(value),old=this.ownVersions.get(owner.account);
    if(this.disposed || !state || state.failed || state.step!=='authorized' || state.connection!==owner.connection || state.realm!==owner.realm || revision===undefined || old && old.connection===owner.connection && old.realm===owner.realm && old.revision>=revision)return;
    this.ownVersions.set(owner.account,{connection:owner.connection,realm:owner.realm,revision,profile});
    const account=this.value.accounts.find(account=>account.key===owner.account);if(account)account.label=[profile.details.first_name,profile.details.last_name].filter(Boolean).join(' ') || 'Мой аккаунт';
    for(const [key,history] of this.value.histories)if(JSON.parse(key)[0]===owner.account){for(const message of [...history.messages.values(),...history.pendingTail.values()])this.decorateOwn(owner.account,message);if(history.reply)this.decorateOwn(owner.account,history.reply);}
    this.notify();
  }
  private decorateOwn(account:string,message:Message){const known=this.ownVersions.get(account);if(!known)return;const name=[known.profile.details.first_name,known.profile.details.last_name].filter(Boolean).join(' ');if(message.self_authored){message.sender=name;message.avatar=known.profile.avatar;}if(message.reply_preview?.self_authored)message.reply_preview.sender=name;}
  openDevices(){this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();this.closePhoto();return this.devices.open();}
  openPrivacy(){this.devices.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();this.closePhoto();return this.privacy.open();}
  openOwnProfile(){this.devices.close(false);this.privacy.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();this.closePhoto();return this.ownEditor.open();}
  openProfile(source:ProfileSource|null){this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.contacts.close();this.messageSearch.close();this.closePhoto();return this.profiles.open(source);}
  openSender(message:Message){const current=this.history(this.value.account,this.value.chat).messages.get(message.id);if(!message.sender_peer || current?.sender_peer!==message.sender_peer || this.history(this.value.account,this.value.chat).deleted.has(message.id))return;return this.openProfile({kind:'sender',peer:message.sender_peer,message:message.id,target:conversation(this.value.chat)});}
  openContacts(){this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.messageSearch.close();this.closePhoto();return this.contacts.open();}
  openMessageSearch(scoped=false){this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.closePhoto();return this.messageSearch.open(scoped && this.value.chat?parentChat(this.value.chat):null);}
  private async showContact(contact:Contact,current:()=>boolean,complete:()=>void):Promise<boolean>{
    const account=this.value.account,source=this.value.chat,selection=this.selection,id=contact.chat.id;
    const revision=this.value.dialogs.get(account)?.revision;
    const owns=()=>current() && this.value.account===account && this.value.chat===source && this.selection===selection;
    if(!owns() || !await this.load(account,id,false,{kind:'open'},owns)){
      if(owns())throw new Error(this.history(account,id).error || 'Контакт больше недоступен');return false;
    }
    if(!owns())return false;
    const owner=this.account(account),known=owner.chats.find(chat=>chat.id===id);
    if(!known)owner.chats=[...owner.chats,contact.chat];
    else if(this.value.dialogs.get(account)?.revision===revision)owner.chats=owner.chats.map(chat=>chat.id===id?{...chat,title:contact.chat.title,avatar:contact.chat.avatar,can_write:contact.chat.can_write,chat_kind:contact.chat.chat_kind}:chat);
    this.adjustDialogView(account,id);this.hideMedia();this.closePhoto();this.value.chat=id;this.manualReads.delete(scope(account,id));complete();this.notify();return true;
  }
  private async showSearchHit(hit:SearchHit,current:()=>boolean,complete:()=>void,mayFocus:()=>boolean):Promise<boolean>{
    const account=this.value.account,source=this.value.chat,selection=this.selection,destination=conversationKey(hit.target);
    const listRevision=this.value.dialogs.get(account)?.revision;
    const owns=()=>current() && this.value.account===account && this.value.chat===source && this.selection===selection;
    if(!owns())return false;
    if(!await this.load(account,destination,false,{kind:'around',message:hit.message},owns)){
      if(owns())throw new Error(this.history(account,destination).error || 'Сообщение больше недоступно');
      return false;
    }
    if(!owns())return false;
    const owner=this.account(account),history=this.history(account,destination);
    if(!owner.chats.some(chat=>chat.id===hit.chat.id))owner.chats=[...owner.chats,hit.chat];
    else if(this.value.dialogs.get(account)?.revision===listRevision)owner.chats=owner.chats.map(chat=>chat.id===hit.chat.id?{...chat,title:hit.chat.title,can_write:hit.chat.can_write,forum:hit.chat.forum,saved_messages:hit.chat.saved_messages,chat_kind:hit.chat.chat_kind}:chat);
    const focus=mayFocus();this.adjustDialogView(account,hit.chat.id);this.hideMedia();this.closePhoto();this.value.chat=destination;
    history.jump={message:hit.message,focus};history.position++;
    this.manualReads.delete(scope(account,hit.chat.id));complete();this.notify();return true;
  }
  notify() { this.store.set(this.value); }
  history(account: string, chat: string): History {
    const key = scope(account, chat);
    let history = this.value.histories.get(key);
    if (!history) {
      history = { jump: null, openingReply: null, replyError: '', reveals: new Map(), topic: null, topicVersion: 0, topicChanges: {}, messages: new Map(), pendingTail: new Map(), hasOlder: false, hasNewer: false, loaded: false, anchor: null, position: 0, read: null, reading: false, readGeneration: 0, loading: false, paging: false, refresh: 0, sendVersion: 0, actionVersion: 0, changes: new Map(), marking: new Set(), editing: new Set(), draft: '', styles: [], draftVersion: 0, reply: null, replyVersion: 0, deleted: new Set(), deleting: new Set(), sending: false, uploads: [], uploadVersion: 0, uploadGeneration: 0, preparing: false, error: '' };
      this.value.histories.set(key, history);
    }
    return history;
  }
  async call(request: LocalRequest): Promise<LocalResponse> {
    if (this.disposed && !['cancel_playback', 'release_playback'].includes(request.kind)) return Promise.reject(new Error('Окно закрыто'));
    const connection = 'account' in request && !['connect', 'release_uploads', 'cancel_upload_preparation', 'cancel_playback', 'release_playback', 'playback_status'].includes(request.kind) ? this.value.accountStates.get(request.account)?.connection : undefined;
    return decode(await this.transport.call(encode(request), connection));
  }
  private account(account: string): AccountState {
    let state = this.value.accountStates.get(account);
    if (!state) { state = { chats: [], step: null, reconnecting: false, failed: false, connection: '0', realm: 0 }; this.value.accountStates.set(account, state); }
    return state;
  }
  private owns(account: string, chat: string, history: History) { return !this.disposed && this.value.histories.get(scope(account, chat)) === history; }
  private cancelReply() {
    const job=this.replyJob; this.replyJob=undefined;
    if(job)job.history.openingReply=null;
  }
  private hideMedia() { this.cancelReply(); this.value.histories.get(scope(this.value.account,this.value.chat))?.reveals.clear(); }
  private invalidateConnection(account: string) {
    if(this.devices.value?.account===account)this.devices.close(false);
    if(this.privacy.value?.account===account)this.privacy.close(false);
    if(this.ownEditor.value?.account===account)this.ownEditor.close(false);
    this.ownVersions.delete(account);
    if(this.profiles.value?.account===account)this.profiles.close(false);
    if(this.contacts.value?.account===account)this.contacts.close();
    if(this.messageSearch.value?.account===account)this.messageSearch.close();
    const dialogs=this.value.dialogs.get(account);
    if(dialogs){dialogs.revision=0n;dialogs.generation++;dialogs.loading=false;dialogs.pending.clear();dialogs.error='';dialogs.errors.clear();}

    if(this.replyJob?.account===account)this.cancelReply();
    this.images.invalidate(account);
    if (this.value.qr?.account === account) this.dismissQr();
    if (this.value.account === account) this.closePhoto();
    for (const map of [this.readVersions, this.manualBusy, this.dialogReads]) for (const key of map.keys()) if (JSON.parse(key)[0] === account) map.delete(key);
    for (const [key, history] of this.value.histories) if (JSON.parse(key)[0] === account) {
      history.reveals.clear(); history.refresh++; history.loading = false; history.paging = false;
      history.readGeneration++; history.read = null; history.reading = false; history.failedRead = undefined; history.readError = '';
      history.uploadGeneration++; history.preparing = false; history.preparation = undefined;
    }
    for (const [key, state] of this.value.forums) if (JSON.parse(key)[0] === account) { state.generation++; state.loading = false; state.paging = false; }
  }
  private applyConnection(response: Extract<LocalResponse, { kind: 'connection' }>): AccountState | undefined {
    const next = sequence(response.connection); if (next === undefined || next === 0n) throw new Error('Некорректное соединение');
    const state = this.account(response.account); const current = sequence(state.connection) ?? 0n;
    if (next < current) return;
    if (next === current && state.failed) throw new Error('Соединение аккаунта завершено');
    if (next !== current) { state.connection = response.connection; state.failed = false; state.reconnecting = false; this.invalidateConnection(response.account); }
    if (state.step === 'authorized' && response.step !== 'authorized') {
      if(this.devices.value?.account===response.account)this.devices.close(false);
      if(this.privacy.value?.account===response.account)this.privacy.close(false);
      if(this.ownEditor.value?.account===response.account)this.ownEditor.close(false);
      this.ownVersions.delete(response.account);
      if(this.profiles.value?.account===response.account)this.profiles.close(false);
      if(this.contacts.value?.account===response.account)this.contacts.close();
      if(this.messageSearch.value?.account===response.account)this.messageSearch.close();
      state.realm++; state.chats = []; this.images.invalidate(response.account);
      if (this.value.forward?.account === response.account) this.closeForward();
      for (const map of [this.readVersions, this.manualReads, this.manualBusy, this.dialogReads]) for (const key of map.keys()) if (JSON.parse(key)[0] === response.account) map.delete(key);
      for (const [key, entry] of this.topicAttempts) if (entry.account === response.account) this.topicAttempts.delete(key);
      for (const [key, entry] of this.forwardAttempts) if (entry.account === response.account) this.forwardAttempts.delete(key);
      for (const [key, entry] of this.releases) if (entry.account === response.account) this.releases.delete(key);
      this.value.dialogs.delete(response.account);
      for (const key of this.value.histories.keys()) if (JSON.parse(key)[0] === response.account) this.value.histories.delete(key);
      for (const key of this.value.forums.keys()) if (JSON.parse(key)[0] === response.account) this.value.forums.delete(key);
      if (this.value.account === response.account) this.value.chat = '';
    }
    state.step = response.step; this.notify(); return state;
  }
  private cancelRetry() {
    if (this.retryHandle !== undefined) this.scheduler.clear(this.retryHandle);
    this.retryHandle = undefined; this.value.retrying = false;
  }
  private scheduleRetry(account: string, selected: number) {
    if (this.disposed || account !== this.value.account || selected !== this.selection || this.retryHandle !== undefined) return;
    const delay = Math.min(30000, 1000 * 2 ** Math.min(this.retryAttempt++, 5));
    this.value.retrying = true;
    this.retryHandle = this.scheduler.set(async () => {
      this.retryHandle = undefined; this.value.retrying = false;
      if (!this.disposed && account === this.value.account && selected === this.selection) await this.connect(account, true, true);
    }, delay);
  }
  dispose() { this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close(); this.hideMedia(); this.closePhoto(); this.images.dispose(); this.player.dispose(); this.dismissQr(); this.disposed = true; this.selection++; this.cancelRetry(); if (this.cleanupHandle !== undefined) this.scheduler.clear(this.cleanupHandle); this.cleanupHandle = undefined; this.releases.clear(); this.value.forward = null; this.forwardAttempts.clear(); }
  async reconnect() { if (this.value.account) await this.connect(this.value.account, true); }
  async startup() {
    try {
      const response = await this.call({ kind: 'startup' });
      if (response.kind !== 'startup') throw new Error('Некорректный ответ запуска');
      this.messageSearch.setScope(response.search_scope ?? '0');
      this.contacts.setScope(response.search_scope ?? '0');
      this.profiles.setScope(response.search_scope ?? '0');
      this.ownEditor.setScope(response.search_scope ?? '0');
      this.devices.setScope(response.search_scope ?? '0');
      this.privacy.setScope(response.search_scope ?? '0');
      this.value.demo = response.demo;
      this.value.accounts = response.accounts;
      this.value.hasCredentials = response.has_credentials;
      this.value.commonReactions = response.common_reactions;
      this.value.initialized = true; this.value.error = ''; this.notify();
      if (response.auto_connect) await this.connect(response.auto_connect);
    } catch (error) { this.value.initialized = true; this.value.error = String(error); this.notify(); }
  }
  async connect(account: string, keepChat = false, automatic = false) {
    if (this.disposed) return;
    this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();
    this.dismissQr();
    this.cancelRetry(); if (!automatic) this.retryAttempt = 0;
    const chat = keepChat && this.value.account === account ? this.value.chat : '';
    const selected = ++this.selection;
    this.hideMedia(); this.closePhoto(); if (this.value.account !== account) this.closeForward(); this.account(account);
    this.value.account = account; this.value.chat = chat; this.value.connecting = true; this.value.error = ''; this.notify();
    try {
      const response = await this.call({ kind: 'connect', account });
      if (this.disposed) return;
      if (response.kind !== 'connection' || response.account !== account) throw new Error('Некорректный аккаунт');
      const state = this.applyConnection(response); if (!state) return;
      if (response.step === 'authorized') {
        if (this.releases.size) await this.flushReleases();
        await this.refreshChats(account);
        if (selected === this.selection && this.value.account === account && this.value.chat && state.chats.some((item) => item.id === parentChat(this.value.chat))) await this.openConversation(account, this.value.chat);
      }
      if (state.failed) throw new Error('Соединение аккаунта завершено');
      if (selected === this.selection) { this.retryAttempt = 0; this.cancelRetry(); }
    } catch (error) { if (!this.disposed && selected === this.selection) { this.value.error = String(error); this.scheduleRetry(account, selected); } }
    finally { if (selected === this.selection) this.value.connecting = false; this.notify(); }
  }
  async login(value: string, restart = false) {
    const account = this.value.account; const selected = this.selection;
    this.value.connecting = true; this.value.error = ''; this.notify();
    try {
      const response = await this.call(restart ? { kind: 'restart_login', account } : { kind: 'login', account, value });
      if (this.disposed) return;
      if (response.kind !== 'connection' || response.account !== account) throw new Error('Некорректный ответ входа');
      const state = this.applyConnection(response);
      if (state?.step === 'authorized') await this.refreshChats(account);
    } catch (error) { if (!this.disposed && selected === this.selection && this.value.account === account) this.value.error = String(error); }
    finally { if (selected === this.selection) this.value.connecting = false; this.notify(); }
  }
  private clearQrTimer() { if (this.qrTimer !== undefined) this.scheduler.clear(this.qrTimer); this.qrTimer = undefined; }
  private ownsQr(qr: QrAttempt) {
    const state = this.value.accountStates.get(qr.account);
    return !this.disposed && this.value.qr === qr && this.value.account === qr.account && state?.connection === qr.connection && state.realm === qr.realm && !state.failed;
  }
  private qrCall(qr: QrAttempt, kind: 'qr_login' | 'qr_status' | 'cancel_qr' | 'demo_scan_qr') {
    return this.transport.call({ kind, account: qr.account, attempt: qr.attempt }, qr.connection);
  }
  dismissQr() {
    const qr = this.value.qr; if (!qr) return;
    this.clearQrTimer(); this.value.qr = null;
    if (qr.busy) void this.qrCall(qr, 'cancel_qr').catch(() => {});
    this.notify();
  }
  async startQr() {
    if (this.disposed || this.value.qr) return;
    const account = this.value.account; const state = this.value.accountStates.get(account);
    if (!state || state.step !== 'phone' || state.failed || this.value.connecting) return;
    const qr: QrAttempt = { account, connection: state.connection, realm: state.realm, attempt: this.nonce(), code: null, cancelling: false, busy: true, error: '' };
    this.value.qr = qr; this.value.error = ''; this.notify();
    const work = async () => {
      try {
        const response = await this.qrCall(qr, 'qr_login');
        if (!this.ownsQr(qr)) return;
        if (response.kind !== 'connection' || response.account !== account || response.connection !== qr.connection) throw new Error('Некорректное подтверждение QR-входа');
        this.clearQrTimer(); this.value.qr = null;
        const next = this.applyConnection(response);
        if (next?.step === 'authorized') await this.refreshChats(account);
      } catch (error) { if (this.ownsQr(qr)) { this.clearQrTimer(); qr.code = null; qr.busy = false; qr.error = String(error); } }
      finally { qr.busy = false; this.notify(); }
    };
    this.qrWork = work(); void this.pollQr(qr); await this.qrWork;
  }
  private async pollQr(qr: QrAttempt) {
    if (!this.ownsQr(qr) || !qr.busy || qr.cancelling) return;
    try {
      const response = await this.qrCall(qr, 'qr_status');
      if (!this.ownsQr(qr) || !qr.busy || qr.cancelling) return;
      if (response.kind !== 'qr' || response.account !== qr.account || response.attempt !== qr.attempt) throw new Error('Некорректный ответ QR-входа');
      if (response.code) qrPath(response.code);
      qr.code = response.code; qr.error = '';
    } catch (error) { if (this.ownsQr(qr)) { qr.code = null; qr.error = String(error); } }
    finally {
      if (this.ownsQr(qr) && qr.busy && !qr.cancelling) this.qrTimer = this.scheduler.set(() => this.pollQr(qr), 1000);
      this.notify();
    }
  }
  async cancelQr() {
    const qr = this.value.qr; if (!qr || qr.cancelling) return;
    this.clearQrTimer(); qr.cancelling = true; qr.code = null; qr.error = ''; this.notify();
    const work = this.qrWork;
    try {
      if (qr.busy) { const response = await this.qrCall(qr, 'cancel_qr'); if (response.kind !== 'done') throw new Error('Некорректное подтверждение отмены QR'); }
      await work;
      if (this.value.qr === qr) { this.value.qr = null; this.notify(); }
    } catch (error) { if (this.ownsQr(qr)) { qr.cancelling = false; qr.error = String(error); this.notify(); } }
  }
  async demoScanQr() {
    const qr = this.value.qr;
    if (this.value.demo && qr && this.ownsQr(qr) && !qr.cancelling) {
      try { await this.qrCall(qr, 'demo_scan_qr'); } catch (error) { if (this.ownsQr(qr)) { qr.error = String(error); this.notify(); } }
    }
  }
  dialogs(account:string):DialogState {
    let state=this.value.dialogs.get(account);if(!state){state=dialogState();this.value.dialogs.set(account,state);}return state;
  }
  selectFolder(account:string,id:number|null) {
    const state=this.dialogs(account);if(id!==null && !state.folders.some(folder=>folder.id===id))return;
    state.selected=id;state.archive=false;this.notify();
  }
  archiveView(account:string,value:boolean){this.dialogs(account).archive=value;this.notify();}
  private acceptDialogs(account:string,state:DialogState,snapshot:DialogSnapshot,started:bigint):boolean {
    const revision=sequence(snapshot.revision);if(revision===undefined)throw new Error('Некорректная версия списка чатов');
    if(revision<state.revision)return false;
    const owner=this.value.accountStates.get(account);if(!owner)return false;
    const current=new Map(owner.chats.map(chat=>[chat.id,chat]));
    const readCommits=new Map<string,bigint>(),readClears:string[]=[];
    const chats=snapshot.chats.map(chat=>{
      const received=sequence(chat.read_revision);if(received===undefined)throw new Error('Некорректная версия чтения списка');
      const key=scope(account,chat.id),known=this.readVersions.get(key),overlay=this.dialogReads.get(key),previous=current.get(chat.id);
      // Automatic visible receipts do not advance the manual read revision.
      // Preserve receipts confirmed after this request began even at equal revisions.
      if(known!==undefined && (received<known || (received===known && overlay && overlay.serial>started))) {
        const retained=overlay ?? (previous ? {unread:previous.unread,marked:previous.unread_mark}:undefined);
        if(retained)return {...chat,unread:retained.unread,unread_mark:retained.marked};
      }else {readCommits.set(key,received);if(overlay && received>=overlay.revision)readClears.push(key);}
      return chat;
    });
    for(const [key,value] of readCommits)this.readVersions.set(key,value);
    for(const key of readClears)this.dialogReads.delete(key);
    state.revision=revision;owner.chats=chats;
    if(snapshot.folders!==null){state.folders=snapshot.folders;if(state.selected!==null && !state.folders.some(folder=>folder.id===state.selected))state.selected=null;}
    state.folderError=snapshot.folder_error ?? (snapshot.folders===null ? 'Папки не загружены. Обновите список.':'');
    state.error='';return true;
  }
  async loadDialogs(account:string):Promise<boolean> {
    const state=this.dialogs(account),owner=this.value.accountStates.get(account);if(!owner || owner.failed || this.disposed)return false;
    const connection=owner.connection,realm=owner.realm,generation=++state.generation,started=this.dialogReadSerial;
    const current=()=>!this.disposed && this.value.dialogs.get(account)===state && this.value.accountStates.get(account)===owner && owner.connection===connection && owner.realm===realm && !owner.failed;
    state.loading=true;state.error='';this.notify();
    try {
      const response=await this.call({kind:'dialogs',account,extra:this.value.account===account && this.value.chat?parentChat(this.value.chat):null});if(!current() || generation!==state.generation)return false;
      if(response.kind!=='dialogs' || response.account!==account)throw new Error('Некорректный список чатов');
      if(this.acceptDialogs(account,state,response.snapshot,started))for(const key of state.errors.keys())if(!state.pending.has(key))state.errors.delete(key);return true;
    }catch(error){if(current() && generation===state.generation)state.error=String(error);return false;}
    finally {if(current() && generation===state.generation)state.loading=false;this.notify();}
  }
  async writeDialog(account:string,dialog:string,change:DialogChange):Promise<boolean> {
    const state=this.dialogs(account),owner=this.value.accountStates.get(account);
    if(!owner || owner.failed || this.disposed || state.pending.has(dialog) || !owner.chats.some(chat=>chat.id===dialog))return false;
    const connection=owner.connection,realm=owner.realm,started=this.dialogReadSerial,job={token:Symbol(),change};state.pending.set(dialog,job);state.errors.delete(dialog);this.notify();
    const current=()=>!this.disposed && this.value.dialogs.get(account)===state && this.value.accountStates.get(account)===owner && owner.connection===connection && owner.realm===realm && !owner.failed;
    try {
      const response=await this.call({kind:'write_dialog',account,dialog,change});if(!current())return false;
      if(response.kind!=='dialog_changed' || response.account!==account || response.dialog!==dialog || !sameDialogChange(response.change,change))throw new Error('Некорректное подтверждение настройки чата');
      this.acceptDialogs(account,state,response.snapshot,started);
      if(change.kind==='archived' && this.value.account===account && parentChat(this.value.chat)===dialog)state.archive=owner.chats.find(chat=>chat.id===dialog)?.archived ?? state.archive;
      return true;
    }catch(error){if(current())state.errors.set(dialog,`Изменение не подтверждено. Обновите список перед повтором. ${String(error)}`);return false;}
    finally {if(state.pending.get(dialog)===job)state.pending.delete(dialog);this.notify();}
  }
  async refreshChats(account: string) {
    const accepted=await this.loadDialogs(account);
    if(!accepted && this.value.dialogs.get(account)?.error)throw new Error(this.dialogs(account).error);
  }
  async selectChat(chat: string) {
    this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();
    this.hideMedia(); this.closePhoto();
    this.adjustDialogView(this.value.account,parentChat(chat));
    this.value.chat = chat; this.notify();
    this.manualReads.delete(scope(this.value.account, parentChat(chat)));
    await this.openConversation(this.value.account, chat, true);
  }
  private adjustDialogView(account:string,id:string){
    const dialogs=this.value.dialogs.get(account),known=this.account(account).chats.find(item=>item.id===id);
    if(dialogs && known){const folder=dialogs.folders.find(item=>item.id===dialogs.selected);if(dialogs.archive || !folder || !folderContains(folder,known)){dialogs.selected=null;dialogs.archive=known.archived;}}
  }
  forum(account: string, chat: string): TopicList {
    const key = scope(account, parentChat(chat)); let state = this.value.forums.get(key);
    if (!state) { state = { permissions: null, writing: false, deleted: new Set(), items: new Map(), next: null, loading: false, paging: false, generation: 0, seen: new Set(), error: '' }; this.value.forums.set(key, state); }
    return state;
  }
  isForumRoot(account: string, key: string) { return !!key && conversation(key).topic === null && !!this.account(account).chats.find((chat) => chat.id === key)?.forum; }
  private async openConversation(account: string, key: string, explicit = false) {
    if (this.isForumRoot(account, key)) await this.loadTopics(account, key);
    else await this.load(account, key, false, explicit ? { kind: 'open' } : undefined);
  }
  async selectTopic(topic: number) {
    this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();
    const { account, chat } = this.value; const parent = parentChat(chat); const metadata = this.forum(account, parent).items.get(topic);
    if (!metadata) return;
    const key = conversationKey({ chat: parent, topic }); this.hideMedia(); this.closePhoto(); this.value.chat = key;
    this.history(account,key).topic = metadata; this.manualReads.delete(scope(account, parent)); this.notify(); await this.load(account,key,false,{ kind: 'open' });
  }
  async back() {
    this.devices.close(false);this.privacy.close(false);this.ownEditor.close(false);this.profiles.close(false);this.contacts.close();this.messageSearch.close();
    this.hideMedia(); this.closePhoto();
    const { account, chat } = this.value;
    if (chat && conversation(chat).topic !== null) { this.value.chat = parentChat(chat); this.notify(); await this.loadTopics(account, this.value.chat); }
    else { this.value.chat = ''; this.notify(); }
  }
  async loadTopics(account: string, forum: string, older = false) {
    const state = this.forum(account, forum); const identity = scope(account,forum);
    if (older && (state.loading || state.paging || !state.next)) return;
    const cursor = older ? state.next : null; const generation = older ? state.generation : ++state.generation;
    if (older) state.paging = true; else { state.loading = true; state.paging = false; }
    state.error = ''; this.notify();
    try {
      const response = await this.call({ kind: 'topics', account, forum, cursor });
      if (this.disposed || this.value.forums.get(identity) !== state || state.generation !== generation) return;
      if (response.kind !== 'topics' || response.account !== account || response.forum !== forum || cursorKey(response.cursor) !== cursorKey(cursor)) throw new Error('Некорректная страница тем');
      if (!older) { state.items.clear(); state.seen.clear(); }
      for (const topic of response.topics) if (!state.deleted.has(topic.id)) state.items.set(topic.id, topic);
      if (!older || response.permissions !== null) state.permissions = response.permissions;
      if (cursor) state.seen.add(cursorKey(cursor));
      state.next = response.next && !state.seen.has(cursorKey(response.next)) ? response.next : null;
    } catch (error) { if (this.value.forums.get(identity) === state && generation === state.generation) state.error = String(error); }
    finally { if (generation === state.generation) { state.loading = false; state.paging = false; } this.notify(); }
  }
  async createTopic(account: string, forum: string, value: string): Promise<TopicResult | null> {
    const state = this.forum(account, forum); if (state.writing || this.disposed) return null;
    if (!state.permissions?.create) { state.error = 'Создание тем недоступно'; this.notify(); return null; }
    let title; try { title = topicTitle(value); } catch (error) { state.error = String(error); this.notify(); return null; }
    const identity = JSON.stringify([account, forum, title]); let attempt = this.topicAttempts.get(identity);
    if (!attempt) {
      if (this.topicAttempts.size >= 80) { state.error = 'Достигнут лимит неподтверждённых тем'; this.notify(); return null; }
      attempt = { account, nonce: this.nonce() }; this.topicAttempts.set(identity, attempt);
    }
    const result = await this.writeTopic(account, forum, { kind: 'create', title, nonce: attempt.nonce });
    if (result?.kind === 'created' && this.topicAttempts.get(identity) === attempt) this.topicAttempts.delete(identity);
    return result;
  }
  async changeTopic(account: string, forum: string, original: Topic, change: TopicChange): Promise<TopicResult | null> {
    const state = this.forum(account, forum);
    if (state.writing || this.disposed) return null;
    if (!topicAllows(state.permissions, original, change)) { state.error = 'У вас нет права менять эту тему'; this.notify(); return null; }
    if (change.kind === 'rename') { try { change = { kind: 'rename', title: topicTitle(change.title) }; } catch (error) { state.error = String(error); this.notify(); return null; } }
    return this.writeTopic(account, forum, { kind: 'change', original: { ...original }, change });
  }
  private async writeTopic(account: string, forum: string, write: TopicWrite): Promise<TopicResult | null> {
    const state = this.forum(account, forum); if (state.writing || this.disposed) return null;
    const owns = () => !this.disposed && this.value.forums.get(scope(account, forum)) === state;
    state.writing = true; state.error = ''; this.notify();
    try {
      const response = await this.call({ kind: 'write_topic', account, forum, write });
      if (!owns()) return null;
      if (response.kind !== 'topic_written' || response.account !== account || response.forum !== forum || topicWriteKey(response.write) !== topicWriteKey(write)) throw new Error('Некорректный ответ изменения темы');
      const result = response.result;
      if (write.kind === 'create') {
        if (result.kind === 'unconfirmed') { state.error = 'Создание пока не подтверждено. Проверьте список тем перед повтором. Повтор сохранит идентификатор.'; return result; }
        if (result.kind !== 'created' || result.topic.id <= 1 || result.topic.title !== write.title) throw new Error('Некорректная созданная тема');
      } else if (result.kind === 'updated') {
        const change = write.change;
        const applied = change.kind === 'rename' ? result.topic.title === change.title : change.kind === 'closed' ? result.topic.closed === change.closed : change.kind === 'hidden' ? result.topic.hidden === change.hidden : change.kind === 'pinned' ? result.topic.pinned === change.pinned : false;
        if (result.topic.id !== write.original.id || !applied) throw new Error('Некорректная изменённая тема');
      } else if (result.kind === 'deleted') {
        if (result.topic !== write.original.id || result.topic === 1 || write.change.kind !== 'delete') throw new Error('Некорректная удалённая тема');
      } else throw new Error('Некорректный результат изменения темы');
      state.generation++; state.loading = false; state.paging = false;
      if (result.kind === 'created' || result.kind === 'updated') {
        if (state.deleted.has(result.topic.id)) throw new Error('Тема уже удалена');
        const patch = write.kind === 'change' ? topicPatch(write.change, result.topic) : {};
        state.items.set(result.topic.id, { ...(state.items.get(result.topic.id) ?? result.topic), ...patch });
        const history = this.value.histories.get(scope(account, conversationKey({ chat: forum, topic: result.topic.id })));
        if (history) {
          history.topic = { ...(history.topic ?? result.topic), ...patch };
          const version = ++history.topicVersion;
          for (const field of Object.keys(patch) as TopicField[]) history.topicChanges[field] = { version, value: patch[field]! };
        }
      } else if (result.kind === 'deleted') {
        state.deleted.add(result.topic); state.items.delete(result.topic);
        const key = conversationKey({ chat: forum, topic: result.topic }); const history = this.value.histories.get(scope(account, key));
        if (history) {
          this.value.histories.delete(scope(account, key));
          if (history.preparation) void this.call({ kind: 'cancel_upload_preparation', account, chat: key, request: history.preparation }).catch(() => {});
          void this.releaseUploads(account, key, history.uploads.map((file) => file.token));
        }
        if (this.value.forward?.account === account && (this.value.forward.source === key || this.value.forward.destination === key)) this.closeForward();
        if (this.value.account === account && this.value.chat === key) { this.closePhoto(); this.value.chat = forum; }
      }
      return result;
    } catch (error) { if (owns()) state.error = `Изменение не подтверждено. Обновите список перед повтором. ${String(error)}`; return null; }
    finally { state.writing = false; this.notify(); }
  }
  async loadNewer(account: string, chat: string) {
    const history = this.history(account, chat);
    if (!history.hasNewer || !history.messages.size) return;
    await this.load(account, chat, false, { kind: 'after', after: Math.max(...history.messages.keys()) });
  }
  async latest(account: string, chat: string) { this.cancelReply(); await this.load(account, chat, false, { kind: 'latest' }); }
  async load(account: string, chat: string, older = false, requested?: WindowQuery, accept:()=>boolean=()=>true):Promise<boolean> {
    if(!accept())return false;
    const history = this.history(account, chat);
    const query: WindowQuery = requested ?? (older ? { kind: 'before', before: Math.min(...history.messages.keys()) } : !history.loaded ? { kind: 'open' } : history.hasNewer && history.messages.size ? { kind: 'refresh', after: Math.max(0, Math.min(...history.messages.keys()) - 1), through: Math.max(...history.messages.keys()) } : { kind: 'latest' });
    const paged = query.kind === 'before' || query.kind === 'after';
    if (paged && (history.paging || history.loading || (older && !history.hasOlder))) return false;
    const generation = paged ? history.refresh : ++history.refresh;
    // Preserve sends that finish while the latest page request is in flight.
    const sendVersion = history.sendVersion;
    const actionVersion = history.actionVersion;
    const topicVersion = history.topicVersion;
    const through = history.messages.size ? Math.max(...history.messages.keys()) : null;
    if (paged) history.paging = true; else { history.loading = true; history.paging = false; }
    history.error = ''; history.readError = ''; history.failedRead = undefined; this.notify();
    try {
      const response = await this.call({ kind: 'history_window', account, chat, query });
      if (!accept() || !this.owns(account, chat, history)) return false;
      if (response.kind !== 'history_window' || response.account !== account || response.chat !== chat || generation !== history.refresh) return false;
      for(const message of response.messages)this.decorateOwn(account,message);
      if(query.kind==='around' && !response.messages.some(message=>message.id===query.message))throw new Error('Исходное сообщение больше недоступно');
      const topic = conversation(chat).topic;
      if ((response.topic_state?.id ?? null) !== topic || response.messages.some((message) => message.topic !== topic)) throw new Error('Некорректная тема истории');
      if (paged) {
        for (const message of response.messages) if (!history.deleted.has(message.id) && !history.messages.has(message.id)) history.messages.set(message.id, message);
      } else {
        const oldest = response.messages[0]?.id;
        const newest = response.messages.at(-1)?.id;
        const concurrentSend=(id:number)=>history.sendVersion !== sendVersion && (through === null || id > through) && (newest === undefined || id > newest);
        // A nonadjacent jump starts a new contiguous window. A concurrent send
        // belongs behind its newer boundary, never across an invisible gap.
        if(query.kind==='around')for(const [id,message] of history.messages)if(concurrentSend(id))history.pendingTail.set(id,message);
        const keepOlder = query.kind !== 'around' && response.has_older && oldest !== undefined && through !== null && oldest <= through;
        const retained = new Map([...history.messages].filter(([id]) =>
          (keepOlder && oldest !== undefined && id < oldest) ||
          (query.kind !== 'around' && concurrentSend(id))));
        for (const message of response.messages) if (!history.deleted.has(message.id)) retained.set(message.id, message);
        history.messages = retained;
      }
      pruneReveals(history.reveals,history.messages);
      const playing = this.value.playback;
      if (playing?.account === account && playing.chat === chat) {
        const current = history.messages.get(playing.message.id);
        if (!current || current.ephemeral || current.playback !== playing.message.playback || (current.spoiler_token ?? null)!==(playing.message.spoiler_token ?? null)) this.player.close();
      }
      const photo=this.value.photo;
      if(photo?.account===account && photo.chat===chat){const current=history.messages.get(photo.message);if(!current || current.ephemeral || !current.photo || (current.spoiler_token ?? null)!==photo.spoilerReference)this.closePhoto();}
      for (const [id, changes] of history.changes) {
        const current = history.messages.get(id);
        if (current && !history.deleted.has(id)) history.messages.set(id, overlay(current, changes, actionVersion));
        if (!paged) for (const field of Object.keys(changes) as ChangeField[]) {
          const patch = changes[field]!;
          if (patch.version <= actionVersion) {
            if (history.sending && current) patch.value = Object.fromEntries(Object.keys(patch.value).map((key) => [key, current[key as keyof Message]]));
            else delete changes[field];
          }
        }
        if (!Object.keys(changes).length) history.changes.delete(id);
      }
      let metadata = response.topic_state;
      for (const field of Object.keys(history.topicChanges) as TopicField[]) {
        const patch = history.topicChanges[field]!;
        if (metadata && patch.version > topicVersion) metadata = { ...metadata, [field]: patch.value };
        else if (patch.version <= topicVersion) delete history.topicChanges[field];
      }
      history.topic = metadata;
      if (query.kind !== 'after') history.hasOlder = response.has_older;
      if (query.kind !== 'before') history.hasNewer = response.has_newer;
      if (query.kind === 'open' || requested?.kind === 'latest') { history.jump=null; history.anchor = response.anchor; history.position++; }
      history.loaded = true;
      for (const id of history.messages.keys()) history.pendingTail.delete(id);
      const confirmedThrough = response.messages.at(-1)?.id;
      if (query.kind !== 'before' && confirmedThrough !== undefined) for (const id of history.pendingTail.keys()) if (id <= confirmedThrough) history.pendingTail.delete(id);
      if ([...history.pendingTail.keys()].some((id) => id > Math.max(0, ...history.messages.keys()))) history.hasNewer = true;
      this.applyRead(account, chat, response.read);
      return true;
    } catch (error) { if (accept() && this.owns(account, chat, history) && generation === history.refresh) history.error = String(error); return false; }
    finally { if (paged && generation === history.refresh) history.paging = false; else if (!paged && generation === history.refresh) history.loading = false; this.notify(); }
  }
  private insertSent(history: History, message: Message, account:string) {
    this.decorateOwn(account,message);
    if (history.hasNewer && message.id > Math.max(0, ...history.messages.keys())) history.pendingTail.set(message.id, message);
    else history.messages.set(message.id, message);
  }
  private applyRead(account: string, chat: string, read: ReadState): boolean {
    const revision = sequence(read.revision); if (revision === undefined) return false;
    const parent = scope(account, parentChat(chat)); const known = this.readVersions.get(parent);
    if (known !== undefined && revision < known) return false;
    this.readVersions.set(parent, revision);
    const history = this.value.histories.get(scope(account, chat)); if (!history) return false;
    const previous = history.read;
    if (previous && revision === sequence(previous.revision) && previous.cursor > read.cursor) return false;
    history.read = read; return true;
  }
  async readVisible(account: string, chat: string, through: number) {
    const history = this.value.histories.get(scope(account, chat)); const parent = scope(account, parentChat(chat));
    if (!Number.isInteger(through) || through < 0) return;
    if (this.disposed || this.value.account !== account || this.value.chat !== chat || !history?.loaded || history.loading || history.paging || history.reading || this.manualReads.has(parent) || this.manualBusy.has(parent) || !history.read) return;
    const read = history.read;
    if (through <= read.cursor && !read.marked) return;
    if (through > read.cursor && (!history.messages.has(through) || history.messages.get(through)!.outgoing)) return;
    const attempt = JSON.stringify([read.revision, through, read.marked]); if (history.failedRead === attempt) return;
    const generation = history.readGeneration; const frame = history.refresh;
    const live = () => this.owns(account, chat, history) && history.readGeneration === generation;
    const current = () => live() && history.refresh === frame;
    history.reading = true; this.notify();
    try {
      const response = await this.call({ kind: 'read_visible', account, chat, through, revision: read.revision, clear_mark: read.marked });
      if (!current()) return;
      if (response.kind !== 'read_updated' || response.account !== account || response.chat !== chat) throw new Error('Некорректное подтверждение чтения');
      if (!response.accepted || response.read.revision !== read.revision) { history.failedRead = attempt; return; }
      const applied = this.applyRead(account, chat, response.read);
      if (applied) { history.failedRead = undefined; history.readError = ''; } else history.failedRead = attempt;
      const revision = sequence(response.read.revision); if (applied && revision !== undefined && revision === this.readVersions.get(parent) && !this.manualBusy.has(parent)) this.updateUnread(account, parentChat(chat), response.dialog_unread, response.marked);
    } catch (error) { if (current()) { history.readError = String(error); history.failedRead = attempt; } }
    finally { if (live()) history.reading = false; this.notify(); }
  }
  private updateUnread(account: string, chat: string, unread: number, marked: boolean) {
    const state = this.value.accountStates.get(account); if (!state) return;
    const revision=this.readVersions.get(scope(account,chat));if(revision!==undefined)this.dialogReads.set(scope(account,chat),{revision,serial:++this.dialogReadSerial,unread,marked});
    state.chats = state.chats.map((item) => item.id === chat ? { ...item, unread, unread_mark: marked } : item);
  }
  async markUnread(account: string, chat: string, unread: boolean, through?: number) {
    const parent = scope(account, chat); if (this.manualBusy.has(parent) || this.disposed) return false;
    const state = this.value.accountStates.get(account); if (state?.failed) return false;
    const realm = state?.realm; const connection = state?.connection; const token = Symbol(); this.manualBusy.set(parent, token); this.manualReads.add(parent);
    const current = () => !this.disposed && this.value.accountStates.get(account) === state && state?.realm === realm && state?.connection === connection && !state?.failed;
    try {
      const response = await this.call({ kind: 'mark_unread', account, dialog: chat, unread, through: unread ? 0 : through ?? state?.chats.find((item) => item.id === chat)?.last_message_id ?? 0 });
      if (!current()) return false;
      if (response.kind !== 'read_updated' || response.account !== account || response.chat !== chat) throw new Error('Некорректная отметка чата');
      const revision = sequence(response.read.revision); if (revision === undefined) throw new Error('Некорректная версия чтения');
      if (revision >= (this.readVersions.get(parent) ?? 0n)) {
        this.readVersions.set(parent, revision); this.updateUnread(account, chat, response.dialog_unread, response.marked);
        for (const [key, history] of this.value.histories) if (JSON.parse(key)[0] === account && parentChat(JSON.parse(key)[1]) === chat && history.read) history.read = { ...history.read, revision: response.read.revision, marked: response.marked };
      }
      return response.accepted;
    } catch (error) { if (current() && this.value.account === account) this.value.error = String(error); return false; }
    finally { if (this.manualBusy.get(parent) === token) this.manualBusy.delete(parent); this.notify(); }
  }
  setDraft(text: string) {
    const history = this.history(this.value.account, this.value.chat);
    this.setFormattedDraft({ text, spans: adjustSpans(history.draft, text, history.styles) });
  }
  setFormattedDraft(body: FormattedText) {
    const history = this.history(this.value.account, this.value.chat);
    history.draft = body.text; history.styles = normalizeSpans(body.text, body.spans); history.draftVersion++; this.notify();
  }
  async openReply(message:Message, mayFocus:()=>boolean=()=>true):Promise<boolean> {
    const {account,chat}=this.value, history=this.history(account,chat), reply=message.reply_to;
    const known=history.messages.get(message.id);
    if(!reply || reply<=0 || known?.reply_to!==reply || history.deleted.has(message.id) || this.disposed)return false;
    if(this.replyJob?.account===account && this.replyJob.chat===chat && this.replyJob.message===message.id && this.replyJob.reply===reply)return false;
    const original=history.messages.get(reply);
    if(original && !history.deleted.has(reply) && original.topic===conversation(chat).topic) {
      this.cancelReply();history.replyError='';this.closePhoto();history.jump={message:reply,focus:mayFocus()};history.position++;this.notify();return true;
    }
    if(this.value.accountStates.get(account)?.failed)return false;
    this.cancelReply();
    const job={account,chat,history,message:message.id,reply};this.replyJob=job;
    const {connection,realm}=this.value.accountStates.get(account) ?? {};
    const owns=()=>this.replyJob===job && this.owns(account,chat,history) && this.value.account===account && this.value.chat===chat && this.value.accountStates.get(account)?.connection===connection && this.value.accountStates.get(account)?.realm===realm && !this.value.accountStates.get(account)?.failed;
    const current=()=>owns() && history.messages.get(message.id)?.reply_to===reply && !history.deleted.has(message.id);
    history.openingReply=message.id;history.replyError='';this.notify();
    try {
      const response=await this.call({kind:'resolve_reply',account,chat,message:message.id,reply});
      if(!current())return false;
      if(response.kind!=='reply_target' || response.account!==account || response.source!==chat || response.message!==message.id || response.reply!==reply || parentChat(response.destination)!==parentChat(chat))throw new Error('Некорректный адрес исходного сообщения');
      const destination=response.destination;
      const loaded=await this.load(account,destination,false,{kind:'around',message:reply},current);
      if(!owns())return false;
      if(!loaded)throw new Error(this.history(account,destination).error || 'Переход не подтверждён. Повторите попытку');
      const focus=mayFocus(); if(destination!==chat)this.hideMedia();else this.cancelReply();this.closePhoto();this.value.chat=destination;
      const target=this.history(account,destination);target.jump={message:reply,focus};target.anchor=null;target.position++;
      this.manualReads.delete(scope(account,parentChat(destination)));this.notify();return true;
    } catch(error) { if(current())history.replyError=String(error);return false; }
    finally { if(this.replyJob===job)this.cancelReply();this.notify(); }
  }
  async revealMedia(message: Message): Promise<boolean> {
    const {account,chat} = this.value;
    const history = this.history(account,chat), known=history.messages.get(message.id);
    const reference=message.spoiler_token;
    if (!reference || !message.spoiler || message.ephemeral || known?.spoiler_token!==reference || history.deleted.has(message.id) || this.disposed) return false;
    const previous=history.reveals.get(message.id);
    if (previous?.reference===reference && previous.pending) return false;
    if (previous?.reference===reference && previous.revealed) return true;
    const {connection,realm}=this.value.accountStates.get(account) ?? {};
    const job:MediaReveal={reference,revealed:false,pending:true,thumbnail:null,error:''};
    history.reveals.delete(message.id);
    while(history.reveals.size>=512) { const first=history.reveals.keys().next().value; if(first===undefined)break;history.reveals.delete(first); }
    history.reveals.set(message.id,job);this.notify();
    const current=()=>this.owns(account,chat,history) && this.value.account===account && this.value.chat===chat && history.reveals.get(message.id)===job && this.value.accountStates.get(account)?.connection===connection && this.value.accountStates.get(account)?.realm===realm && !this.value.accountStates.get(account)?.failed && history.messages.get(message.id)?.spoiler_token===reference && !!history.messages.get(message.id)?.spoiler && !history.messages.get(message.id)?.ephemeral && !history.deleted.has(message.id);
    try {
      const response=await this.call({kind:'reveal_media',account,chat,message:message.id,reference});
      if(!current())return false;
      if(response.kind!=='media_revealed' || response.account!==account || response.chat!==chat || response.message!==message.id || response.reference!==reference)throw new Error('Некорректный ответ раскрытия');
      job.revealed=true;
      const model=history.messages.get(message.id);
      job.thumbnail=(model!==known ? model?.revealed_thumbnail : null) ?? response.thumbnail;
      return true;
    } catch(error) {if(current())job.error=String(error);return false;}
    finally {if(history.reveals.get(message.id)===job){if(current())job.pending=false;else history.reveals.delete(message.id);}this.notify();}
  }
  closePhoto() {
    this.player.close();
    this.previewGeneration++; this.value.photo = null; this.value.photoLoading = false; this.notify();
  }
  private mediaVisible(message: Message): boolean {
    if(message.ephemeral)return false;
    if(!message.spoiler)return true;
    const history=this.value.histories.get(scope(this.value.account,this.value.chat)),known=history?.messages.get(message.id);
    return !!history && !!known && known.spoiler && !known.ephemeral && !!message.spoiler_token && known.spoiler_token===message.spoiler_token && !history.deleted.has(message.id) && !mediaPresentation(message,history.reveals.get(message.id)).concealed;
  }
  async preview(message: Message) {
    if(!this.mediaVisible(message))return;
    this.player.close();
    const { account, chat } = this.value;
    const history=this.history(account,chat);
    const known=history.messages.get(message.id);
    const state=this.value.accountStates.get(account), connection=state?.connection, realm=state?.realm;
    const generation = ++this.previewGeneration;
    const current=()=>!this.disposed && generation===this.previewGeneration && this.value.account===account && this.value.chat===chat && this.value.accountStates.get(account)?.connection===connection && this.value.accountStates.get(account)?.realm===realm && !state?.failed && this.value.histories.get(scope(account,chat))===history && !history.deleted.has(message.id) && (!known || (!!history.messages.get(message.id)?.photo && !history.messages.get(message.id)?.ephemeral && history.messages.get(message.id)?.thumbnail===known.thumbnail && history.messages.get(message.id)?.spoiler_token===known.spoiler_token));
    this.value.photoLoading = true; this.notify();
    try {
      const response = await this.call({ kind: 'preview', account, chat, message: message.id });
      if (response.kind !== 'preview') throw new Error('Некорректный ответ предпросмотра');
      if (current()) this.value.photo = { token: response.token, name: message.attachment ?? 'Фото', account, chat, message:message.id, spoilerReference:message.spoiler_token ?? null, busy:null, error:'', feedback:'' };
    } catch (error) { if(current()) history.error=String(error); }
    finally { if(generation===this.previewGeneration)this.value.photoLoading=false;this.notify(); }
  }
  async photoAction(action: 'copy' | 'save'): Promise<boolean> {
    const photo = this.value.photo;
    if (!photo || photo.busy || this.disposed || photo.account !== this.value.account || photo.chat !== this.value.chat) return false;
    photo.busy = action; photo.error = ''; photo.feedback = ''; this.notify();
    try {
      const {account,chat,message,token} = photo;
      const response = await this.call(action === 'copy' ? {kind:'copy_photo',account,chat,message,token} : {kind:'save',account,chat,message});
      if (action === 'copy' ? response.kind !== 'done' : response.kind !== 'saved') throw new Error('Некорректный ответ действия с фото');
      if (this.value.photo !== photo) return false;
      const done = response.kind === 'done' || (response.kind === 'saved' && response.saved);
      if (done) photo.feedback = action === 'copy' ? 'Изображение скопировано' : 'Вложение сохранено';
      return done;
    } catch (error) { if (this.value.photo === photo) photo.error = String(error); return false; }
    finally { if (this.value.photo === photo) photo.busy = null; this.notify(); }
  }
  async play(message: Message, whole = false) { if(!this.mediaVisible(message))return;this.closePhoto(); await this.player.open(message, whole); }
  replyTo(message: Message | null) {
    const history = this.history(this.value.account, this.value.chat);
    if (message && (!message.can_reply || history.deleted.has(message.id))) return;
    history.reply = message; history.replyVersion++; this.notify();
  }
  beginForward(message: Message) {
    if (this.disposed || !message.can_forward || message.ephemeral || !this.value.account || !this.value.chat) return;
    this.value.forward = { account: this.value.account, source: this.value.chat, message, destination: '', busy: false, error: '' }; this.notify();
  }
  closeForward() { this.value.forward = null; this.notify(); }
  async forwardTo() {
    const draft = this.value.forward; if (this.disposed || !draft || draft.busy) return false;
    const { account, source, message, destination } = draft;
    let address;
    try { address = conversation(destination); } catch { draft.error = 'Выберите доступный чат и тему'; this.notify(); return false; }
    const destinationChat = this.value.accountStates.get(account)?.chats.find((chat) => chat.id === address.chat);
    const topic = address.topic === null ? null : this.forum(account, address.chat).items.get(address.topic);
    if (!destinationChat?.can_write || (destinationChat.forum ? !topic || topic.closed : address.topic !== null)) { draft.error = 'Выберите доступный чат и тему'; this.notify(); return false; }
    const original = this.history(account, source); const target = this.history(account, destination);
    if (target.sending) { draft.error = 'Дождитесь текущей отправки в этот чат'; this.notify(); return false; }
    const identity = JSON.stringify([account, source, message.id, destination]);
    let attempt = this.forwardAttempts.get(identity);
    if (attempt?.busy) { draft.error = 'Дождитесь текущей пересылки'; this.notify(); return false; }
    if (!attempt) {
      if (this.forwardAttempts.size >= 80) { draft.error = 'Достигнут лимит неподтверждённых пересылок'; this.notify(); return false; }
      attempt = { account, nonce: this.nonce(), busy: false }; this.forwardAttempts.set(identity, attempt);
    }
    const nonce = attempt.nonce; attempt.busy = true;
    draft.busy = true; draft.error = ''; target.sending = true; this.notify();
    try {
      const response = await this.call({ kind: 'forward_message', account, source, message: message.id, destination, nonce });
      if (!this.owns(account, source, original) || !this.owns(account, destination, target)) return false;
      if (response.kind !== 'forwarded' || response.account !== account || response.source !== source || response.original !== message.id || response.destination !== destination || response.nonce !== nonce || response.message.topic !== address.topic) throw new Error('Некорректный ответ пересылки');
      if (!target.deleted.has(response.message.id)) this.insertSent(target, overlay(response.message, target.changes.get(response.message.id)),account);
      target.sendVersion++; target.error = '';
      if (this.forwardAttempts.get(identity) === attempt) this.forwardAttempts.delete(identity);
      if (this.value.forward === draft) this.closeForward();
      return true;
    } catch (error) {
      if (this.owns(account, source, original) && this.owns(account, destination, target)) {
        draft.error = `Пересылка не подтверждена. Проверьте чат перед повтором. ${String(error)}`;
        target.error = draft.error;
      }
      return false;
    } finally { attempt.busy = false; draft.busy = false; target.sending = false; this.notify(); }
  }
  async editMessage(account: string, chat: string, id: number, body: FormattedText) {
    const history = this.history(account, chat);
    if (history.editing.has(id) || history.deleted.has(id)) return false;
    history.editing.add(id); history.error = ''; this.notify();
    try {
      const response = await this.call({ kind: 'edit_message', account, chat, message: id, body: { text: body.text, spans: normalizeSpans(body.text, body.spans) } });
      if (!this.owns(account, chat, history)) return false;
      if (response.kind !== 'edited' || response.account !== account || response.chat !== chat || response.message.id !== id || response.message.topic !== conversation(chat).topic) throw new Error('Некорректный ответ редактирования');
      if (!history.deleted.has(id)) {
        const current = history.messages.get(id) ?? overlay(response.message, history.changes.get(id));
        history.messages.set(id, { ...current, ...textFields(response.message) });
        this.change(history, id, 'text', textFields(response.message));
      }
      return true;
    } catch (error) { if (this.owns(account, chat, history)) history.error = String(error); return false; }
    finally { history.editing.delete(id); this.notify(); }
  }
  private change(history: History, id: number, field: ChangeField, value: Partial<Message>) {
    const changes = history.changes.get(id) ?? {};
    changes[field] = { version: ++history.actionVersion, value }; history.changes.set(id, changes);
    const current = history.messages.get(id); if (current) history.messages.set(id, { ...current, ...value });
  }
  async markMessage(account: string, chat: string, id: number, action: { pinned: boolean } | { emoji: string }) {
    const history = this.history(account, chat);
    if (history.marking.has(id) || history.deleted.has(id)) return false;
    history.marking.add(id); history.error = ''; this.notify();
    try {
      const response = await this.call('pinned' in action ? { kind: 'set_message_pinned', account, chat, message: id, pinned: action.pinned } : { kind: 'toggle_reaction', account, chat, message: id, emoji: action.emoji });
      if (!this.owns(account, chat, history)) return false;
      const expected = 'pinned' in action ? 'message_pinned' : 'reactions';
      if ((response.kind !== 'message_pinned' && response.kind !== 'reactions') || response.kind !== expected || response.account !== account || response.chat !== chat || response.message !== id) throw new Error('Некорректный ответ действия');
      if (!history.deleted.has(id)) {
        if (response.kind === 'message_pinned') this.change(history, id, 'pin', { pinned: response.pinned });
        else this.change(history, id, 'reactions', { reactions: response.reactions });
      }
      return true;
    } catch (error) { if (this.owns(account, chat, history)) history.error = String(error); return false; }
    finally { history.marking.delete(id); this.notify(); }
  }
  async deleteMessage(account: string, chat: string, id: number) {
    const history = this.history(account, chat);
    if (history.deleting.has(id)) return false;
    history.deleting.add(id); history.error = ''; this.notify();
    try {
      const response = await this.call({ kind: 'delete_message', account, chat, message: id });
      if (!this.owns(account, chat, history)) return false;
      if (response.kind !== 'deleted' || response.account !== account || response.chat !== chat || response.message !== id) throw new Error('Некорректный ответ удаления');
      if (this.value.playback?.account === account && this.value.playback?.chat === chat && this.value.playback.message.id === id) this.player.close();
      if (this.value.photo?.account===account && this.value.photo.chat===chat && this.value.photo.message===id)this.closePhoto();
      history.deleted.add(id); history.messages.delete(id); history.changes.delete(id); history.reveals.delete(id);
      if (history.reply?.id === id) { history.reply = null; history.replyVersion++; }
      return true;
    } catch (error) { if (this.owns(account, chat, history)) history.error = String(error); return false; }
    finally { history.deleting.delete(id); this.notify(); }
  }
  private async flushReleases(): Promise<void> {
    if (this.disposed) return;
    if (this.cleanup) return this.cleanup;
    if (this.cleanupHandle !== undefined) { this.scheduler.clear(this.cleanupHandle); this.cleanupHandle = undefined; }
    const work = async () => {
      while (!this.disposed && this.releases.size) {
        const [key, entry] = this.releases.entries().next().value!;
        const tokens = [...entry.tokens];
        try {
          const response = await this.call({ kind: 'release_uploads', account: entry.account, chat: entry.chat, tokens });
          if (response.kind !== 'done') throw new Error('Некорректный ответ очистки');
          if (this.releases.get(key) === entry) { for (const token of tokens) entry.tokens.delete(token); if (!entry.tokens.size) this.releases.delete(key); }
        } catch {
          if (!this.disposed && this.cleanupHandle === undefined) this.cleanupHandle = this.scheduler.set(async () => { this.cleanupHandle = undefined; await this.flushReleases(); }, 1000);
          break;
        }
      }
    };
    const pending = work(); this.cleanup = pending;
    try { await pending; } finally {
      if (this.cleanup === pending) this.cleanup = undefined;
      // A release can arrive after the worker drained the map but before its
      // settled promise is cleared. Keep that final enqueue from being stranded.
      if (!this.disposed && this.releases.size && this.cleanupHandle === undefined) this.cleanupHandle = this.scheduler.set(async () => { this.cleanupHandle = undefined; await this.flushReleases(); }, 1000);
    }
  }
  private async releaseUploads(account: string, chat: string, tokens: string[]) {
    if (!tokens.length || this.disposed) return;
    const key = scope(account, chat);
    let entry = this.releases.get(key);
    if (!entry) { entry = { account, chat, tokens: new Set() }; this.releases.set(key, entry); }
    for (const token of tokens) entry.tokens.add(token);
    await this.flushReleases();
  }
  async chooseUploads(uploadKind: UploadKind) {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    if (history.preparing || !account || !chat) return;
    const generation = ++history.uploadGeneration;
    const request = `${this.nonce()}:${generation}`;
    history.preparing = true; history.preparation = request; history.error = ''; this.notify();
    try {
      if (this.releases.size) await this.flushReleases();
      if (!this.owns(account, chat, history) || generation !== history.uploadGeneration) return;
      const response = await this.call({ kind: 'choose_uploads', account, chat, request, upload_kind: uploadKind });
      if (response.kind !== 'prepared' || response.account !== account || response.chat !== chat) throw new Error('Некорректный ответ выбора вложений');
      if (!this.owns(account, chat, history) || generation !== history.uploadGeneration) { await this.releaseUploads(account, chat, response.files.map((file) => file.token)); return; }
      if (!response.cancelled) {
        const previous = history.uploads;
        history.uploads = response.files; history.uploadVersion++;
        this.notify();
        await this.releaseUploads(account, chat, previous.filter((file) => !response.files.some((current) => current.token === file.token)).map((file) => file.token));
      }
    } catch (error) { if (this.owns(account, chat, history) && generation === history.uploadGeneration) history.error = String(error); }
    finally { if (generation === history.uploadGeneration) { history.preparing = false; history.preparation = undefined; } this.notify(); }
  }
  cancelPreparation() {
    const { account, chat } = this.value;
    const history = this.history(account, chat);
    const request = history.preparation;
    history.uploadGeneration++; history.preparing = false; history.preparation = undefined;
    if (request) void this.call({ kind: 'cancel_upload_preparation', account, chat, request }).catch(() => {});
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
      const response = await this.call({ kind: 'send', account, chat, submission: { text, spans, nonces: attempt.nonces, uploads: files.map((file) => file.token), reply_to: reply?.id ?? null } });
      if (!this.owns(account, chat, history)) return;
      if (response.kind !== 'sent' || response.account !== account || response.chat !== chat || response.messages.some((message) => message.topic !== conversation(chat).topic)) throw new Error('Некорректный ответ отправки');
      for (const message of response.messages) if (!history.deleted.has(message.id)) this.insertSent(history, overlay(message, history.changes.get(message.id)),account);
      history.sendVersion++;
      if (!history.hasNewer) { history.anchor = null; history.position++; }
      if (history.draftVersion === draftVersion) { history.draft = ''; history.styles = []; history.draftVersion++; }
      if (history.uploadVersion === uploadVersion) { history.uploads = []; history.uploadVersion++; }
      if (history.replyVersion === replyVersion) { history.reply = null; history.replyVersion++; }
      history.attempt = undefined;
      await this.releaseUploads(account, chat, files.filter((file) => !history.uploads.some((current) => current.token === file.token)).map((file) => file.token));
    } catch (error) { if (this.owns(account, chat, history)) history.error = String(error); }
    finally { history.sending = false; this.notify(); }
  }
  async update(event: CoreEvent) {
    if (this.disposed) return;
    if (event.account === '*') {
      if (this.resyncing) { this.resyncAgain = true; return; }
      this.resyncing = true;
      try { do { this.resyncAgain = false; await this.reconnect(); } while (this.resyncAgain && !this.disposed); }
      finally { this.resyncing = false; }
      return;
    }
    const account = event.account;
    const next = event.connection === null ? undefined : sequence(event.connection);
    if (next === undefined || next === 0n) return;
    const state = this.account(account); const current = sequence(state.connection) ?? 0n;
    if (next < current) return;
    if (next !== current) { state.connection = event.connection!; state.failed = false; state.reconnecting = false; this.invalidateConnection(account); }
    if (state.failed && !event.failed) return;
    if (event.failed) {
      state.failed = true; state.reconnecting = false;
      this.invalidateConnection(account);
      if (account === this.value.account) { this.value.error = event.error ?? 'Соединение завершено'; this.scheduleRetry(account, this.selection); }
      this.notify(); return;
    }
    if(event.blocked_revision!==undefined){if(!state.failed && state.step==='authorized')this.profiles.blockedChanged(account,event.connection!,event.blocked_revision);return;}
    state.reconnecting = event.reconnecting;
    if (account === this.value.account && event.error) this.value.error = event.error;
    this.notify();
    if (account !== this.value.account || state.step !== 'authorized') return;
    if (this.refreshing.has(account)) { this.dirty.add(account); return; }
    this.refreshing.add(account);
    try {
      do {
        this.dirty.delete(account);
        if (state.failed) break;
        await this.refreshChats(account);
        const chat = this.value.account === account ? this.value.chat : '';
        if (chat && !state.failed) await this.openConversation(account, chat);
      } while (this.dirty.has(account));
    } catch (error) { if (!state.failed && this.value.account === account) this.value.error = String(error); }
    finally { this.refreshing.delete(account); this.notify(); }
  }
}
