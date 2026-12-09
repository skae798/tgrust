import { expect, it } from 'vitest';
import { collageLayout, historyRows, receiptEligible, mediaAspect } from './albums';
import type { Message } from './generated/Message';
const item=(id:number, album:string|null='9000000000000000001'):Message=>({id,album,sender:'Synthetic',outgoing:false,photo:true,playback:null,ephemeral:false,topic:null,forwarded:false,dimensions:[600,1000]} as Message);
it('groups consecutive album strings without losing order, members or identity across partial pages',()=>{
  const partial=historyRows([item(3)]),complete=historyRows([item(1),item(2),item(3)]);
  expect(partial[0].key).toBe(complete[0].key);expect(complete[0].collage).toBe(true);expect(complete[0].messages.map(m=>m.id)).toEqual([1,2,3]);
  const rows=historyRows([item(1),item(2),item(3,null),item(4),item(5)]);expect(rows).toHaveLength(3);expect(rows[0].key).not.toBe(rows[2].key);
  expect(historyRows([item(1,'9000000000000000001'),item(2,'9000000000000000002')])).toHaveLength(2);
});
it('keeps mixed photo/video collages and falls back safely for documents, timers and incompatible authors',()=>{
  expect(historyRows([item(1),{...item(2),photo:false,playback:'video'}])[0].collage).toBe(true);
  for(const patch of [{photo:false,playback:null},{ephemeral:true},{playback:'voice',photo:false}] as Partial<Message>[])expect(historyRows([item(1),{...item(2),...patch}])[0].collage).toBe(false);
  for(const patch of [{outgoing:true},{sender:'Other'},{topic:1},{forwarded:true}])expect(historyRows([item(1),{...item(2),...patch}])).toHaveLength(2);
  const all=Array.from({length:100},(_,i)=>item(i));const rows=historyRows(all);expect(rows).toHaveLength(10);expect(rows.flatMap(r=>r.messages)).toEqual(all);
});
it('matches the existing portrait-three partition and covers every cell without overlaps',()=>{
  expect(collageLayout([.6,1,1],480)).toEqual([{x:0,y:0,width:261,height:435},{x:263,y:0,width:217,height:217},{x:263,y:219,width:217,height:216}]);
  for(let count=2;count<=10;count++)for(const width of [160,240,280,480]){
    const tiles=collageLayout(Array.from({length:count},(_,i)=>i%3===0 ? .6 : 16/9),width);expect(tiles).toHaveLength(count);
    tiles.forEach((a,i)=>{expect(a.width).toBeGreaterThan(0);expect(a.height).toBeGreaterThan(0);expect(a.x).toBeGreaterThanOrEqual(0);expect(a.x+a.width).toBeLessThanOrEqual(width);
      for(const b of tiles.slice(i+1))expect(a.x+a.width<=b.x || b.x+b.width<=a.x || a.y+a.height<=b.y || b.y+b.height<=a.y).toBe(true);
    });
  }
});
it('bounds malformed dimensions and never constructs infinite geometry',()=>{
  expect(mediaAspect({...item(1),dimensions:null})).toBe(1);expect(mediaAspect({...item(1),dimensions:[0,-2]})).toBe(1);
  for(const width of [0,-100,NaN,Infinity,1e20])for(const tile of collageLayout([NaN,Infinity,-100],width))for(const value of Object.values(tile))expect(Number.isFinite(value)).toBe(true);
  expect(collageLayout([],480)).toEqual([]);
});
it('does not read an incomplete tail album, an outgoing member or an earlier loaded member',()=>{
  const messages=[item(1),item(2)];expect(receiptEligible(messages[0],messages,false)).toBe(false);expect(receiptEligible(messages[1],messages,false)).toBe(true);expect(receiptEligible(messages[1],messages,true)).toBe(false);
  expect(receiptEligible({...item(2),outgoing:true},messages,false)).toBe(false);
  expect(receiptEligible(item(3,null),[...messages,item(3,null)],true)).toBe(true);
  expect(receiptEligible(messages[1],[...messages,item(3,null)],true)).toBe(true);
});

it('keeps original authors separate when display names collide',()=>{expect(historyRows([{...item(1),sender_peer:'10'},{...item(2),sender_peer:'11'}])).toHaveLength(2);expect(historyRows([{...item(1),sender_peer:'10'},{...item(2),sender_peer:'10'}])).toHaveLength(1);});
