import { describe, it, expect } from 'vitest';
import { conversation, conversationKey, encode, decode } from './conversation';

describe('structured IPC conversation addresses', () => {
  it('round trips signed 64-bit IDs without Number conversion and separates General from the topic list', () => {
    for (const key of ['-9223372036854775808', '9223372036854775807:2147483647', '14', '14:1', '14:100']) expect(conversationKey(conversation(key))).toBe(key);
    expect(encode({ kind: 'history', account: 'synthetic', chat: '14:1', before: null })).toEqual({ kind: 'history', account: 'synthetic', chat: { chat: '14', topic: 1 }, before: null });
    expect(decode({ kind: 'deleted', account: 'synthetic', chat: { chat: '14', topic: 100 }, message: 5 })).toEqual({ kind: 'deleted', account: 'synthetic', chat: '14:100', message: 5 });
    expect(encode({ kind: 'topics', account: 'synthetic', forum: '14', cursor: null })).toEqual({ kind: 'topics', account: 'synthetic', forum: '14', cursor: null });
  });
  it('rejects ambiguous, zero and overflowing addresses on both sides of the IPC boundary', () => {
    for (const key of ['', '0', '-0', '+1', '01', '1:0', '1:-1', '1:01', '1:1:1', '1:2147483648', '9223372036854775808']) expect(() => conversation(key)).toThrow();
    expect(() => conversationKey({ chat: '14', topic: NaN })).toThrow();
    expect(() => conversationKey({ chat: '14', topic: 1.5 })).toThrow();
  });
});

it('does not mistake a typed profile source for a conversation address',()=>{
  for(const source of [{kind:'own' as const},{kind:'peer' as const,peer:'10'},{kind:'sender' as const,peer:'10',message:12,target:{chat:'14',topic:100}}]){
    const request={kind:'get_profile' as const,account:'synthetic',scope:'1',request:'1',source};expect(encode(request)).toEqual(request);
    const response={kind:'profile' as const,account:'synthetic',scope:'1',request:'1',source,profile:{id:'10',title:'Synthetic',chat_kind:'user' as const,is_self:false,blocked:false,avatar:null,about:'',usernames:[],phone:null,members:null,online_members:null,verified:false,scam:false,fake:false}};expect(decode(response)).toEqual(response);
  }
});
