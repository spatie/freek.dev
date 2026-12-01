import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const manifest = JSON.parse(readFileSync(new URL('../public/build/.vite/manifest.json', import.meta.url), 'utf8'));
const script = readFileSync(new URL(`../public/build/${manifest['resources/js/app.js'].file}`, import.meta.url), 'utf8');

test('read-only search navigates to an encoded same-origin GET URL', () => {
  for (const [query, expected] of [
    ['Laravel', '/search?query=Laravel'],
    ['Laravel & C++? café/#', '/search?query=Laravel+%26+C%2B%2B%3F+caf%C3%A9%2F%23'],
    ['https://outside.example/path?next=1', '/search?query=https%3A%2F%2Foutside.example%2Fpath%3Fnext%3D1'],
    ['', '/search'],
  ]) {
    const form = new EventTarget();
    form.action = 'https://outside.example/not-search';
    form.querySelector = () => ({ value: query });
    let destination;
    runInNewContext(script, {
      document: {
        body: { hasAttribute: () => true, classList: { contains: () => false } },
        querySelector: selector => selector === '[data-search-form]' ? form : null,
        querySelectorAll: () => [],
      },
      window: { addEventListener() {} },
      location: {
        origin: 'https://preview.example.test',
        assign(url) { destination = url.href; },
      },
      URL,
      fetch() { throw new Error('Read-only search must not use AJAX'); },
    });
    const event = new Event('submit', { cancelable: true });
    form.dispatchEvent(event);
    assert.equal(event.defaultPrevented, true, 'CSP-blocked form submission must be cancelled');
    assert.equal(destination, `https://preview.example.test${expected}`);
  }
});
