import type { Conversation } from './generated/Conversation';
import type { Request } from './generated/Request';
import type { Response } from './generated/Response';

// The DOM uses canonical keys; IPC always carries the generated structured DTO.
// A bare forum key denotes its topic list, never General's message history.
export function conversationKey(target: Conversation): string {
  if (!/^-?[1-9][0-9]{0,18}$/.test(target.chat)) throw new Error('Некорректный чат');
  const id = BigInt(target.chat);
  if (id < -9223372036854775808n || id > 9223372036854775807n) throw new Error('Некорректный чат');
  if (target.topic !== null && (!Number.isInteger(target.topic) || target.topic <= 0 || target.topic > 2147483647)) throw new Error('Некорректная тема');
  return target.topic === null ? target.chat : `${target.chat}:${target.topic}`;
}
export function conversation(key: string): Conversation {
  const parts = key.split(':');
  if (parts.length > 2 || (parts.length === 2 && !/^[1-9][0-9]*$/.test(parts[1]))) throw new Error('Некорректная беседа');
  const target = { chat: parts[0], topic: parts.length === 2 ? Number(parts[1]) : null };
  if (conversationKey(target) !== key) throw new Error('Некорректная беседа');
  return target;
}
export const parentChat = (key: string) => key ? conversation(key).chat : '';
type Keyed<T> = T extends unknown ? { [K in keyof T]: T[K] extends Conversation ? string : T[K] } : never;
export type LocalRequest = Keyed<Request>;
export type LocalResponse = Keyed<Response>;
const addresses = new Set(['chat', 'source', 'destination']);
export function encode(request: LocalRequest): Request {
  return Object.fromEntries(Object.entries(request).map(([key, value]) => [key, addresses.has(key) && typeof value==='string' ? conversation(value) : value])) as Request;
}
export function decode(response: Response): LocalResponse {
  return Object.fromEntries(Object.entries(response).map(([key, value]) => [key, addresses.has(key) && typeof value==='object' && value!==null && 'chat' in value && 'topic' in value ? conversationKey(value as Conversation) : value])) as LocalResponse;
}
