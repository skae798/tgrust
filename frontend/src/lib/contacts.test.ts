import {describe,it,expect} from 'vitest';
import {Contacts} from './contacts';
import {Client} from './client';
import type {Contact} from './generated/Contact';
import type {Chat} from './generated/Chat';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {SearchOwner} from './search';
const chat=(id='10'):Chat=>({id,title:`Synthetic ${id}`,preview:'',avatar:null,thumbnail:null,unread:0,unread_mark:false,last_message_id:0,archived:false,can_write:true,forum:false,pinned:false,muted:false,saved_messages:false,last_activity:0,chat_kind:'contact',read_revision:'0'});
const contact=(id='10',available=true):Contact=>({chat:chat(id),name:`Synthetic <b>${id}</b>`,usernames:['@synthetic'],phone:'+00000000010',available,is_self:false});
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
function page(items=[contact()],query='',offset=0,total=items.length,snapshot='1',request='1'):Extract<Response,{kind:'contacts'}>{return{kind:'contacts',account:'demo',scope:'0',request,page:{snapshot,query,offset,total,next:offset+items.length<total?offset+items.length:null,contacts:items}};}
const target=(found=contact(),snapshot='1'):Extract<Response,{kind:'contact_target'}>=>({kind:'contact_target',account:'demo',scope:'0',request:'1',snapshot,contact:found});
async function ticks(){for(let i=0;i<8;i++)await Promise.resolve();}
function fixture(){
  let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};
  const pending:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[];
  const cancellations:Request[]=[];
  const destinations:{contact:Contact;current:()=>boolean;complete:()=>void;result:ReturnType<typeof deferred<boolean>>}[]=[];
  const manager=new Contacts((request,connection)=>{if(request.kind==='cancel_contacts'){cancellations.push(request);return Promise.resolve({kind:'done'});}const result=deferred<Response>();pending.push({request,connection,result});return result.promise;},()=>owner,(contact,current,complete)=>{const result=deferred<boolean>();destinations.push({contact,current,complete,result});return result.promise;},()=>{});
  return{manager,pending,destinations,cancellations,setOwner:(value:SearchOwner|null)=>owner=value};
}
describe('native contact snapshots and navigation',()=>{
  it('closes on its captured connection and fences renderer reloads with native scopes',async()=>{
    const {manager,pending,cancellations}=fixture();manager.setScope('1');const old=manager.open();manager.close();
    expect(cancellations[0]).toEqual({kind:'cancel_contacts',account:'demo',scope:'1',request:'1'});
    manager.setScope('2');const next=manager.open();expect(pending[1].request).toMatchObject({scope:'2',request:'1'});
    pending[0].result.resolve({...page(),scope:'1'});await old;expect(manager.value!.items).toEqual([]);
    pending[1].result.resolve({...page(),scope:'2'});await next;expect(manager.value!.items).toHaveLength(1);
    const refresh=manager.refresh();expect(cancellations[1]).toMatchObject({scope:'2',request:'1'});expect(pending[2].request).toMatchObject({scope:'2',request:'2',snapshot:null,refresh:true});pending[2].result.resolve({...page([],'',0,0,'2','2'),scope:'2'});await refresh;
  });
  it('applies the latest query typed while the initial list is still loading',async()=>{
    const {manager,pending}=fixture();const work=manager.open();manager.change('latest');pending[0].result.resolve(page());await work;
    expect(pending[1].request).toMatchObject({snapshot:'1',query:'latest',offset:0,refresh:false});expect(manager.value!.items).toEqual([]);
    pending[1].result.resolve(page([contact('11')],'latest'));await ticks();expect(manager.value!.items[0].chat.id).toBe('11');
    manager.change('old');manager.change('new');pending[3].result.resolve(page([contact('12')],'new'));pending[2].result.resolve(page([contact('13')],'old'));await ticks();expect(manager.value!.items[0].chat.id).toBe('12');
  });
  it('replays failed pages and renews visible old avatar references without truncating later pages',async()=>{
    const {manager,pending}=fixture();const first=Array.from({length:50},(_,i)=>contact(String(i+10))),second=Array.from({length:50},(_,i)=>contact(String(i+60)));
    const load=manager.open();pending[0].result.resolve(page(first,'',0,100));await load;
    const more=manager.more();pending[1].result.reject(new Error('Synthetic lost page'));await more;
    const retry=manager.retry();expect(pending[2].request).toEqual(pending[1].request);pending[2].result.resolve(page(second,'',50,100));await retry;expect(manager.value!.items).toHaveLength(100);
    const down=manager.visible(50);pending[3].result.resolve(page(second,'',50,100));await down;
    const up=manager.visible(0);pending[4].result.resolve(page(first.map(c=>({...c,chat:{...c.chat,avatar:'a'.repeat(48)}})),'',0,100));await up;expect(manager.value!.items).toHaveLength(100);expect(manager.value!.items[0].chat.avatar).toBe('a'.repeat(48));expect(manager.value!.next).toBeNull();
  });
  it('ignores responses after close, account/connection change or authorization loss',async()=>{
    for(const owner of [null,{account:'other',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1}]){
      const {manager,pending,setOwner}=fixture();const work=manager.open();setOwner(owner);pending[0].result.resolve(page());await work;expect(manager.value!.items).toEqual([]);
    }
    const {manager,pending}=fixture();const old=manager.open();manager.close();pending[0].result.resolve(page());await old;expect(manager.value).toBeNull();
  });
  it('defers Enter during loading, skips unavailable contacts and cancels that intent on edits',async()=>{
    const {manager,pending,destinations}=fixture();const loading=manager.open();await manager.first();pending[0].result.resolve(page([contact('10',false),contact('11')]));await loading;
    expect(pending[1].request).toMatchObject({kind:'resolve_contact',peer:'11'});pending[1].result.resolve(target(contact('11')));await ticks();expect(destinations).toHaveLength(1);destinations[0].complete();destinations[0].result.resolve(true);await ticks();expect(manager.value).toBeNull();
    const second=manager.open();await manager.first();manager.change('edit');pending[2].result.resolve(page([contact()],'',0,1,'2','2'));await second;pending[3].result.resolve(page([contact()],'edit',0,1,'2','2'));await ticks();expect(pending).toHaveLength(4);
  });
  it('newest navigation wins, and refreshing fences a pending target',async()=>{
    const {manager,pending,destinations}=fixture();const loading=manager.open();pending[0].result.resolve(page([contact(),contact('11')]));await loading;
    const a=manager.choose(manager.value!.items[0]);expect(await manager.choose(manager.value!.items[0])).toBe(false);
    const b=manager.choose(manager.value!.items[1]);pending[1].result.resolve(target());expect(await a).toBe(false);pending[2].result.resolve(target(contact('11')));await ticks();expect(destinations[0].current()).toBe(true);
    const refresh=manager.refresh();expect(destinations[0].current()).toBe(false);destinations[0].result.resolve(false);expect(await b).toBe(false);pending[3].result.resolve(page([],'',0,0,'2','2'));await refresh;expect(manager.value!.snapshot).toBe('2');
  });
  it('rejects wrong snapshots and unavailable contact gestures without publishing data',async()=>{
    const {manager,pending}=fixture();const load=manager.open();pending[0].result.resolve(page([contact('10',false)]));await load;expect(await manager.choose(manager.value!.items[0])).toBe(false);expect(pending).toHaveLength(1);
    manager.change('next');pending[1].result.resolve(page([contact()],'next',0,1,'2'));await ticks();expect(manager.value!.items).toEqual([]);expect(manager.value!.error).not.toBe('');
  });
  it('keeps source drafts and independent settings when opening a contact outside the normal dialogs',async()=>{
    const pending:{request:Request;result:ReturnType<typeof deferred<Response>>}[]=[];
    const client=new Client({call(request){if(request.kind==='cancel_contacts')return Promise.resolve({kind:'done'});const result=deferred<Response>();pending.push({request,result});return result.promise;}});
    client.value.account='demo';client.value.chat='1';client.value.accountStates.set('demo',{chats:[chat('1')],step:'authorized',connection:'1',realm:0,failed:false,reconnecting:false});client.history('demo','1').draft='Synthetic source draft';
    const open=client.openContacts();pending[0].result.resolve(page());await open;const select=client.contacts.choose(client.value.contacts!.items[0]);pending[1].result.resolve(target());await ticks();expect(client.value.chat).toBe('1');expect(pending[2].request).toMatchObject({kind:'history_window',query:{kind:'open'}});
    pending[2].result.resolve({kind:'history_window',account:'demo',chat:{chat:'10',topic:null},messages:[],has_older:false,has_newer:false,anchor:null,read:{revision:'0',cursor:0,unread:0,marked:false},topic_state:null});expect(await select).toBe(true);expect(client.value.chat).toBe('10');expect(client.value.contacts).toBeNull();expect(client.history('demo','1').draft).toBe('Synthetic source draft');expect(client.value.accountStates.get('demo')!.chats.map(c=>c.id)).toEqual(['1','10']);
  });
});
