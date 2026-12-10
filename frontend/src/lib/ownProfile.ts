import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {OwnProfile} from './generated/OwnProfile';
import type {ProfileDetails} from './generated/ProfileDetails';
import type {SearchOwner} from './search';
import {conversationKey} from './conversation';
type Command=Extract<Request,{kind:'get_own_profile'|'cancel_own_profile'|'edit_own_profile'|'choose_own_photo'|'cancel_own_photo'|'save_own_photo'|'demo_choose_own_photo'}>;
type Saved=Extract<Response,{kind:'own_profile_saved'}>;
export interface OwnView extends SearchOwner {
  scope:string;request:string;profile:OwnProfile|null;details:ProfileDetails;username:string;
  baseDetails:ProfileDetails;baseUsername:string;busy:'load'|'details'|'username'|'choose'|'photo'|null;
  error:string;status:string;photoError:string;photoStatus:string;identityWarning:string;preview:string|null;restoreFocus:boolean;
}
const empty=():ProfileDetails=>({first_name:'',last_name:'',about:''});
const equal=(a:ProfileDetails,b:ProfileDetails)=>a.first_name===b.first_name && a.last_name===b.last_name && a.about===b.about;
export class OwnEditor {
  value:OwnView|null=null;
  private scope='0';private serial=0n;private generation=0;
  constructor(private send:(request:Command,connection:string)=>Promise<Response>,private owner:()=>SearchOwner|null,private changed:()=>void,private remember:(owner:SearchOwner,profile:OwnProfile,revision:string)=>void){}
  setScope(scope:string){if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область редактора');if(scope!==this.scope){this.close(false);this.scope=scope;this.serial=0n;}}
  private owns(view:OwnView){const current=this.owner();return this.value===view && view.scope===this.scope && !!current && current.account===view.account && current.connection===view.connection && current.realm===view.realm;}
  private cancel(view:OwnView){void this.send({kind:'cancel_own_profile',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}
  close(restoreFocus=true){if(this.value){this.value.restoreFocus=restoreFocus;this.cancel(this.value);}this.value=null;this.generation++;this.changed();}
  async open(){const owner=this.owner();if(!owner)return;this.close(false);this.value={...owner,scope:this.scope,request:(++this.serial).toString(),profile:null,details:empty(),username:'',baseDetails:empty(),baseUsername:'',busy:null,error:'',status:'',photoError:'',photoStatus:'',identityWarning:'',preview:null,restoreFocus:true};await this.load(this.value);}
  private validate(view:OwnView,response:Extract<Response,{kind:'own_profile'|'own_profile_saved'}>){
    if(response.account!==view.account || response.scope!==view.scope || response.request!==view.request || !/^[1-9][0-9]*$/.test(response.revision))throw new Error('Некорректный ответ редактора');
    conversationKey({chat:response.profile.id,topic:null});if(BigInt(response.profile.id)<=0 || view.profile && view.profile.id!==response.profile.id)throw new Error('Telegram вернул другой аккаунт');
  }
  private show(view:OwnView,profile:OwnProfile,keepDetails=false,keepUsername=false){view.profile=profile;if(!keepDetails){view.details={...profile.details};view.baseDetails={...profile.details};}if(!keepUsername){view.username=profile.username;view.baseUsername=profile.username;}}
  private warning(view:OwnView,saved:boolean){view.identityWarning=saved?'':'Не удалось запомнить имя аккаунта локально.';}
  private async load(view:OwnView,refresh=false){const generation=++this.generation;view.busy='load';view.error='';view.status='';view.preview=null;view.photoError='';view.photoStatus='';this.changed();
    try{const response=await this.send({kind:'get_own_profile',account:view.account,scope:view.scope,request:view.request,refresh},view.connection);if(!this.owns(view) || generation!==this.generation)return;if(response.kind!=='own_profile')throw new Error('Профиль не загружен');this.validate(view,response);this.show(view,response.profile);this.warning(view,response.identity_saved);this.remember(view,response.profile,response.revision);}
    catch(error){if(this.owns(view) && generation===this.generation)view.error=String(error);}
    finally{if(this.owns(view) && generation===this.generation){view.busy=null;this.changed();}}
  }
  async refresh(){const view=this.value;if(!view || !this.owns(view) || view.busy)return;await this.load(view,true);}
  detailsDirty(view:OwnView){return !equal(view.details,view.baseDetails);}
  usernameDirty(view:OwnView){return view.username!==view.baseUsername;}
  async save(section:'details'|'username'){
    const view=this.value;if(!view || !this.owns(view) || !view.profile || view.busy || view.preview)return false;
    const keepDetails=section!=='details' && this.detailsDirty(view),keepUsername=section!=='username' && this.usernameDirty(view);
    return this.write(view,{kind:'edit_own_profile',account:view.account,scope:view.scope,request:view.request,change:section==='details'?{kind:'details',details:{...view.details}}:{kind:'username',username:view.username},keep_details:keepDetails,keep_username:keepUsername},section,keepDetails,keepUsername);
  }
  async choosePhoto(demo=false){const view=this.value;if(!view || !this.owns(view) || !view.profile || view.busy)return false;view.preview=null;view.busy='choose';view.photoError='';view.photoStatus='';this.changed();
    try{const response=await this.send({kind:demo?'demo_choose_own_photo':'choose_own_photo',account:view.account,scope:view.scope,request:view.request},view.connection);if(!this.owns(view))return false;if(response.kind!=='own_photo' || response.account!==view.account || response.scope!==view.scope || response.request!==view.request || response.reference!==null && !/^[a-f0-9]{48}$/.test(response.reference))throw new Error('Фото не подготовлено');view.preview=response.reference;return !!view.preview;}
    catch(error){if(this.owns(view))view.photoError=String(error);return false;}finally{if(this.owns(view)){view.busy=null;this.changed();}}
  }
  cancelPhoto(){const view=this.value;if(!view?.preview || view.busy)return;const reference=view.preview;view.preview=null;void this.send({kind:'cancel_own_photo',account:view.account,scope:view.scope,request:view.request,reference},view.connection).catch(()=>{});this.changed();}
  async savePhoto(){const view=this.value;if(!view || !this.owns(view) || !view.preview || view.busy)return false;return this.write(view,{kind:'save_own_photo',account:view.account,scope:view.scope,request:view.request,reference:view.preview,keep_details:this.detailsDirty(view),keep_username:this.usernameDirty(view)},'photo',this.detailsDirty(view),this.usernameDirty(view));}
  private async write(view:OwnView,request:Command,section:'details'|'username'|'photo',keepDetails:boolean,keepUsername:boolean){view.busy=section;if(section==='photo'){view.photoError='';view.photoStatus='';}else {view.error='';view.status='';}this.changed();
    try{const response=await this.send(request,view.connection);if(response.kind!=='own_profile_saved')throw new Error('Изменение не подтверждено');this.validate(view,response);this.remember(view,response.profile,response.revision);if(!this.owns(view))return false;
      if(!response.unchanged)this.show(view,response.profile,keepDetails,keepUsername);this.warning(view,response.identity_saved);if(section==='photo'){view.preview=null;view.photoStatus=this.feedback(response,true);}else view.status=this.feedback(response,false);return true;
    }catch(error){if(this.owns(view)){if(section==='photo')view.photoError=String(error);else view.error=String(error);}return false;}
    finally{if(this.owns(view)){view.busy=null;this.changed();}}
  }
  private feedback(response:Saved,photo:boolean){if(response.unchanged)return 'Изменений нет.';if(response.status==='conflict')return photo?'Фото уже изменилось в другом клиенте. Проверьте новое фото.':'Это поле уже изменилось в другом клиенте. Проверьте новое значение.';if(response.status==='confirmed')return photo?'Telegram принял фото. Обновите профиль, чтобы сверить его.':'Telegram принял изменения. Обновите профиль, чтобы сверить описание.';return photo?'Фото обновлено.':'Сохранено.';}
}
