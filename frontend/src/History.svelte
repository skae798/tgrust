<script lang="ts">
  import { createVirtualizer } from '@tanstack/svelte-virtual';
  import { get } from 'svelte/store';
  import { tick, onMount, onDestroy } from 'svelte';
  import MessageCard from './MessageCard.svelte';
  import AlbumCard from './AlbumCard.svelte';
  import { historyRows, receiptEligible, type HistoryRow } from './lib/albums';
  import type { Images } from './lib/images';
  import type { Message } from './lib/generated/Message';
  import type { MediaReveal } from './lib/reveals';
  export let reveals = new Map<number, MediaReveal>();
  export let images: Images;
  export let account: string;
  export let messages: Message[] = [];
  export let hasOlder = false;
  export let hasNewer = false;
  export let anchor: number | null = null;
  export let position = 0;
  export let jump:{message:number;focus:boolean}|null=null;
  export let openingReply:number|null=null;
  export let openProfile:((message:Message)=>void)|undefined=undefined;
  export let openReply:(message:Message)=>void;
  export let readCursor = 0;
  export let marked = false;
  export let readingEnabled = false;
  export let loadNewer: () => Promise<unknown>;
  export let jumpLatest: () => Promise<unknown>;
  export let readVisible: (through: number) => void;
  export let paging = false;
  export let canReply = true;
  export let canAct = true;
  export let commonReactions: string[] = [];
  export let marking = new Set<number>();
  export let forward: (message: Message) => void;
  export let pin: (message: Message) => void;
  export let react: (message: Message, emoji: string) => void;
  export let openLink: (uri: string) => void;
  export let loadOlder: () => Promise<unknown>;
  export let save: (message: Message) => void;
  export let play: (message: Message) => void;
  export let preview: (message: Message) => void;
  export let reveal: (message: Message) => void;
  export let reply: (message: Message) => void;
  export let remove: (message: Message) => void;
  export let edit: (message: Message) => void;
  let viewport: HTMLDivElement;
  let atBottom = true;
  let follow = true;
  let positioned = -1;
  let positioning = true;
  let mounted = false;
  let readTimer: ReturnType<typeof setTimeout> | undefined;
  function cancelRead() { if (readTimer) clearTimeout(readTimer); readTimer = undefined; }
  function scheduleRead() {
    cancelRead(); readTimer = setTimeout(() => {
      readTimer = undefined;
      if (!readingEnabled || positioning || !viewport?.isConnected || !document.hasFocus() || document.visibilityState !== 'visible' || document.querySelector('dialog[open], .message-menu[open], .chat-read-menu[open]') || viewport.clientHeight <= 0) return;
      const bounds = viewport.getBoundingClientRect(); const top = bounds.top + viewport.clientTop; let bottom = top + viewport.clientHeight;
      const controls = viewport.querySelector('.history-newer')?.getBoundingClientRect(); if (controls && controls.top > top && controls.top < bottom) bottom = controls.top;
      let through: number | undefined; let visible = false;
      for (const row of viewport.querySelectorAll<HTMLElement>('.message')) {
        const rect = row.getBoundingClientRect(); if (rect.bottom <= top || rect.bottom > bottom + 0.5) continue;
        const message = messages.find((m) => m.id === Number(row.dataset.readMessageId ?? row.dataset.messageId)); if (!message) continue;
        visible = true;
        if (receiptEligible(message,messages,hasNewer)) through = Math.max(through ?? 0, message.id);
      }
      if (through !== undefined || (visible && marked)) readVisible(through ?? readCursor);
    }, 200);
  }
  $: rows = historyRows(messages);
  $: originals=new Map(messages.map(message=>[message.id,message]));
  $: commands = {openProfile,openReply, reply, remove, edit, pin, react, forward, save, play, preview, reveal, openLink};
  $: firstUnread = anchor === null ? undefined : messages.find(message=>!message.outgoing && message.id>anchor! )?.id;
  let previousRows: HistoryRow[]=[];
  let previousShape='';
  let layoutSerial=0;
  let previousFirst: number | undefined;
  let previousLast: number | undefined;
  let previousCount = 0;
  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0, getScrollElement: () => viewport, estimateSize: () => 130, overscan: 5,
  });
  function configure(items: Message[], groups: HistoryRow[], element: HTMLDivElement | undefined, signal: number, boundary: number | null, destination:typeof jump) {
    const instance = get(virtualizer);
    const offset = element?.scrollTop ?? 0;
    const oldFirst=previousFirst, oldLast=previousLast, count=previousCount;
    const bounds=element?.getBoundingClientRect();
    const ids=new Set(items.map(message=>message.id));
    const visibleAnchor=bounds && [...element!.querySelectorAll<HTMLElement>('[data-message-anchor]')].find(node=>ids.has(Number(node.dataset.messageAnchor)) && node.getBoundingClientRect().bottom>bounds.top && node.getBoundingClientRect().top<bounds.bottom);
    const anchorId=visibleAnchor ? Number(visibleAnchor.dataset.messageAnchor) : oldFirst;
    const anchorTop=visibleAnchor?.getBoundingClientRect().top;
    const oldIndex=previousRows.findIndex(row=>row.messages.some(message=>message.id===anchorId));
    const oldStart=instance.measurementsCache[oldIndex]?.start ?? 0;
    const shape=groups.map(row=>row.key+':'+row.collage+':'+row.messages.map(message=>`${message.id}/${message.dimensions?.join('x') ?? ''}`).join(',')).join('|');
    const changed=shape!==previousShape;
    previousFirst=items[0]?.id;previousLast=items.at(-1)?.id;previousCount=items.length;
    previousRows=groups;previousShape=shape;
    instance.setOptions({count:groups.length,getScrollElement:()=>element ?? null,getItemKey:index=>groups[index]?.key ?? index});
    const settle=(serial:number)=>requestAnimationFrame(()=>{if(serial===layoutSerial && viewport?.isConnected){positioning=false;scheduleRead();}});
    if (items.length && signal!==positioned) {
      const serial=++layoutSerial; positioned=signal;positioning=true;follow=destination===null && boundary===null;
      const firstUnread=boundary===null ? -1 : groups.findIndex(row=>row.messages.some(message=>!message.outgoing && message.id>boundary));
      const target=destination ? groups.findIndex(row=>row.messages.some(message=>message.id===destination.message)) : -1;
      void tick().then(()=>{
        if(serial!==layoutSerial || !element?.isConnected)return;
        instance.scrollToIndex(target>=0 ? target : firstUnread>=0 ? firstUnread : groups.length-1,{align:target>=0 ? 'center' : firstUnread>=0 ? 'start':'end'});
        if(target<0 || !destination){settle(serial);return;}
        const correct=(attempt=0,stable=0)=>requestAnimationFrame(()=>{
          if(serial!==layoutSerial || !element?.isConnected)return;
          const node=element.querySelector<HTMLElement>(`[data-message-anchor="${destination.message}"]`);
          let next=0;
          if(node){const v=element.getBoundingClientRect(),r=node.getBoundingClientRect();const delta=r.top-v.top-(element.clientHeight-r.height)/2;if(Math.abs(delta)>.5)instance.scrollToOffset(element.scrollTop+delta);else next=stable+1;}
          else instance.scrollToIndex(target,{align:'center'});
          if(next>=2 || attempt>=11){if(node && destination.focus)node.focus({preventScroll:true});settle(serial);}
          else void tick().then(()=>correct(attempt+1,next));
        });correct();
      });
    } else if (items.length && follow && !hasNewer && !paging && oldLast!==previousLast) {
      const serial=++layoutSerial;positioning=true;
      void tick().then(()=>{if(serial!==layoutSerial || !element?.isConnected)return;instance.scrollToIndex(groups.length-1,{align:'end'});settle(serial);});
    } else if (items.length && changed && anchorId!==undefined && count) {
      const serial=++layoutSerial;positioning=true;
      const index=groups.findIndex(row=>row.messages.some(message=>message.id===anchorId));
      void tick().then(()=>{
        if(serial!==layoutSerial || !element?.isConnected)return;
        if(index>=0)instance.scrollToOffset(offset+(instance.measurementsCache[index]?.start ?? oldStart)-oldStart);
        // Added rows are measured after mounting; wait for the tile anchor to settle.
        const correct=(attempt=0,stable=0)=>requestAnimationFrame(()=>{
          if(serial!==layoutSerial || !element?.isConnected)return;
          const node=element.querySelector<HTMLElement>(`[data-message-anchor="${anchorId}"]`);
          let nextStable=0;
          if(node && anchorTop!==undefined){
            const delta=node.getBoundingClientRect().top-anchorTop;
            if(Math.abs(delta)>.5)instance.scrollToOffset(element.scrollTop+delta);else nextStable=stable+1;
          }else if(index>=0 && attempt<4)instance.scrollToIndex(index,{align:'start'});
          if(nextStable>=2 || attempt>=11)settle(serial);
          else void tick().then(()=>correct(attempt+1,nextStable));
        });
        correct();
      });
    }
    if(paging && oldLast!==previousLast)follow=false;
    if(!items.length){layoutSerial++;positioning=false;}
    if(count!==items.length || oldFirst!==previousFirst || oldLast!==previousLast)scheduleRead();
  }
  // A reply may mount an already populated history. Do not consume its position
  // signal before the viewport exists and belongs to the document.
  $: if (mounted) configure(messages, rows, viewport, position, anchor, jump);
  $: if (marked || readingEnabled) scheduleRead();
  function measure(node: HTMLDivElement) {
    get(virtualizer).measureElement(node);
    const resize = new ResizeObserver(scheduleRead); resize.observe(node); scheduleRead();
    return { destroy() { resize.disconnect(); get(virtualizer).measureElement(null); } };
  }
  function scroll() {
    viewport.querySelectorAll<HTMLDetailsElement>('.message-menu[open]').forEach((menu) => menu.open = false);
    atBottom = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 80;
    follow = atBottom && !hasNewer; scheduleRead();
    if (viewport.scrollTop < 180 && hasOlder && !paging) void loadOlder();
  }
  function interruptLayout() { layoutSerial++; positioning=false; }
  function scrollKeys(event:KeyboardEvent) { if(event.target===viewport && ['ArrowUp','ArrowDown','PageUp','PageDown','Home','End',' '].includes(event.key))interruptLayout(); }
  onMount(() => {
    mounted = true;
    const resize = new ResizeObserver(scheduleRead); resize.observe(viewport);
    const modals = new MutationObserver(scheduleRead); modals.observe(document.body, { attributes: true, subtree: true, attributeFilter: ['open'] });
    document.addEventListener('visibilitychange', scheduleRead); scheduleRead();
    return () => { resize.disconnect(); modals.disconnect(); document.removeEventListener('visibilitychange', scheduleRead); };
  });
  onDestroy(() => { previousCount = 0; layoutSerial++; cancelRead(); });
