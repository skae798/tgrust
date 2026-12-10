import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {PrivacyKey} from './generated/PrivacyKey';
import type {PrivacyAudience} from './generated/PrivacyAudience';
import type {PrivacySetting} from './generated/PrivacySetting';
import type {PrivacyStatus} from './generated/PrivacyStatus';
import type {SearchOwner} from './search';
export const privacyKeys:PrivacyKey[]=['phone_number','added_by_phone','last_seen','profile_photo'];
export const privacyInfo:Record<PrivacyKey,{title:string;question:string;choices:PrivacyAudience[]}>= {
  phone_number:{title:'Номер телефона',question:'Кто видит мой номер',choices:['everyone','contacts','nobody']},
  added_by_phone:{title:'Поиск по номеру',question:'Кто может найти меня по номеру',choices:['everyone','contacts']},
  last_seen:{title:'Время последней активности',question:'Кто видит точное время',choices:['everyone','contacts','nobody']},
  profile_photo:{title:'Фото профиля',question:'Кто видит мои фотографии',choices:['everyone','contacts','nobody']},
};
export const audienceLabel:Record<PrivacyAudience,string>={everyone:'Все',contacts:'Мои контакты',nobody:'Никто'};
export interface PrivacyRow {current:PrivacySetting|null;selected:PrivacyAudience|null;busy:'load'|'save'|null;error:string;status:string;generation:number}
export function canSavePrivacy(key:PrivacyKey,row:PrivacyRow){return !row.busy && !!row.current?.editable && row.selected!==null && row.selected!==row.current.audience && privacyInfo[key].choices.includes(row.selected);}
export interface PrivacyView extends SearchOwner {scope:string;request:string;rows:Record<PrivacyKey,PrivacyRow>;restoreFocus:boolean}
type Command=Extract<Request,{kind:'get_privacy'|'set_privacy'|'cancel_privacy'}>;
export class Privacy {
  value:PrivacyView|null=null;private scope='0';private serial=0n;
  constructor(private send:(request:Command,connection:string)=>Promise<Response>,private owner:()=>SearchOwner|null,private changed:()=>void){}
  setScope(scope:string){if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область конфиденциальности');if(scope!==this.scope){this.close(false);this.scope=scope;this.serial=0n;}}
  private owns(view:PrivacyView){const current=this.owner();return this.value===view && view.scope===this.scope && !!current && view.account===current.account && view.connection===current.connection && view.realm===current.realm;}
  close(restoreFocus=true){const view=this.value;if(view){view.restoreFocus=restoreFocus;void this.send({kind:'cancel_privacy',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}this.value=null;this.changed();}
  async open(){const owner=this.owner();if(!owner)return;this.close(false);const rows=Object.fromEntries(privacyKeys.map(key=>[key,{current:null,selected:null,busy:null,error:'',status:'',generation:0}])) as Record<PrivacyKey,PrivacyRow>;const view:PrivacyView={...owner,scope:this.scope,request:(++this.serial).toString(),rows,restoreFocus:true};this.value=view;this.changed();await this.refresh();}
  private validate(view:PrivacyView,key:PrivacyKey,response:Extract<Response,{kind:'privacy'|'privacy_saved'}>){
    if(response.account!==view.account || response.scope!==view.scope || response.request!==view.request || response.key!==key)throw new Error('Некорректный ответ конфиденциальности');
    const value=response.setting;if(!Number.isInteger(value.exception_rules) || value.exception_rules<0 || value.exception_rules>4294967295 || value.audience!==null && !privacyInfo[key].choices.includes(value.audience) || value.editable && value.audience===null)throw new Error('Некорректные правила конфиденциальности');
  }
  async refresh(){const view=this.value;if(!view || !this.owns(view))return;await Promise.all(privacyKeys.filter(key=>!view.rows[key].busy).map(key=>this.load(view,key)));}
  async retry(key:PrivacyKey){const view=this.value;if(view && this.owns(view) && !view.rows[key].busy)await this.load(view,key);}
  private async load(view:PrivacyView,key:PrivacyKey){const row=view.rows[key],generation=++row.generation;row.busy='load';row.error='';row.status='';this.changed();
    try{const response=await this.send({kind:'get_privacy',account:view.account,scope:view.scope,request:view.request,key,refresh:row.current!==null},view.connection);if(!this.owns(view) || generation!==row.generation)return;if(response.kind!=='privacy')throw new Error('Настройка не загружена');this.validate(view,key,response);row.current=response.setting;row.selected=response.setting.audience;}
    catch(error){if(this.owns(view) && generation===row.generation)row.error=`Не удалось загрузить. ${String(error)}`;}
    finally{if(this.owns(view) && generation===row.generation){row.busy=null;this.changed();}}
  }
  select(key:PrivacyKey,audience:PrivacyAudience){const view=this.value;if(!view || !this.owns(view))return;const row=view.rows[key];if(row.busy || !row.current?.editable || !privacyInfo[key].choices.includes(audience))return;row.selected=audience;this.changed();}
  canSave(key:PrivacyKey){const view=this.value;if(!view || !this.owns(view))return false;return canSavePrivacy(key,view.rows[key]);}
  async save(key:PrivacyKey){const view=this.value;if(!view || !this.canSave(key))return false;const row=view.rows[key],generation=++row.generation,audience=row.selected!;row.busy='save';row.error='';row.status='';this.changed();
    try{const response=await this.send({kind:'set_privacy',account:view.account,scope:view.scope,request:view.request,key,audience},view.connection);if(!this.owns(view) || generation!==row.generation)return false;if(response.kind!=='privacy_saved')throw new Error('Изменение не подтверждено');this.validate(view,key,response);row.current=response.setting;row.selected=response.setting.audience;row.status=this.feedback(response.status);return true;}
    catch(error){if(this.owns(view) && generation===row.generation)row.error=`Не удалось подтвердить сохранение. ${String(error)}`;return false;}
    finally{if(this.owns(view) && generation===row.generation){row.busy=null;this.changed();}}
  }
  private feedback(status:PrivacyStatus){switch(status){case 'conflict':return 'Настройка изменилась в другом клиенте. Проверьте новое значение.';case 'different_audience':return 'Telegram вернул другой набор правил.';case 'exceptions_changed':return 'Telegram сохранил аудиторию и изменил правила исключений.';case 'saved':return 'Сохранено';}}
}
