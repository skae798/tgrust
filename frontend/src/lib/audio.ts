import type { Message } from './generated/Message';

export function mediaTitle(message: Message): string {
  if (message.playback === 'voice') return 'Голосовое сообщение';
  return message.audio?.title?.trim() || message.attachment || 'Медиа';
}
export function mediaTime(value: number): string {
  const seconds = Number.isFinite(value) ? Math.max(0, Math.floor(value)) : 0;
  const rest = `${Math.floor(seconds / 60) % 60}:${String(seconds % 60).padStart(2, '0')}`;
  return seconds >= 3600 ? `${Math.floor(seconds / 3600)}:${rest.padStart(5, '0')}` : `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}
export function amplitudes(values: number[]): number[] {
  return values.slice(0, 48).map((v) => Number.isFinite(v) ? Math.max(0, Math.min(31, v)) : 0);
}
