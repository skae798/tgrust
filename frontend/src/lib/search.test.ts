import {describe,it,expect} from 'vitest';
import {MessageSearch,type SearchOwner} from './search';
import {Client} from './client';
import type {Chat} from './generated/Chat';
import type {Message} from './generated/Message';
import type {SearchHit} from './generated/SearchHit';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';

const chat=(id='1',changes:Partial<Chat>={}):Chat=>({id,title:`Synthetic ${id}`,preview:'',avatar:null,thumbnail:null,unread:0,unread_mark:false,last_message_id:10,archived:false,can_write:true,forum:false,pinned:false,muted:false,saved_messages:false,last_activity:10,chat_kind:'user',read_revision:'0',...changes});
const hit=(id=10,peer='1',topic:number|null=null):SearchHit=>({chat:chat(peer,{forum:topic!==null}),target:{chat:peer,topic},message:id,sender:'Synthetic <b>author</b>',summary:'<script>Synthetic result</script>',timestamp:1,ephemeral:false});
const message=(id:number,topic:number|null=null):Message=>({id,text:'Synthetic result',summary:'Synthetic result',spans:[],links:[],sender:'Synthetic',timestamp:1,outgoing:false,attachment:null,photo:false,dimensions:null,avatar:null,thumbnail:null,playback:null,audio:null,spoiler:false,spoiler_token:null,revealed_thumbnail:null,ephemeral:false,reply_to:null,reply_preview:null,edited:false,pinned:false,forwarded:false,reactions:[],can_edit:false,can_delete:false,can_reply:true,can_forward:true,topic,album:null});
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
const page=(request='1',hits=[hit()],index=0,more=false,dialog:string|null=null):Extract<Response,{kind:'messages_found'}>=>({kind:'messages_found',account:'demo',scope:'0',request,query:'needle',dialog,batch:{page:index,hits,has_more:more}});
const target=(found:SearchHit,request='1'):Response=>({kind:'search_target',account:'demo',scope:'0',request,hit:found});
function fixture(){
  let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};
  const pending:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[];
  const navigations:{hit:SearchHit;current:()=>boolean;complete:()=>void;result:ReturnType<typeof deferred<boolean>>}[]=[];
  const manager=new MessageSearch((request,connection)=>{const result=deferred<Response>();pending.push({request,connection,result});if(request.kind==='cancel_search')result.resolve({kind:'done'});return result.promise;},()=>owner,(hit,current,complete)=>{const result=deferred<boolean>();navigations.push({hit,current,complete,result});return result.promise;},()=>{});
  manager.open();manager.change('needle');
  return {manager,pending,navigations,setOwner:(value:SearchOwner|null)=>owner=value};
}
async function microtasks(){for(let i=0;i<8;i++)await Promise.resolve();}

