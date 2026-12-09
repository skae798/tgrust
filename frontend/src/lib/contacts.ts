import type {Contact} from './generated/Contact';
import type {ContactPage} from './generated/ContactPage';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {SearchOwner} from './search';
import {conversationKey} from './conversation';
export interface ContactView extends SearchOwner {
  scope:string;request:string|null;query:string;snapshot:string|null;items:Contact[];total:number;next:number|null;
  busy:boolean;loading:boolean;error:string;opening:string|null;navigated:boolean;focusComposer:boolean;activateFirst:boolean;
}
type Send=(request:Extract<Request,{kind:'contacts'|'resolve_contact'|'cancel_contacts'}>,connection:string)=>Promise<Response>;
type Navigate=(contact:Contact,current:()=>boolean,complete:()=>void)=>Promise<boolean>;
/** Native snapshots preserve a stable contact list while queries and pages change. */
export class Contacts {
  value:ContactView|null=null;
  private generation=0;
  private scope='0';
  private serial=0n;
  private opening=0;
  private firstFocus:()=>boolean=()=>true;
  private visiblePage=0;
  private failed?:{view:ContactView;snapshot:string|null;offset:number;refresh:boolean;replace:boolean};
  constructor(private send:Send,private owner:()=>SearchOwner|null,private navigate:Navigate,private changed:()=>void){}
  setScope(scope:string){if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область контактов');if(this.scope!==scope){this.close();this.scope=scope;this.serial=0n;}}
  private cancel(view:ContactView){if(view.request)void this.send({kind:'cancel_contacts',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}
  private owns(view:ContactView){const owner=this.owner();return this.value===view && view.scope===this.scope && !!owner && view.account===owner.account && view.connection===owner.connection && view.realm===owner.realm;}
  async open(){const owner=this.owner();if(!owner)return;this.close();this.value={...owner,scope:this.scope,request:null,query:'',snapshot:null,items:[],total:0,next:null,busy:false,loading:false,error:'',opening:null,navigated:false,focusComposer:false,activateFirst:false};this.changed();await this.refresh(false);}
  close(){if(this.value)this.cancel(this.value);this.generation++;this.opening++;this.value=null;this.changed();}
  async refresh(force=true){
    const view=this.value;if(!view || !this.owns(view) || view.loading)return;
    this.cancel(view);view.request=(++this.serial).toString();view.activateFirst=false;this.visiblePage=0;view.snapshot=null;view.loading=true;view.items=[];view.next=null;view.total=0;view.opening=null;this.opening++;
    await this.fetch(view,null,0,force);
  }
  change(query:string){const view=this.value;if(!view || !this.owns(view) || view.query===query)return;view.query=query;view.activateFirst=false;this.visiblePage=0;view.opening=null;this.opening++;view.error='';
    if(view.snapshot){view.items=[];view.total=0;view.next=null;void this.fetch(view,view.snapshot,0,false);}else this.changed();
  }
  private accept(view:ContactView,page:ContactPage,offset:number,replace:boolean){
    if(page.offset!==offset || page.contacts.length>50 || page.next!==null && page.next!==offset+page.contacts.length || page.total<offset+page.contacts.length)throw new Error('Некорректная страница контактов');
    for(const contact of page.contacts){conversationKey({chat:contact.chat.id,topic:null});if(contact.chat.forum)throw new Error('Некорректный контакт');}
    const ids=new Set(page.contacts.map(contact=>contact.chat.id));
    if(ids.size!==page.contacts.length)throw new Error('Повторяющиеся контакты');
    if(replace)view.items=[...view.items.slice(0,offset),...page.contacts,...view.items.slice(offset+page.contacts.length)];
    else if(offset===0)view.items=[...page.contacts];
    else if(offset<view.items.length)view.items=[...view.items.slice(0,offset),...page.contacts,...view.items.slice(offset+page.contacts.length)];
    else if(offset===view.items.length)view.items=[...view.items,...page.contacts];
    else throw new Error('Пропущена страница контактов');
    view.snapshot=page.snapshot;view.total=page.total;view.next=view.items.length<page.total?view.items.length:null;

  }
  private async fetch(view:ContactView,snapshot:string|null,offset:number,refresh:boolean,replace=false){
    const query=view.query,request=view.request! ,generation=++this.generation;this.failed=undefined;view.busy=true;view.error='';this.changed();
    let refilter=false;
    try{
      const response=await this.send({kind:'contacts',account:view.account,scope:view.scope,request,refresh,query,snapshot,offset},view.connection);
      if(!this.owns(view) || generation!==this.generation)return;
      if(response.kind!=='contacts' || response.account!==view.account || response.scope!==view.scope || response.request!==request || response.page.query!==query || snapshot!==null && response.page.snapshot!==snapshot || !/^[1-9][0-9]*$/.test(response.page.snapshot))throw new Error('Некорректный ответ контактов');
      if(view.query!==query){view.snapshot=response.page.snapshot;refilter=true;}else this.accept(view,response.page,offset,replace);
    }catch(error){if(this.owns(view) && generation===this.generation){view.error=String(error);view.activateFirst=false;this.failed={view,snapshot,offset,refresh,replace};}}
    finally{if(this.owns(view) && generation===this.generation){view.busy=false;view.loading=false;this.changed();if(refilter)void this.fetch(view,view.snapshot,0,false);else if(view.activateFirst){view.activateFirst=false;void this.first(this.firstFocus);}}}
  }
  async first(mayFocus:()=>boolean=()=>true){
    const view=this.value;if(!view || !this.owns(view))return false;
    if(view.busy || view.loading){view.activateFirst=true;this.firstFocus=mayFocus;return false;}
    const first=view.items.find(contact=>contact.available);return first?this.choose(first,mayFocus):false;
  }
  async visible(offset:number){
    const view=this.value;if(!view || !this.owns(view) || view.busy || view.opening || !view.snapshot || offset>=view.items.length || offset===this.visiblePage)return;
    this.visiblePage=offset;await this.fetch(view,view.snapshot,offset,false,true);
  }
  async more(){const view=this.value;if(view && this.owns(view) && !view.busy && !view.opening && view.snapshot && view.next!==null)await this.fetch(view,view.snapshot,view.next,false);}
  async retry(){const view=this.value;if(!view || view.busy)return;const failed=this.failed;if(failed?.view===view && failed.snapshot){await this.fetch(view,failed.snapshot,failed.offset,failed.refresh,failed.replace);return;}if(!view.snapshot)await this.refresh(true);else await this.fetch(view,view.snapshot,view.next ?? 0,false);}
  async choose(contact:Contact,mayFocus:()=>boolean=()=>true):Promise<boolean>{
    const view=this.value;if(!view || !this.owns(view) || !view.snapshot || !view.request || !contact.available || !view.items.includes(contact) || view.opening===contact.chat.id)return false;
    const token=++this.opening,snapshot=view.snapshot,request=view.request;view.opening=contact.chat.id;view.error='';this.changed();
    const current=()=>this.owns(view) && token===this.opening && view.snapshot===snapshot;
    try{
      const response=await this.send({kind:'resolve_contact',account:view.account,scope:view.scope,request,snapshot,peer:contact.chat.id},view.connection);
      if(!current())return false;
      if(response.kind!=='contact_target' || response.account!==view.account || response.scope!==view.scope || response.request!==request || response.snapshot!==snapshot || response.contact.chat.id!==contact.chat.id || !response.contact.available)throw new Error('Контакт больше недоступен');
      return await this.navigate(response.contact,current,()=>{if(current()){view.navigated=true;view.focusComposer=mayFocus();this.close();}});
    }catch(error){if(current())view.error=String(error);return false;}
    finally{if(current())view.opening=null;this.changed();}
  }
}
