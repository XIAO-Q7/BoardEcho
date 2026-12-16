<script lang="ts">
  import { useNodesInitialized, useSvelteFlow } from '@xyflow/svelte';
  let { ready }: { ready: (f: () => void) => void } = $props();
  const api = useSvelteFlow(),
    measured = useNodesInitialized();
  const fit = () => {
    void api.fitView({ padding: 0.18, maxZoom: 1.35, duration: 0 });
  };
  $effect(() => ready(fit));
  // Each restored board mounts a new flow. Wait for its ResizeObserver measurements.
  $effect(() => {
    if (!measured.current) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(fit);
    });
    return () => cancelAnimationFrame(frame);
  });
</script>
