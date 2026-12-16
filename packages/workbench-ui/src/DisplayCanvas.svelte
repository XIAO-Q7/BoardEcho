<script lang="ts">
  import { translate as tr } from './locale';
  import type { Frame } from '@boardecho/protocol';
  let { frame }: { frame?: Frame } = $props();
  let canvas: HTMLCanvasElement;
  $effect(() => {
    if (!frame || !canvas) return;
    const { width, height, rgb } = frame;
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext('2d')!;
    const img = ctx.createImageData(width, height);
    for (let p = 0, i = 0; p < rgb.length; p += 3, i += 4) {
      img.data[i] = rgb[p];
      img.data[i + 1] = rgb[p + 1];
      img.data[i + 2] = rgb[p + 2];
      img.data[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  });
</script>

<canvas
  bind:this={canvas}
  aria-label="{$tr('ST7789 framebuffer')}"
  style="width:110px;image-rendering:pixelated;background:black"
></canvas>