</script>

<svelte:window on:focus={scheduleRead} on:blur={cancelRead} />

<!-- svelte-ignore a11y_no_noninteractive_tabindex a11y_no_noninteractive_element_interactions (Focusable scroll region; these handlers only cancel stale layout restoration and preserve native keyboard scrolling.) -->
<div class="history" data-history-through={messages.at(-1)?.id ?? 0} data-loaded-count={messages.length} data-read-cursor={readCursor} data-positioning={positioning} data-jump-message={jump?.message} bind:this={viewport} on:scroll={scroll} on:wheel={interruptLayout} on:touchstart={interruptLayout} on:pointerdown={interruptLayout} on:keydown={scrollKeys} role="region" aria-label="История сообщений" tabindex="0">
  <div class="history-toolbar">
    {#if hasOlder}<button on:click={loadOlder} disabled={paging}>{paging ? 'Загрузка…' : 'Загрузить предыдущие сообщения'}</button>{/if}
  </div>
  {#if !messages.length}<p class="empty-hint">В этом чате пока нет загруженных сообщений.</p>{/if}
  <div class="virtual-history" style:height={`${$virtualizer.getTotalSize()}px`}>
    {#each $virtualizer.getVirtualItems() as item (item.key)}
      {@const row = rows[item.index]}
      {#if row}
        <div class="message-row" data-row-key={row.key} data-index={item.index} use:measure style:transform={`translateY(${item.start}px)`}>
          {#if row.collage}
            <AlbumCard messages={row.messages} {commands} {images} {account} {reveals} {originals} {openingReply} unread={row.messages.some(message=>message.id===firstUnread)} {canReply} {canAct} {commonReactions} {marking} />
          {:else}
            {#each row.messages as message (message.id)}
              <MessageCard {message} {commands} {images} {account} {originals} {openingReply} revealState={reveals.get(message.id)} unread={message.id===firstUnread} {canReply} {canAct} {commonReactions} {marking} />
            {/each}
          {/if}
        </div>
      {/if}
    {/each}
  </div>
  {#if hasNewer}<div class="history-newer"><button on:click={loadNewer} disabled={paging}>{paging ? 'Загрузка…' : 'Следующие сообщения'}</button><button on:click={jumpLatest} disabled={paging}>К последним сообщениям</button></div>{/if}
</div>
