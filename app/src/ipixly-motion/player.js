// Svelte action. Vite resolves these URLs at build time, including Tauri bundles.
const assets = {
  mark: new URL('./media/logo.svg', import.meta.url).href,
  start: new URL('./media/mark.png', import.meta.url).href,
  rest: new URL('./media/rest.png', import.meta.url).href,
  pulse: new URL('./media/pulse.webm', import.meta.url).href,
  welcome: new URL('./media/bounce.webm', import.meta.url).href,
  about: new URL('./media/about.webm', import.meta.url).href,
  idle: new URL('./media/idle.webm', import.meta.url).href
};
const welcomeKey = 'ipixly.welcome.seen.1';
let seenHere = false;
export function firstVisit() {
  if (seenHere) return false;
  try { if (localStorage.getItem(welcomeKey)) return false; } catch {}
  seenHere = true;
  try { localStorage.setItem(welcomeKey, '1'); } catch {}
  return true;
}

export function motion(host, options) {
  const kind = options.kind;
  const phone = kind === 'phone';
  const compact = phone || kind === 'header';
  const preference = matchMedia('(prefers-reduced-motion: reduce)');
  const poster = document.createElement('img');
  const video = document.createElement('video');
  const fallback = compact ? assets.mark : assets.rest;
  const clip = compact ? assets.pulse : assets[kind];
  let timer, ticket = 0, running = false, disposed = false, failed = false;
  let once = false, aboutStage = 'intro', cycleTimer;
  const blocked = () => disposed || failed || document.hidden || preference.matches ||
    options.halted || (compact && !options.active);
  poster.draggable = false;
  poster.alt = '';
  video.playsInline = true;
  video.muted = video.defaultMuted = true;
  video.preload = 'none';
  for (const el of [poster,video]) {
    Object.assign(el.style,{position:'absolute',inset:'0',width:'100%',height:'100%',
      objectFit:'contain',display:'block',pointerEvents:'none',opacity:'0'});
    host.appendChild(el);
  }
  function showPoster(url) {
    poster.src = url;
    poster.style.opacity = '1';
    video.style.opacity = '0';
  }
  function stop() {
    clearTimeout(timer);
    clearTimeout(cycleTimer);
    timer = cycleTimer = undefined;
    ++ticket;
    running = false;
    video.pause();
    video.loop = false;
    showPoster(fallback);
  }
  function releaseClip() {
    if (video.hasAttribute('src')) { video.removeAttribute('src'); video.load(); }
  }
  function fail() {
    if (disposed) return;
    failed = true;
    stop();
    releaseClip();
  }
  function run(stage = 'intro') {
    timer = undefined;
    if (blocked() || running) return;
    const current = ++ticket;
    running = true;
    if (!compact) once = true;
    // About uses the original approved intro only once. The supplied idle
    // loop stays alive between the two-jump clip; a single element decodes
    // at most one clip and releases it on hide/close/reduced motion.
    if (kind === 'about') aboutStage = stage;
    const source = kind === 'about'
      ? stage === 'idle' ? assets.idle : stage === 'bounce' ? assets.welcome : assets.about
      : clip;
    if (kind === 'about' && stage === 'intro') showPoster(assets.start);
    else showPoster(fallback);
    try {
      if (video.getAttribute('src') !== source) video.src = source;
      video.loop = kind === 'about' && stage === 'idle';
      video.currentTime = 0;
      video.play().then(() => {
        if (current !== ticket || blocked()) return;
        video.style.opacity = '1';
        poster.style.opacity = '0';
        if (kind === 'about' && stage === 'idle') {
          // Two seconds of jumps + seven seconds of idle = roughly nine
          // seconds between jump sequences. No repeating logo formation.
          cycleTimer = setTimeout(() => {
            if (current !== ticket || blocked()) return;
            stop();
            run('bounce');
          }, 7000);
        }
      }).catch(() => { if (current === ticket) fail(); });
    } catch { fail(); }
  }
  function schedule(ms) {
    if (!blocked() && timer === undefined && !running) timer = setTimeout(run,ms);
  }
  function sync() {
    if (blocked()) { stop(); releaseClip(); }
    else if (compact) schedule(phone ? 250 : 650);
    else if (kind === 'about' && !running) run(once ? 'idle' : 'intro');
    else if (!once) run();
  }
  video.onerror = fail;
  video.onended = () => {
    if (!running || !video.ended) return;
    stop();
    if (compact) schedule(4000);
    else if (kind === 'about' && (aboutStage === 'intro' || aboutStage === 'bounce')) run('idle');
  };
  preference.addEventListener('change',sync);
  document.addEventListener('visibilitychange',sync);
  showPoster(fallback);
  sync();
  return {
    update(next) {
      options = next;
      sync();
    },
    destroy() {
      disposed = true;
      preference.removeEventListener('change',sync);
      document.removeEventListener('visibilitychange',sync);
      video.onended = video.onerror = null;
      stop();
      releaseClip();
      video.remove();
      poster.remove();
    }
  };
}
