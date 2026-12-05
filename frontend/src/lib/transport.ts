import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Request } from './generated/Request';
import type { Response } from './generated/Response';
import type { CoreEvent } from './generated/CoreEvent';

export interface Transport { call(request: Request, connection?: string): Promise<Response> }
export const native: Transport = { call: (request, connection) => invoke<Response>('execute', { request, connection: connection ?? null }) };
export const subscribe = (handle: (event: CoreEvent) => void) => listen<CoreEvent>('core-update', (event) => handle(event.payload));
export const imageUrl = (token: string) => convertFileSrc(token, 'media');
