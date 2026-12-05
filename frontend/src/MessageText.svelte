<script lang="ts">
  import type { TextSpan } from './lib/generated/TextSpan';
  import type { TextLink } from './lib/generated/TextLink';
  import { textParts } from './lib/text';
  export let text = '';
  export let spans: TextSpan[] = [];
  export let links: TextLink[] = [];
  export let identity: string | number = '';
  export let openLink: (uri: string) => void = () => {};
  let revealed = false;
  let previous = '';
  $: revision = JSON.stringify([identity, text, spans, links]);
  $: if (revision !== previous) { previous = revision; revealed = false; }
  $: parts = textParts(text, spans, links, revealed);
</script>

{#each parts as part}{#if part.hidden}<button class="spoiler-reveal" aria-label="Показать спойлер" on:click={() => revealed = true}>{part.text}</button>{:else}<span class:text-bold={part.styles.includes('bold')} class:text-italic={part.styles.includes('italic')} class:text-underline={part.styles.includes('underline')} class:text-strike={part.styles.includes('strike')} class:text-code={part.styles.includes('code')}>{#if part.uri}<a href={part.uri} title={part.uri} on:click|preventDefault={() => openLink(part.uri!)}>{part.text}</a>{:else}{part.text}{/if}</span>{/if}{/each}
