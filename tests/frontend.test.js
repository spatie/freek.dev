import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const manifest = JSON.parse(readFileSync(new URL('../public/build/.vite/manifest.json', import.meta.url), 'utf8'));
const script = readFileSync(new URL(`../public/build/${manifest['resources/js/app.js'].file}`, import.meta.url), 'utf8');

test('sent newsletters retain their original PNG logo URL', () => {
  const logo = readFileSync(new URL('../public/images/murzicoon.png', import.meta.url));
  assert.equal(logo.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
});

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
        cookie: '',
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

test('only the admin hint cookie adds edit links to cached posts', () => {
  for (const [cookie, expected] of [
    ['', []],
    ['not_admin=1; administrator=1', []],
    ['theme=dark; admin=encrypted-hint', ['/admin/posts/3271/edit', '/admin/posts/42/edit']],
  ]) {
    const links = [];
    const placeholders = ['3271', '42'].map(editPost => ({
      dataset: { editPost },
      hidden: true,
      append(link) { links.push(link); },
    }));
    runInNewContext(script, {
      document: {
        cookie,
        body: { hasAttribute: () => false, classList: { contains: () => false } },
        createElement: tag => ({ tag }),
        querySelector: () => null,
        querySelectorAll: selector => selector === '[data-edit-post]' ? placeholders : [],
      },
      window: { addEventListener() {} },
    });
    assert.equal(placeholders.filter(element => !element.hidden).length, expected.length);
    assert.deepEqual(links, expected.map(href => ({
      tag: 'a', href, textContent: 'Edit', target: '_blank', rel: 'noopener noreferrer',
    })));
  }
});

test('recommendations prevent duplicate submits and restore the button on back navigation', () => {
  const form = new EventTarget();
  const attributes = new Map();
  const button = { disabled: false, textContent: 'Submit recommendation' };
  form.getAttribute = name => attributes.get(name);
  form.setAttribute = (name, value) => attributes.set(name, value);
  form.removeAttribute = name => attributes.delete(name);
  form.querySelector = () => button;
  const window = new EventTarget();
  runInNewContext(script, {
    document: {
      cookie: '',
      body: { hasAttribute: () => false, classList: { contains: () => false } },
      querySelector: selector => selector === '[data-testimonial-form]' ? form : null,
      querySelectorAll: () => [],
    },
    window,
  });
  const first = new Event('submit', { cancelable: true });
  form.dispatchEvent(first);
  assert.equal(first.defaultPrevented, false);
  assert.equal(button.disabled, true);
  assert.equal(button.textContent, 'Submitting…');
  const duplicate = new Event('submit', { cancelable: true });
  form.dispatchEvent(duplicate);
  assert.equal(duplicate.defaultPrevented, true);
  window.dispatchEvent(new Event('pageshow'));
  assert.equal(button.disabled, false);
  assert.equal(button.textContent, 'Submit recommendation');
  const retry = new Event('submit', { cancelable: true });
  form.dispatchEvent(retry);
  assert.equal(retry.defaultPrevented, false);
});
