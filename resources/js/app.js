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

for (const template of document.querySelectorAll('[data-lazy-content]')) {
  const observer = new IntersectionObserver((entries) => {
    if (!entries.some((entry) => entry.isIntersecting)) return;
    template.replaceWith(template.content.cloneNode(true));
    observer.disconnect();
  }, { rootMargin: '500px' });
  observer.observe(template.parentElement);
}
