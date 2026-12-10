import {expect,it} from 'vitest';
import {Devices,canSaveDeviceTtl,deviceTimestamp} from './devices';
import {Client} from './client';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {DeviceSession} from './generated/DeviceSession';
import type {DeviceSessions} from './generated/DeviceSessions';
import type {SearchOwner} from './search';
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
const device=(id:string,current=false):DeviceSession=>({id,current,device:`Synthetic <b>device ${id}</b>`,application:'Synthetic client',app_version:'1',platform:'Linux',system_version:'Synthetic',created:'1700000000',active:'1700000100',ip:'192.0.2.10',country:'Synthetic country',region:'Synthetic region',official:false,password_pending:false,unconfirmed:!current,can_terminate:!current && id!=='0'});
const snapshot=(days=180):DeviceSessions=>({sessions:[device('0',true),device('-9223372036854775765'),device('2')],inactive_ttl_days:days});
const reply=(sessions=snapshot(),request='1',scope='0'):Extract<Response,{kind:'devices'}>=>({kind:'devices',account:'demo',scope,request,sessions});
const saved=(sessions=snapshot(),refresh_error:string|null=null):Extract<Response,{kind:'devices_changed'}>=>({...reply(sessions),kind:'devices_changed',refresh_error});
function fixture(){let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};const calls:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[],cleanup:Request[]=[];
  const manager=new Devices((request,connection)=>{if(request.kind==='cancel_devices'){cleanup.push(request);return Promise.resolve({kind:'done'});}const result=deferred<Response>();calls.push({request,connection,result});return result.promise;},()=>owner,()=>{});
  return{manager,calls,cleanup,setOwner:(value:SearchOwner|null)=>owner=value};
}
async function ready(days=180){const value=fixture(),open=value.manager.open();value.calls[0].result.resolve(reply(snapshot(days)));await open;return value;}
it('retains signed identifiers and requires explicit confirmation for the displayed noncurrent target',async()=>{
  const {manager,calls}=await ready();manager.askTerminate('0');expect(manager.value!.confirmation).toBeNull();manager.askTerminate('unseen');expect(await manager.confirm()).toBe(false);expect(calls).toHaveLength(1);
  manager.askTerminate('-9223372036854775765');expect(manager.value!.confirmation!.body).toContain('<b>device');expect(calls).toHaveLength(1);manager.cancelConfirmation();expect(calls).toHaveLength(1);
  manager.askTerminate('-9223372036854775765');const operation=manager.confirm();expect(calls[1]).toMatchObject({connection:'1',request:{kind:'change_devices',account:'demo',scope:'0',request:'1',change:{kind:'terminate',session:'-9223372036854775765'}}});const current=snapshot();current.sessions=current.sessions.filter(value=>value.id==='0');calls[1].result.resolve(saved(current));await operation;expect(manager.value!.snapshot!.sessions).toHaveLength(1);expect(manager.value!.status).toBe('Сеанс завершён.');
});
it('all-other confirmation explains fresh sessions and prevents refresh or duplicate writes while pending',async()=>{
  const {manager,calls}=await ready();manager.askTerminateOthers();expect(manager.value!.confirmation!.body).toContain('появившиеся после обновления');await manager.refresh();expect(calls).toHaveLength(1);const operation=manager.confirm();expect(await manager.confirm()).toBe(false);await manager.refresh();expect(calls).toHaveLength(2);expect(calls[1].request).toMatchObject({change:{kind:'terminate_others'}});const current=snapshot();current.sessions=current.sessions.slice(0,1);calls[1].result.resolve(saved(current));await operation;manager.askTerminateOthers();expect(manager.value!.confirmation).toBeNull();
});
it('displays a nonstandard existing TTL without allowing it as a new write and can return to the original choice',async()=>{
  const {manager,calls}=await ready(17);expect(manager.value!.selectedTtl).toBe(17);expect(canSaveDeviceTtl(manager.value!)).toBe(false);manager.selectTtl(30);expect(canSaveDeviceTtl(manager.value!)).toBe(true);manager.selectTtl(17);expect(manager.value!.selectedTtl).toBe(17);expect(await manager.saveTtl()).toBe(false);manager.selectTtl(18);expect(manager.value!.selectedTtl).toBe(17);manager.selectTtl(30);const operation=manager.saveTtl();expect(manager.value!.confirmation).toBeNull();calls[1].result.resolve(saved(snapshot(30)));await operation;expect(manager.value!.status).toBe('Срок сохранён.');expect(canSaveDeviceTtl(manager.value!)).toBe(false);
});
it('retains confirmed removal and success feedback when the follow-up read fails',async()=>{
  const {manager,calls}=await ready();manager.askTerminate('2');const operation=manager.confirm();const current=snapshot();current.sessions=current.sessions.filter(value=>value.id!=='2');calls[1].result.resolve(saved(current,'Synthetic refresh failure'));expect(await operation).toBe(true);expect(manager.value!.snapshot!.sessions.some(value=>value.id==='2')).toBe(false);expect(manager.value!.status).toBe('Сеанс завершён.');expect(manager.value!.error).toContain('обновить');
  manager.selectTtl(90);const refresh=manager.refresh();calls[2].result.reject(new Error('Synthetic offline'));await refresh;expect(manager.value!.snapshot!.sessions).toHaveLength(2);expect(manager.value!.selectedTtl).toBe(90);expect(canSaveDeviceTtl(manager.value!)).toBe(true);
  const retry=manager.refresh();calls[3].result.resolve(reply(current));await retry;expect(manager.value!.error).toBe('');expect(manager.value!.selectedTtl).toBe(180);
});
it('reports an unconfirmed change without replacing its previous snapshot or desired TTL',async()=>{
  const {manager,calls}=await ready();manager.selectTtl(7);const operation=manager.saveTtl();calls[1].result.reject(new Error('Synthetic timeout'));expect(await operation).toBe(false);expect(manager.value!.snapshot!.inactive_ttl_days).toBe(180);expect(manager.value!.selectedTtl).toBe(7);expect(manager.value!.error).toContain('Не удалось подтвердить');expect(manager.value!.status).toBe('');
});
it('close cleans up the captured native view and a late accepted write cannot update its replacement',async()=>{
  const {manager,calls,cleanup}=await ready();manager.selectTtl(90);const operation=manager.saveTtl();manager.close(false);expect(cleanup[0]).toEqual({kind:'cancel_devices',account:'demo',scope:'0',request:'1'});const open=manager.open();calls[1].result.resolve(saved(snapshot(90)));expect(await operation).toBe(false);expect(manager.value!.snapshot).toBeNull();calls[2].result.resolve(reply(snapshot(),'2'));await open;expect(manager.value!.selectedTtl).toBe(180);
});
it('rejects owner/renderer changes and invalid echoed scopes, duplicate IDs or unrepresentable IDs',async()=>{
  for(const owner of [null,{account:'other',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1}]){const {manager,calls,setOwner}=fixture();const open=manager.open();setOwner(owner);calls[0].result.resolve(reply());await open;expect(manager.value!.snapshot).toBeNull();}
  for(const invalid of [reply(snapshot(),'2'),reply({...snapshot(),sessions:[device('2'),device('2')]}),reply({...snapshot(),sessions:[device('9223372036854775808')]})]){const {manager,calls}=fixture();const open=manager.open();calls[0].result.resolve(invalid);await open;expect(manager.value!.snapshot).toBeNull();expect(manager.value!.error).not.toBe('');}
  const {manager,calls}=fixture();manager.setScope('1');const old=manager.open();manager.setScope('2');const next=manager.open();calls[1].result.resolve(reply(snapshot(),'1','2'));calls[0].result.resolve(reply(snapshot(7),'1','1'));await Promise.all([old,next]);expect(manager.value).toMatchObject({scope:'2',selectedTtl:180});
});
it('device metadata dates remain bounded even for valid signed 64-bit timestamps',()=>{
  for(const value of ['0','-1','-9223372036854775808','9223372036854775807','1e3','01'])expect(deviceTimestamp(value)).toBe('Неизвестно');expect(deviceTimestamp('1700000000')).not.toBe('Неизвестно');
});
it('opening devices retains the source draft and disconnect closes its pending request',async()=>{
  const calls:{request:Request;result:ReturnType<typeof deferred<Response>>}[]=[];const client=new Client({call(request){if(request.kind==='cancel_devices')return Promise.resolve({kind:'done'});const result=deferred<Response>();calls.push({request,result});return result.promise;}});client.value.account='demo';client.value.chat='1';client.value.accountStates.set('demo',{chats:[],step:'authorized',failed:false,reconnecting:false,connection:'1',realm:0});client.history('demo','1').draft='Synthetic devices draft';const open=client.openDevices();await client.update({account:'demo',connection:'1',failed:true,reconnecting:false,revision:'0',error:'Synthetic disconnect'});calls[0].result.resolve(reply());await open;expect(client.value.devices).toBeNull();expect(client.value.chat).toBe('1');expect(client.history('demo','1').draft).toBe('Synthetic devices draft');client.dispose();
});
