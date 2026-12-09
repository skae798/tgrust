import {describe,it,expect} from 'vitest';
import {Client,scope} from './client';
import {folderContains,visibleDialogs} from './dialogs';
import type {Chat} from './generated/Chat';
import type {ChatFolder} from './generated/ChatFolder';
import type {DialogSnapshot} from './generated/DialogSnapshot';
import type {DialogChange} from './generated/DialogChange';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {Message} from './generated/Message';
import {conversation} from './conversation';
const chat=(id:string,changes:Partial<Chat>={}):Chat=>({id,title:`Synthetic ${id}`,preview:'',avatar:null,thumbnail:null,unread:0,unread_mark:false,last_message_id:10,archived:false,can_write:true,forum:false,pinned:false,muted:false,saved_messages:false,last_activity:10,chat_kind:'group',read_revision:'0',...changes});
const folder=(id=2,changes:Partial<ChatFolder>={}):ChatFolder=>({id,title:`Synthetic folder ${id}`,pinned:[],included:[],excluded:[],kinds:['group','user'],exclude_muted:false,exclude_read:false,exclude_archived:false,...changes});
const snapshot=(revision='1',chats=[chat('1'),chat('5')],folders:ChatFolder[]|null=[folder(2),folder(3)]):DialogSnapshot=>({revision,chats,folders,folder_error:null});
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return {promise,resolve,reject};}
async function microtasks(){for(let i=0;i<8;i++)await Promise.resolve();}
function fixture(){
  const pending:{request:Request;connection?:string;result:ReturnType<typeof deferred<Response>>}[]=[];
  const client=new Client({call(request,connection){const result=deferred<Response>();pending.push({request,connection,result});return result.promise;}});
  client.value.account='demo';
  for(const account of ['demo','demo-work'])client.value.accountStates.set(account,{chats:[chat('1'),chat('5')],step:'authorized',failed:false,reconnecting:false,connection:'1',realm:0});
  return {client,pending,state:client.dialogs('demo')};
}
const list=(data:DialogSnapshot,account='demo'):Response=>({kind:'dialogs',account,snapshot:data});
const changed=(dialog:string,change:DialogChange,data:DialogSnapshot,account='demo'):Response=>({kind:'dialog_changed',account,dialog,change,snapshot:data});

describe('server folder rules and ordering',()=>{
  it('exclusions win, explicit peers bypass flags, and the manual unread marker counts',()=>{
    const rules=folder(5,{pinned:['5','1'],included:['2'],excluded:['1'],exclude_muted:true,exclude_read:true,exclude_archived:true});
    const entries=[chat('1',{unread:3}),chat('2',{archived:true,muted:true,last_activity:50}),chat('3',{chat_kind:'contact',unread:5}),chat('4',{unread:2,last_activity:40}),chat('5',{chat_kind:'bot'})];
    expect(visibleDialogs(entries,rules,false).map(chat=>chat.id)).toEqual(['5','2','4']);
    expect(folderContains(rules,entries[0])).toBe(false);expect(folderContains(rules,entries[1])).toBe(true);
    expect(folderContains(rules,chat('4',{unread_mark:true}))).toBe(true);expect(folderContains(rules,chat('4'))).toBe(false);
    expect(visibleDialogs(entries,rules,true).map(chat=>chat.id)).toEqual(['2']);
  });
  it('folder pins override global order without mutating another view',()=>{
    const entries=[chat('1',{pinned:true,last_activity:100}),chat('2',{last_activity:50}),chat('5',{last_activity:2}),chat('4',{last_activity:1})];
    expect(visibleDialogs(entries,folder(2,{pinned:['4','5']}),false).map(chat=>chat.id)).toEqual(['4','5','1','2']);
    expect(entries.map(chat=>chat.id)).toEqual(['1','2','5','4']);expect(visibleDialogs(entries,undefined,false,' Synthetic 5 ').map(chat=>chat.id)).toEqual(['5']);
  });
  it('peer IDs beyond JavaScript precision keep exact membership',()=>{
    const rules=folder(2,{kinds:[],included:['9007199254740993']});expect(folderContains(rules,chat('9007199254740993'))).toBe(true);expect(folderContains(rules,chat('9007199254740992'))).toBe(false);
  });
});

