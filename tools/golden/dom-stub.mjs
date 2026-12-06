// Minimal browser globals so Code-OSS's compiled editor modules import under Node. Nothing renders.
const noop = () => {};
const el = () => new Proxy(function () {}, { get: (t, k) => (k === 'style' || k === 'dataset' || k === 'classList' ? el() : k === Symbol.toPrimitive ? () => '' : k === 'length' ? 0 : el()), apply: () => el(), set: () => true });
globalThis.window ??= globalThis;
globalThis.self ??= globalThis;
globalThis.document ??= el();
Object.defineProperty(globalThis, 'navigator', { value: { userAgent: 'node', platform: 'Win32', language: 'en', languages: ['en'], maxTouchPoints: 0 }, configurable: true });
for (const n of ['addEventListener', 'removeEventListener', 'matchMedia', 'getComputedStyle', 'requestAnimationFrame', 'cancelAnimationFrame']) globalThis[n] ??= n === 'matchMedia' ? () => ({ matches: false, addEventListener: noop, addListener: noop }) : n === 'getComputedStyle' ? () => el() : noop;
globalThis.devicePixelRatio ??= 1;
globalThis.customElements ??= { define: noop, get: noop };
globalThis.location ??= { href: 'file:///', protocol: 'file:', origin: 'file://', host: '', hostname: '', pathname: '/', search: '', hash: '' };
for (const n of ['HTMLElement', 'Element', 'Node', 'MouseEvent', 'KeyboardEvent', 'Event', 'ShadowRoot', 'HTMLIFrameElement', 'SVGElement', 'HTMLInputElement', 'HTMLTextAreaElement', 'HTMLAnchorElement', 'PointerEvent', 'DragEvent', 'WheelEvent', 'ResizeObserver', 'MutationObserver', 'IntersectionObserver', 'CSSStyleSheet', 'TouchEvent']) globalThis[n] ??= class {};
