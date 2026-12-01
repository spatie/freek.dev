import './admin.js';

window.addEventListener('load', () => {
  const fonts = document.createElement('link');
  fonts.rel = 'stylesheet';
  fonts.href = 'https://cloud.typography.com/6194432/6581412/css/fonts.css';
  document.head.appendChild(fonts);
}, { once: true });

for (const frame of document.querySelectorAll('[data-newsletter-content]')) {
  let observer;
  function resizeContent() {
    observer?.disconnect();
    const body = frame.contentDocument?.body;
    if (!body) return;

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
