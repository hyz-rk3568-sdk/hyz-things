(function () {
  var form = document.getElementById('watch-ai-composer');
  var transcript = document.getElementById('watch-ai-transcript');
  var statusLine = document.getElementById('watch-ai-status');
  var stopButton = document.getElementById('watch-ai-stop');
  var sendButton = document.getElementById('watch-ai-send');
  if (!form || !transcript || !statusLine || !stopButton || !sendButton) return;

  var input = form.elements.message;

  var eventsUrl = form.getAttribute('data-events');
  var csrf = form.getAttribute('data-csrf');
  var moduleName = form.getAttribute('data-module');
  var sessionId = form.getAttribute('data-session');
  var question = Number(form.getAttribute('data-index') || '0');
  var id = { module: moduleName, session_id: sessionId, question: question };
  var source = null;
  var busy = false;
  var requestId = '';

  function setStatus(text) {
    statusLine.textContent = text || '';
  }

  function renderMath() {
    if (typeof window.hyzRenderWatchMath === 'function') {
      window.hyzRenderWatchMath();
    }
  }

  function setBusy(next) {
    busy = next;
    stopButton.hidden = !busy;
    sendButton.hidden = busy;
  }

  function requestKey() {
    if (requestId) return requestId;
    if (window.crypto && typeof window.crypto.randomUUID === 'function') {
      requestId = window.crypto.randomUUID();
    } else {
      requestId = 'watch-' + Date.now() + '-' + Math.random().toString(16).slice(2);
    }
    return requestId;
  }

  function connect() {
    if (!eventsUrl) return;
    if (typeof window.EventSource !== 'function') {
      setStatus('当前浏览器不支持实时更新');
      return;
    }
    if (source) source.close();
    source = new EventSource(eventsUrl);
    source.onmessage = function (event) {
      var value;
      try {
        value = JSON.parse(event.data);
      } catch (_) {
        return;
      }
      if (typeof value.html === 'string') {
        transcript.innerHTML = value.html;
        renderMath();
      }
      setBusy(value.status === 'running');
      if (value.error) {
        setStatus('出错：' + value.error);
      } else if (busy) {
        setStatus('正在生成…');
      } else {
        setStatus('');
      }
    };
    source.onerror = function () {
      setStatus('连接中断，正在重连…');
    };
  }

  function errorText(body, fallback) {
    try {
      var value = JSON.parse(body);
      if (value && value.error && value.error.message) return value.error.message;
    } catch (_) {}
    return fallback;
  }

  form.addEventListener('submit', function (event) {
    event.preventDefault();
    if (busy) return;
    var message = (input.value || '').trim() || '请解答本题';
    setBusy(true);
    setStatus('正在发送…');
    fetch('/api/v1/study/ai-practice/agent/messages', {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-HYZ-CSRF': csrf
      },
      body: JSON.stringify({
        id: id,
        message: message,
        attachments: [],
        request_id: requestKey(),
        fresh: false
      })
    }).then(function (response) {
      if (!response.ok) {
        return response.text().then(function (body) {
          setBusy(false);
          setStatus(errorText(body, '发送失败，请稍后重试'));
        });
      }
      requestId = '';
      input.value = '';
      setStatus('正在生成…');
    }).catch(function () {
      setBusy(false);
      setStatus('发送失败，请检查网络');
    });
  });

  stopButton.addEventListener('click', function () {
    if (!busy) return;
    fetch('/api/v1/study/ai-practice/agent/stop', {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-HYZ-CSRF': csrf
      },
      body: JSON.stringify({ id: id })
    }).then(function (response) {
      if (response.ok) {
        setStatus('正在停止…');
      } else {
        setStatus('停止失败，请稍后重试');
      }
    }).catch(function () {
      setStatus('停止失败，请检查网络');
    });
  });

  var details = form.closest ? form.closest('details') : null;
  if (details) {
    details.addEventListener('toggle', function () {
      if (details.open) {
        connect();
      } else if (source) {
        source.close();
        source = null;
      }
    });
    if (details.open) connect();
  } else {
    connect();
  }
})();
