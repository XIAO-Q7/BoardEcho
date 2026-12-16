<script lang="ts">
  import { translate as tr } from '../../../workbench-ui/src/locale';
  import { onMount } from 'svelte';
  import { WorkbenchShell } from '@boardecho/workbench-ui';
  import type { LoadResponse, Target } from '@boardecho/protocol';
  import { VscodeWebviewHost } from './host';
  const host = new VscodeWebviewHost();
  let target: Target | undefined = $state(),
    currentLoad: LoadResponse | undefined = $state.raw(),
    error = $state('');
  onMount(() => {
    const off = host.loads.on((load) => (currentLoad = load));
    host
      .ready()
      .then((t) => (target = t))
      .catch((e) => (error = String(e)));
    return () => {
      off();
      host.dispose();
    };
  });
</script>

{#if target}
  <WorkbenchShell
    {host}
    mode="vscode"
    initialTarget={target}
    {currentLoad}
    readCircuit={host.circuit}
    onSelectBoard={host.selectBoard}
    onSetS3Setting={host.setS3Setting}
    onLoadFirmware={host.loadFirmware}
    onStartDebug={host.startDebug}
  />
{:else}<p role="status">{error || $tr('Opening circuit workbench…')}</p>{/if}
