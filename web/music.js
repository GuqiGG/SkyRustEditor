// The desktop plays local Steam FMOD banks. No audio is sent to the WebView.
export function attachMusic(levelName) {
  const editor = document.getElementById('screen-editor');
  const bar = editor.querySelector('.topbar');
  const controls = document.createElement('div');
  controls.className = 'render-scale';
  controls.setAttribute('role', 'group');
  controls.setAttribute('aria-label', '原版音乐 / Stock music');
  controls.innerHTML = '<button type="button" class="btn quiet" aria-pressed="false">暂停音乐</button>' +
    '<button type="button" class="btn quiet" aria-pressed="false">静音</button>' +
    '<input type="range" min="0" max="100" value="35" style="width:4rem" aria-label="音乐音量 / Music volume">' +
    '<span role="status" class="caption" style="max-width:6rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap"></span>';
  bar.append(controls);
  const [pause, mute, volume, status] = controls.children;
  let paused = false;
  let muted = false;
  let id = 0;
  let active = '';
  let timer;
  try {
    paused = localStorage.getItem('sky.music.paused') === '1';
    muted = localStorage.getItem('sky.music.muted') === '1';
    const saved = localStorage.getItem('sky.music.volume');
    if (saved !== null) volume.value = saved;
  } catch { /* Preferences are optional. */ }

  function send() {
    clearTimeout(timer);
    window.ipc.postMessage(['music', ++id, active, volume.value, Number(muted), Number(paused)].join('\n'));
  }
  function state() {
    pause.textContent = paused ? '播放音乐' : '暂停音乐';
    pause.setAttribute('aria-pressed', paused);
    mute.textContent = muted ? '取消静音' : '静音';
    mute.setAttribute('aria-pressed', muted);
  }
  function save() {
    try {
      localStorage.setItem('sky.music.paused', Number(paused));
      localStorage.setItem('sky.music.muted', Number(muted));
      localStorage.setItem('sky.music.volume', volume.value);
    } catch { /* Controls still work without storage. */ }
  }
  state();
  pause.onclick = () => { paused = !paused; state(); save(); send(); };
  mute.onclick = () => { muted = !muted; state(); save(); send(); };
  volume.oninput = () => {
    save();
    clearTimeout(timer);
    timer = setTimeout(send, 45);
  };
  window.skyMusicStatus = (request, cue, error) => {
    if (request !== id || !active) return;
    status.textContent = error ? '音乐不可用' : cue || '此场景无音乐';
    status.title = error || cue || '此场景没有可用的原版音乐';
    if (error) console.warn('原版音乐', error);
  };
  function sync() {
    const next = editor.hidden ? '' : levelName();
    if (next === active) return;
    active = next;
    status.textContent = next ? '正在加载…' : '';
    status.title = '';
    send();
  }
  const observer = new MutationObserver(sync);
  observer.observe(editor, { attributes: true, attributeFilter: ['hidden'] });
  observer.observe(document.getElementById('map-switch-name'), { childList: true, characterData: true, subtree: true });
  window.addEventListener('pagehide', () => { active = ''; send(); });
  window.addEventListener('pageshow', sync);
  sync();
}
