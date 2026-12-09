import type { Message } from './generated/Message';
export interface HistoryRow { key: string; messages: Message[]; collage: boolean }
const visual = (message: Message) => !message.ephemeral && (message.photo || message.playback === 'video');
/** Telegram album IDs remain decimal strings. Only consecutive, compatible items share a row. */
export function historyRows(messages: Message[]): HistoryRow[] {
  const rows: HistoryRow[] = []; const occurrences = new Map<string, number>();
  for (const message of messages) {
    const row = rows.at(-1); const previous = row?.messages.at(-1);
    if (message.album && previous?.album === message.album && row!.messages.length < 10 && previous.sender === message.sender && previous.sender_peer === message.sender_peer && previous.outgoing === message.outgoing && previous.topic === message.topic && previous.forwarded === message.forwarded) row!.messages.push(message);
    else {
      const album = message.album;
      const part = album ? occurrences.get(album) ?? 0 : 0;
      if (album) occurrences.set(album, part + 1);
      rows.push({key:album ? `a:${album}:${part}` : `m:${message.id}`,messages:[message],collage:false});
    }
  }
  for (const row of rows) row.collage = row.messages.length > 1 && row.messages.every(visual);
  return rows;
}
export interface Tile { x: number; y: number; width: number; height: number }
const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));
/** Same metadata-only partition and rounding as src/media_collage.rs. */
export function collageLayout(ratios: number[], available: number): Tile[] {
  const width = Number.isFinite(available) ? clamp(Math.floor(available),16,4096) : 480;
  const aspects = ratios.slice(0,10).map(ratio=>Number.isFinite(ratio) ? clamp(ratio,.6,1.8) : 1);
  const gap = 2;
  if (aspects.length === 3 && aspects[0] < 1) {
    const [a,b,c] = aspects; const stack = 1 / (1/b + 1/c);
    const height = clamp(Math.round((width-gap)/(a+stack)), Math.floor(width/2),width);
    const left = clamp(Math.round(height*a),Math.floor(width/3),Math.floor(width*2/3));
    const top = clamp(Math.round((height-gap)*c/(b+c)),1,height-gap-1);
    return [{x:0,y:0,width:left,height},{x:left+gap,y:0,width:width-gap-left,height:top},{x:left+gap,y:top+gap,width:width-gap-left,height:height-top-gap}];
  }
  const rows:number[]=[]; let remaining=aspects.length;
  while (remaining>0) { const count=remaining<=3 ? remaining : [4,7,10].includes(remaining) ? 2 : 3;rows.push(count);remaining-=count; }
  const tiles:Tile[]=[];let offset=0,y=0;
  for(const count of rows) {
    const row=aspects.slice(offset,offset+count); const available=width-gap*(count-1); const sum=row.reduce((a,b)=>a+b,0);
    const height=clamp(Math.round(available/sum),Math.max(1,Math.floor(width/5)),Math.max(1,Math.floor(width*3/4)));
    let x=0,cumulative=0;
    row.forEach((ratio,index)=>{ cumulative+=ratio;const right=index+1===count ? width : Math.round(available*cumulative/sum)+gap*index;tiles.push({x,y,width:Math.max(1,right-x),height});x=right+gap; });
    offset+=count;y+=height+gap;
  }
  return tiles;
}
export function mediaAspect(message: Message): number {
  const dimensions=message.dimensions;
  return dimensions && dimensions[0]>0 && dimensions[1]>0 ? dimensions[0]/dimensions[1] : 1;
}
/** A loaded tail inside an album is not a complete visible album boundary. */
export function receiptEligible(message: Message, messages: Message[], hasNewer: boolean): boolean {
  return !message.outgoing && (!message.album || (!messages.some(m=>m.album===message.album && m.id>message.id) && !(hasNewer && messages.at(-1)?.album===message.album)));
}
