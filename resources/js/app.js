import './admin.js';

const testimonialForm = document.querySelector('[data-testimonial-form]');
if (testimonialForm) {
  testimonialForm.addEventListener('submit', event => {
    if (testimonialForm.getAttribute('aria-busy') === 'true') {
      event.preventDefault();
      return;
    }
    testimonialForm.setAttribute('aria-busy', 'true');
    const button = testimonialForm.querySelector('button[type="submit"]');
    button.disabled = true;
    button.textContent = 'Submitting…';
  });
  window.addEventListener('pageshow', () => {
    testimonialForm.removeAttribute('aria-busy');
    const button = testimonialForm.querySelector('button[type="submit"]');
    button.disabled = false;
    button.textContent = 'Submit recommendation';
  });
}

const testimonialAvatar = document.querySelector('[data-testimonial-avatar]');
if (testimonialAvatar) {
  const preview = document.querySelector('[data-avatar-preview]');
  const name = document.querySelector('[data-avatar-name]');
  let objectUrl;
  testimonialAvatar.addEventListener('change', () => {
    if (objectUrl) URL.revokeObjectURL(objectUrl);
    const file = testimonialAvatar.files[0];
    name.textContent = file ? file.name : 'Choose a photo…';
    preview.hidden = !file || !file.type.startsWith('image/');
    if (!preview.hidden) {
      objectUrl = URL.createObjectURL(file);
      preview.src = objectUrl;
    } else {
      preview.removeAttribute('src');
    }
  });
}

if (document.cookie.split(';').some(cookie => cookie.trim().startsWith('admin='))) {
  for (const placeholder of document.querySelectorAll('[data-edit-post]')) {
    const link = document.createElement('a');
    link.href = `/admin/posts/${placeholder.dataset.editPost}/edit`;
    link.textContent = 'Edit';
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    placeholder.append(link);
    placeholder.hidden = false;
  }
}

for (const frame of document.querySelectorAll('[data-newsletter-content]')) {
  let observer;
  let mediaQueries = [];
  let mediaDocument;
  function syncMedia() {
    for (const [rule, query] of mediaQueries) {
      rule.media.mediaText = window.matchMedia(query).matches ? 'all' : 'not all';
    }
  }
  window.addEventListener('resize', syncMedia);

  function resizeContent() {
    observer?.disconnect();
    const body = frame.contentDocument?.body;
    if (!body) return;

    // PHP's shadow-root email uses the page viewport, not the narrower email column.
    if (mediaDocument !== body.ownerDocument) {
      mediaDocument = body.ownerDocument;
      mediaQueries = [...mediaDocument.querySelectorAll('style')]
        .flatMap(style => [...style.sheet.cssRules])
        .filter(rule => rule.type === CSSRule.MEDIA_RULE)
        .map(rule => [rule, rule.conditionText]);
    }
    syncMedia();

    function resize() {
      const style = getComputedStyle(body);
      const height = Math.ceil(body.getBoundingClientRect().bottom + frame.contentWindow.scrollY + parseFloat(style.marginBottom));
      frame.style.height = `${height}px`;
    }

    observer = new ResizeObserver(resize);
    observer.observe(body);
    resize();
  }
  frame.addEventListener('load', resizeContent);
  resizeContent();
}

const searchForm = document.querySelector('[data-search-form]');
if (searchForm && document.body.hasAttribute('data-readonly-copy')) {
  const input = searchForm.querySelector('input[type="search"]');
  searchForm.addEventListener('submit', event => {
    event.preventDefault();
    const url = new URL('/search', location.origin);
    if (input.value) url.searchParams.set('query', input.value);
    location.assign(url);
  });
}
if (searchForm && !document.body.hasAttribute('data-readonly-copy')) {
  const input = searchForm.querySelector('input[type="search"]');
  const results = document.querySelector('[data-search-results]');
  let pending;
  let controller;
  async function search() {
    controller?.abort();
    controller = new AbortController();
    const url = new URL(searchForm.action);
    if (input.value) url.searchParams.set('query', input.value);
    history.replaceState(null, '', url);
    try {
      const response = await fetch(url, { signal: controller.signal });
      if (!response.ok) throw new Error('Search failed');
      const document = new DOMParser().parseFromString(await response.text(), 'text/html');
      results.replaceChildren(...document.querySelector('[data-search-results]').childNodes);
    } catch (error) {
      if (error.name !== 'AbortError') location.assign(url);
    }
  }
  input.addEventListener('input', () => {
    clearTimeout(pending);
    controller?.abort();
    pending = setTimeout(search, 300);
  });
  searchForm.addEventListener('submit', event => {
    event.preventDefault();
    clearTimeout(pending);
    search();
  });
}

const lazyContent = document.body.hasAttribute('data-readonly-copy') ? [] : document.querySelectorAll('[data-lazy-content]');
for (const template of lazyContent) {
  const observer = new IntersectionObserver((entries) => {
    if (!entries.some((entry) => entry.isIntersecting)) return;
    template.replaceWith(template.content.cloneNode(true));
    observer.disconnect();
  }, { rootMargin: '500px' });
  observer.observe(template.parentElement);
}

window.addEventListener('load', () => {
  if (document.body.hasAttribute('data-readonly-copy')) return;
  let twitterLoaded = false;
  const tweets = new IntersectionObserver((entries, observer) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      if (!twitterLoaded) {
        twitterLoaded = true;
        const script = document.createElement('script');
        script.src = 'https://platform.twitter.com/widgets.js';
        script.async = true;
        document.body.appendChild(script);
      }
      observer.unobserve(entry.target);
    }
  }, { rootMargin: '500px' });
  for (const tweet of document.querySelectorAll('[data-lazy="twitter"]')) {
    tweets.observe(tweet);
  }
}, { once: true });

for (const button of document.querySelectorAll('[data-copy-url]')) {
  const label = button.querySelector('[data-copy-label]');
  let reset;
  button.addEventListener('click', async () => {
    clearTimeout(reset);
    try {
      await navigator.clipboard.writeText(button.dataset.copyUrl);
      label.textContent = 'Copied!';
    } catch {
      label.textContent = 'Could not copy';
    }
    reset = setTimeout(() => { label.textContent = 'Copy link'; }, 2000);
  });
}
