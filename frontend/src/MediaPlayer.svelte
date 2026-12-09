<script lang="ts">
  import { onDestroy } from 'svelte';
  import Waveform from './Waveform.svelte';
  import { mediaTitle, mediaTime } from './lib/audio';
  import type { PlayerView } from './lib/playback';
  export let view: PlayerView;
  export let close: () => void;
  export let retry: (whole: boolean) => void;
  export let save: () => void;
  let element: HTMLMediaElement;
  let error = '';
  let duration = 0; let position = 0; let paused = true; let muted = false; let volume = 1;
  function update() { if (!element) return; duration = Number.isFinite(element.duration) ? element.duration : 0; position = element.currentTime; paused = element.paused; muted = element.muted; volume = element.volume; }
  async function toggle() { if (!element) return; if (!element.paused) element.pause(); else try { await element.play(); } catch { error = 'Не удалось начать воспроизведение. Повторите загрузку или сохраните вложение.'; } }
  function seek(value: number) { if (element && duration > 0) element.currentTime = Math.max(0, Math.min(duration, value)); }
  function ready() { update(); if (view.source?.kind === 'video' && element instanceof HTMLVideoElement && element.videoWidth === 0) error = 'Видеодорожка недоступна: установите подходящий декодер GStreamer или сохраните вложение.'; }
  function failed() { error = 'Медиа не удалось воспроизвести. Проверьте доступность кодека, повторите загрузку целиком или сохраните вложение.'; }
  function dialog(node: HTMLDialogElement) { const previous = document.activeElement as HTMLElement | null; node.showModal(); return { destroy() { node.close(); if (previous?.isConnected) previous.focus(); } }; }
  onDestroy(() => { if (element) { element.pause(); element.removeAttribute('src'); element.load(); } });
</script>
<dialog use:dialog class="modal media-modal" data-playback-message={view.message.id} data-source-mode={view.source ? view.source.streaming ? 'stream' : 'file' : 'loading'} aria-labelledby="media-title" on:cancel={close}>
  <header><h2 id="media-title">{mediaTitle(view.message)}</h2><button class="close-playback" aria-label="Закрыть плеер" on:click={close}>×</button></header>
  {#if view.message.audio?.performer}<p class="audio-performer" dir="auto">{view.message.audio.performer}</p>{/if}
  {#if view.loading}<p role="status">Подготовка медиа…</p>{#if view.progress && view.progress.total > 0}<progress max={view.progress.total} value={view.progress.received} aria-label="Загрузка медиа"></progress>{/if}{/if}
  {#if view.error || error}<p class="error-banner" role="alert">{view.error || error}</p>{/if}
  {#if view.source}
    {#if view.source.kind === 'video'}
      <!-- svelte-ignore a11y_media_has_caption (Telegram attachments have no caption-track projection.) -->
      <video bind:this={element} src={view.source.url} preload="metadata" playsinline crossorigin="anonymous" on:loadedmetadata={update} on:loadeddata={ready} on:durationchange={update} on:timeupdate={update} on:play={update} on:pause={update} on:ended={update} on:volumechange={update} on:error={failed}></video>
    {:else}
      <audio bind:this={element} src={view.source.url} preload="metadata" crossorigin="anonymous" on:loadedmetadata={update} on:loadeddata={ready} on:durationchange={update} on:timeupdate={update} on:play={update} on:pause={update} on:ended={update} on:volumechange={update} on:error={failed}></audio>
    {/if}
    <div class="playback-controls"><button class="playback-toggle" disabled={!duration || !!error} aria-label={paused ? 'Воспроизвести' : 'Пауза'} on:click={toggle}>{paused ? '▶' : 'Ⅱ'}</button><span class="playback-time">{mediaTime(position)} / {mediaTime(duration)}</span><label class="seek-label">Позиция<span class:wave-seek={view.source.kind === 'voice' && !!view.message.audio?.waveform.length}>{#if view.source.kind === 'voice' && view.message.audio?.waveform.length}<Waveform values={view.message.audio.waveform} progress={duration > 0 ? position / duration : 0} />{/if}<input class="playback-seek" type="range" min="0" max={duration || 1} step="0.1" value={position} disabled={!duration} aria-valuetext={`${mediaTime(position)} из ${mediaTime(duration)}`} on:input={(event) => seek(Number(event.currentTarget.value))} /></span></label><button class="playback-mute" aria-label={muted ? 'Включить звук' : 'Выключить звук'} aria-pressed={muted} on:click={() => { element.muted = !element.muted; }}> {muted ? '🔇' : '🔊'} </button><label class="volume-label">Громкость<input type="range" min="0" max="1" step="0.05" value={volume} on:input={(event) => { element.volume = Number(event.currentTarget.value); }} /></label></div>
  {/if}
  <div class="dialog-actions"><button on:click={save}>Сохранить…</button>{#if !view.loading}<button class="reload-playback" on:click={() => retry(view.whole)}>Повторить</button>{#if !view.whole && (!view.source || view.source.streaming)}<button class="whole-playback" on:click={() => retry(true)}>Загрузить целиком</button>{/if}{/if}</div>
</dialog>
