<script lang="ts">
  import { tick } from 'svelte';
  import type { FormattedText } from './lib/generated/FormattedText';
  import type { TextStyle } from './lib/generated/TextStyle';
  import { adjustSpans, toggleStyle } from './lib/text';
  import MessageText from './MessageText.svelte';
  export let value: FormattedText;
  export let change: (value: FormattedText) => void;
  export let element: HTMLTextAreaElement;
  export let id = 'message';
  export let disabled = false;
  export let placeholder = '';
  export let sendOnEnter = false;
  export let submit: () => void = () => {};
  let start = 0; let end = 0;
  const options: { style: TextStyle; label: string; glyph: string; shortcut: string }[] = [
    { style: 'bold', label: 'Полужирный', glyph: 'B', shortcut: 'Ctrl+B' },
    { style: 'italic', label: 'Курсив', glyph: 'I', shortcut: 'Ctrl+I' },
    { style: 'underline', label: 'Подчёркнутый', glyph: 'U', shortcut: 'Ctrl+U' },
    { style: 'strike', label: 'Зачёркнутый', glyph: 'S', shortcut: 'Ctrl+Shift+X' },
    { style: 'code', label: 'Моноширинный', glyph: '</>', shortcut: 'Ctrl+M' },
    { style: 'spoiler', label: 'Спойлер', glyph: '▰', shortcut: 'Ctrl+Shift+P' },
  ];
  function selection() { start = element.selectionStart; end = element.selectionEnd; }
  async function format(style: TextStyle) {
    if (disabled || start === end) return;
    const from = start; const to = end;
    change({ text: value.text, spans: toggleStyle(value.text, value.spans, from, to, style) });
    await tick(); element.focus(); element.setSelectionRange(from, to); selection();
  }
  function input(event: Event) {
    const text = (event.currentTarget as HTMLTextAreaElement).value;
    change({ text, spans: adjustSpans(value.text, text, value.spans) }); selection();
  }
  function keys(event: KeyboardEvent) {
    selection();
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.isComposing) {
      const key = event.key.toLowerCase();
      const style = event.shiftKey ? ({ x: 'strike', p: 'spoiler' } as const)[key as 'x' | 'p'] : ({ b: 'bold', i: 'italic', u: 'underline', m: 'code' } as const)[key as 'b' | 'i' | 'u' | 'm'];
      if (style) { event.preventDefault(); if (!event.repeat) void format(style); return; }
    }
    if (sendOnEnter && event.key === 'Enter' && !event.shiftKey && !event.isComposing) { event.preventDefault(); submit(); }
  }
</script>

<div class="rich-editor">
  <div class="format-toolbar" role="group" aria-label="Форматирование выделенного текста">
    {#each options as option}<button type="button" title={`${option.label} · ${option.shortcut}`} aria-label={option.label} disabled={disabled || start === end} aria-pressed={start !== end && value.spans.some((span) => span.style === option.style && span.start <= start && span.end >= end)} on:click={() => format(option.style)}>{option.glyph}</button>{/each}
  </div>
  <textarea {id} bind:this={element} value={value.text} {disabled} {placeholder} rows="2" on:input={input} on:select={selection} on:keyup={selection} on:mouseup={selection} on:keydown={keys}></textarea>
  {#if value.spans.length}<div class="editor-preview" aria-label="Предпросмотр форматирования"><MessageText text={value.text} spans={value.spans} identity={id} /></div>{/if}
</div>
