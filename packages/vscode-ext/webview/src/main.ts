import { mount } from 'svelte';
import App from './App.svelte';
import '@boardecho/workbench-ui/style.css';

mount(App, {
  target: document.getElementById('app')!,
});
