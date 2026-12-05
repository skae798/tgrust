import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Request } from './generated/Request';
import type { Response } from './generated/Response';
import type { CoreEvent } from './generated/CoreEvent';

export interface Transport { call(request: Request): Promise<Response> }
export const native: Transport = { call: (request) => invoke<Response>('execute', { request }) };
export const subscribe = (handle: (event: CoreEvent) => void) => listen<CoreEvent>('core-update', (event) => handle(event.payload));
export const imageUrl = (token: string) => convertFileSrc(token, 'media');
