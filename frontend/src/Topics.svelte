<script lang="ts">
  import type { TopicList } from './lib/client';
  import type { Topic } from './lib/generated/Topic';
  import { topicEditable } from './lib/topics';
  export let state: TopicList;
  export let edit: (topic: Topic) => void;
  export let select: (id: number) => void;
  export let more: () => void;
  export let retry: () => void;
  function keys(event: KeyboardEvent) {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const buttons = [...(event.currentTarget as HTMLElement).closest('.topic-list')!.querySelectorAll<HTMLButtonElement>('.topic-button')];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : index + (event.key === 'ArrowDown' ? 1 : -1);
    buttons[Math.max(0, Math.min(next, buttons.length - 1))]?.focus(); event.preventDefault();
  }
</script>

<section class="topic-list" aria-label="Темы форума">
  {#if state.error}<div role="alert" class="error-banner">{state.error}<button on:click={retry}>Повторить</button></div>{/if}
  {#if state.loading}<p role="status" class="empty-hint">Загрузка тем…</p>{/if}
  {#each [...state.items.values()] as topic (topic.id)}
    <div class="topic-row"><button class="topic-button" on:keydown={keys} on:click={() => select(topic.id)} data-topic={topic.id}>
      <span class="topic-symbol" aria-hidden="true">{topic.closed ? '⊘' : '#'}</span>
      <span class="topic-copy"><strong>{topic.title}</strong><small>{[topic.pinned ? 'Закреплена' : '', topic.closed ? 'Закрыта' : '', topic.hidden ? 'Скрыта' : ''].filter(Boolean).join(' · ') || 'Тема форума'}</small></span>
      {#if topic.unread > 0}<span class="unread" aria-label={`${topic.unread} непрочитанных`}>{topic.unread}</span>{/if}
    </button>{#if topicEditable(state.permissions, topic)}<button class="topic-settings" aria-label={`Управлять темой ${topic.title}`} title="Управление темой" disabled={state.writing} on:click={() => edit(topic)}>⋯</button>{/if}</div>
  {/each}
  {#if !state.loading && !state.items.size && !state.error}<p class="empty-hint">В этом форуме пока нет доступных тем.</p>{/if}
  {#if state.next}<button class="more-topics" on:click={more} disabled={state.paging || state.loading}>{state.paging ? 'Загрузка…' : 'Ещё темы'}</button>{/if}
</section>