describe('dialog snapshot ownership',()=>{
  it('preserves selected folder by ID, falls back after removal and isolates accounts',async()=>{
    const {client,pending,state}=fixture();const first=client.loadDialogs('demo');pending[0].result.resolve(list(snapshot()));await first;client.selectFolder('demo',2);
    client.dialogs('demo-work').folders=[folder(3)];client.selectFolder('demo-work',3);
    const next=client.loadDialogs('demo');pending[1].result.resolve(list(snapshot('2',undefined,[folder(3),folder(2,{title:'<b>renamed</b>'})])));await next;
    expect(state.selected).toBe(2);expect(state.folders[1].title).toBe('<b>renamed</b>');client.archiveView('demo',true);
    const remove=client.loadDialogs('demo');pending[2].result.resolve(list(snapshot('3',undefined,[folder(3)])));await remove;
    expect(state.selected).toBeNull();expect(state.archive).toBe(true);expect(client.dialogs('demo-work').selected).toBe(3);
  });
  it('folder fetch failure keeps known filters while chat counters still update',async()=>{
    const {client,pending,state}=fixture();state.folders=[folder(2)];state.selected=2;
    const work=client.loadDialogs('demo');pending[0].result.resolve(list({...snapshot('1',[chat('1',{muted:true})],null),folder_error:'Synthetic unavailable folders'}));expect(await work).toBe(true);
    expect(state.selected).toBe(2);expect(state.folders).toHaveLength(1);expect(state.folderError).toContain('unavailable');expect(client.value.accountStates.get('demo')!.chats[0].muted).toBe(true);
  });
  it('a late dialog list cannot undo a confirmed unread marker or its folder membership',async()=>{
    const {client,pending,state}=fixture();const read=client.loadDialogs('demo');
    const mark=client.markUnread('demo','1',true);pending[1].result.resolve({kind:'read_updated',account:'demo',chat:conversation('1'),accepted:true,dialog_unread:0,marked:true,read:{revision:'2',cursor:0,unread:0,marked:true}});await mark;
    pending[0].result.resolve(list(snapshot('1',[chat('1')],[folder(4,{exclude_read:true})])));await read;
    const current=client.value.accountStates.get('demo')!.chats[0];expect(current.unread_mark).toBe(true);expect(folderContains(state.folders[0],current)).toBe(true);
    const fresh=client.loadDialogs('demo');pending[2].result.resolve(list(snapshot('2',[chat('1',{read_revision:'3'})],[folder(4,{exclude_read:true})])));await fresh;
    expect(client.value.accountStates.get('demo')!.chats[0].unread_mark).toBe(false);
  });
  it.each(['list','write'] as const)('a pending %s cannot undo a visible receipt with the same read revision',async(kind)=>{
    const {client,pending,state}=fixture();client.value.chat='1';
    const history=client.history('demo','1');history.loaded=true;
    history.read={revision:'0',cursor:0,unread:1,marked:false};
    history.messages.set(10,{id:10,outgoing:false} as Message);
    const change:DialogChange={kind:'muted',muted:true};
    const stale=kind==='list'?client.loadDialogs('demo'):client.writeDialog('demo','1',change);
    const receipt=client.readVisible('demo','1',10);
    pending[1].result.resolve({kind:'read_updated',account:'demo',chat:conversation('1'),accepted:true,dialog_unread:0,marked:false,read:{revision:'0',cursor:10,unread:0,marked:false}});await receipt;
    const old=snapshot('1',[chat('1',{unread:1,muted:kind==='write'})],[folder(4,{exclude_read:true})]);
    pending[0].result.resolve(kind==='list'?list(old):changed('1',change,old));await stale;
    const current=client.value.accountStates.get('demo')!.chats[0];
    expect(current.unread).toBe(0);expect(folderContains(state.folders[0],current)).toBe(false);
    // A later request can reconcile new incoming messages at this same revision.
    const fresh=client.loadDialogs('demo');pending[2].result.resolve(list(snapshot('2',[chat('1',{unread:2})],[folder(4,{exclude_read:true})])));await fresh;
    expect(client.value.accountStates.get('demo')!.chats[0].unread).toBe(2);
  });
  it('invalid read metadata cannot partly advance the fence before rejecting the snapshot',async()=>{
    const {client,pending}=fixture(),work=client.loadDialogs('demo');pending[0].result.resolve(list(snapshot('1',[chat('1',{read_revision:'99'}),chat('5',{read_revision:'bad'})])));expect(await work).toBe(false);
    const mark=client.markUnread('demo','1',true);pending[1].result.resolve({kind:'read_updated',account:'demo',chat:conversation('1'),accepted:true,dialog_unread:0,marked:true,read:{revision:'1',cursor:0,unread:0,marked:true}});await mark;
    expect(client.value.accountStates.get('demo')!.chats[0].unread_mark).toBe(true);
  });
  it('newer snapshots win over late mutation acknowledgements without losing independent fields',async()=>{
    const {client,pending,state}=fixture();const mute:DialogChange={kind:'muted',muted:true},pin:DialogChange={kind:'pinned',pinned:true,folder:null};
    const a=client.writeDialog('demo','1',mute),b=client.writeDialog('demo','5',pin);expect(await client.writeDialog('demo','1',mute)).toBe(false);expect(pending).toHaveLength(2);
    pending[1].result.resolve(changed('5',pin,snapshot('2',[chat('1',{muted:true}),chat('5',{pinned:true})])));await b;
    pending[0].result.resolve(changed('1',mute,snapshot('1',[chat('1',{muted:true}),chat('5')])));await a;
    expect(state.revision).toBe(2n);const entries=client.value.accountStates.get('demo')!.chats;expect(entries.find(chat=>chat.id==='1')!.muted).toBe(true);expect(entries.find(chat=>chat.id==='5')!.pinned).toBe(true);expect(state.pending.size).toBe(0);
  });
  it('semantic change correlation ignores JSON property order and rejects other dialogs',async()=>{
    const {client,pending,state}=fixture();const request:DialogChange={folder:2,kind:'pinned',pinned:true},work=client.writeDialog('demo','1',request);
    pending[0].result.resolve(changed('1',{kind:'pinned',pinned:true,folder:2},snapshot('1',undefined,[folder(2,{pinned:['1']})])));expect(await work).toBe(true);
    const wrong=client.writeDialog('demo','1',{kind:'muted',muted:true});pending[1].result.resolve(changed('5',{kind:'muted',muted:true},snapshot('99',[chat('1',{muted:true})])));expect(await wrong).toBe(false);expect(state.revision).toBe(1n);expect(state.errors.has('1')).toBe(true);
  });
  it('unconfirmed writes retain the last view and reconcile only through explicit refresh',async()=>{
    const {client,pending,state}=fixture();client.value.chat='1';client.history('demo','1').draft='Synthetic draft';
    const work=client.writeDialog('demo','1',{kind:'archived',archived:true});pending[0].result.reject(new Error('Synthetic lost reply'));expect(await work).toBe(false);expect(state.archive).toBe(false);expect(state.errors.has('1')).toBe(true);expect(pending).toHaveLength(1);
    const refresh=client.loadDialogs('demo');pending[1].result.resolve(list(snapshot('1',[chat('1',{archived:true})])));await refresh;expect(state.errors.size).toBe(0);expect(client.history('demo','1').draft).toBe('Synthetic draft');
  });
  it('responses update only their own account and never change another account view',async()=>{
    const {client,pending,state}=fixture();const work=client.writeDialog('demo','1',{kind:'archived',archived:true});client.value.account='demo-work';client.value.chat='1';
    client.history('demo','1').draft='alpha';client.history('demo-work','1').draft='beta';
    pending[0].result.resolve(changed('1',{kind:'archived',archived:true},snapshot('1',[chat('1',{archived:true})])));expect(await work).toBe(true);
    expect(state.archive).toBe(false);expect(client.dialogs('demo-work').archive).toBe(false);expect(client.value.accountStates.get('demo-work')!.chats[0].archived).toBe(false);expect(client.history('demo-work','1').draft).toBe('beta');expect(client.history('demo','1').draft).toBe('alpha');
  });
  it('transport replacement rejects old high revisions and old cleanup cannot erase a new write',async()=>{
    const {client,pending,state}=fixture(),oldRead=client.loadDialogs('demo'),oldWrite=client.writeDialog('demo','1',{kind:'muted',muted:true});
    const reconnect=client.reconnect();pending[2].result.resolve({kind:'connection',account:'demo',connection:'2',step:'authorized'});await microtasks();expect(pending[3].request.kind).toBe('dialogs');pending[3].result.resolve(list(snapshot('1')));await reconnect;
    const next=client.writeDialog('demo','1',{kind:'muted',muted:true});pending[1].result.resolve(changed('1',{kind:'muted',muted:true},snapshot('98')));expect(await oldWrite).toBe(false);expect(state.pending.has('1')).toBe(true);
    pending[0].result.resolve(list(snapshot('99')));expect(await oldRead).toBe(false);expect(state.revision).toBe(1n);
    pending[4].result.resolve(changed('1',{kind:'muted',muted:true},snapshot('2',[chat('1',{muted:true})])));expect(await next).toBe(true);expect(state.pending.size).toBe(0);
  });
  it('authorization loss discards folder metadata and rejects an old list response',async()=>{
    const {client,pending,state}=fixture();state.folders=[folder(2)];state.selected=2;const old=client.loadDialogs('demo');
    const login=client.login('Synthetic',true);pending[1].result.resolve({kind:'connection',account:'demo',connection:'1',step:'phone'});await login;
    pending[0].result.resolve(list(snapshot('99')));expect(await old).toBe(false);expect(client.dialogs('demo').folders).toEqual([]);expect(client.value.accountStates.get('demo')!.chats).toEqual([]);expect(client.value.histories.get(scope('demo','1'))).toBeUndefined();
  });
});
