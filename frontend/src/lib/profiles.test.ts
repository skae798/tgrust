import {it,expect} from 'vitest';
import {Profiles,profileSourceKey} from './profiles';
import {Client} from './client';
import type {ProfileSource} from './generated/ProfileSource';
import type {PeerProfile} from './generated/PeerProfile';
import type {BlockedPeer} from './generated/BlockedPeer';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {SearchOwner} from './search';
import type {Message} from './generated/Message';
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
const source=(id='10'):ProfileSource=>({kind:'peer',peer:id});
const info=(id='10',blocked=false):PeerProfile=>({id,title:`Synthetic <b>${id}</b>`,chat_kind:'contact',is_self:false,blocked,avatar:null,about:'Synthetic <script>profile</script>',usernames:['@synthetic'],phone:'+00000000010',members:null,online_members:null,verified:false,scam:false,fake:false});
const profile=(id='10',request='1',blocked=false,scope='0'):Response=>({kind:'profile',account:'demo',scope,request,source:source(id),profile:info(id,blocked)});
const peer=(id='10',available=true):BlockedPeer=>({id,name:`Synthetic ${id}`,username:null,avatar:null,available});
const page=(peers=[peer()],offset=0,next:number|null=null,request='1'):Response=>({kind:'blocked',account:'demo',scope:'0',request,offset,page:{peers,next_offset:next}});
async function ticks(){for(let i=0;i<8;i++)await Promise.resolve();}
function fixture(){
  let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};
  const pending:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[];const cancelled:{request:Request;connection:string}[]=[];
  const manager=new Profiles((request,connection)=>{if(request.kind==='cancel_profile' || request.kind==='cancel_blocked'){cancelled.push({request,connection});return Promise.resolve({kind:'done'});}const result=deferred<Response>();pending.push({request,connection,result});return result.promise;},()=>owner,()=>{});
  return{manager,pending,cancelled,setOwner:(value:SearchOwner|null)=>owner=value};
}
it('keeps late profile responses out of a newer source and cancels using the captured connection',async()=>{
  const {manager,pending,cancelled}=fixture();const a=manager.open(source());const b=manager.open(source('11'));expect(cancelled[0]).toEqual({connection:'1',request:{kind:'cancel_profile',account:'demo',scope:'0',request:'1'}});
  pending[1].result.resolve(profile('11','2'));await b;pending[0].result.resolve(profile());await a;expect(manager.value).toMatchObject({kind:'profile',profile:{id:'11'}});
});
it('rejects changed sender/topic sources and malformed source addresses',async()=>{
  const {manager,pending}=fixture();const sender:ProfileSource={kind:'sender',peer:'10',message:100,target:{chat:'14',topic:200}};const open=manager.open(sender);pending[0].result.resolve({...profile(),source:{...sender,target:{chat:'14',topic:100}}} as Extract<Response,{kind:'profile'}>);await open;expect(manager.value).toMatchObject({profile:null});expect(manager.value!.error).not.toBe('');
  for(const value of ['0','01','9223372036854775808'])expect(()=>profileSourceKey(source(value))).toThrow();expect(()=>profileSourceKey({...sender,peer:'-10'})).toThrow();
});
it('reuses local counters only in a new native renderer scope',async()=>{
  const {manager,pending,cancelled}=fixture();manager.setScope('1');const old=manager.open(source());manager.setScope('2');const next=manager.open(source('11'));expect(pending[1].request).toMatchObject({scope:'2',request:'1'});
  pending[0].result.resolve(profile('10','1',false,'1'));await old;pending[1].result.resolve(profile('11','1',false,'2'));await next;expect(manager.value).toMatchObject({profile:{id:'11'}});expect(cancelled[0].request).toMatchObject({scope:'1',request:'1'});
});
it('invalidates late data across account, connection, realm and close',async()=>{
  for(const owner of [null,{account:'work',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1}]){const {manager,pending,setOwner}=fixture();const open=manager.open(source());setOwner(owner);pending[0].result.resolve(profile());await open;expect(manager.value).toMatchObject({profile:null});}
  const {manager,pending}=fixture();const open=manager.open(source());manager.close();pending[0].result.resolve(profile());await open;expect(manager.value).toBeNull();
});
it('does not report a stale clipboard completion over a refreshed profile',async()=>{
  const {manager,pending}=fixture();const open=manager.open(source());pending[0].result.resolve(profile());await open;
  const copy=manager.copy({kind:'phone'});expect(await manager.copy({kind:'phone'})).toBe(false);expect(pending[1].request).toMatchObject({kind:'copy_profile',request:'1',field:{kind:'phone'}});
  const refresh=manager.refresh();pending[1].result.resolve({kind:'done'});expect(await copy).toBe(false);expect(manager.value!.feedback).toBe('');expect(manager.value!.copying).toBe(false);pending[2].result.resolve(profile('10','2'));await refresh;
});
it('counts raw blocked offsets, deduplicates signed peer IDs and retries a failed page',async()=>{
  const {manager,pending}=fixture();const open=manager.open(null);pending[0].result.resolve(page([peer('10'),peer('-10'),peer('12',false)],0,20));await open;
  const view=manager.value!;if(view.kind!=='blocked')throw new Error('Wrong panel');expect(await manager.unblock(view.peers[2])).toBe(false);
  const more=manager.more();pending[1].result.reject(new Error('Synthetic lost page'));await more;const retry=manager.retry();expect(pending[2].request).toEqual(pending[1].request);pending[2].result.resolve(page([peer('10'),peer('11')],20,null));await retry;expect(view.peers.map(p=>p.id)).toEqual(['10','-10','12','11']);expect(view.next).toBeNull();
});
it('coalesces list-change events during unblocking and refreshes after the mutation finishes',async()=>{
  const {manager,pending}=fixture();const open=manager.open(null);pending[0].result.resolve(page());await open;const view=manager.value!;if(view.kind!=='blocked')throw new Error('Wrong panel');const write=manager.unblock(view.peers[0]);expect(await manager.unblock(view.peers[0])).toBe(false);
  manager.blockedChanged('demo','1','1');manager.blockedChanged('demo','1','2');expect(pending).toHaveLength(2);pending[1].result.resolve({kind:'done'});expect(await write).toBe(true);expect(pending[2].request).toMatchObject({kind:'get_blocked',request:'2'});
  manager.blockedChanged('demo','1','1');pending[2].result.resolve(page([],0,null,'2'));await ticks();expect(pending).toHaveLength(3);expect(manager.value).toMatchObject({peers:[],writing:false,busy:false});
});
it('confirmed profile blocking updates the shown identity without reloading a vanished message source',async()=>{
  const {manager,pending}=fixture();const open=manager.open(source());pending[0].result.resolve(profile());await open;const write=manager.setBlocked(true);manager.blockedChanged('demo','1','1');pending[1].result.resolve({kind:'done'});expect(await write).toBe(true);expect(manager.value).toMatchObject({profile:{id:'10',blocked:true},busy:false});expect(pending).toHaveLength(2);
});
it('a confirmed mutation retains its account while its late completion cannot affect another panel',async()=>{
  const {manager,pending,setOwner}=fixture();const open=manager.open(source());pending[0].result.resolve(profile());await open;const mutation=manager.setBlocked(true);manager.close(false);setOwner({account:'work',connection:'2',realm:0});const next=manager.open(source('11'));
  expect(pending[1]).toMatchObject({connection:'1',request:{kind:'set_blocked',account:'demo',peer:'10',blocked:true}});pending[1].result.resolve({kind:'done'});expect(await mutation).toBe(false);expect(manager.value).toMatchObject({account:'work',feedback:'',profile:null});pending[2].result.resolve({...profile('11','2'),account:'work'} as Extract<Response,{kind:'profile'}>);await next;
});
it('opening a sender profile preserves the draft and dedicated block events do not refresh chat history',async()=>{
  const pending:{request:Request;result:ReturnType<typeof deferred<Response>>}[]=[];
  const client=new Client({call(request){if(request.kind==='cancel_profile')return Promise.resolve({kind:'done'});const result=deferred<Response>();pending.push({request,result});return result.promise;}});client.value.account='demo';client.value.chat='1';client.value.accountStates.set('demo',{chats:[],connection:'1',realm:0,step:'authorized',failed:false,reconnecting:false});
  const message={id:1,sender:'Synthetic',sender_peer:'10'} as Message;const history=client.history('demo','1');history.draft='Synthetic draft';history.messages.set(1,message);
  const open=client.openSender(message);expect(pending[0].request).toMatchObject({kind:'get_profile',source:{kind:'sender',target:{chat:'1',topic:null},message:1,peer:'10'}});pending[0].result.resolve({...profile(),source:{kind:'sender',target:{chat:'1',topic:null},message:1,peer:'10'}} as Extract<Response,{kind:'profile'}>);await open;
  await client.update({account:'demo',connection:'1',failed:false,reconnecting:false,revision:'0',error:null,blocked_revision:'1'});expect(pending).toHaveLength(1);expect(history.draft).toBe('Synthetic draft');expect(client.value.chat).toBe('1');client.dispose();
});
