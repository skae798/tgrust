import {it,expect} from 'vitest';
import {Privacy,privacyKeys} from './privacy';
import {Client} from './client';
import type {PrivacyKey} from './generated/PrivacyKey';
import type {PrivacyAudience} from './generated/PrivacyAudience';
import type {PrivacySetting} from './generated/PrivacySetting';
import type {Response} from './generated/Response';
import type {Request} from './generated/Request';
import type {SearchOwner} from './search';
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
const setting=(key:PrivacyKey):PrivacySetting=>({audience:key==='profile_photo'?null:key==='phone_number'?'nobody':'everyone',editable:key!=='profile_photo',exception_rules:key==='phone_number'?2:0});
const reply=(key:PrivacyKey,request='1',scope='0'):Extract<Response,{kind:'privacy'}>=>({kind:'privacy',account:'demo',scope,request,key,setting:setting(key)});
const saved=(key:PrivacyKey,audience:PrivacyAudience,status:'saved'|'conflict'|'different_audience'|'exceptions_changed'='saved'):Extract<Response,{kind:'privacy_saved'}>=>({...reply(key),kind:'privacy_saved',setting:{...setting(key),audience},status});
function fixture(){let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};const pending:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[],cleanup:Request[]=[];
  const manager=new Privacy((request,connection)=>{if(request.kind==='cancel_privacy'){cleanup.push(request);return Promise.resolve({kind:'done'});}const result=deferred<Response>();pending.push({request,connection,result});return result.promise;},()=>owner,()=>{});
  return{manager,pending,cleanup,setOwner:(value:SearchOwner|null)=>owner=value};
}
async function ready(){const value=fixture();const open=value.manager.open();for(const [index,key] of privacyKeys.entries())value.pending[index].result.resolve(reply(key));await open;return value;}
it('loads four independent rows and binds out-of-order responses to the requested key',async()=>{
  const {manager,pending}=fixture();const open=manager.open();expect(pending).toHaveLength(4);pending[2].result.resolve(reply('last_seen'));await Promise.resolve();await Promise.resolve();expect(manager.value!.rows.last_seen.current).not.toBeNull();expect(manager.value!.rows.phone_number.current).toBeNull();
  pending[0].result.resolve(reply('added_by_phone'));pending[1].result.resolve(reply('added_by_phone'));pending[3].result.resolve(reply('profile_photo'));await open;expect(manager.value!.rows.phone_number.error).not.toBe('');expect(manager.value!.rows.phone_number.current).toBeNull();expect(manager.value!.rows.added_by_phone.current).not.toBeNull();
});
it('keeps unsupported rules read-only, validates available audiences and suppresses unchanged writes',async()=>{
  const {manager,pending}=await ready();manager.select('profile_photo','everyone');expect(manager.canSave('profile_photo')).toBe(false);expect(await manager.save('profile_photo')).toBe(false);manager.select('added_by_phone','nobody');expect(manager.value!.rows.added_by_phone.selected).toBe('everyone');expect(await manager.save('phone_number')).toBe(false);expect(pending).toHaveLength(4);
});
it('refresh skips a saving row while the remaining settings still load independently',async()=>{
  const {manager,pending}=await ready();manager.select('phone_number','contacts');const write=manager.save('phone_number');expect(await manager.save('phone_number')).toBe(false);const refresh=manager.refresh();expect(pending.slice(5).map(item=>(item.request as Extract<Request,{kind:'get_privacy'}>).key)).toEqual(['added_by_phone','last_seen','profile_photo']);
  for(const [index,key] of ['added_by_phone','last_seen','profile_photo'].entries())pending[index+5].result.resolve(reply(key as PrivacyKey));await refresh;expect(manager.value!.rows.phone_number.busy).toBe('save');pending[4].result.resolve(saved('phone_number','contacts'));await write;expect(manager.value!.rows.phone_number.current!.exception_rules).toBe(2);expect(manager.value!.rows.phone_number.status).toBe('Сохранено');
});
it('reports concurrent and server-adjusted rules using the returned native snapshot',async()=>{
  for(const status of ['conflict','different_audience','exceptions_changed'] as const){const {manager,pending}=await ready();manager.select('phone_number','contacts');const write=manager.save('phone_number');pending[4].result.resolve(saved('phone_number','everyone',status));await write;expect(manager.value!.rows.phone_number.selected).toBe('everyone');expect(manager.value!.rows.phone_number.error).toBe('');expect(manager.value!.rows.phone_number.status).toContain(status==='conflict'?'другом клиенте':status==='different_audience'?'другой набор':'правила исключений');}
});
it('failed refresh retains the original editable value and the unsaved selected audience',async()=>{
  const {manager,pending}=await ready();manager.select('phone_number','contacts');const refresh=manager.retry('phone_number');expect(pending[4].request).toMatchObject({kind:'get_privacy',key:'phone_number',refresh:true,request:'1'});pending[4].result.reject(new Error('Synthetic offline'));await refresh;expect(manager.value!.rows.phone_number.selected).toBe('contacts');expect(manager.value!.rows.phone_number.current!.audience).toBe('nobody');expect(manager.canSave('phone_number')).toBe(true);
});
it('close cancels the whole captured native panel and late writes cannot update its replacement',async()=>{
  const {manager,pending,cleanup}=await ready();manager.select('phone_number','contacts');const write=manager.save('phone_number');manager.close(false);expect(cleanup[0]).toEqual({kind:'cancel_privacy',account:'demo',scope:'0',request:'1'});const next=manager.open();pending[4].result.resolve(saved('phone_number','contacts'));expect(await write).toBe(false);expect(manager.value!.rows.phone_number.current).toBeNull();for(const [index,key] of privacyKeys.entries())pending[index+5].result.resolve(reply(key,'2'));await next;expect(manager.value!.rows.phone_number.status).toBe('');
});
it('rejects stale rows across account, connection, realm and renderer scope changes',async()=>{
  for(const owner of [null,{account:'work',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1}]){const {manager,pending,setOwner}=fixture();const open=manager.open();setOwner(owner);for(const [index,key] of privacyKeys.entries())pending[index].result.resolve(reply(key));await open;expect(manager.value!.rows.phone_number.current).toBeNull();}
  const {manager,pending}=fixture();manager.setScope('1');const old=manager.open();manager.setScope('2');const next=manager.open();for(const [index,key] of privacyKeys.entries()){pending[index+4].result.resolve(reply(key,'1','2'));pending[index].result.resolve(reply(key,'1','1'));}await Promise.all([old,next]);expect(manager.value).toMatchObject({scope:'2',request:'1'});expect(manager.value!.rows.phone_number.current).not.toBeNull();
});
it('opening settings keeps the source chat/draft and disconnect closes the pending panel',async()=>{
  const pending:{request:Request;result:ReturnType<typeof deferred<Response>>}[]=[];const client=new Client({call(request){if(request.kind==='cancel_privacy')return Promise.resolve({kind:'done'});const result=deferred<Response>();pending.push({request,result});return result.promise;}});client.value.account='demo';client.value.chat='1';client.value.accountStates.set('demo',{chats:[],step:'authorized',failed:false,reconnecting:false,connection:'1',realm:0});client.history('demo','1').draft='Synthetic settings draft';const open=client.openPrivacy();
  await client.update({account:'demo',connection:'1',failed:true,reconnecting:false,revision:'0',error:'Synthetic disconnect'});for(const [index,key] of privacyKeys.entries())pending[index].result.resolve(reply(key));await open;expect(client.value.privacy).toBeNull();expect(client.value.chat).toBe('1');expect(client.history('demo','1').draft).toBe('Synthetic settings draft');client.dispose();
});
