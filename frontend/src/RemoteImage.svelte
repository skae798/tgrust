<script lang="ts">
  import { onMount } from 'svelte';
  import { imageUrl } from './lib/transport';
  import type { Images } from './lib/images';
  export let images: Images;
  export let account: string;
  export let reference: string | null;
  export let fallback = '';
  export let avatar = false;
  let node: HTMLSpanElement;
  let visible = false;
  let token: string | null = null;
  let release: (() => void) | undefined;
  let mounted = false;
  let retried = false;
  function failed(event: Event) { if (!token || !(event.currentTarget as HTMLElement).isConnected) return; token=null; if (!retried && reference) { retried=true; images.missing(account,reference); } }
  $: { reference; account; visible; if (mounted) { release?.(); release=undefined; token=null; retried=false; if (visible && reference) release=images.watch(account,reference,value=>token=value); } }
  onMount(() => {
    mounted = true;
    const observer = new IntersectionObserver(entries => { visible=entries.some(entry=>entry.isIntersecting); }, {rootMargin:'100px'});
    observer.observe(node);
    return () => { mounted=false; observer.disconnect(); release?.(); };
  });
</script>
<span bind:this={node} class="remote-image" class:round={avatar} aria-hidden="true" data-image-reference={reference ?? undefined}>
  {#if token}{#key token}<img src={imageUrl(token)} alt="" on:error={failed} />{/key}{:else}<span>{fallback}</span>{/if}
</span>
<style>
  .remote-image { display: inline-grid; place-items: center; width: 100%; height: 100%; overflow: hidden; vertical-align: middle; }
  .round { border-radius: 50%; }
  img { display:block; width:100%; height:100%; object-fit:cover; }
</style>
