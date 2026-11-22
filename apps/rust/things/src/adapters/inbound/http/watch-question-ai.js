(function () {
  var form = document.getElementById('watch-ai-composer');
  var transcript = document.getElementById('watch-ai-transcript');
  var statusLine = document.getElementById('watch-ai-status');
  var stopButton = document.getElementById('watch-ai-stop');
  var sendButton = document.getElementById('watch-ai-send');
  var deleteButton = document.getElementById('watch-ai-delete');
  if (!form || !transcript || !statusLine || !stopButton || !sendButton || !deleteButton) return;

  var input = form.elements.message;

  var eventsUrl = form.getAttribute('data-events');
  var stateUrl = form.getAttribute('data-state');
  var endpoint = form.getAttribute('data-endpoint');
  var stopUrl = form.getAttribute('data-stop');
  var csrf = form.getAttribute('data-csrf');
  var started = form.getAttribute('data-started') === 'true';
  var source = null;
  var busy = false;
  var requestId = '';
  var pollTimer = 0;
  var deleteArmed = false;
  var deleteTimer = 0;
  var confirmUncertain = false;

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
    sendButton.disabled = busy;
    deleteButton.disabled = busy;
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

  function apply(value) {
    if (!value) return;
    if (typeof value.html === 'string') {
      transcript.innerHTML = value.html;
      renderMath();
    }
    if (value.has_messages) {
      started = true;
      sendButton.textContent = '发送追问';
      deleteButton.hidden = false;
    } else if (value.status !== 'running') {
      started = false;
      sendButton.textContent = '生成 AI 解析';
      deleteButton.hidden = true;
    }
    setBusy(value.status === 'running');
    if (value.error) {
      setStatus('出错：' + value.error);
    } else if (busy) {
      setStatus('正在生成…');
    } else {
      setStatus('');
    }
  }

  function poll() {
    if (!stateUrl || source) return;
    fetch(stateUrl, { credentials: 'same-origin' }).then(function (response) {
      if (!response.ok) throw new Error('state');
      return response.json();
    }).then(function (value) {
      apply(value);
      if (value && value.status === 'running') {
        pollTimer = window.setTimeout(poll, 1200);
      }
    }).catch(function () {
      pollTimer = window.setTimeout(poll, 2500);
    });
  }

  function connect() {
    if (!eventsUrl) return;
    if (typeof window.EventSource !== 'function') {
      poll();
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
      apply(value);
    };
    source.onerror = function () {
      setStatus('连接中断，尝试恢复…');
      source.close();
      source = null;
      poll();
    };
  }

  function errorText(body, fallback) {
    try {
      var value = JSON.parse(body);
      if (value && value.error && value.error.message) return value.error.message;
    } catch (_) {}
    return fallback;
  }

  function errorCode(body) {
    try {
      var value = JSON.parse(body);
      if (value && value.error && value.error.code) return value.error.code;
    } catch (_) {}
    return '';
  }

  function resetDelete() {
    deleteArmed = false;
    window.clearTimeout(deleteTimer);
    deleteButton.textContent = '删除';
  }

  function finishDelete() {
    resetDelete();
    confirmUncertain = false;
    started = false;
    form.setAttribute('data-started', 'false');
    transcript.innerHTML = '<p class="watch-ai-empty">还没有 AI 解析。输入问题后点击发送，AI 会开始解题。</p>';
    sendButton.textContent = '生成 AI 解析';
    deleteButton.hidden = true;
    setBusy(false);
    setStatus('已删除');
  }

  function deleteReview(uncertain) {
    fetch(endpoint, {
      method: 'DELETE',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-HYZ-CSRF': csrf
      },
      body: JSON.stringify({ confirm_uncertain: uncertain })
    }).then(function (response) {
      return response.text().then(function (text) {
        if (response.ok) {
          finishDelete();
          return;
        }
        if (errorCode(text) === 'question_bank_ai_confirmation_required') {
          confirmUncertain = true;
          deleteArmed = true;
          deleteButton.textContent = '确认删除';
          deleteTimer = window.setTimeout(resetDelete, 8000);
          setStatus('远端状态不确定，再次点击确认删除');
          return;
        }
        resetDelete();
        setStatus(errorText(text, '删除失败，请稍后重试'));
      });
    }).catch(function () {
      resetDelete();
      setStatus('删除失败，请检查网络');
    });
  }

  deleteButton.addEventListener('click', function () {
    if (!started || busy) {
      if (busy) setStatus('正在生成，停止后才能删除');
      return;
    }
    if (!deleteArmed) {
      deleteArmed = true;
      deleteButton.textContent = '确认删除';
      deleteTimer = window.setTimeout(resetDelete, 5000);
      setStatus('再次点击删除以确认');
      return;
    }
    resetDelete();
    deleteReview(confirmUncertain);
  });

  form.addEventListener('submit', function (event) {
    event.preventDefault();
    if (busy) return;
    var message = (input.value || '').trim();
    var target = endpoint;
    var body;
    if (started) {
      target = endpoint + '/messages';
      body = {
        message: message || '请继续解释',
        attachments: [],
        request_id: requestKey()
      };
    } else {
      body = {
        instruction: message || '请解答本题',
        attachments: [],
        request_id: requestKey()
      };
    }
    setBusy(true);
    setStatus(started ? '正在发送…' : '正在生成…');
    fetch(target, {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-HYZ-CSRF': csrf
      },
      body: JSON.stringify(body)
    }).then(function (response) {
      if (!response.ok) {
        return response.text().then(function (text) {
          setBusy(false);
          setStatus(errorText(text, '发送失败，请稍后重试'));
        });
      }
      requestId = '';
      input.value = '';
      started = true;
      sendButton.textContent = '发送追问';
      setStatus('正在生成…');
      connect();
    }).catch(function () {
      setBusy(false);
      setStatus('发送失败，请检查网络');
    });
  });

  stopButton.addEventListener('click', function () {
    if (!busy || !stopUrl) return;
    fetch(stopUrl, {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-HYZ-CSRF': csrf
      },
      body: '{}'
    }).then(function (response) {
      if (response.ok) {
        setStatus('正在停止…');
        connect();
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
  if (form.getAttribute('data-started') === 'true') {
    var initial = form.closest ? form.closest('details') : null;
    if (!initial || initial.open) poll();
  }
})();
