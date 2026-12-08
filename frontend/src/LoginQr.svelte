<script lang="ts">
  import type { LoginQr } from './lib/generated/LoginQr';
  import { qrPath } from './lib/qr';
  export let code: LoginQr | null;
  $: path = code ? qrPath(code) : '';
</script>
{#if code}
  <svg class="login-qr" role="img" aria-label="QR-код входа" viewBox={`0 0 ${code.size} ${code.size}`} width="220" height="220" shape-rendering="crispEdges"><title>QR-код для подключения устройства</title><rect width={code.size} height={code.size} fill="white" /><path d={path} fill="black" /></svg>
{:else}<p role="status">Получаем QR-код…</p>{/if}
