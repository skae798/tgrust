import type {Request} from './generated/Request';
import type {Response} from './generated/Response';
import type {DeviceSession} from './generated/DeviceSession';
import type {DeviceSessions} from './generated/DeviceSessions';
import type {DeviceChange} from './generated/DeviceChange';
import type {SearchOwner} from './search';

export const deviceTtlDays=[7,30,90,180,365];
export const joined=(values:string[])=>values.map(value=>value.trim()).filter(Boolean).join(' · ');
export const deviceName=(value:DeviceSession)=>value.device.trim() || 'Неизвестное устройство';
export function deviceTtlLabel(days:number){return days===7?'1 неделя':days===30?'1 месяц':days===90?'3 месяца':days===180?'6 месяцев':days===365?'1 год':`${days} дней`;}
function signed(value:string){return /^(0|-?[1-9][0-9]{0,18})$/.test(value) && BigInt(value)>=-9223372036854775808n && BigInt(value)<=9223372036854775807n;}
export function deviceTimestamp(value:string){if(!signed(value))return 'Неизвестно';const seconds=BigInt(value);if(seconds<=0n || seconds>8640000000000n)return 'Неизвестно';return new Intl.DateTimeFormat(undefined,{dateStyle:'short',timeStyle:'short'}).format(new Date(Number(seconds)*1000));}
export interface DeviceConfirmation {change:Extract<DeviceChange,{kind:'terminate'|'terminate_others'}>;title:string;body:string;action:string}
export interface DevicesView extends SearchOwner {
  scope:string;request:string;snapshot:DeviceSessions|null;selectedTtl:number|null;
  busy:'load'|'change'|null;confirmation:DeviceConfirmation|null;error:string;status:string;
  restoreFocus:boolean;focus:'scroll'|'refresh'|'retry'|'confirmation'|'opener';focusVersion:number;
}
export function canSaveDeviceTtl(view:DevicesView){return !view.busy && !view.confirmation && !!view.snapshot && view.selectedTtl!==null && deviceTtlDays.includes(view.selectedTtl) && view.selectedTtl!==view.snapshot.inactive_ttl_days;}
type Command=Extract<Request,{kind:'get_devices'|'change_devices'|'cancel_devices'}>;
export class Devices {
  value:DevicesView|null=null;private scope='0';private serial=0n;
  constructor(private send:(request:Command,connection:string)=>Promise<Response>,private owner:()=>SearchOwner|null,private changed:()=>void){}
  setScope(scope:string){if(!/^(0|[1-9][0-9]{0,19})$/.test(scope) || BigInt(scope)>18446744073709551615n)throw new Error('Некорректная область устройств');if(scope!==this.scope){this.close(false);this.scope=scope;this.serial=0n;}}
  private owns(view:DevicesView){const owner=this.owner();return this.value===view && view.scope===this.scope && !!owner && owner.account===view.account && owner.connection===view.connection && owner.realm===view.realm;}
  close(restoreFocus=true){const view=this.value;if(view){view.restoreFocus=restoreFocus;void this.send({kind:'cancel_devices',account:view.account,scope:view.scope,request:view.request},view.connection).catch(()=>{});}this.value=null;this.changed();}
  private focus(view:DevicesView,target:DevicesView['focus']){view.focus=target;view.focusVersion++;}
  async open(){const owner=this.owner();if(!owner)return;this.close(false);this.value={...owner,scope:this.scope,request:(++this.serial).toString(),snapshot:null,selectedTtl:null,busy:null,confirmation:null,error:'',status:'',restoreFocus:true,focus:'scroll',focusVersion:0};this.changed();await this.refresh();}
  private validate(view:DevicesView,response:Extract<Response,{kind:'devices'|'devices_changed'}>){
    if(response.account!==view.account || response.scope!==view.scope || response.request!==view.request)throw new Error('Некорректный ответ устройств');
    const snapshot=response.sessions,ids=new Set<string>();
    if(!Number.isInteger(snapshot.inactive_ttl_days) || snapshot.inactive_ttl_days<-2147483648 || snapshot.inactive_ttl_days>2147483647)throw new Error('Некорректный срок неактивности');
    for(const session of snapshot.sessions){if(!signed(session.id) || ids.has(session.id) || !signed(session.created) || !signed(session.active) || session.can_terminate!==(!session.current && session.id!=='0'))throw new Error('Некорректный сеанс устройства');ids.add(session.id);}
  }
  private apply(view:DevicesView,response:Extract<Response,{kind:'devices'|'devices_changed'}>){this.validate(view,response);view.snapshot=response.sessions;view.selectedTtl=response.sessions.inactive_ttl_days;}
  async refresh(){const view=this.value;if(!view || !this.owns(view) || view.busy || view.confirmation)return;view.busy='load';view.error='';view.status='Загрузка устройств…';this.focus(view,'scroll');this.changed();
    try{const response=await this.send({kind:'get_devices',account:view.account,scope:view.scope,request:view.request,refresh:view.snapshot!==null},view.connection);if(!this.owns(view))return;if(response.kind!=='devices')throw new Error('Устройства не загружены');this.apply(view,response);view.status='Выберите устройство, чтобы посмотреть сведения о сеансе.';}
    catch(error){if(this.owns(view)){view.error=`Не удалось обновить устройства. ${String(error)}`;view.status='';}}
    finally{if(this.owns(view)){view.busy=null;this.focus(view,view.error?'retry':'refresh');this.changed();}}
  }
  selectTtl(days:number){const view=this.value;if(!view || !this.owns(view) || view.busy || view.confirmation || !view.snapshot || (!deviceTtlDays.includes(days) && days!==view.snapshot.inactive_ttl_days))return;view.selectedTtl=days;this.changed();}
  async saveTtl(){const view=this.value;if(!view || !this.owns(view) || !canSaveDeviceTtl(view))return false;return this.mutate(view,{kind:'set_ttl',days:view.selectedTtl!});}
  askTerminate(id:string){const view=this.value;if(!view || !this.owns(view) || view.busy || view.confirmation)return;const target=view.snapshot?.sessions.find(session=>session.id===id && session.can_terminate);if(!target)return;
    view.confirmation={change:{kind:'terminate',session:id},title:'Завершить сеанс?',body:`${deviceName(target)}\n${joined([target.application,target.app_version])}\n${joined([target.ip,target.country,target.region])}\n\nНа этом устройстве потребуется снова войти в Telegram.`,action:'Завершить сеанс'};this.focus(view,'confirmation');this.changed();
  }
  askTerminateOthers(){const view=this.value;if(!view || !this.owns(view) || view.busy || view.confirmation || !view.snapshot?.sessions.some(session=>!session.current))return;
    view.confirmation={change:{kind:'terminate_others'},title:'Завершить все остальные сеансы?',body:'Другие устройства потеряют доступ к Telegram и потребуют повторного входа. Команда затронет все остальные сеансы, включая появившиеся после обновления списка. Текущий сеанс останется открыт.',action:'Завершить все остальные'};this.focus(view,'confirmation');this.changed();
  }
  cancelConfirmation(){const view=this.value;if(!view || !this.owns(view) || !view.confirmation || view.busy)return;view.confirmation=null;this.focus(view,'opener');this.changed();}
  async confirm(){const view=this.value;if(!view || !this.owns(view) || view.busy || !view.confirmation)return false;const change=view.confirmation.change;view.confirmation=null;return this.mutate(view,change);}
  private async mutate(view:DevicesView,change:DeviceChange){
    view.busy='change';view.error='';view.status=change.kind==='set_ttl'?'Сохранение срока…':change.kind==='terminate'?'Завершение сеанса…':'Завершение сеансов…';this.focus(view,'scroll');this.changed();
    try{const response=await this.send({kind:'change_devices',account:view.account,scope:view.scope,request:view.request,change},view.connection);if(!this.owns(view))return false;if(response.kind!=='devices_changed')throw new Error('Изменение не подтверждено');this.apply(view,response);view.status=change.kind==='set_ttl'?'Срок сохранён.':change.kind==='terminate'?'Сеанс завершён.':'Другие сеансы завершены.';if(response.refresh_error)view.error=`Не удалось обновить устройства. ${response.refresh_error}`;return true;}
    catch(error){if(this.owns(view)){view.status='';view.error=`${change.kind==='set_ttl'?'Не удалось подтвердить сохранение срока.':change.kind==='terminate'?'Не удалось подтвердить завершение сеанса.':'Не удалось подтвердить завершение сеансов.'} Обновите список. ${String(error)}`;}return false;}
    finally{if(this.owns(view)){view.busy=null;this.focus(view,view.error?'retry':'refresh');this.changed();}}
  }
}
