<script lang="ts">
  import { onMount } from 'svelte';
  import RemoteImage from './RemoteImage.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import { collageLayout, mediaAspect } from './lib/albums';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  import type { Images } from './lib/images';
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
    {#if tile}
      <div class="collage-tile" data-message-id={message.id} data-message-anchor={message.id} style:left={`${tile.x}px`} style:top={`${tile.y}px`} style:width={`${tile.width}px`} style:height={`${tile.height}px`}>
        <button class="collage-open" class:concealed={message.spoiler} class:open-playback={message.playback === 'video'} aria-label={`${message.spoiler ? 'Показать скрытое' : 'Открыть'} ${message.playback === 'video' ? 'видео' : 'фото'} ${index+1} из ${messages.length}, ${message.attachment ?? ''}`} on:click={()=>message.playback === 'video' ? commands.play(message) : commands.preview(message)}>
          <RemoteImage {images} {account} reference={message.spoiler ? null : message.thumbnail} fallback={message.spoiler ? 'Скрытое медиа' : message.playback === 'video' ? '▶' : 'Фото'} />
          {#if message.playback === 'video' && !message.spoiler}<span class="video-badge" aria-hidden="true">▶</span>{/if}
        </button>
        <div class="collage-menu"><MessageMenu {message} {commands} {canReply} {canAct} {commonReactions} {marking} /></div>
        {#if message.attachment}<button class="collage-save" aria-label={`Сохранить ${message.attachment}, элемент ${index+1}`} on:click={()=>commands.save(message)}>↧</button>{/if}
      </div>
    {/if}
  {/each}
</div>
