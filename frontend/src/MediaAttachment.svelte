<script lang="ts">
  import { beforeUpdate, afterUpdate } from 'svelte';
  import RemoteImage from './RemoteImage.svelte';
  import Waveform from './Waveform.svelte';
  import { mediaTime, mediaTitle } from './lib/audio';
  import { mediaPresentation, type MediaReveal } from './lib/reveals';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  import type { Images } from './lib/images';
  export let message: Message;
  export let commands: MessageCommands;
  export let images: Images;
  export let account: string;
  export let revealState: MediaReveal | undefined = undefined;
  export let canAct = true;
  let element: HTMLDivElement;
  let wasConcealed = false, restore = false;
  $: media = mediaPresentation(message,revealState);
  beforeUpdate(()=>{
    if(element && wasConcealed && !media.concealed && element.contains(document.activeElement))restore=true;
    wasConcealed=media.concealed;
  });
  afterUpdate(()=>{
    if(restore){restore=false;if(document.activeElement===document.body)element?.querySelector<HTMLButtonElement>('.open-playback,.open-photo,.message-actions button')?.focus();}
  });
</script>
<div bind:this={element} class="message-media" data-concealed={media.concealed}>
  {#if media.concealed}
    <button class="reveal-media" disabled={!canAct || !message.spoiler_token} aria-disabled={media.pending} aria-busy={media.pending} on:click={()=>{if(!media.pending)commands.reveal(message);}}>{media.pending ? 'Раскрытие…' : 'Показать медиа со спойлером'}</button>
    {#if media.error}<p class="spoiler-error" role="alert">{media.error}</p>{/if}
  {:else}
    {#if media.thumbnail}<div class="attachment-thumbnail"><RemoteImage {images} {account} reference={media.thumbnail} /></div>{/if}
    {#if message.attachment}
      <div class="attachment"><span aria-hidden="true">↧</span><span>{message.attachment}</span></div>
      {#if message.audio && !message.ephemeral}
        <div class="audio-details" dir="auto"><strong>{mediaTitle(message)}</strong>{#if message.audio.performer}<span class="audio-performer">{message.audio.performer}</span>{/if}{#if message.audio.duration !== null}<span>{mediaTime(message.audio.duration)}</span>{/if}{#if message.playback === 'voice' && message.audio.waveform.length}<Waveform values={message.audio.waveform} />{/if}</div>
      {/if}
      <div class="message-actions">
        {#if message.playback && !message.ephemeral}<button class="open-playback" on:click={()=>commands.play(message)}>{message.playback === 'video' ? 'Открыть видео' : message.playback === 'voice' ? 'Воспроизвести голосовое' : 'Воспроизвести аудио'}</button>{/if}
        {#if message.photo && !message.ephemeral}<button class="open-photo" on:click={()=>commands.preview(message)}>Открыть фото</button>{/if}
        <button on:click={()=>commands.save(message)} aria-label={`Сохранить ${message.attachment}`}>Сохранить…</button>
      </div>
    {/if}
  {/if}
</div>
