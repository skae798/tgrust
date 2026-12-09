import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {ProfileSource} from './generated/ProfileSource';
import type {PeerProfile} from './generated/PeerProfile';
import type {ProfileField} from './generated/ProfileField';
import type {BlockedPeer} from './generated/BlockedPeer';
import type {SearchOwner} from './search';
import {conversationKey} from './conversation';
interface Base extends SearchOwner {scope:string;request:string|null;busy:boolean;writing:boolean;copying:boolean;error:string;actionError:string;feedback:string;restoreFocus:boolean;reloadPending:boolean}
export type ProfileView=Base & ({kind:'profile';source:ProfileSource;profile:PeerProfile|null}|{kind:'blocked';peers:BlockedPeer[];next:number|null;loaded:boolean});
type Command=Extract<Request,{kind:'get_profile'|'cancel_profile'|'copy_profile'|'get_blocked'|'cancel_blocked'|'set_blocked'|'unblock_peer'}>;
export function profileSourceKey(source:ProfileSource):string {
  if(source.kind==='own')return 'own';
  conversationKey({chat:source.peer,topic:null});
  if(source.kind==='peer')return JSON.stringify(['peer',source.peer]);
  if(BigInt(source.peer)<=0 || !Number.isInteger(source.message) || source.message<=0)throw new Error('Некорректный отправитель');
  return JSON.stringify(['sender',conversationKey(source.target),source.message,source.peer]);
}
export class Profiles {
  value:ProfileView|null=null;
  private scope='0';private serial=0n;private generation=0;private copyJob=0;private blockedRevision=0n;
  constructor(private send:(request:Command,connection:string)=>Promise<Response>,private owner:()=>SearchOwner|null,private changed:()=>void){}
  setScope(scope:string){if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область профиля');if(scope!==this.scope){this.close(false);this.scope=scope;this.serial=0n;}}
  private owns(view:ProfileView){const owner=this.owner();return this.value===view && view.scope===this.scope && !!owner && owner.account===view.account && owner.connection===view.connection && owner.realm===view.realm;}
  private cancel(view:ProfileView){if(view.request)void this.send({kind:view.kind==='profile'?'cancel_profile':'cancel_blocked',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}
  close(restoreFocus=true){if(this.value){this.value.restoreFocus=restoreFocus;this.cancel(this.value);}this.generation++;this.copyJob++;this.value=null;this.changed();}
  async open(source:ProfileSource|null){const owner=this.owner();if(!owner)return; if(source)profileSourceKey(source);this.close(false);this.blockedRevision=0n;
    const base:Base={...owner,scope:this.scope,request:null,busy:false,writing:false,copying:false,error:'',actionError:'',feedback:'',restoreFocus:true,reloadPending:false};
    this.value=source?{...base,kind:'profile',source,profile:null}:{...base,kind:'blocked',peers:[],next:null,loaded:false};this.changed();await this.refresh();
  }
  async refresh(){const view=this.value;if(!view || !this.owns(view) || view.writing)return;this.cancel(view);view.request=(++this.serial).toString();view.copying=false;this.copyJob++;view.reloadPending=false;if(view.kind==='blocked'){view.next=null;view.loaded=false;}await this.read(view,0);}
  private async read(view:ProfileView,offset:number){
    const request=view.request! ,generation=++this.generation;view.busy=true;view.error='';this.changed();
    try{
      const command:Command=view.kind==='profile'?{kind:'get_profile',account:view.account,scope:view.scope,request,source:view.source}:{kind:'get_blocked',account:view.account,scope:view.scope,request,offset};
      const response=await this.send(command,view.connection);if(!this.owns(view) || generation!==this.generation)return;
      if(!('account' in response) || response.account!==view.account || !('scope' in response) || response.scope!==view.scope || !('request' in response) || response.request!==request)throw new Error('Некорректный ответ профиля');
      if(view.kind==='profile'){
        if(response.kind!=='profile' || profileSourceKey(response.source)!==profileSourceKey(view.source) || (view.source.kind==='own'?!response.profile.is_self:response.profile.id!==view.source.peer))throw new Error('Источник профиля изменился');
        conversationKey({chat:response.profile.id,topic:null});view.profile=response.profile;
      }else{
        if(response.kind!=='blocked' || response.offset!==offset || response.page.next_offset!==null && (!Number.isInteger(response.page.next_offset) || response.page.next_offset<=offset))throw new Error('Некорректная страница заблокированных');
        for(const peer of response.page.peers)conversationKey({chat:peer.id,topic:null});
        const peers=offset?[...view.peers]:[];const ids=new Set(peers.map(peer=>peer.id));for(const peer of response.page.peers)if(!ids.has(peer.id)){ids.add(peer.id);peers.push(peer);}view.peers=peers;view.next=response.page.next_offset;view.loaded=true;
      }
    }catch(error){if(this.owns(view) && generation===this.generation)view.error=String(error);}
    finally{if(this.owns(view) && generation===this.generation){view.busy=false;this.changed();if(view.reloadPending && !view.writing)void this.refresh();}}
  }
  async more(){const view=this.value;if(view?.kind==='blocked' && this.owns(view) && !view.busy && !view.writing && view.next!==null)await this.read(view,view.next);}
  async retry(){const view=this.value;if(!view || view.busy)return;if(view.kind==='blocked' && view.loaded && view.next!==null)await this.more();else await this.refresh();}
  async copy(field:ProfileField){const view=this.value;if(view?.kind!=='profile' || !this.owns(view) || view.busy || view.writing || view.copying || !view.profile || !view.request)return false;
    const request=view.request,job=++this.copyJob;view.copying=true;view.actionError='';view.feedback='';this.changed();const current=()=>this.owns(view) && this.copyJob===job && view.request===request;
    try{const response=await this.send({kind:'copy_profile',account:view.account,scope:view.scope,request,field},view.connection);if(!current())return false;if(response.kind!=='done')throw new Error('Буфер обмена не подтвердил копирование');view.feedback='Скопировано';return true;}
    catch(error){if(current())view.actionError=String(error);return false;}finally{if(current())view.copying=false;this.changed();}
  }
  async setBlocked(blocked:boolean){const view=this.value;if(view?.kind!=='profile' || !view.profile || view.profile.blocked===null || view.profile.is_self)return false;return this.write(view,{kind:'set_blocked',account:view.account,peer:view.profile.id,blocked});}
  async unblock(peer:BlockedPeer){const view=this.value;if(view?.kind!=='blocked' || !view.peers.includes(peer) || !peer.available)return false;return this.write(view,{kind:'unblock_peer',account:view.account,peer:peer.id});}
  private async write(view:ProfileView,command:Command){if(!this.owns(view) || view.writing || view.busy)return false;view.writing=true;view.actionError='';view.feedback='';this.changed();
    try{const response=await this.send(command,view.connection);if(!this.owns(view))return false;if(response.kind!=='done')throw new Error('Изменение не подтверждено');view.feedback='Сохранено';if(view.kind==='profile' && command.kind==='set_blocked' && view.profile?.id===command.peer)view.profile.blocked=command.blocked;if(view.kind==='blocked')view.reloadPending=true;return true;}
    catch(error){if(this.owns(view))view.actionError=String(error);return false;}
    finally{if(this.owns(view)){view.writing=false;this.changed();if(view.reloadPending)void this.refresh();}}
  }
  blockedChanged(account:string,connection:string,revision:string){const view=this.value;if(!view || view.kind!=='blocked' || !this.owns(view) || view.account!==account || view.connection!==connection || !/^(0|[1-9][0-9]*)$/.test(revision))return;const value=BigInt(revision);if(value<=this.blockedRevision)return;this.blockedRevision=value;if(view.busy || view.writing)view.reloadPending=true;else void this.refresh();}
}
