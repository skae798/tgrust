<script lang="ts">
  import { createVirtualizer } from '@tanstack/svelte-virtual';
  import { get } from 'svelte/store';
  import { tick, onMount, onDestroy } from 'svelte';
  import MessageText from './MessageText.svelte';
  import Waveform from './Waveform.svelte';
  import RemoteImage from './RemoteImage.svelte';
  import type { Images } from './lib/images';
  export let images: Images;
  export let account: string;
  import { mediaTitle, mediaTime } from './lib/audio';
  import type { Message } from './lib/generated/Message';
  export let messages: Message[] = [];
  export let hasOlder = false;
  export let hasNewer = false;
  export let anchor: number | null = null;
  export let position = 0;
  export let readCursor = 0;
  export let marked = false;
  export let readingEnabled = false;
  export let loadNewer: () => Promise<void>;
  export let jumpLatest: () => Promise<void>;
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
  export let loadOlder: () => Promise<void>;
  export let save: (message: Message) => void;
  export let play: (message: Message) => void;
  export let preview: (message: Message) => void;
  export let reply: (message: Message) => void;
  export let remove: (message: Message) => void;
  export let edit: (message: Message) => void;
  let viewport: HTMLDivElement;
  let atBottom = true;
  let follow = true;
  let positioned = -1;
  let positioning = true;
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
        const message = messages.find((m) => m.id === Number(row.dataset.messageId)); if (!message) continue;
        visible = true;
        if (!message.outgoing && (!message.album || !messages.some((m) => m.album === message.album && m.id > message.id))) through = Math.max(through ?? 0, message.id);
      }
      if (through !== undefined || (visible && marked)) readVisible(through ?? readCursor);
    }, 200);
  }
  let previousFirst: number | undefined;
  let previousLast: number | undefined;
  let previousCount = 0;
  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0, getScrollElement: () => viewport, estimateSize: () => 130, overscan: 5,
  });
  function configure(items: Message[], element: HTMLDivElement | undefined, signal: number, boundary: number | null) {
    const instance = get(virtualizer);
    const offset = element?.scrollTop ?? 0;
    const oldFirst = previousFirst;
    const oldLast = previousLast;
    const count = previousCount;
    previousFirst = items[0]?.id; previousLast = items.at(-1)?.id; previousCount = items.length;
    instance.setOptions({ count: items.length, getScrollElement: () => element ?? null, getItemKey: (index) => items[index]?.id ?? index });
    if (items.length && signal !== positioned) {
      positioned = signal; positioning = true; follow = boundary === null;
      const firstUnread = boundary === null ? -1 : items.findIndex((message) => !message.outgoing && message.id > boundary);
      void tick().then(() => {
        instance.scrollToIndex(firstUnread >= 0 ? firstUnread : items.length - 1, { align: firstUnread >= 0 ? 'start' : 'end' });
        requestAnimationFrame(() => { positioning = false; scheduleRead(); });
      });
    } else if (items.length && follow && !hasNewer && !paging && oldLast !== previousLast) {
      void tick().then(() => { instance.scrollToIndex(items.length - 1, { align: 'end' }); scheduleRead(); });
    } else if (items.length > count && oldFirst !== previousFirst && oldLast === previousLast && oldFirst !== undefined) {
      // Keyed measurements survive prepending; keep the first visible message at its offset.
      const added = items.findIndex((message) => message.id === oldFirst);
      if (added > 0) void tick().then(() => {
        const height = instance.measurementsCache[added]?.start ?? 0;
        instance.scrollToOffset(offset + height);
      });
    }
    if (paging && oldLast !== previousLast) follow = false;
    if (!items.length) positioning = false;
    if (count !== items.length || oldFirst !== previousFirst || oldLast !== previousLast) scheduleRead();
  }
  $: configure(messages, viewport, position, anchor);
  $: if (marked || readingEnabled) scheduleRead();
  function messageMenu(node: HTMLDetailsElement) {
    const panel = node.querySelector<HTMLElement>(':scope > div')!;
    const close = () => { node.open = false; };
    const outside = (event: PointerEvent) => { if (!node.contains(event.target as Node)) close(); };
    const toggle = () => {
      if (node.open && node.isConnected) {
        panel.showPopover();
        const anchor = node.getBoundingClientRect();
        panel.style.setProperty('--menu-left', `${Math.max(8, Math.min(anchor.right - panel.offsetWidth, window.innerWidth - panel.offsetWidth - 8))}px`);
        panel.style.setProperty('--menu-top', `${Math.max(8, Math.min(anchor.bottom + 5, window.innerHeight - panel.offsetHeight - 8))}px`);
      } else if (panel.matches(':popover-open')) panel.hidePopover();
    };
    node.addEventListener('toggle', toggle); window.addEventListener('pointerdown', outside); window.addEventListener('resize', close);
    return { destroy() { node.removeEventListener('toggle', toggle); window.removeEventListener('pointerdown', outside); window.removeEventListener('resize', close); if (panel.matches(':popover-open')) panel.hidePopover(); } };
  }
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
  function time(timestamp: number) {
    return new Date(timestamp * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  }
  onMount(() => {
    const resize = new ResizeObserver(scheduleRead); resize.observe(viewport);
    const modals = new MutationObserver(scheduleRead); modals.observe(document.body, { attributes: true, subtree: true, attributeFilter: ['open'] });
    document.addEventListener('visibilitychange', scheduleRead); scheduleRead();
    return () => { resize.disconnect(); modals.disconnect(); document.removeEventListener('visibilitychange', scheduleRead); };
  });
  onDestroy(() => { previousCount = 0; cancelRead(); });
</script>

<svelte:window on:focus={scheduleRead} on:blur={cancelRead} />

<!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus and scroll this viewport.) -->
<div class="history" data-history-through={messages.at(-1)?.id ?? 0} data-loaded-count={messages.length} bind:this={viewport} on:scroll={scroll} role="region" aria-label="История сообщений" tabindex="0">
  <div class="history-toolbar">
    {#if hasOlder}<button on:click={loadOlder} disabled={paging}>{paging ? 'Загрузка…' : 'Загрузить предыдущие сообщения'}</button>{/if}
  </div>
  {#if !messages.length}<p class="empty-hint">В этом чате пока нет загруженных сообщений.</p>{/if}
  <div class="virtual-history" style:height={`${$virtualizer.getTotalSize()}px`}>
    {#each $virtualizer.getVirtualItems() as item (item.key)}
      {@const message = messages[item.index]}
      {#if message}
        <div class="message-row" data-index={item.index} use:measure style:transform={`translateY(${item.start}px)`}>
          <article class:outgoing={message.outgoing} class="message" data-message-id={message.id} aria-label={`${message.sender}, ${time(message.timestamp)}`}>
            {#if anchor !== null && !message.outgoing && message.id > anchor && !messages.some((m) => !m.outgoing && m.id > anchor! && m.id < message.id)}<div class="unread-boundary">Непрочитанные сообщения</div>{/if}
            <div class="message-meta">{#if message.avatar}<span class="sender-avatar"><RemoteImage {images} {account} reference={message.avatar} avatar /></span>{/if}<strong>{message.sender}</strong>{#if message.pinned}<span title="Закреплено">⌖</span>{/if}{#if (canReply && message.can_reply) || message.can_delete || message.can_edit || (canAct && message.can_forward && !message.ephemeral) || (canAct && message.can_reply && !message.ephemeral)}<details class="message-menu" use:messageMenu><summary aria-label={`Действия с сообщением ${message.id}`}>⋯</summary><div popover="manual">{#if canReply && message.can_reply}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; reply(message); }}>Ответить</button>{/if}{#if canAct && message.can_reply && !message.ephemeral}<button disabled={marking.has(message.id)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; pin(message); }}>{message.pinned ? 'Открепить' : 'Закрепить'}</button><div class="reaction-picker" role="group" aria-label="Выбрать реакцию">{#each [...new Set([...commonReactions, ...message.reactions.map((r) => r.emoji)])] as emoji}<button disabled={marking.has(message.id)} aria-label={`${message.reactions.some((r) => r.emoji === emoji && r.chosen) ? 'Убрать' : 'Поставить'} реакцию ${emoji}`} aria-pressed={message.reactions.some((r) => r.emoji === emoji && r.chosen)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; react(message, emoji); }}>{emoji}</button>{/each}</div>{/if}{#if canAct && message.can_forward && !message.ephemeral}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; forward(message); }}>Переслать…</button>{/if}{#if message.can_edit}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; edit(message); }}>Изменить…</button>{/if}{#if message.can_delete}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; remove(message); }}>Удалить…</button>{/if}</div></details>{/if}</div>
            {#if message.forwarded}<div class="forwarded-hint">Пересланное сообщение</div>{/if}
            {#if message.reply_to}<div class="reply-hint">Ответ на сообщение #{message.reply_to}</div>{/if}
            <p class="message-text" dir="auto"><MessageText text={message.text} spans={message.spans} links={message.links} identity={message.id} {openLink} /></p>
            {#if message.thumbnail && !message.ephemeral && !message.spoiler}<div class="attachment-thumbnail"><RemoteImage {images} {account} reference={message.thumbnail} /></div>{/if}
            {#if message.attachment}
              <div class="attachment"><span aria-hidden="true">↧</span><span>{message.attachment}</span></div>
              {#if message.audio && !message.ephemeral && !message.spoiler}
                <div class="audio-details" dir="auto"><strong>{mediaTitle(message)}</strong>{#if message.audio.performer}<span class="audio-performer">{message.audio.performer}</span>{/if}{#if message.audio.duration !== null}<span>{mediaTime(message.audio.duration)}</span>{/if}{#if message.playback === 'voice' && message.audio.waveform.length}<Waveform values={message.audio.waveform} />{/if}</div>
              {/if}
              <div class="message-actions">
                {#if message.playback && !message.ephemeral}<button class="open-playback" on:click={() => play(message)}>{message.spoiler ? 'Показать скрытое медиа' : message.playback === 'video' ? 'Открыть видео' : message.playback === 'voice' ? 'Воспроизвести голосовое' : 'Воспроизвести аудио'}</button>{/if}
                {#if message.photo}<button on:click={() => preview(message)}>{message.spoiler ? 'Показать скрытое фото' : 'Открыть фото'}</button>{/if}
                <button on:click={() => save(message)} aria-label={`Сохранить ${message.attachment}`}>Сохранить…</button>
              </div>
            {/if}
            {#if message.reactions.length}<div class="message-reactions" role="group" aria-label="Реакции">{#each message.reactions.filter((r) => r.count > 0) as reaction}<button aria-pressed={reaction.chosen} aria-label={`${reaction.chosen ? 'Убрать' : 'Поставить'} реакцию ${reaction.emoji}, ${reaction.count}`} disabled={!canAct || !message.can_reply || message.ephemeral || marking.has(message.id)} on:click={() => react(message, reaction.emoji)}><span>{reaction.emoji}</span> {reaction.count}</button>{/each}</div>{/if}
            <footer>{#if message.edited}изменено · {/if}<time datetime={new Date(message.timestamp * 1000).toISOString()}>{time(message.timestamp)}</time>{#if message.outgoing}<span aria-label="Отправлено"> ✓</span>{/if}</footer>
          </article>
        </div>
      {/if}
    {/each}
  </div>
  {#if hasNewer}<div class="history-newer"><button on:click={loadNewer} disabled={paging}>{paging ? 'Загрузка…' : 'Следующие сообщения'}</button><button on:click={jumpLatest} disabled={paging}>К последним сообщениям</button></div>{/if}
</div>
