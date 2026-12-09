import type {Chat} from './generated/Chat';
import type {ChatFolder} from './generated/ChatFolder';
import type {DialogChange} from './generated/DialogChange';

export interface DialogState {
  folders:ChatFolder[]; selected:number|null; archive:boolean;
  revision:bigint; generation:number; loading:boolean; error:string; folderError:string;
  pending:Map<string,{token:symbol;change:DialogChange}>; errors:Map<string,string>;
}
export function dialogState():DialogState {
  return {folders:[],selected:null,archive:false,revision:0n,generation:0,loading:false,error:'',folderError:'',pending:new Map(),errors:new Map()};
}
/** Shared-core folder precedence: exclusions, explicit peers, then category rules. */
export function folderContains(folder:ChatFolder,chat:Chat):boolean {
  if(folder.excluded.includes(chat.id))return false;
  if(folder.pinned.includes(chat.id) || folder.included.includes(chat.id))return true;
  return folder.kinds.includes(chat.chat_kind) && (!folder.exclude_muted || !chat.muted) && (!folder.exclude_read || chat.unread>0 || chat.unread_mark) && (!folder.exclude_archived || !chat.archived);
}
export function visibleDialogs(chats:Chat[],folder:ChatFolder|undefined,archive:boolean,query=''):Chat[] {
  const text=query.trim().toLocaleLowerCase();
  const selected=archive ? undefined : folder;
  const rank=(chat:Chat)=>selected ? (selected.pinned.includes(chat.id) ? selected.pinned.indexOf(chat.id) : Number.MAX_SAFE_INTEGER) : chat.pinned ? 0 : 1;
  const pinned=(chat:Chat)=>selected ? selected.pinned.includes(chat.id) : chat.pinned;
  return chats.filter(chat=>(selected ? folderContains(selected,chat) : chat.archived===archive) && chat.title.toLocaleLowerCase().includes(text)).sort((a,b)=>rank(a)-rank(b) || (pinned(a)&&pinned(b) ? 0 : b.last_activity-a.last_activity));
}

export function sameDialogChange(a:DialogChange,b:DialogChange):boolean {
  if(a.kind==='pinned' && b.kind==='pinned')return a.pinned===b.pinned && a.folder===b.folder;
  if(a.kind==='muted' && b.kind==='muted')return a.muted===b.muted;
  return a.kind==='archived' && b.kind==='archived' && a.archived===b.archived;
}
