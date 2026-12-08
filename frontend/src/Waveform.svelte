<script lang="ts">
  import { amplitudes } from './lib/audio';
  export let values: number[];
  export let progress = 0;
  $: bars = amplitudes(values);
  $: played = Math.max(0, Math.min(1, progress));
</script>
<svg class="voice-waveform" viewBox={`0 0 ${Math.max(1, bars.length) * 4} 32`} preserveAspectRatio="none" aria-hidden="true" focusable="false">
  {#each bars as amplitude, index}
    <rect x={index * 4} y={(32 - Math.max(2, amplitude)) / 2} width="2" height={Math.max(2, amplitude)} rx="1" class:played={(index + .5) / bars.length <= played} />
  {/each}
</svg>
<style>
  svg { display: block; width: 100%; height: 2rem; color: var(--accent); }
  rect { fill: currentColor; opacity: .35; }
  rect.played { opacity: 1; }
</style>
