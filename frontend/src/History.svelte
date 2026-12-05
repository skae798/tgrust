<script lang="ts">
  import { createVirtualizer } from '@tanstack/svelte-virtual';
  import { get } from 'svelte/store';
  import { tick, onDestroy } from 'svelte';
  import MessageText from './MessageText.svelte';
  import type { Message } from './lib/generated/Message';
  export let messages: Message[] = [];
  export let hasOlder = false;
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
  export let preview: (message: Message) => void;
  export let reply: (message: Message) => void;
  export let remove: (message: Message) => void;
  export let edit: (message: Message) => void;
  let viewport: HTMLDivElement;
  let atBottom = true;
  let previousFirst: number | undefined;
  let previousLast: number | undefined;
  let previousCount = 0;
  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0, getScrollElement: () => viewport, estimateSize: () => 130, overscan: 5,
  });
  function configure(items: Message[], element: HTMLDivElement | undefined) {
    const instance = get(virtualizer);
    const offset = element?.scrollTop ?? 0;
    const oldFirst = previousFirst;
    const oldLast = previousLast;
    const count = previousCount;
    previousFirst = items[0]?.id; previousLast = items.at(-1)?.id; previousCount = items.length;
    instance.setOptions({ count: items.length, getScrollElement: () => element ?? null, getItemKey: (index) => items[index]?.id ?? index });
    if (items.length && (atBottom || count === 0) && oldLast !== previousLast) {
      void tick().then(() => instance.scrollToIndex(items.length - 1, { align: 'end' }));
    } else if (items.length > count && oldFirst !== previousFirst && oldLast === previousLast && oldFirst !== undefined) {
      // Keyed measurements survive prepending; keep the first visible message at its offset.
      const added = items.findIndex((message) => message.id === oldFirst);
      if (added > 0) void tick().then(() => {
        const height = instance.measurementsCache[added]?.start ?? 0;
        instance.scrollToOffset(offset + height);
      });
    }
  }
  $: configure(messages, viewport);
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
    return { destroy() { get(virtualizer).measureElement(null); } };
  }
  function scroll() {
    viewport.querySelectorAll<HTMLDetailsElement>('.message-menu[open]').forEach((menu) => menu.open = false);
    atBottom = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 80;
    if (viewport.scrollTop < 180 && hasOlder && !paging) void loadOlder();
  }
  function time(timestamp: number) {
    return new Date(timestamp * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  }
  onDestroy(() => { previousCount = 0; });
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus and scroll this viewport.) -->
<div class="history" bind:this={viewport} on:scroll={scroll} role="region" aria-label="История сообщений" tabindex="0">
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
            <div class="message-meta"><strong>{message.sender}</strong>{#if message.pinned}<span title="Закреплено">⌖</span>{/if}{#if (canReply && message.can_reply) || message.can_delete || message.can_edit || (canAct && message.can_forward && !message.ephemeral) || (canAct && message.can_reply && !message.ephemeral)}<details class="message-menu" use:messageMenu><summary aria-label={`Действия с сообщением ${message.id}`}>⋯</summary><div popover="manual">{#if canReply && message.can_reply}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; reply(message); }}>Ответить</button>{/if}{#if canAct && message.can_reply && !message.ephemeral}<button disabled={marking.has(message.id)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; pin(message); }}>{message.pinned ? 'Открепить' : 'Закрепить'}</button><div class="reaction-picker" role="group" aria-label="Выбрать реакцию">{#each [...new Set([...commonReactions, ...message.reactions.map((r) => r.emoji)])] as emoji}<button disabled={marking.has(message.id)} aria-label={`${message.reactions.some((r) => r.emoji === emoji && r.chosen) ? 'Убрать' : 'Поставить'} реакцию ${emoji}`} aria-pressed={message.reactions.some((r) => r.emoji === emoji && r.chosen)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; react(message, emoji); }}>{emoji}</button>{/each}</div>{/if}{#if canAct && message.can_forward && !message.ephemeral}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; forward(message); }}>Переслать…</button>{/if}{#if message.can_edit}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; edit(message); }}>Изменить…</button>{/if}{#if message.can_delete}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; remove(message); }}>Удалить…</button>{/if}</div></details>{/if}</div>
            {#if message.forwarded}<div class="forwarded-hint">Пересланное сообщение</div>{/if}
            {#if message.reply_to}<div class="reply-hint">Ответ на сообщение #{message.reply_to}</div>{/if}
            <p class="message-text" dir="auto"><MessageText text={message.text} spans={message.spans} links={message.links} identity={message.id} {openLink} /></p>
            {#if message.attachment}
              <div class="attachment"><span aria-hidden="true">↧</span><span>{message.attachment}</span></div>
              <div class="message-actions">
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
</div>
