<script lang="ts">
  import { translate as tr } from './locale';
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
  <span data-hw-pending={type} title={$tr('Not tested on hardware by users')}>
    {$tr('Not tested on hardware by users')}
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
