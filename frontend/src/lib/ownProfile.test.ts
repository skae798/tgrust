import {it,expect} from 'vitest';
import {OwnEditor} from './ownProfile';
import {Client} from './client';
import type {OwnProfile} from './generated/OwnProfile';
import type {Response} from './generated/Response';
import type {Request} from './generated/Request';
import type {SearchOwner} from './search';
import type {Message} from './generated/Message';
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{promise,resolve,reject};}
const profile=():OwnProfile=>({id:'2',details:{first_name:'Synthetic',last_name:'Account',about:'Synthetic <b>about</b>'},username:'synthetic_account',avatar:null});
const loaded=(request='1',scope='0',revision='1'):Extract<Response,{kind:'own_profile'}>=>({kind:'own_profile',account:'demo',scope,request,profile:profile(),identity_saved:true,revision});
const saved=(status:'saved'|'conflict'|'confirmed'='saved',revision='2'):Extract<Response,{kind:'own_profile_saved'}>=>({...loaded('1','0',revision),kind:'own_profile_saved',status,unchanged:false});
function fixture(){let owner:SearchOwner|null={account:'demo',connection:'1',realm:0};const pending:{request:Request;connection:string;result:ReturnType<typeof deferred<Response>>}[]=[],cleanup:Request[]=[],remembered:{owner:SearchOwner;profile:OwnProfile;revision:string}[]=[];
  const editor=new OwnEditor((request,connection)=>{if(request.kind==='cancel_own_profile' || request.kind==='cancel_own_photo'){cleanup.push(request);return Promise.resolve({kind:'done'});}const result=deferred<Response>();pending.push({request,connection,result});return result.promise;},()=>owner,()=>{},(owner,profile,revision)=>remembered.push({owner,profile,revision}));
  return{editor,pending,cleanup,remembered,setOwner:(value:SearchOwner|null)=>owner=value};
}
async function ready(){const value=fixture();const open=value.editor.open();value.pending[0].result.resolve(loaded());await open;return value;}
it('rejects old reads after close/account/connection/authorization changes',async()=>{
  for(const owner of [null,{account:'work',connection:'1',realm:0},{account:'demo',connection:'2',realm:0},{account:'demo',connection:'1',realm:1}]){const {editor,pending,setOwner}=fixture();const open=editor.open();setOwner(owner);pending[0].result.resolve(loaded());await open;expect(editor.value?.profile).toBeNull();}
  const {editor,pending,cleanup}=fixture();const open=editor.open();editor.close(false);pending[0].result.resolve(loaded());await open;expect(editor.value).toBeNull();expect(cleanup[0]).toEqual({kind:'cancel_own_profile',account:'demo',scope:'0',request:'1'});
});
it('resets counters only in a new native renderer scope and ignores old completions',async()=>{
  const {editor,pending}=fixture();editor.setScope('1');const a=editor.open();editor.setScope('2');const b=editor.open();expect(pending[1].request).toMatchObject({scope:'2',request:'1'});pending[1].result.resolve(loaded('1','2'));await b;pending[0].result.resolve(loaded('1','1'));await a;expect(editor.value).toMatchObject({scope:'2',profile:{id:'2'}});
});
it('keeps the dirty username and its original baseline while details are saved',async()=>{
  const {editor,pending}=await ready();editor.value!.details.first_name='Synthetic edited';editor.value!.username='synthetic_draft';const write=editor.save('details');expect(await editor.save('username')).toBe(false);expect(pending[1].request).toMatchObject({kind:'edit_own_profile',keep_details:false,keep_username:true,change:{kind:'details',details:{first_name:'Synthetic edited'}}});
  const result=saved();result.profile.details.first_name='Synthetic edited';result.profile.username='external_username';pending[1].result.resolve(result);await write;expect(editor.value).toMatchObject({username:'synthetic_draft',baseUsername:'synthetic_account',details:{first_name:'Synthetic edited'}});
  const username=editor.save('username');const conflict=saved('conflict','3');conflict.profile.username='external_username';pending[2].result.resolve(conflict);await username;expect(editor.value).toMatchObject({username:'external_username',baseUsername:'external_username'});expect(editor.value!.status).toContain('другом клиенте');
});
it('refresh failure preserves the editable original snapshot and unsaved fields',async()=>{
  const {editor,pending,cleanup}=await ready();editor.value!.details.about='Unsaved synthetic about';const refresh=editor.refresh();expect(pending[1].request).toMatchObject({kind:'get_own_profile',request:'1',refresh:true});expect(cleanup).toHaveLength(0);pending[1].result.reject(new Error('synthetic offline'));await refresh;expect(editor.value).toMatchObject({details:{about:'Unsaved synthetic about'},profile:{id:'2'},busy:null});
  const write=editor.save('details');expect(pending[2].request).toMatchObject({request:'1',change:{kind:'details',details:{about:'Unsaved synthetic about'}}});pending[2].result.resolve(saved());await write;
});
it('distinguishes unchanged and confirmed results without losing unrelated fields',async()=>{
  const {editor,pending}=await ready();editor.value!.details.about='  Synthetic <b>about</b>  ';const noChange=editor.save('details');pending[1].result.resolve({...saved(),unchanged:true});await noChange;expect(editor.value!.details.about).toBe('  Synthetic <b>about</b>  ');expect(editor.value!.status).toBe('Изменений нет.');
  const write=editor.save('details');pending[2].result.resolve({...saved('confirmed'),identity_saved:false});await write;expect(editor.value!.status).toContain('Telegram принял');expect(editor.value!.error).toBe('');expect(editor.value!.identityWarning).not.toBe('');
});
it('suppresses a late saved result in a replacement editor while remembering the accepted account mutation',async()=>{
  const {editor,pending,remembered}=await ready();const write=editor.save('username');editor.close(false);const open=editor.open();pending[1].result.resolve(saved());expect(await write).toBe(false);expect(editor.value!.profile).toBeNull();expect(remembered.at(-1)?.revision).toBe('2');pending[2].result.resolve(loaded('2','0','3'));await open;
});
it('shows a native photo capability, retains draft fields, and cancels exactly the displayed reference',async()=>{
  const {editor,pending,cleanup}=await ready();editor.value!.details.about='Synthetic unsaved';const choose=editor.choosePhoto(true);expect(pending[1].request.kind).toBe('demo_choose_own_photo');expect(await editor.choosePhoto()).toBe(false);pending[1].result.resolve({kind:'own_photo',account:'demo',scope:'0',request:'1',reference:'a'.repeat(48)});await choose;editor.cancelPhoto();expect(editor.value!.preview).toBeNull();expect(editor.value!.details.about).toBe('Synthetic unsaved');expect(cleanup.at(-1)).toMatchObject({kind:'cancel_own_photo',reference:'a'.repeat(48)});
});
it('keeps an immutable prepared photo for retry after an unconfirmed RPC and handles photo conflict',async()=>{
  const {editor,pending}=await ready();const choose=editor.choosePhoto();pending[1].result.resolve({kind:'own_photo',account:'demo',scope:'0',request:'1',reference:'b'.repeat(48)});await choose;editor.value!.username='synthetic_draft';const write=editor.savePhoto();expect(pending[2].request).toMatchObject({kind:'save_own_photo',reference:'b'.repeat(48),keep_details:false,keep_username:true});pending[2].result.reject(new Error('Synthetic timeout'));await write;expect(editor.value!.preview).toBe('b'.repeat(48));const retry=editor.savePhoto();pending[3].result.resolve(saved('conflict'));await retry;expect(editor.value!.preview).toBeNull();expect(editor.value!.username).toBe('synthetic_draft');expect(editor.value!.photoStatus).toContain('Фото уже изменилось');
});
it('invalidated selection and malformed profile/photo replies cannot populate another editor',async()=>{
  const {editor,pending}=await ready();const choose=editor.choosePhoto();editor.close();pending[1].result.resolve({kind:'own_photo',account:'demo',scope:'0',request:'1',reference:'c'.repeat(48)});await choose;expect(editor.value).toBeNull();
  const value=fixture();const open=value.editor.open();value.pending[0].result.resolve({...loaded(),profile:{...profile(),id:'-2'}});await open;expect(value.editor.value!.profile).toBeNull();expect(value.editor.value!.error).not.toBe('');
});
it('account labels accept only the latest native identity revision and preserve chat drafts',async()=>{
  const pending:{request:Request;result:ReturnType<typeof deferred<Response>>}[]=[];const client=new Client({call(request){if(request.kind==='cancel_own_profile')return Promise.resolve({kind:'done'});const result=deferred<Response>();pending.push({request,result});return result.promise;}});
  client.value.account='demo';client.value.accounts=[{key:'demo',label:'Synthetic original'}];client.value.accountStates.set('demo',{connection:'1',realm:0,failed:false,reconnecting:false,step:'authorized',chats:[]});client.value.chat='1';client.history('demo','1').draft='Synthetic draft';client.history('demo','1').messages.set(1,{id:1,sender:'Old synthetic self',self_authored:true,avatar:null} as Message);client.history('demo','1').messages.set(2,{id:2,sender:'Synthetic channel',self_authored:false,outgoing:true,avatar:null} as Message);
  const open=client.openOwnProfile();pending[0].result.resolve(loaded());await open;const write=client.ownEditor.save('username');client.ownEditor.close(false);const next=client.openOwnProfile();const newer=loaded('2','0','3');newer.profile.details.first_name='Synthetic newest';pending[2].result.resolve(newer);await next;pending[1].result.resolve(saved('saved','2'));await write;expect(client.value.accounts[0].label).toBe('Synthetic newest Account');expect(client.history('demo','1').draft).toBe('Synthetic draft');expect(client.history('demo','1').messages.get(1)?.sender).toBe('Synthetic newest Account');expect(client.history('demo','1').messages.get(2)?.sender).toBe('Synthetic channel');client.dispose();
});
