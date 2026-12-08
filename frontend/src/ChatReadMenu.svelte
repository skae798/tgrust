<script lang="ts">
  export let mark: () => void;
  export let all: () => void;
  export let unread = false;
  export let disabled = false;
  function close(event: MouseEvent) { event.currentTarget instanceof HTMLElement && (event.currentTarget.closest('details')!.open = false); }
</script>
<details class="chat-read-menu"><summary aria-label="Чтение чата" title="Чтение чата">✓</summary><div><button {disabled} on:click={(event) => { close(event); mark(); }}>Отметить непрочитанным</button><button disabled={disabled || !unread} on:click={(event) => { close(event); all(); }}>Прочитать весь чат…</button></div></details>
