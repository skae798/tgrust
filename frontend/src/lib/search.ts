import {conversationKey} from './conversation';
import type {SearchHit} from './generated/SearchHit';
import type {SearchBatch} from './generated/SearchBatch';
import type {Request} from './generated/Request';
import type {Response} from './generated/Response';

export interface SearchOwner {account:string;connection:string;realm:number}
export interface SearchView extends SearchOwner {
  scope:string;
  query:string;dialog:string|null;request:string|null;submitted:string;
  hits:SearchHit[];page:number;hasMore:boolean;busy:boolean;error:string;
  opening:{key:string;token:symbol}|null;navigated:boolean;
}
type SearchRequest=Extract<Request,{kind:'search_messages'|'search_page'|'resolve_search'|'cancel_search'}>;
type Navigate=(hit:SearchHit,current:()=>boolean,complete:()=>void,mayFocus:()=>boolean)=>Promise<boolean>;
export const searchKey=(hit:SearchHit)=>JSON.stringify([hit.chat.id,hit.message]);

function validHit(hit:SearchHit,dialog:string|null):boolean {
  try {
    conversationKey(hit.target);
    return hit.chat.id===hit.target.chat && (dialog===null || hit.chat.id===dialog)
      && hit.chat.forum===(hit.target.topic!==null) && Number.isInteger(hit.message) && hit.message>0 && hit.message<=2147483647
      && [...hit.summary].length<=1024 && [...hit.sender].length<=256;
  }catch{return false;}
}

/** Own one search at a time; query edits cancel native work before replacing the view. */
export class MessageSearch {
  value:SearchView|null=null;
  private serial=0n;
  private scope='0';
  constructor(private send:(request:SearchRequest,connection:string)=>Promise<Response>,private owner:()=>SearchOwner|null,private navigate:Navigate,private changed:()=>void){}
  setScope(scope:string){
    if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область поиска');
    if(this.scope!==scope){this.close();this.scope=scope;this.serial=0n;}
  }
  private owns(view:SearchView):boolean {
    const owner=this.owner();
    return this.value===view && view.scope===this.scope && !!owner && owner.account===view.account && owner.connection===view.connection && owner.realm===view.realm;
  }
  private cancel(view:SearchView){if(view.request)void this.send({kind:'cancel_search',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}
  open(dialog:string|null=null):boolean {
    const owner=this.owner();if(!owner)return false;
    this.close();
    this.value={...owner,scope:this.scope,dialog,query:'',submitted:'',request:null,hits:[],page:-1,hasMore:false,busy:false,error:'',opening:null,navigated:false};
    this.changed();return true;
  }
  close(restoreFocus=true){const view=this.value;if(!view)return;view.navigated=!restoreFocus;this.value=null;this.cancel(view);this.changed();}
  change(query:string,dialog=this.value?.dialog ?? null){
    const view=this.value;if(!view || !this.owns(view) || (view.query===query && view.dialog===dialog))return;
    this.cancel(view);this.value={...view,query,dialog,request:null,submitted:'',hits:[],page:-1,hasMore:false,busy:false,error:'',opening:null};this.changed();
  }
  async submit():Promise<boolean>{
    const view=this.value;if(!view || !this.owns(view))return false;
    const query=view.query.trim();
    if(!query || new TextEncoder().encode(query).length>4096){view.error='Введите запрос длиной до 4096 байт';this.changed();return false;}
    this.cancel(view);
    const request=(++this.serial).toString();
    this.value={...view,request,submitted:query,hits:[],page:-1,hasMore:true,busy:false,error:'',opening:null};
    return this.more();
  }
  async more():Promise<boolean>{
    const view=this.value;if(!view || !this.owns(view) || !view.request || view.busy || view.opening || !view.hasMore)return false;
    const page=view.page+1;view.busy=true;view.error='';this.changed();
    try {
      const request:SearchRequest=page===0?{kind:'search_messages',account:view.account,scope:view.scope,request:view.request,query:view.submitted,dialog:view.dialog}:{kind:'search_page',account:view.account,scope:view.scope,request:view.request,page};
      const response=await this.send(request,view.connection);if(!this.owns(view))return false;
      if(response.kind!=='messages_found' || response.account!==view.account || response.scope!==view.scope || response.request!==view.request || response.query!==view.submitted || response.dialog!==view.dialog)throw new Error('Некорректная страница поиска');
      this.accept(view,response.batch,page);return true;
    }catch(error){if(this.owns(view))view.error=String(error);return false;}
    finally{if(this.owns(view))view.busy=false;this.changed();}
  }
  private accept(view:SearchView,batch:SearchBatch,page:number){
    if(batch.page!==page || batch.hits.length>50 || !batch.hits.every(hit=>validHit(hit,view.dialog)))throw new Error('Некорректные результаты поиска');
    const seen=new Set(view.hits.map(searchKey));
    const added=batch.hits.filter(hit=>{const key=searchKey(hit);if(seen.has(key))return false;seen.add(key);return true;});
    view.hits=[...view.hits,...added];view.page=page;view.hasMore=batch.has_more;
  }
  async choose(hit:SearchHit,mayFocus:()=>boolean=()=>true):Promise<boolean>{
    const view=this.value;if(!view || !view.request || !this.owns(view) || !view.hits.includes(hit))return false;
    const key=searchKey(hit);if(view.opening?.key===key)return false;
    const job={key,token:Symbol()};view.opening=job;view.error='';this.changed();
    const current=()=>this.owns(view) && view.opening===job;
    try {
      const response=await this.send({kind:'resolve_search',account:view.account,scope:view.scope,request:view.request,dialog:hit.chat.id,message:hit.message},view.connection);
      if(!current())return false;
      if(response.kind!=='search_target' || response.account!==view.account || response.scope!==view.scope || response.request!==view.request || response.hit.chat.id!==hit.chat.id || response.hit.message!==hit.message || !validHit(response.hit,view.dialog))throw new Error('Результат поиска больше недоступен');
      const complete=()=>{if(current())this.close(false);};
      return await this.navigate(response.hit,current,complete,mayFocus);
    }catch(error){if(current())view.error=String(error);return false;}
    finally{if(current())view.opening=null;this.changed();}
  }
}
