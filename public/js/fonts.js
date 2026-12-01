const stylesheet = document.querySelector('[data-font-stylesheet]');

if (stylesheet && !stylesheet.sheet) {
  // Match PHP's first paint without waiting indefinitely for the font service.
  const timeout = setTimeout(() => stylesheet.remove(), 1500);
  stylesheet.addEventListener('load', () => clearTimeout(timeout), { once: true });
  stylesheet.addEventListener('error', () => clearTimeout(timeout), { once: true });
}