describe('message search ownership and paging',()=>{
  it('a native-issued renderer scope resets local counters without mixing old replies or cleanup',async()=>{
    const {manager,pending}=fixture();manager.setScope('1');manager.open();manager.change('needle');const old=manager.submit();
    manager.setScope('2');expect(pending[1].request).toEqual({kind:'cancel_search',account:'demo',scope:'1',request:'1'});
    manager.open();manager.change('needle');const next=manager.submit();expect(pending[2].request).toMatchObject({scope:'2',request:'1'});
    pending[0].result.resolve({...page(),scope:'1'});expect(await old).toBe(false);
    pending[2].result.resolve({...page(),scope:'1'});expect(await next).toBe(false);expect(manager.value!.hits).toEqual([]);
    const retry=manager.more();pending[3].result.resolve({...page(),scope:'2'});expect(await retry).toBe(true);expect(manager.value!.hits).toHaveLength(1);
  });
  it('query edits cancel pending starts on the captured connection and reject old pages',async()=>{
    const {manager,pending}=fixture();const old=manager.submit();manager.change('next');
    expect(pending[1].request).toEqual({kind:'cancel_search',account:'demo',scope:'0',request:'1'});expect(pending[1].connection).toBe('1');
    const next=manager.submit();pending[0].result.resolve(page());expect(await old).toBe(false);expect(manager.value!.hits).toEqual([]);
    pending[2].result.resolve({...page('2'),query:'next'});expect(await next).toBe(true);expect(manager.value!.submitted).toBe('next');
  });
  it('retries the same page identity after a lost response and deduplicates only peer-local IDs',async()=>{
    const {manager,pending}=fixture();const first=manager.submit();pending[0].result.reject(new Error('Synthetic lost page'));expect(await first).toBe(false);
    const retry=manager.more();expect(pending[1].request).toEqual(pending[0].request);pending[1].result.resolve(page('1',[hit(10,'1'),hit(10,'2')],0,true));await retry;
    const more=manager.more();expect(await manager.more()).toBe(false);pending[2].result.resolve(page('1',[hit(10,'1'),hit(11,'1')],1,false));await more;
    expect(manager.value!.hits.map(hit=>[hit.chat.id,hit.message])).toEqual([['1',10],['2',10],['1',11]]);
    expect(await manager.more()).toBe(false);
  });
  it('malformed or wrong-scope pages cannot partly commit valid results',async()=>{
    const {manager,pending}=fixture();manager.change('needle','1');const work=manager.submit();pending[0].result.resolve(page('1',[hit(10,'1'),hit(11,'2')],0,true,'1'));
    expect(await work).toBe(false);expect(manager.value!.hits).toEqual([]);expect(manager.value!.page).toBe(-1);
    const retry=manager.more();pending[1].result.resolve(page('1',[{...hit(),target:{chat:'1',topic:0}}],0,true,'1'));expect(await retry).toBe(false);expect(manager.value!.hits).toEqual([]);
  });
  it('closing or changing account/realm/connection invalidates pending replies',async()=>{
    for(const change of [{account:'demo-work',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1},null]){
      const {manager,pending,setOwner}=fixture();const work=manager.submit();setOwner(change);pending[0].result.resolve(page());expect(await work).toBe(false);expect(manager.value!.hits).toEqual([]);manager.close();
      expect(pending[1].connection).toBe('1');expect(pending[1].request.kind).toBe('cancel_search');
    }
  });
  it('newest result navigation wins and an old cleanup cannot clear it',async()=>{
    const {manager,pending,navigations}=fixture(),first=manager.submit();pending[0].result.resolve(page('1',[hit(10),hit(11)]));await first;
    const a=manager.choose(manager.value!.hits[0]);expect(await manager.choose(manager.value!.hits[0])).toBe(false);
    const b=manager.choose(manager.value!.hits[1]);pending[1].result.resolve(target(hit(10)));expect(await a).toBe(false);expect(manager.value!.opening).not.toBeNull();expect(navigations).toHaveLength(0);
    pending[2].result.resolve(target(hit(11)));await microtasks();expect(navigations).toHaveLength(1);expect(navigations[0].current()).toBe(true);
    const view=manager.value!;navigations[0].complete();navigations[0].result.resolve(true);expect(await b).toBe(true);expect(manager.value).toBeNull();expect(view.navigated).toBe(true);
  });
  it('a missing target preserves the search without navigating',async()=>{
    const {manager,pending,navigations}=fixture(),first=manager.submit();pending[0].result.resolve(page());await first;
    const missing=manager.choose(manager.value!.hits[0]);pending[1].result.reject(new Error('Synthetic missing result'));expect(await missing).toBe(false);expect(manager.value!.hits).toHaveLength(1);expect(navigations).toHaveLength(0);
  });
  it('an available timed result remains a navigable location without preparing media',async()=>{
    const {manager,pending,navigations}=fixture(),first=manager.submit();pending[0].result.resolve(page('1',[{...hit(),ephemeral:true,summary:'Самоуничтожающееся сообщение'}]));await first;
    const chosen=manager.choose(manager.value!.hits[0]);expect(pending[1]?.request.kind).toBe('resolve_search');
    pending[1].result.resolve(target({...hit(),ephemeral:true,summary:'Самоуничтожающееся сообщение'}));await microtasks();expect(navigations).toHaveLength(1);
    navigations[0].complete();navigations[0].result.resolve(true);expect(await chosen).toBe(true);
    expect(pending.every(item=>['search_messages','resolve_search','cancel_search'].includes(item.request.kind))).toBe(true);
  });
  it('cancel during target history loading prevents publication',async()=>{
    const {manager,pending,navigations}=fixture(),first=manager.submit();pending[0].result.resolve(page());await first;
    const chosen=manager.choose(manager.value!.hits[0]);pending[1].result.resolve(target(hit()));await microtasks();manager.change('different');expect(navigations[0].current()).toBe(false);navigations[0].result.resolve(false);expect(await chosen).toBe(false);expect(manager.value!.query).toBe('different');
  });
});

