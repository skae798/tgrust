import { expect, it } from 'vitest';
import { Images, type ImageContext } from './images';
import type { Response } from './generated/Response';
function scene() {
  let context: ImageContext|null={connection:'1',realm:0};
  const calls: {account:string;connection:string;reference:string;resolve:(r:Response)=>void;reject:(e:Error)=>void}[]=[];
  const images=new Images((account,connection,reference)=>new Promise<Response>((resolve,reject)=>calls.push({account,connection,reference,resolve,reject})),()=>context);
  return {images,calls,set:(value:ImageContext|null)=>context=value};
}
const ref=(n:number)=>n.toString(16).padStart(48,'0');
const ready=(reference:string,account='fictional'):Response=>({kind:'image_loaded',account,reference});
async function drain(){for(let i=0;i<12;i++) await Promise.resolve();}
it('coalesces visible consumers and uses the captured account/connection', async()=>{
  const {images,calls}=scene(); const a:(string|null)[]=[],b:(string|null)[]=[];
  images.watch('fictional',ref(1),v=>a.push(v)); images.watch('fictional',ref(1),v=>b.push(v));
  expect(calls).toHaveLength(1); expect(calls[0].connection).toBe('1'); calls[0].resolve(ready(ref(1))); await drain();
  expect(a).toEqual([null,ref(1)]);expect(b).toEqual([null,ref(1)]);
  const cached:(string|null)[]=[];images.watch('fictional',ref(1),v=>cached.push(v));expect(cached).toEqual([null,ref(1)]);expect(calls).toHaveLength(1);
});
it('limits concurrent work and drops offscreen queued consumers',async()=>{
  const {images,calls}=scene(); const releases=Array.from({length:10},(_,i)=>images.watch('fictional',ref(i),()=>{}));
  expect(calls).toHaveLength(3);releases[3]();calls[0].resolve(ready(ref(0)));await drain();
  expect(calls).toHaveLength(4);expect(calls[3].reference).toBe(ref(4));images.dispose();
  calls[1].resolve(ready(ref(1)));calls[2].reject(new Error('Fictional failure'));calls[3].resolve(ready(ref(4)));await drain();expect(calls).toHaveLength(4);
});
it('discards retired connections, replaced accounts and late completion after dispose', async()=>{
  const {images,calls,set}=scene(); const seen:(string|null)[]=[]; images.watch('fictional',ref(1),v=>seen.push(v));
  set({connection:'2',realm:0});images.invalidate('fictional');calls[0].resolve(ready(ref(1)));await drain();expect(seen).toEqual([null,null]);
  images.watch('fictional',ref(1),v=>seen.push(v));expect(calls[1].connection).toBe('2');set({connection:'2',realm:1});calls[1].resolve(ready(ref(1)));await drain();expect(seen.every(v=>v===null)).toBe(true);
  images.watch('fictional',ref(1),v=>seen.push(v));images.dispose();calls[2].resolve(ready(ref(1)));await drain();expect(seen.every(v=>v===null)).toBe(true);
});
it('rejects malformed references and mismatched responses without retry loops',async()=>{
  const {images,calls}=scene(); for(const value of ['../../etc/passwd',ref(1)+'?file=x','A'.repeat(48),'a'.repeat(49)]) images.watch('fictional',value,()=>{});expect(calls).toHaveLength(0);
  const seen:(string|null)[]=[];images.watch('fictional',ref(1),v=>seen.push(v));calls[0].resolve(ready(ref(2)));await drain();expect(seen).toEqual([null,null]);expect(calls).toHaveLength(1);
});
it('bounds cached resources and reloads a reference evicted from the cache',async()=>{
  const {images,calls}=scene(); for(let i=0;i<140;i++){const release=images.watch('fictional',ref(i),()=>{});calls.at(-1)!.resolve(ready(ref(i)));await drain();release();}
  images.watch('fictional',ref(0),()=>{});expect(calls).toHaveLength(141);
});
it('reloads evicted binary bytes once requested without duplicating simultaneous consumers',async()=>{
  const {images,calls}=scene();const seen:(string|null)[]=[];images.watch('fictional',ref(1),v=>seen.push(v));calls[0].resolve(ready(ref(1)));await drain();
  images.missing('fictional',ref(1));images.missing('fictional',ref(1));expect(calls).toHaveLength(2);
  calls[1].resolve(ready(ref(1)));await drain();expect(seen).toEqual([null,ref(1),null,ref(1)]);
});
