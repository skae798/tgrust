import { expect, it } from 'vitest';
import { mediaPresentation, pruneReveals, type MediaReveal } from './reveals';
import type { Message } from './generated/Message';
const hidden={id:9,spoiler:true,ephemeral:false,spoiler_token:'sealed',thumbnail:null} as Message;
const shown:MediaReveal={reference:'sealed',revealed:true,pending:false,thumbnail:'revealed-image',error:''};
it('shows no thumbnail until the exact current spoiler was explicitly revealed',()=>{
  expect(mediaPresentation(hidden)).toMatchObject({concealed:true,thumbnail:null,pending:false});
  expect(mediaPresentation(hidden,shown)).toMatchObject({concealed:false,thumbnail:'revealed-image'});
  expect(mediaPresentation(hidden,{...shown,reference:'old'})).toMatchObject({concealed:true,thumbnail:null});
  expect(mediaPresentation(hidden,{...shown,revealed:false,pending:true})).toMatchObject({concealed:true,thumbnail:null,pending:true});
  expect(mediaPresentation({...hidden,ephemeral:true},shown).thumbnail).toBeNull();
  expect(mediaPresentation({...hidden,spoiler:false,thumbnail:'normal'},shown)).toMatchObject({concealed:false,thumbnail:'normal'});
});
it('drops successful, pending and failed reveals when their model identity disappears or changes',()=>{
  const records=new Map([[9,shown],[10,{...shown,pending:true}],[11,{...shown,error:'synthetic'}],[12,shown]]);
  pruneReveals(records,new Map([[9,hidden],[10,{...hidden,id:10,spoiler_token:'replacement'}],[11,{...hidden,id:11,ephemeral:true}]]));
  expect([...records.keys()]).toEqual([9]);
});

it('a server offer from earlier consent never opens a new visit or a failed gesture',()=>{
  const offered={...hidden,revealed_thumbnail:'offered-image'};
  expect(mediaPresentation(offered).concealed).toBe(true);
  expect(mediaPresentation(offered,{...shown,revealed:false,error:'temporary'})).toMatchObject({concealed:true,thumbnail:null});
  const states=new Map<number,MediaReveal>();pruneReveals(states,new Map([[9,offered]]));expect(states.size).toBe(0);
});
