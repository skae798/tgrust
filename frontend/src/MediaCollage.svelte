<script lang="ts">
  import { onMount } from 'svelte';
  import RemoteImage from './RemoteImage.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import { collageLayout, mediaAspect } from './lib/albums';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  import type { Images } from './lib/images';
  import { mediaPresentation, type MediaReveal } from './lib/reveals';
  export let reveals = new Map<number, MediaReveal>();
  export let messages: Message[];
  export let commands: MessageCommands;
  export let images: Images;
  export let account: string;
  export let canReply = true;
  export let canAct = true;
  export let commonReactions: string[] = [];
  export let marking = new Set<number>();
  let node: HTMLDivElement; let width=480;
  $: tiles=collageLayout(messages.map(mediaAspect),width);
  $: height=Math.max(0,...tiles.map(tile=>tile.y+tile.height));
  onMount(()=>{ const observer=new ResizeObserver(entries=>{width=entries[0]?.contentRect.width ?? 480;});observer.observe(node);return ()=>observer.disconnect(); });
</script>
<div bind:this={node} class="media-collage" role="group" aria-label={`Альбом, ${messages.length} вложений`} style:height={`${height}px`}>
  {#each messages as message, index (message.id)}
    {@const tile=tiles[index]}
    {@const media=mediaPresentation(message,reveals.get(message.id))}
    {#if tile}
      <div class="collage-tile" tabindex="-1" data-message-id={message.id} data-message-anchor={message.id} style:left={`${tile.x}px`} style:top={`${tile.y}px`} style:width={`${tile.width}px`} style:height={`${tile.height}px`}>
        <button class="collage-open" class:concealed={media.concealed} class:open-playback={!media.concealed && message.playback === 'video'} disabled={media.concealed && (!canAct || !message.spoiler_token)} aria-disabled={media.pending} aria-busy={media.pending} aria-label={media.concealed ? `Показать медиа со спойлером, элемент ${index+1} из ${messages.length}` : `Открыть ${message.playback === 'video' ? 'видео' : 'фото'} ${index+1} из ${messages.length}, ${message.attachment ?? ''}`} on:click={()=>{if(media.concealed){if(!media.pending)commands.reveal(message);}else if(message.playback === 'video')commands.play(message);else commands.preview(message);}}>
          {#if media.concealed}<span>{media.pending ? 'Раскрытие…' : 'Скрытое медиа'}</span>{:else}<RemoteImage {images} {account} reference={media.thumbnail} fallback={message.playback === 'video' ? '▶' : 'Фото'} />{/if}
          {#if media.error}<span class="spoiler-error" role="alert">{media.error}</span>{/if}
          {#if message.playback === 'video' && !media.concealed}<span class="video-badge" aria-hidden="true">▶</span>{/if}
        </button>
        <div class="collage-menu"><MessageMenu {message} {commands} {canReply} {canAct} {commonReactions} {marking} /></div>
        {#if message.attachment && !media.concealed}<button class="collage-save" aria-label={`Сохранить ${message.attachment}, элемент ${index+1}`} on:click={()=>commands.save(message)}>↧</button>{/if}
      </div>
    {/if}
  {/each}
</div>