describe('search navigation in the conversation controller',()=>{
  function setup(){
    const pending:{request:Request;connection?:string;result:ReturnType<typeof deferred<Response>>}[]=[];
    const client=new Client({call(request,connection){const result=deferred<Response>();pending.push({request,connection,result});if(request.kind==='cancel_search')result.resolve({kind:'done'});return result.promise;}});
    client.value.account='demo';client.value.chat='1';client.value.accountStates.set('demo',{chats:[chat('1')],step:'authorized',failed:false,reconnecting:false,connection:'1',realm:0});
    client.history('demo','1').draft='Synthetic source draft';
    client.openMessageSearch();client.messageSearch.change('needle');return{client,pending};
  }
  it('opens an external forum topic only after its window arrives and keeps source drafts',async()=>{
    const {client,pending}=setup(),work=client.messageSearch.submit();const found=hit(401,'151',200);pending[0].result.resolve(page('1',[found]));await work;
    const chosen=client.messageSearch.choose(client.value.search!.hits[0]);pending[1].result.resolve(target(found));await microtasks();expect(pending[2].request.kind).toBe('history_window');expect(client.value.chat).toBe('1');
    pending[2].result.resolve({kind:'history_window',account:'demo',chat:found.target,messages:[message(401,200)],has_older:true,has_newer:true,anchor:null,read:{revision:'0',cursor:0,unread:1,marked:false},topic_state:{id:200,title:'Synthetic topic',closed:false,hidden:false,pinned:false,unread:1,mine:false}});
    expect(await chosen).toBe(true);expect(client.value.chat).toBe('151:200');expect(client.value.search).toBeNull();expect(client.history('demo','1').draft).toBe('Synthetic source draft');expect(client.history('demo','151:200').jump?.message).toBe(401);
    const refresh=client.loadDialogs('demo');expect(pending.at(-1)!.request).toEqual({kind:'dialogs',account:'demo',extra:'151'});pending.at(-1)!.result.resolve({kind:'dialogs',account:'demo',snapshot:{revision:'1',chats:[found.chat],folders:[],folder_error:null}});await refresh;
  });
  it('a failed target window leaves the selected conversation and search results intact',async()=>{
    const {client,pending}=setup(),work=client.messageSearch.submit();pending[0].result.resolve(page());await work;
    const chosen=client.messageSearch.choose(client.value.search!.hits[0]);pending[1].result.resolve(target(hit()));await microtasks();pending[2].result.reject(new Error('Synthetic failed target window'));expect(await chosen).toBe(false);expect(client.value.chat).toBe('1');expect(client.value.search!.hits).toHaveLength(1);expect(client.history('demo','1').draft).toBe('Synthetic source draft');
  });
  it('a target that becomes timed after resolution is located with its media controls still blocked',async()=>{
    const {client,pending}=setup();const source=client.history('demo','1');source.loaded=true;source.messages.set(99,message(99));
    const work=client.messageSearch.submit();pending[0].result.resolve(page());await work;
    const chosen=client.messageSearch.choose(client.value.search!.hits[0]);pending[1].result.resolve(target(hit()));await microtasks();
    pending[2].result.resolve({kind:'history_window',account:'demo',chat:{chat:'1',topic:null},messages:[{...message(10),ephemeral:true}],has_older:true,has_newer:true,anchor:null,read:{revision:'0',cursor:0,unread:0,marked:false},topic_state:null});
    expect(await chosen).toBe(true);expect([...source.messages.keys()]).toEqual([10]);expect(client.value.chat).toBe('1');expect(client.value.search).toBeNull();expect(source.draft).toBe('Synthetic source draft');
    const count=pending.length;await client.play(source.messages.get(10)!);await client.preview(source.messages.get(10)!);expect(pending).toHaveLength(count);
  });
  it('authorization loss clears cached search results and cancels with the old connection',async()=>{
    const {client,pending}=setup(),work=client.messageSearch.submit();pending[0].result.resolve(page());await work;
    const login=client.login('Synthetic',true);pending[1].result.resolve({kind:'connection',account:'demo',connection:'1',step:'phone'});await login;
    expect(client.value.search).toBeNull();expect(client.messageSearch.value).toBeNull();expect(pending[2].request).toEqual({kind:'cancel_search',account:'demo',scope:'0',request:'1'});expect(pending[2].connection).toBe('1');
  });
  it('fresh target permissions do not overwrite independent pin/mute/read settings',async()=>{
    const {client,pending}=setup();const state=client.value.accountStates.get('demo')!;state.chats=[chat('1',{pinned:true,muted:true,unread:4})];
    const work=client.messageSearch.submit();pending[0].result.resolve(page());await work;
    const found=hit();found.chat.can_write=false;const chosen=client.messageSearch.choose(client.value.search!.hits[0]);pending[1].result.resolve(target(found));await microtasks();
    pending[2].result.resolve({kind:'history_window',account:'demo',chat:found.target,messages:[message(10)],has_older:false,has_newer:false,anchor:null,read:{revision:'0',cursor:0,unread:4,marked:false},topic_state:null});await chosen;
    expect(state.chats[0]).toMatchObject({can_write:false,pinned:true,muted:true,unread:4});
  });
  it('a newer list snapshot wins over target permissions fetched before the history window',async()=>{
    const {client,pending}=setup(),work=client.messageSearch.submit();pending[0].result.resolve(page());await work;
    const found=hit();found.chat.can_write=false;const chosen=client.messageSearch.choose(client.value.search!.hits[0]);pending[1].result.resolve(target(found));await microtasks();
    const refreshed=client.loadDialogs('demo');pending[3].result.resolve({kind:'dialogs',account:'demo',snapshot:{revision:'2',chats:[chat('1',{can_write:true,pinned:true})],folders:[],folder_error:null}});await refreshed;
    pending[2].result.resolve({kind:'history_window',account:'demo',chat:found.target,messages:[message(10)],has_older:false,has_newer:false,anchor:null,read:{revision:'0',cursor:0,unread:0,marked:false},topic_state:null});await chosen;
    expect(client.value.accountStates.get('demo')!.chats[0]).toMatchObject({can_write:true,pinned:true});
  });
});
