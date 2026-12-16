<script lang="ts">
  import { onMount } from 'svelte';
  import * as monaco from 'monaco-editor/editor/editor.api';
  import 'monaco-editor/languages/definitions/cpp/register';
  import EditorWorker from 'monaco-editor/editor/editor.worker.start?worker';
  Object.assign(self, { MonacoEnvironment: { getWorker: () => new EditorWorker() } });
  let {
    path,
    content,
    onsave,
    onchange,
  }: { path: string; content: string; onsave: () => void; onchange: (s: string) => void } = $props();
  let el: HTMLDivElement;
  onMount(() => {
    const model = monaco.editor.createModel(content, /\.(c|cpp|h|hpp|S)$/.test(path) ? 'cpp' : 'plaintext');
    const editor = monaco.editor.create(el, {
      model,
      theme: 'vs-dark',
      automaticLayout: true,
      minimap: { enabled: false },
      fontSize: 13,
      scrollBeyondLastLine: false,
    });
    const watch = model.onDidChangeContent(() => onchange(model.getValue()));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, onsave);
    return () => {
      watch.dispose();
      editor.dispose();
      model.dispose();
    };
  });
</script>

<div class="monaco-area" bind:this={el}></div>
