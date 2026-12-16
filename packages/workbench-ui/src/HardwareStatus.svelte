<script lang="ts">
  // Explicit catalog, not a guess based on digits in a display name. Remove an
  // entry only after recording a user's comparison for that hardware model.
  const pending = new Set([
    'lan8742a',
    'ws2812',
    'st7789',
    'mpu9250',
    'ssd1306',
    'lcd1602',
    'w25q128',
    'bme280',
    'ds3231',
  ]);
  let { type }: { type: string } = $props();
</script>

{#if pending.has(type)}
  <span data-hw-pending={type} title="No user hardware test recorded for this model · 尚无用户硬件实测记录">
    未经用户实测
  </span>
{/if}

<style>
  span[data-hw-pending] {
    display: inline-block;
    width: fit-content;
    color: #ffce87;
    background: #432f19;
    border-radius: 4px;
    padding: 2px 5px;
    line-height: 1.3;
    font-size: 11px;
    white-space: nowrap;
    letter-spacing: 0;
  }
</style>
