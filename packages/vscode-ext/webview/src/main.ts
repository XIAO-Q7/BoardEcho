import { mount } from 'svelte';
import App from './App.svelte';
import '@boardecho/workbench-ui/style.css';
import '@boardecho/workbench-ui/workbench.css';

mount(App, {
  target: document.getElementById('app')!,
});
