import { expect, it } from 'vitest';
import { mediaTitle, mediaTime, amplitudes } from './audio';
import type { Message } from './generated/Message';
it('uses track titles, filename fallback and a voice label without interpreting metadata', () => {
  const message = { playback: 'audio', attachment: 'fictional.wav', audio: {title:'<b>Тон 🎵</b>'} } as Message;
  expect(mediaTitle(message)).toBe('<b>Тон 🎵</b>');
  expect(mediaTitle({...message,audio:null})).toBe('fictional.wav');
  expect(mediaTitle({...message, audio: {...message.audio!,title:'  '}})).toBe('fictional.wav');
  expect(mediaTitle({...message, playback:'voice'})).toBe('Голосовое сообщение');
});
it('formats bounded playback clocks, including hours, without NaN or negative values', () => {
  expect([0,4.9,65,3605,NaN,Infinity,-1].map(mediaTime)).toEqual(['0:00','0:04','1:05','1:00:05','0:00','0:00','0:00']);
});
it('keeps unpacked amplitudes and bounds malformed waveform geometry', () => {
  expect(amplitudes([1,30,31,15])).toEqual([1,30,31,15]);
  expect(amplitudes([-1,32,NaN,Infinity])).toEqual([0,31,0,0]);
  expect(amplitudes(Array(500).fill(31))).toHaveLength(48);
  expect(amplitudes([])).toEqual([]);
});
