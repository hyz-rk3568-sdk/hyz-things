(function () {
  function render() {
    if (!window.katex) return;
    document.querySelectorAll('.watch-math[data-latex]').forEach(function (element) {
      if (element.dataset.katexRendered === 'true') return;
      try {
        window.katex.render(element.dataset.latex || '', element, {
          displayMode: element.classList.contains('watch-math-display'),
          throwOnError: false,
          trust: false,
          strict: 'warn'
        });
        element.dataset.katexRendered = 'true';
      } catch (_) {
        element.dataset.katexRendered = 'error';
      }
    });
  }
  window.hyzRenderWatchMath = render;
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', render);
  } else {
    render();
  }
})();
