<script lang="ts">
  import type { Client } from './lib/client';
  import type { Topic } from './lib/generated/Topic';
  import type { TopicChange } from './lib/generated/TopicChange';
  import { topicAllows, topicTitle } from './lib/topics';
  export let client: Client;
  export let account: string;
  export let forum: string;
  export let original: Topic | null;
  export let close: () => void;
  const view = client.store;
  let name = original?.title ?? '';
  let confirming = false;
  let attempted = false;
  $: state = $view.forums.get(JSON.stringify([account, forum]));
  $: permissions = state?.permissions ?? null;
  let actions: { label: string; change: TopicChange }[];
  $: actions = original ? [
    { label: original.closed ? 'Открыть тему' : 'Закрыть тему', change: { kind: 'closed', closed: !original.closed } },
    { label: original.pinned ? 'Открепить тему' : 'Закрепить тему', change: { kind: 'pinned', pinned: !original.pinned } },
    { label: original.hidden ? 'Показать общую тему' : 'Скрыть общую тему', change: { kind: 'hidden', hidden: !original.hidden } },
  ] : [];
  async function submit(change?: TopicChange) {
    if (!state || state.writing) return;
    if (!original || !change) {
      try { name = topicTitle(name); } catch (error) { state.error = String(error); client.notify(); return; }
    }
    attempted = true;
    const result = original ? await client.changeTopic(account, forum, original, change ?? { kind: 'rename', title: name }) : await client.createTopic(account, forum, name);
    if (result && result.kind !== 'unconfirmed') close();
  }
  function dialog(node: HTMLDialogElement) {
    const previous = document.activeElement as HTMLElement | null; node.showModal(); node.querySelector<HTMLInputElement>('input')?.focus();
    return { destroy() { node.close(); if (previous?.isConnected) previous.focus(); else document.querySelector<HTMLButtonElement>('.topic-button')?.focus(); } };
  }
</script>

<dialog use:dialog class="modal topic-editor" aria-labelledby="topic-editor-title" on:cancel={close}>
  <h2 id="topic-editor-title">{confirming ? 'Удалить тему?' : original ? 'Управление темой' : 'Новая тема'}</h2>
  {#if confirming && original}
    <p>«{original.title}» и все сообщения в ней будут удалены у участников. Это действие нельзя отменить.</p>
    {#if state?.error}<p role="alert">{state.error}</p>{/if}
    <div class="dialog-actions"><button on:click={() => confirming = false}>Назад</button><button class="danger" disabled={state?.writing} on:click={() => submit({ kind: 'delete' })}>Удалить тему</button></div>
  {:else}
    <form on:submit|preventDefault={() => submit()}>
      <label for="topic-name">Название темы</label><input id="topic-name" bind:value={name} disabled={state?.writing || (!original && attempted) || (!!original && !topicAllows(permissions, original, { kind: 'rename', title: name }))} required />
      <small class="muted">До 128 байт в UTF-8, без переносов строк.</small>
      {#if state?.error}<p role="alert">{state.error}</p>{/if}
      <div class="dialog-actions"><button type="button" on:click={close}>{state?.writing ? 'Закрыть' : 'Отмена'}</button><button class="primary" disabled={state?.writing || !name.trim() || (original ? !topicAllows(permissions, original, { kind: 'rename', title: name }) || name === original.title : !permissions?.create)}>{state?.writing ? 'Сохранение…' : original ? 'Переименовать' : attempted ? 'Повторить создание' : 'Создать'}</button></div>
    </form>
    {#if original}<div class="topic-management" aria-label="Действия с темой">
      {#each actions as action}{#if topicAllows(permissions, original, action.change)}<button disabled={state?.writing} on:click={() => submit(action.change)}>{action.label}</button>{/if}{/each}
      {#if topicAllows(permissions, original, { kind: 'delete' })}<button class="danger" disabled={state?.writing} on:click={() => confirming = true}>Удалить тему…</button>{/if}
    </div>{/if}
  {/if}
</dialog>
