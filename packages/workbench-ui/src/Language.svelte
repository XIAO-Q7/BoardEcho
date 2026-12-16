<script lang="ts">
  import { locale, setLanguage, productVersion } from './locale';
</script>

<div class="be-language">
  <span class="be-version">v{productVersion}</span>
  <button
    type="button"
    lang={$locale === 'zh' ? 'en' : 'zh-CN'}
    onclick={() => setLanguage($locale === 'zh' ? 'en' : 'zh')}
  >
    {$locale === 'zh' ? 'English' : '中文'}
  </button>
</div>
