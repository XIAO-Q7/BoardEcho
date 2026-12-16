// Physical keys belong to the layout, never the simulated circuit or part parameters.
export const keyLabels = new Map<string, string>([
  ['ArrowUp', '↑'],
  ['ArrowDown', '↓'],
  ['ArrowLeft', '←'],
  ['ArrowRight', '→'],
  ['Space', 'Space'],
]);
for (const letter of 'ABCDEFGHIJKLMNOPQRSTUVWXYZ') keyLabels.set('Key' + letter, letter);
for (const digit of '0123456789') keyLabels.set('Digit' + digit, digit);

export function shortcutAllowed(e: KeyboardEvent) {
  if (e.defaultPrevented || e.isComposing || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return false;
  return !e
    .composedPath()
    .some(
      (el) =>
        el instanceof HTMLElement &&
        (el.isContentEditable ||
          el.matches('input,textarea,select,dialog,[role="textbox"],[role="slider"],.monaco-editor') ||
          (e.code === 'Space' && el.matches('button,a,summary,[role="button"]'))),
    );
}

// Multiple input sources can hold the same physical switch. Only the first down
// and last up reach the host. A keyup releases its original target, even after a rebind.
export class ButtonHolds {
  private held = new Map<string, string>();
  constructor(private send: (part: string, value: boolean) => void) {}
  down(source: string, part: string) {
    if (this.held.has(source)) return;
    const first = ![...this.held.values()].includes(part);
    this.held.set(source, part);
    if (first) this.send(part, true);
  }
  up(source: string) {
    const part = this.held.get(source);
    if (!part) return;
    this.held.delete(source);
    if (![...this.held.values()].includes(part)) this.send(part, false);
  }
  release(part?: string) {
    for (const [source, id] of this.held) if (!part || part === id) this.up(source);
  }
  forget() {
    // A new session owns a new board. Do not inject releases into its transcript.
    this.held.clear();
  }
}
